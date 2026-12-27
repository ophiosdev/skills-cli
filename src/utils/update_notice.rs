use crate::diagnostics::Result;
use crate::lock::global::read_skill_lock;
use crate::lock::local::read_local_lock;
use crate::sources::blob::{get_skill_folder_hash_from_tree, RepoTree, TreeEntry};
use crate::sources::github_host::get_github_host;
use crate::utils::ci::is_ci;
use crate::utils::concurrency::{http_concurrency, map_concurrent};
use std::collections::{HashMap, HashSet};
use std::io::IsTerminal;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/** The whole check gives up after this long and prints nothing. */
const CHECK_BUDGET_MS: u64 = 1500;
/** Leave the anonymous rate limit to the commands that need it. */
const MIN_RATE_LIMIT_REMAINING: f64 = 10.0;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateNoticeOptions {
    pub cwd: Option<PathBuf>,
    pub exclude: HashSet<String>,
}

/// Only a person at a terminal sees the notice; scripts, agents and CI skip the requests.
pub fn should_check_for_updates() -> bool {
    std::io::stdin().is_terminal() && std::io::stdout().is_terminal() && !is_ci()
}

#[derive(Debug, Clone)]
enum Pin {
    Hash(String),
    Commit(String),
}

#[derive(Debug, Clone)]
struct LockedGitHubSkill {
    repo: String,
    r#ref: Option<String>,
    skill_path: String,
    pin: Pin,
}

fn is_tree_sha(value: &str) -> bool {
    value.len() == 40 && value.chars().all(|c| c.is_ascii_hexdigit())
}

fn read_locked_github_skills(
    global: bool,
    options: &UpdateNoticeOptions,
) -> Result<Vec<LockedGitHubSkill>> {
    let cwd = options
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    if global {
        let lock = read_skill_lock()?;
        Ok(lock
            .skills
            .iter()
            .flat_map(|(name, entry)| {
                if options.exclude.contains(name) || entry.source_type != "github" {
                    return None;
                }
                let skill_path = entry.skill_path.as_deref().filter(|s| !s.is_empty())?;
                if !is_tree_sha(&entry.skill_folder_hash) {
                    return None;
                }
                Some(LockedGitHubSkill {
                    repo: entry.source.clone(),
                    r#ref: entry.r#ref.clone(),
                    skill_path: skill_path.to_string(),
                    pin: Pin::Hash(entry.skill_folder_hash.clone()),
                })
            })
            .collect())
    } else {
        // Project locks record a content hash, so compare the folder at the locked commit instead.
        let lock = read_local_lock(Some(&cwd), false)?;
        Ok(lock
            .skills
            .iter()
            .flat_map(|(name, entry)| {
                if options.exclude.contains(name) || entry.source_type != "github" {
                    return None;
                }
                let skill_path = entry.skill_path.as_deref().filter(|s| !s.is_empty())?;
                let commit = entry.commit.as_deref().filter(|s| !s.is_empty())?;
                Some(LockedGitHubSkill {
                    repo: entry.source.clone(),
                    r#ref: entry.r#ref.clone(),
                    skill_path: skill_path.to_string(),
                    pin: Pin::Commit(commit.to_string()),
                })
            })
            .collect())
    }
}

fn encode_uri_component(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for &byte in value.as_bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => {
                out.push(byte as char)
            }
            _ => out.push_str(&format!("%{byte:02X}")),
        }
    }
    out
}

fn api_base() -> String {
    if let Ok(value) = std::env::var("SKILLS_GITHUB_API_URL") {
        let trimmed = value.trim();
        if !trimmed.is_empty() {
            return trimmed.trim_end_matches('/').to_string();
        }
    }
    let host = get_github_host();
    if host == "github.com" {
        "https://api.github.com".to_string()
    } else {
        format!("https://{host}/api/v3")
    }
}

/**
 * Count the installed GitHub skills in one scope whose folder changed upstream,
 * or null when the check could not finish. One anonymous Trees API request per
 * repo and ref (plus one per locked commit for project skills), no auth
 * fallbacks or clones, and a fixed time budget.
 */
pub fn count_outdated_skills(global: bool, options: &UpdateNoticeOptions) -> Result<Option<usize>> {
    let skills = match read_locked_github_skills(global, options) {
        Ok(skills) => skills,
        Err(_) => return Ok(None),
    };
    if skills.is_empty() {
        return Ok(Some(0));
    }

    let deadline = Instant::now() + Duration::from_millis(CHECK_BUDGET_MS);
    let base = api_base();
    // Low on rate limit: stop sending requests, and report nothing rather than a partial count
    let exhausted = AtomicBool::new(false);
    let incomplete = AtomicBool::new(false);
    let trees: Mutex<HashMap<String, Option<RepoTree>>> = Mutex::new(HashMap::new());

    let fetch_tree = |repo: &str, reference: &str| -> Option<RepoTree> {
        if exhausted.load(Ordering::SeqCst) || Instant::now() >= deadline {
            incomplete.store(true, Ordering::SeqCst);
            return None;
        }
        let remaining = deadline.saturating_duration_since(Instant::now());
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(remaining))
                .build(),
        );
        let url = format!(
            "{base}/repos/{repo}/git/trees/{}?recursive=1",
            encode_uri_component(reference)
        );
        let response = agent
            .get(&url)
            .header("Accept", "application/vnd.github.v3+json")
            .call()
            .ok()?;
        let status = response.status().as_u16();
        let rate_remaining = response
            .headers()
            .get("x-ratelimit-remaining")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<f64>().ok());
        if let Some(remaining_count) = rate_remaining {
            if remaining_count < MIN_RATE_LIMIT_REMAINING {
                exhausted.store(true, Ordering::SeqCst);
            }
        }
        if !(200..300).contains(&status) {
            // A rate-limited answer says nothing about the skill
            if status == 403 || status == 429 {
                incomplete.store(true, Ordering::SeqCst);
            }
            return None;
        }
        let body = response.into_body().read_to_vec().ok()?;
        let value: serde_json::Value = serde_json::from_slice(&body).ok()?;
        let sha = value.get("sha")?.as_str()?.to_string();
        let entries = value.get("tree")?.as_array()?;
        let mut tree = Vec::with_capacity(entries.len());
        for entry in entries {
            let Some(path) = entry.get("path").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(ty) = entry.get("type").and_then(|v| v.as_str()) else {
                continue;
            };
            let Some(entry_sha) = entry.get("sha").and_then(|v| v.as_str()) else {
                continue;
            };
            tree.push(TreeEntry {
                path: path.to_string(),
                ty: ty.to_string(),
                sha: entry_sha.to_string(),
                size: entry.get("size").and_then(|v| v.as_u64()),
                mode: entry
                    .get("mode")
                    .and_then(|v| v.as_str())
                    .map(str::to_string),
            });
        }
        Some(RepoTree {
            sha,
            branch: reference.to_string(),
            tree,
        })
    };

    let outdated = map_concurrent(&skills, http_concurrency(), |skill| {
        let tree_at = |repo: &str, reference: &str| -> Option<RepoTree> {
            let key = format!("{repo}\n{reference}");
            {
                let guard = trees.lock().unwrap_or_else(|e| e.into_inner());
                if let Some(cached) = guard.get(&key) {
                    return cached.clone();
                }
            }
            let fetched = fetch_tree(repo, reference);
            let mut guard = trees.lock().unwrap_or_else(|e| e.into_inner());
            guard.entry(key).or_insert_with(|| fetched.clone()).clone()
        };
        let reference = skill.r#ref.as_deref().unwrap_or("HEAD");
        let tip = tree_at(&skill.repo, reference);
        let latest = tip
            .as_ref()
            .and_then(|tree| get_skill_folder_hash_from_tree(tree, &skill.skill_path));
        let Some(latest) = latest else {
            return false;
        };
        match &skill.pin {
            Pin::Hash(hash) => latest != *hash,
            Pin::Commit(commit) => {
                let pinned = tree_at(&skill.repo, commit);
                let installed = pinned
                    .as_ref()
                    .and_then(|tree| get_skill_folder_hash_from_tree(tree, &skill.skill_path));
                matches!(installed, Some(installed) if installed != latest)
            }
        }
    });

    if incomplete.load(Ordering::SeqCst) || Instant::now() >= deadline {
        return Ok(None);
    }
    Ok(Some(outdated.iter().filter(|flag| **flag).count()))
}

/// The notice `add` prints after installing, or null when there is nothing to say.
pub fn get_update_notice(global: bool, options: &UpdateNoticeOptions) -> Result<Option<String>> {
    if !should_check_for_updates() {
        return Ok(None);
    }
    let count = count_outdated_skills(global, options).unwrap_or_default();
    let Some(count) = count.filter(|c| *c > 0) else {
        return Ok(None);
    };
    let scope = if global { "global" } else { "project" };
    let verb = if count == 1 {
        "skill has"
    } else {
        "skills have"
    };
    let flag = if global { "-g" } else { "-p" };
    Ok(Some(format!(
        "{count} {scope} {verb} new updates. Run `skills update {flag}` to update them."
    )))
}
