//! Checks well-known indexes for changed and new skills.

use crate::diagnostics::{Diagnostic, Result};
use crate::skills::pipeline::source_name_of;
use crate::sources::wellknown::{
    compute_well_known_skill_digest, get_well_known_max_index_bytes, WellKnownFileContent,
    WellKnownSkill, WellKnownSkillEntry,
};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WellKnownUpdateItem {
    pub name: String,
    pub skill_name: Option<String>,
    pub digest: String,
    pub subagents: Vec<String>,
    pub install_mode: Option<String>,
}

/// A well-known skill to reinstall: its source changed, or (`missing`) the
/// source still matches the lock but no installation remains.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ChangedWellKnownSkill {
    pub item: WellKnownUpdateItem,
    pub missing: bool,
}

/// upstream discriminated union mapped onto one struct: `changed_skills` carries the
/// changed skills, `status: 'error'` is returned as `Err(Diagnostic)` by
/// `check_well_known_for_updates` (see tests/wellknown-update.rs header), and
/// the remaining fields carry the upstream union's other arms for internal use.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct WellKnownCheckResult {
    pub changed_skills: Vec<ChangedWellKnownSkill>,
    pub status: String,
    pub new_skills: Vec<String>,
    pub removed_skills: Vec<String>,
    pub error: Option<String>,
}

// ---------------------------------------------------------------------------
// Well-known check / process
// ---------------------------------------------------------------------------

pub fn check_well_known_for_updates(
    base_url: &str,
    items: &[WellKnownUpdateItem],
) -> Result<WellKnownCheckResult> {
    let locked_names: HashSet<String> = items
        .iter()
        .map(|item| source_name_of(&item.name, item.skill_name.as_deref()).to_string())
        .collect();
    check_well_known_inner(base_url, items, &locked_names, &HashMap::new(), &|_| true)
}

pub(super) const WELLKNOWN_INDEX_NOT_FOUND_CODE: &str = "SKILLS_WELLKNOWN_INDEX_NOT_FOUND";

pub(super) fn wellknown_index_not_found() -> Diagnostic {
    Diagnostic::new(
        WELLKNOWN_INDEX_NOT_FOUND_CODE,
        "No skills found at this URL. Make sure the server has a /.well-known/agent-skills/index.json or /.well-known/skills/index.json file.",
    )
}

pub(super) fn wellknown_index_too_large(url: &str, max: u64) -> Diagnostic {
    Diagnostic::new(
        "SKILLS_WELLKNOWN_INDEX_TOO_LARGE",
        format!(
            "Well-known skills index at {} is larger than the {} limit. Set wellKnown.maxIndexSize to a larger value (for example `skills config set wellKnown.maxIndexSize 8MiB`).",
            url,
            crate::sources::wellknown::format_bytes(max)
        ),
    )
}

pub(super) struct UrlParts {
    pub(super) scheme: String,
    pub(super) origin: String,
    pub(super) hostname: String,
    pub(super) path: String,
}

pub(super) fn split_url_parts(url: &str) -> Option<UrlParts> {
    let (scheme, rest) = url.split_once("://")?;
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority_raw = &rest[..authority_end];
    let authority = match authority_raw.rfind('@') {
        Some(at) => &authority_raw[at + 1..],
        None => authority_raw,
    };
    let hostname = if let Some(stripped) = authority.strip_prefix('[') {
        stripped.split(']').next()?.to_ascii_lowercase()
    } else {
        authority
            .split(':')
            .next()
            .unwrap_or("")
            .to_ascii_lowercase()
    };
    if hostname.is_empty() || scheme.is_empty() {
        return None;
    }
    let tail = &rest[authority_end..];
    let path_end = tail.find(['?', '#']).unwrap_or(tail.len());
    Some(UrlParts {
        scheme: scheme.to_ascii_lowercase(),
        origin: format!("{scheme}://{authority}"),
        hostname,
        path: tail[..path_end].to_string(),
    })
}

#[derive(Debug, Clone)]
pub(super) struct WkEntry {
    pub(super) name: String,
    pub(super) description: String,
    pub(super) digest: Option<String>,
    pub(super) artifact_url: Option<String>,
    pub(super) files: Vec<String>,
    pub(super) v2: bool,
    pub(super) resolved_base: String,
    pub(super) wk_path: String,
}

pub(super) fn wk_entry_source_url(entry: &WkEntry) -> String {
    if entry.v2 {
        entry.artifact_url.clone().unwrap_or_default()
    } else {
        let base = entry
            .resolved_base
            .strip_suffix('/')
            .unwrap_or(&entry.resolved_base);
        format!("{base}/{}/{}/SKILL.md", entry.wk_path, entry.name)
    }
}

pub(super) fn valid_wellknown_skill_name(name: &str) -> bool {
    // /^(?!.*--)[a-z0-9](?:[a-z0-9-]{0,62}[a-z0-9])?$/
    if name.is_empty() || name.len() > 64 || name.contains("--") {
        return false;
    }
    let is_alnum = |c: char| c.is_ascii_lowercase() || c.is_ascii_digit();
    let chars: Vec<char> = name.chars().collect();
    is_alnum(chars[0])
        && is_alnum(chars[chars.len() - 1])
        && chars.iter().all(|c| is_alnum(*c) || *c == '-')
}

pub(super) fn resolve_artifact_url(raw: &str, index_url: &str) -> Option<String> {
    if raw.starts_with("http://") || raw.starts_with("https://") {
        return Some(raw.to_string());
    }
    let parts = split_url_parts(index_url)?;
    if let Some(path) = raw.strip_prefix('/') {
        return Some(format!("{}/{path}", parts.origin));
    }
    let dir_end = index_url.rfind('/');
    let dir = &index_url[..dir_end?];
    Some(format!("{dir}/{raw}"))
}

pub(super) fn normalize_wellknown_index(
    value: &serde_json::Value,
    index_url: &str,
    wk_path: &str,
) -> Option<Vec<WkEntry>> {
    let record = value.as_object()?;
    let skills = record.get("skills")?.as_array()?;
    let schema = record
        .get("$schema")
        .cloned()
        .unwrap_or(serde_json::Value::Null);
    if schema.as_str() == Some("https://schemas.agentskills.io/discovery/0.2.0/schema.json") {
        let index_scheme = split_url_parts(index_url)?.scheme;
        let mut entries = Vec::new();
        for raw in skills {
            let Some(obj) = raw.as_object() else { continue };
            let name = obj.get("name").and_then(|v| v.as_str()).unwrap_or("");
            let description = obj
                .get("description")
                .and_then(|v| v.as_str())
                .unwrap_or("");
            let ty = obj.get("type").and_then(|v| v.as_str()).unwrap_or("");
            let url = obj.get("url").and_then(|v| v.as_str()).unwrap_or("");
            let digest = obj.get("digest").and_then(|v| v.as_str()).unwrap_or("");
            let digest_valid = digest.len() == 71
                && digest.starts_with("sha256:")
                && digest[7..]
                    .chars()
                    .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase());
            if !valid_wellknown_skill_name(name)
                || description.is_empty()
                || description.chars().count() > 1024
                || !matches!(ty, "skill-md" | "archive")
                || url.is_empty()
                || !digest_valid
            {
                continue;
            }
            let Some(artifact_url) = resolve_artifact_url(url, index_url) else {
                continue;
            };
            let artifact_scheme = split_url_parts(&artifact_url)?.scheme;
            if artifact_scheme != "https" && !(artifact_scheme == "http" && index_scheme == "http")
            {
                continue;
            }
            entries.push(WkEntry {
                name: name.to_string(),
                description: description.to_string(),
                digest: Some(digest.to_string()),
                artifact_url: Some(artifact_url),
                files: Vec::new(),
                v2: true,
                resolved_base: String::new(),
                wk_path: wk_path.to_string(),
            });
        }
        if entries.is_empty() {
            return None;
        }
        return Some(entries);
    }
    if !schema.is_null() {
        return None;
    }

    // Legacy/v0.1.0: all entries must be valid or the index is rejected wholesale.
    let marker = format!("/{wk_path}/index.json");
    let resolved_base = index_url.strip_suffix(&marker)?.to_string();
    let mut entries = Vec::new();
    for raw in skills {
        let obj = raw.as_object()?;
        let name = obj.get("name").and_then(|v| v.as_str()).unwrap_or("");
        let description = obj
            .get("description")
            .and_then(|v| v.as_str())
            .unwrap_or("");
        let files_value = obj.get("files").and_then(|v| v.as_array());
        if !valid_wellknown_skill_name(name) || description.is_empty() {
            return None;
        }
        let files_value = files_value?;
        if files_value.is_empty() {
            return None;
        }
        let mut files = Vec::with_capacity(files_value.len());
        let mut has_skill_md = false;
        for file in files_value {
            let file_str = file.as_str()?;
            if file_str.is_empty()
                || file_str.starts_with('/')
                || file_str.starts_with('\\')
                || file_str.contains('\0')
                || file_str.contains("..")
            {
                return None;
            }
            if file_str.to_lowercase() == "skill.md" {
                has_skill_md = true;
            }
            files.push(file_str.to_string());
        }
        if !has_skill_md {
            return None;
        }
        entries.push(WkEntry {
            name: name.to_string(),
            description: description.to_string(),
            digest: None,
            artifact_url: None,
            files,
            v2: false,
            resolved_base: resolved_base.clone(),
            wk_path: wk_path.to_string(),
        });
    }
    Some(entries)
}

pub(super) struct WkIndexProbe {
    pub(super) entries: Vec<WkEntry>,
    pub(super) scoped: bool,
}

pub(super) fn probe_wellknown_index(base_url: &str) -> Result<Option<Vec<WkEntry>>> {
    let Some(parts) = split_url_parts(base_url) else {
        return Ok(None);
    };
    let base_path = parts
        .path
        .strip_suffix('/')
        .unwrap_or(&parts.path)
        .to_string();
    let root_origin = parts.origin.clone();
    let source_base_url = format!("{root_origin}{base_path}");
    let is_pack_page = matches!(parts.hostname.as_str(), "skills.sh" | "www.skills.sh") && {
        let segments: Vec<&str> = parts.path.split('/').collect();
        segments.len() > 2 && segments[1] == "p" && !segments[2].is_empty()
    };
    let max_bytes = get_well_known_max_index_bytes();
    let timeout = Duration::from_secs(10);

    let mut urls: Vec<(String, String, bool, String)> = Vec::new();
    for wk_path in [".well-known/agent-skills", ".well-known/skills"] {
        urls.push((
            format!("{source_base_url}/{wk_path}/index.json"),
            wk_path.to_string(),
            true,
            source_base_url.clone(),
        ));
        if !base_path.is_empty() {
            urls.push((
                format!("{root_origin}/{wk_path}/index.json"),
                wk_path.to_string(),
                false,
                root_origin.clone(),
            ));
        }
    }

    let mut candidates: Vec<WkIndexProbe> = Vec::new();
    let mut rate_limited_url: Option<String> = None;
    let mut scoped_too_large: Option<Diagnostic> = None;
    let mut unscoped_too_large: Option<Diagnostic> = None;

    for (index_url, wk_path, scoped, _resolved_base) in &urls {
        let record_too_large =
            |diagnostic: Diagnostic,
             scoped_too_large: &mut Option<Diagnostic>,
             unscoped_too_large: &mut Option<Diagnostic>| {
                if *scoped {
                    if scoped_too_large.is_none() {
                        *scoped_too_large = Some(diagnostic);
                    }
                } else if unscoped_too_large.is_none() {
                    *unscoped_too_large = Some(diagnostic);
                }
            };
        let agent = ureq::Agent::new_with_config(
            ureq::Agent::config_builder()
                .http_status_as_error(false)
                .timeout_global(Some(timeout))
                .build(),
        );
        let response = match agent
            .get(index_url)
            .header("X-Skills-Update-Check", "1")
            .call()
        {
            Ok(response) => response,
            Err(_) => continue,
        };
        let status = response.status().as_u16();
        if status == 429 && is_pack_page && *scoped {
            if rate_limited_url.is_none() {
                rate_limited_url = Some(index_url.clone());
            }
            continue;
        }
        if !(200..300).contains(&status) {
            continue;
        }
        let declared_len = response
            .headers()
            .get("content-length")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.trim().parse::<u64>().ok());
        if declared_len.is_some_and(|len| len > max_bytes) {
            record_too_large(
                wellknown_index_too_large(index_url, max_bytes),
                &mut scoped_too_large,
                &mut unscoped_too_large,
            );
            continue;
        }
        let body = match response.into_body().read_to_vec() {
            Ok(body) => body,
            Err(_) => continue,
        };
        if body.len() as u64 > max_bytes {
            record_too_large(
                wellknown_index_too_large(index_url, max_bytes),
                &mut scoped_too_large,
                &mut unscoped_too_large,
            );
            continue;
        }
        let value: serde_json::Value = match serde_json::from_slice(&body) {
            Ok(value) => value,
            Err(_) => continue,
        };
        let Some(entries) = normalize_wellknown_index(&value, index_url, wk_path) else {
            continue;
        };
        candidates.push(WkIndexProbe {
            entries,
            scoped: *scoped,
        });
    }

    let has_scoped_candidate = candidates.iter().any(|c| c.scoped);
    if let Some(error) = scoped_too_large {
        if !has_scoped_candidate {
            return Err(error);
        }
    }
    if let Some(error) = unscoped_too_large {
        if candidates.is_empty() {
            return Err(error);
        }
    }
    if let Some(url) = rate_limited_url {
        if !has_scoped_candidate {
            return Err(Diagnostic::new(
                "SKILLS_WELLKNOWN_INDEX_RATE_LIMITED",
                format!("Well-known skills index at {url} was rate limited (HTTP 429)."),
            ));
        }
    }
    Ok(candidates.into_iter().next().map(|c| c.entries))
}

pub(super) enum WkV1Fetch {
    Fetched(Box<WellKnownSkill>),
    Incomplete,
    Missing,
}

pub(super) fn fetch_wellknown_text(url: &str) -> Option<String> {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build(),
    );
    let response = agent.get(url).call().ok()?;
    if !(200..300).contains(&response.status().as_u16()) {
        return None;
    }
    let body = response.into_body().read_to_vec().ok()?;
    Some(String::from_utf8_lossy(&body).into_owned())
}

pub(super) fn fetch_wellknown_v1_skill(entry: &WkEntry) -> WkV1Fetch {
    let base = entry
        .resolved_base
        .strip_suffix('/')
        .unwrap_or(&entry.resolved_base);
    let directory = format!("{base}/{}/{}", entry.wk_path, entry.name);
    let Some(skill_md) = fetch_wellknown_text(&format!("{directory}/SKILL.md")) else {
        return WkV1Fetch::Missing;
    };
    let mut files: std::collections::HashMap<String, WellKnownFileContent> =
        std::collections::HashMap::new();
    files.insert(
        "SKILL.md".to_string(),
        WellKnownFileContent {
            content: skill_md,
            executable: false,
        },
    );
    for file_path in entry
        .files
        .iter()
        .filter(|f| f.to_lowercase() != "skill.md")
    {
        let Some(content) = fetch_wellknown_text(&format!("{directory}/{file_path}")) else {
            return WkV1Fetch::Incomplete;
        };
        files.insert(
            file_path.clone(),
            WellKnownFileContent {
                content,
                executable: false,
            },
        );
    }
    WkV1Fetch::Fetched(Box::new(WellKnownSkill {
        files,
        executables: HashSet::new(),
        index_entry: WellKnownSkillEntry {
            source: None,
            name: entry.name.clone(),
            description: entry.description.clone(),
            url: None,
            digest: None,
            ty: None,
        },
        name: entry.name.clone(),
    }))
}

pub(super) fn check_well_known_inner(
    base_url: &str,
    items: &[WellKnownUpdateItem],
    locked_names: &HashSet<String>,
    names_by_artifact_url: &HashMap<String, HashSet<String>>,
    is_installed: &dyn Fn(&WellKnownUpdateItem) -> bool,
) -> Result<WellKnownCheckResult> {
    let Some(entries) = probe_wellknown_index(base_url)? else {
        return Err(wellknown_index_not_found());
    };

    let by_name: HashMap<&str, &WkEntry> = entries
        .iter()
        .map(|entry| (entry.name.as_str(), entry))
        .collect();
    let mut removed_skills: Vec<String> = Vec::new();
    let mut changed_skills: Vec<ChangedWellKnownSkill> = Vec::new();
    let mut compare_digest = |item: &WellKnownUpdateItem, digest: Option<&str>| {
        let outdated = item.digest.is_empty() || digest != Some(item.digest.as_str());
        if outdated || !is_installed(item) {
            changed_skills.push(ChangedWellKnownSkill {
                item: item.clone(),
                missing: !outdated,
            });
        }
    };
    let mut needs_content_check: Vec<&WellKnownUpdateItem> = Vec::new();

    for item in items {
        let source_name = source_name_of(&item.name, item.skill_name.as_deref());
        match by_name.get(source_name) {
            None => removed_skills.push(item.name.clone()),
            Some(entry) if !entry.v2 => needs_content_check.push(item),
            Some(entry) => compare_digest(item, entry.digest.as_deref()),
        }
    }

    let new_skills: Vec<String> = entries
        .iter()
        .filter(|entry| {
            !locked_names.contains(&entry.name)
                && !names_by_artifact_url
                    .get(&wk_entry_source_url(entry))
                    .is_some_and(|names| names.contains(&entry.name))
        })
        .map(|entry| entry.name.clone())
        .collect();

    if !needs_content_check.is_empty() {
        let tracked: HashSet<&str> = needs_content_check
            .iter()
            .map(|item| source_name_of(&item.name, item.skill_name.as_deref()))
            .collect();
        // An incomplete download says nothing about upstream changes, so skip the skill.
        let mut incomplete: HashSet<String> = HashSet::new();
        let mut digests: HashMap<String, String> = HashMap::new();
        let mut fetched_count = 0usize;
        for entry in entries.iter().filter(|e| tracked.contains(e.name.as_str())) {
            match fetch_wellknown_v1_skill(entry) {
                WkV1Fetch::Fetched(skill) => {
                    fetched_count += 1;
                    digests.insert(entry.name.clone(), compute_well_known_skill_digest(&skill));
                }
                WkV1Fetch::Incomplete => {
                    incomplete.insert(entry.name.clone());
                }
                WkV1Fetch::Missing => {}
            }
        }
        if fetched_count == 0 {
            return Err(wellknown_index_not_found());
        }
        for item in &needs_content_check {
            let source_name = source_name_of(&item.name, item.skill_name.as_deref());
            if incomplete.contains(source_name) {
                continue;
            }
            compare_digest(item, digests.get(source_name).map(String::as_str));
        }
    }

    let status = if changed_skills.is_empty() && removed_skills.is_empty() {
        "current"
    } else {
        "changed"
    };
    Ok(WellKnownCheckResult {
        changed_skills,
        status: status.to_string(),
        new_skills,
        removed_skills,
        error: None,
    })
}
