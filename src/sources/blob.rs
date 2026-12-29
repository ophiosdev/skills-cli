use crate::diagnostics::{Diagnostic, Result};
use crate::skills::discovery::{is_internal_skill, CONTAINER_SKIP_DIRS, FALLBACK_SKIP_DIRS};
use crate::skills::frontmatter::parse_frontmatter;
use crate::skills::frontmatter_fast::parse_frontmatter_async;
use crate::skills::hash::{hash_skill_files, is_excluded_path, HashedFile};
use crate::skills::sanitize::sanitize_metadata;
use crate::sources::github_host::get_github_host;
use crate::sources::skills_sh::parse_skills_sh_paths;
use crate::utils::constants::DEFAULT_SKILL_CONTAINER_DEPTH;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::cell::RefCell;
use std::collections::{HashMap, HashSet};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

/// Repos that self-host their downloads on the blob fast-path (upstream
/// `BLOB_ALLOWED_REPOS` keys; the download URL is the Zapier snapshot URL).
pub const BLOB_ALLOWED_REPOS: &[&str] = &["zapier/connectors"];

/// Owners whose repos are all eligible for the skills.sh-hosted blob
/// fast-path (pipeline `BLOB_ALLOWED_OWNERS`).
pub const BLOB_ALLOWED_OWNERS: &[&str] = &["vercel", "vercel-labs", "heygen-com", "remotion-dev"];

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SkillSnapshotFile {
    pub path: String,
    pub contents: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SkillDownloadResponse {
    pub files: Vec<SkillSnapshotFile>,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BlobSkill {
    pub name: String,
    pub description: String,
    pub raw_content: String,
    pub metadata: Option<serde_json::Map<String, Value>>,
    pub files: Vec<SkillSnapshotFile>,
    pub executables: HashSet<String>,
    pub snapshot_hash: String,
    pub repo_path: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TreeEntry {
    pub path: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RepoTree {
    pub sha: String,
    pub branch: String,
    pub tree: Vec<TreeEntry>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GitHubRepoInfo {
    pub private: Option<bool>,
    pub full_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BlobInstallResult {
    pub skills: Vec<BlobSkill>,
    pub tree: RepoTree,
    pub commit: Option<String>,
}

/// Why the repo tree could not be read, so the caller can tell the user what
/// to fix (upstream `BlobFallbackReason`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobFallbackReason {
    RateLimited,
    TreeUnavailable,
    NotAllowed,
    NotFound,
    Private,
    NoSkills,
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BlobFallback {
    pub reason: Option<BlobFallbackReason>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TryBlobInstallOptions {
    pub subpath: Option<String>,
    pub skill_filter: Option<String>,
    /// Explicit ref: snapshot downloads are ref-agnostic, so a pinned ref
    /// must use the git clone path (upstream `options.ref`).
    pub r#ref: Option<String>,
    /// Include skills whose frontmatter metadata marks them internal.
    pub include_internal: bool,
}

thread_local! {
    static LAST_BLOB_FALLBACK: RefCell<Option<BlobFallback>> = const { RefCell::new(None) };
}

/// The fallback reason recorded by the most recent `try_blob_install` on this
/// thread whose tree read failed (the Rust stand-in for upstream `onFallback`).
/// Consumed (cleared) by this call.
pub fn take_last_blob_fallback() -> Option<BlobFallback> {
    LAST_BLOB_FALLBACK.with(|slot| slot.borrow_mut().take())
}

fn record_fallback(reason: BlobFallbackReason) {
    LAST_BLOB_FALLBACK.with(|slot| {
        *slot.borrow_mut() = Some(BlobFallback {
            reason: Some(reason),
        });
    });
}

fn clear_fallback() {
    LAST_BLOB_FALLBACK.with(|slot| *slot.borrow_mut() = None);
}

pub fn to_skill_slug(name: &str) -> String {
    // toSkillSlug (upstream): lowercase, [\s_]+ -> '-', drop [^a-z0-9-], collapse
    // '-', then strip one leading and one trailing '-'.
    let mut out = String::with_capacity(name.len());
    let mut last_dash = false;
    for c in name.to_lowercase().chars() {
        let mapped = if c.is_whitespace() || c == '_' {
            Some('-')
        } else if c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-' {
            Some(c)
        } else {
            None
        };
        if let Some(m) = mapped {
            if m == '-' {
                if last_dash {
                    continue;
                }
                last_dash = true;
            } else {
                last_dash = false;
            }
            out.push(m);
        }
    }
    let out = out.trim_start_matches('-');
    out.trim_end_matches('-').to_owned()
}

// ---------------------------------------------------------------------------
// Session auth state (upstream `_rateLimitedThisSession` / `_ghCliUnavailable`).
// ---------------------------------------------------------------------------

// Relaxed: independent session flags guarding no payload data and no
// cross-atomic ordering; only same-location coherence matters.
static RATE_LIMITED_THIS_SESSION: AtomicBool = AtomicBool::new(false);
static GH_CLI_UNAVAILABLE: AtomicBool = AtomicBool::new(false);

/// Reset this module's auth-session flags plus the parser module's repo-info
/// cache/flags (the upstream module-level memos span both Rust modules).
pub fn reset_repo_tree_auth_state() {
    RATE_LIMITED_THIS_SESSION.store(false, Ordering::Relaxed);
    GH_CLI_UNAVAILABLE.store(false, Ordering::Relaxed);
    clear_fallback();
    crate::sources::parser::reset_github_repo_info_cache();
}

fn is_rate_limited_this_session() -> bool {
    RATE_LIMITED_THIS_SESSION.load(Ordering::Relaxed)
}

fn env_base(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().trim_end_matches('/').to_owned())
        .filter(|v| !v.is_empty())
}

fn github_api_base(host: &str) -> String {
    if let Some(base) = env_base("SKILLS_GITHUB_API_URL") {
        return base;
    }
    if host == "github.com" {
        "https://api.github.com".to_owned()
    } else {
        format!("https://{host}/api/v3")
    }
}

fn download_base() -> String {
    env_base("SKILLS_DOWNLOAD_URL").unwrap_or_else(|| "https://skills.sh".to_owned())
}

fn raw_base() -> String {
    env_base("SKILLS_RAW_URL")
        .or_else(|| env_base("SKILLS_GITHUB_RAW_URL"))
        .unwrap_or_else(|| "https://raw.githubusercontent.com".to_owned())
}

struct HttpResponse {
    status: u16,
    rate_limit_remaining: Option<String>,
    body: Vec<u8>,
}

fn http_get(url: &str, headers: &[(&str, &str)]) -> Option<HttpResponse> {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build(),
    );
    let mut request = agent.get(url).header("User-Agent", "skills-cli");
    for (name, value) in headers {
        request = request.header(*name, *value);
    }
    let response = request.call().ok()?;
    let status = response.status().as_u16();
    let rate_limit_remaining = response
        .headers()
        .get("x-ratelimit-remaining")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .map(str::to_owned);
    let body = response.into_body().read_to_vec().ok()?;
    Some(HttpResponse {
        status,
        rate_limit_remaining,
        body,
    })
}

enum ApiOutcome<T> {
    Value(T),
    RateLimited,
    AuthRetryable,
    Failed,
}

fn fetch_github_api_once<T, F: Fn(&[u8]) -> Option<T> + ?Sized>(
    endpoint: &str,
    token: Option<&str>,
    host: &str,
    parse: &F,
) -> ApiOutcome<T> {
    let url = format!("{}/{endpoint}", github_api_base(host));
    let mut headers: Vec<(&str, &str)> = vec![
        ("Accept", "application/vnd.github.v3+json"),
        ("User-Agent", "skills-cli"),
    ];
    let auth;
    if let Some(token) = token {
        auth = format!("Bearer {token}");
        headers.push(("Authorization", &auth));
    }
    let Some(response) = http_get(&url, &headers) else {
        return ApiOutcome::Failed;
    };
    if (200..300).contains(&response.status) {
        return match parse(&response.body) {
            Some(value) => ApiOutcome::Value(value),
            None => ApiOutcome::Failed,
        };
    }
    if response.status == 403 && response.rate_limit_remaining.as_deref() == Some("0") {
        return ApiOutcome::RateLimited;
    }
    if response.status == 401 || response.status == 404 {
        return ApiOutcome::AuthRetryable;
    }
    ApiOutcome::Failed
}

fn run_gh_api(endpoint: &str, host: &str) -> Option<Vec<u8>> {
    if GH_CLI_UNAVAILABLE.load(Ordering::Relaxed) {
        return None;
    }
    match Command::new("gh")
        .args(["api", endpoint, "--method", "GET", "--hostname", host])
        .env("GH_PROMPT_DISABLED", "1")
        .stderr(std::process::Stdio::null())
        .output()
    {
        Ok(output) if output.status.success() => Some(output.stdout),
        Ok(_) => None,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            GH_CLI_UNAVAILABLE.store(true, Ordering::Relaxed);
            None
        }
        Err(_) => None,
    }
}

type ApiTarget<T> = (String, Box<dyn Fn(&[u8]) -> Option<T>>);

fn fetch_github_api_via_gh_cli<T>(targets: &[ApiTarget<T>], host: &str) -> Option<T> {
    if GH_CLI_UNAVAILABLE.load(Ordering::Relaxed) {
        return None;
    }
    for (endpoint, parse) in targets {
        if let Some(stdout) = run_gh_api(endpoint, host) {
            if let Some(value) = parse(&stdout) {
                return Some(value);
            }
        }
        if GH_CLI_UNAVAILABLE.load(Ordering::Relaxed) {
            return None;
        }
    }
    None
}

fn fetch_with_available_auth<T>(targets: &[ApiTarget<T>], host: &str) -> Option<T> {
    if let Some(token) = crate::lock::global::get_github_token() {
        for (endpoint, parse) in targets {
            if let ApiOutcome::Value(value) =
                fetch_github_api_once(endpoint, Some(&token), host, parse.as_ref())
            {
                return Some(value);
            }
        }
    }
    fetch_github_api_via_gh_cli(targets, host)
}

/// upstream `fetchFirstGitHubApi`: anonymous first, token/`gh` retry only on a
/// rate-limit 403 (`x-ratelimit-remaining: 0`) or a private-repo 401/404.
fn fetch_first_github_api<T>(
    owner_repo: &str,
    targets: &[ApiTarget<T>],
    host: &str,
    unanswered: Option<T>,
) -> Option<T> {
    if !crate::sources::parser::is_github_full_name(owner_repo) {
        return None;
    }
    if is_rate_limited_this_session() {
        return fetch_with_available_auth(targets, host).or(unanswered);
    }
    for (endpoint, parse) in targets {
        match fetch_github_api_once(endpoint, None, host, parse.as_ref()) {
            ApiOutcome::Value(value) => return Some(value),
            ApiOutcome::RateLimited => {
                RATE_LIMITED_THIS_SESSION.store(true, Ordering::Relaxed);
                return fetch_with_available_auth(targets, host).or(unanswered);
            }
            ApiOutcome::AuthRetryable => {
                return fetch_with_available_auth(targets, host);
            }
            ApiOutcome::Failed => continue,
        }
    }
    unanswered
}

/// Frontmatter fields of a SKILL.md read from a repo tree.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeSkillFrontmatter {
    pub name: String,
    pub metadata: Value,
}

/// A candidate SKILL.md entry from a fetched GitHub repo tree.
#[derive(Debug, Clone, PartialEq)]
pub struct TreeSkillCandidate {
    pub path: String,
    pub blob_sha: String,
}

/// Tight cap on REST `git/blobs/{sha}` fallback reads for private repos and GHE hosts.
pub const MAX_TREE_SKILL_API_FALLBACKS: usize = 8;

fn is_git_blob_sha(s: &str) -> bool {
    s.len() == 40 && s.chars().all(|c| c.is_ascii_hexdigit())
}

fn base64_decode_tolerant(s: &str) -> Vec<u8> {
    fn val(c: u8) -> Option<u32> {
        match c {
            b'A'..=b'Z' => Some((c - b'A') as u32),
            b'a'..=b'z' => Some((c - b'a' + 26) as u32),
            b'0'..=b'9' => Some((c - b'0' + 52) as u32),
            b'+' => Some(62),
            b'/' => Some(63),
            _ => None,
        }
    }
    let bytes: Vec<u8> = s.bytes().filter(|b| val(*b).is_some()).collect();
    let mut out = Vec::new();
    for chunk in bytes.chunks(4) {
        let mut vals = [0u32; 4];
        for (i, &b) in chunk.iter().enumerate() {
            vals[i] = val(b).unwrap_or(0);
        }
        if chunk.len() >= 2 {
            out.push(((vals[0] << 2) | (vals[1] >> 4)) as u8);
        }
        if chunk.len() >= 3 {
            out.push((((vals[1] & 0xF) << 4) | (vals[2] >> 2)) as u8);
        }
        if chunk.len() >= 4 {
            out.push((((vals[2] & 0x3) << 6) | vals[3]) as u8);
        }
    }
    out
}

fn parse_blob_content(body: &[u8]) -> Option<String> {
    let value: Value = serde_json::from_slice(body).ok()?;
    let content = value.get("content")?.as_str()?;
    match value.get("encoding").and_then(Value::as_str) {
        Some("base64") => {
            Some(String::from_utf8_lossy(&base64_decode_tolerant(content)).into_owned())
        }
        _ => Some(content.to_string()),
    }
}

fn parse_tree_skill_frontmatter(content: &str) -> Option<TreeSkillFrontmatter> {
    let parsed = parse_frontmatter_async(content).ok()?;
    let data = &parsed.data;
    let name = data.get("name")?.as_str()?;
    let description = data.get("description")?.as_str()?;
    let name = sanitize_metadata(name);
    let description = sanitize_metadata(description);
    if name.is_empty() || description.is_empty() {
        return None;
    }
    Some(TreeSkillFrontmatter {
        name,
        metadata: data.get("metadata").cloned().unwrap_or(Value::Null),
    })
}

/// Read a SKILL.md's frontmatter by its blob SHA from a fetched tree, using
/// the same lazy authentication as `fetch_repo_tree`.
pub fn fetch_tree_skill_frontmatter(
    owner_repo: &str,
    blob_sha: &str,
) -> Option<TreeSkillFrontmatter> {
    if !is_git_blob_sha(blob_sha) {
        return None;
    }
    let content = fetch_blob_content(owner_repo, blob_sha, &get_github_host())?;
    parse_tree_skill_frontmatter(&content)
}

fn fetch_blob_content(owner_repo: &str, blob_sha: &str, host: &str) -> Option<String> {
    let targets: Vec<ApiTarget<String>> = vec![(
        format!("repos/{owner_repo}/git/blobs/{blob_sha}"),
        Box::new(parse_blob_content),
    )];
    fetch_first_github_api(owner_repo, &targets, host, None)
}

/// Read one file of a fetched tree at the same commit: anonymously from
/// raw.githubusercontent.com when its Git blob SHA matches, else from the blob API.
pub fn fetch_tree_file(
    owner_repo: &str,
    branch: &str,
    path: &str,
    blob_sha: &str,
) -> Option<String> {
    if !is_git_blob_sha(blob_sha) {
        return None;
    }
    let host = get_github_host();
    if host == "github.com" {
        if let Some(raw) = fetch_raw_content(owner_repo, branch, path) {
            if git_blob_sha(&raw) == blob_sha.to_lowercase() {
                return Some(raw);
            }
        }
    }
    fetch_blob_content(owner_repo, blob_sha, &host)
}

enum RawFrontmatterOutcome {
    Ok(Option<TreeSkillFrontmatter>),
    Stale,
    Unavailable,
}

fn fetch_raw_tree_skill_candidate(
    owner_repo: &str,
    branch: &str,
    skill_path: &str,
    blob_sha: &str,
) -> RawFrontmatterOutcome {
    // Always anonymous: never send Authorization to raw.githubusercontent.com.
    let Some(content) = fetch_raw_content(owner_repo, branch, skill_path) else {
        return RawFrontmatterOutcome::Unavailable;
    };
    if git_blob_sha(&content) != blob_sha.to_lowercase() {
        return RawFrontmatterOutcome::Stale;
    }
    RawFrontmatterOutcome::Ok(parse_tree_skill_frontmatter(&content))
}

#[derive(Clone, Copy, PartialEq)]
enum BlobApiAuthMode {
    Unauth,
    Token,
    Gh,
}

fn probe_blob_api(
    owner_repo: &str,
    blob_sha: &str,
    host: &str,
) -> Option<(String, BlobApiAuthMode, Option<String>)> {
    let endpoint = format!("repos/{owner_repo}/git/blobs/{blob_sha}");
    let try_auth = || -> Option<(String, BlobApiAuthMode, Option<String>)> {
        if let Some(token) = crate::lock::global::get_github_token() {
            match fetch_github_api_once(&endpoint, Some(&token), host, &parse_blob_content) {
                ApiOutcome::Value(content) => {
                    return Some((content, BlobApiAuthMode::Token, Some(token)));
                }
                ApiOutcome::RateLimited => return None,
                _ => {}
            }
        }
        let targets: Vec<ApiTarget<String>> =
            vec![(endpoint.clone(), Box::new(parse_blob_content))];
        fetch_github_api_via_gh_cli(&targets, host)
            .map(|content| (content, BlobApiAuthMode::Gh, None))
    };

    if is_rate_limited_this_session() {
        return try_auth();
    }
    match fetch_github_api_once(&endpoint, None, host, &parse_blob_content) {
        ApiOutcome::Value(content) => Some((content, BlobApiAuthMode::Unauth, None)),
        ApiOutcome::RateLimited => {
            RATE_LIMITED_THIS_SESSION.store(true, Ordering::Relaxed);
            try_auth()
        }
        ApiOutcome::AuthRetryable => try_auth(),
        ApiOutcome::Failed => None,
    }
}

/// Read frontmatter for pending SKILL.md candidates from a fetched GitHub
/// repo tree. On `github.com`, probes `raw.githubusercontent.com`
/// anonymously first (zero REST quota, blob-SHA verified); private repos and
/// GHE hosts fall back to `git/blobs/{sha}` under a tight cap, stopping on
/// rate-limit or auth failures.
pub fn fetch_tree_skill_frontmatters(
    owner_repo: &str,
    branch: &str,
    candidates: &[TreeSkillCandidate],
) -> Vec<Option<TreeSkillFrontmatter>> {
    let mut results: Vec<Option<TreeSkillFrontmatter>> = vec![None; candidates.len()];
    if !crate::sources::parser::is_github_full_name(owner_repo) || candidates.is_empty() {
        return results;
    }
    let valid: Vec<(usize, &TreeSkillCandidate)> = candidates
        .iter()
        .enumerate()
        .filter(|(_, c)| is_git_blob_sha(&c.blob_sha))
        .collect();
    if valid.is_empty() {
        return results;
    }
    let host = get_github_host();

    if host == "github.com" {
        let first = valid[0].1;
        let first_outcome =
            fetch_raw_tree_skill_candidate(owner_repo, branch, &first.path, &first.blob_sha);
        let first_unavailable = matches!(first_outcome, RawFrontmatterOutcome::Unavailable);
        if !first_unavailable {
            if let RawFrontmatterOutcome::Ok(frontmatter) = first_outcome {
                results[valid[0].0] = frontmatter;
            }
            let rest: Vec<&TreeSkillCandidate> = valid[1..].iter().map(|(_, c)| *c).collect();
            if !rest.is_empty() {
                let outcomes = crate::utils::concurrency::map_concurrent(
                    &rest,
                    crate::utils::concurrency::http_concurrency(),
                    |candidate| {
                        fetch_raw_tree_skill_candidate(
                            owner_repo,
                            branch,
                            &candidate.path,
                            &candidate.blob_sha,
                        )
                    },
                );
                for (i, outcome) in outcomes.into_iter().enumerate() {
                    if let RawFrontmatterOutcome::Ok(frontmatter) = outcome {
                        results[valid[i + 1].0] = frontmatter;
                    }
                }
            }
            return results;
        }
    }

    // Private repo on github.com (anonymous raw unavailable) or GHE host.
    let api_candidates = &valid[..valid.len().min(MAX_TREE_SKILL_API_FALLBACKS)];
    let Some((first_content, mode, token)) =
        probe_blob_api(owner_repo, &api_candidates[0].1.blob_sha, &host)
    else {
        return results;
    };
    results[api_candidates[0].0] = parse_tree_skill_frontmatter(&first_content);
    let rest = &api_candidates[1..];
    if rest.is_empty() {
        return results;
    }

    if mode == BlobApiAuthMode::Gh {
        for (index, candidate) in rest {
            let targets: Vec<ApiTarget<String>> = vec![(
                format!("repos/{owner_repo}/git/blobs/{}", candidate.blob_sha),
                Box::new(parse_blob_content),
            )];
            let Some(content) = fetch_github_api_via_gh_cli(&targets, &host) else {
                break;
            };
            results[*index] = parse_tree_skill_frontmatter(&content);
        }
        return results;
    }

    let stopped = AtomicBool::new(false);
    let rest_items: Vec<(usize, String)> = rest
        .iter()
        .map(|(index, candidate)| (*index, candidate.blob_sha.clone()))
        .collect();
    let outcomes = crate::utils::concurrency::map_concurrent(
        &rest_items,
        crate::utils::concurrency::http_concurrency(),
        |(index, blob_sha)| {
            if stopped.load(Ordering::SeqCst) {
                return (*index, None);
            }
            let endpoint = format!("repos/{owner_repo}/git/blobs/{blob_sha}");
            let outcome =
                fetch_github_api_once(&endpoint, token.as_deref(), &host, &parse_blob_content);
            match outcome {
                ApiOutcome::Value(content) => (*index, parse_tree_skill_frontmatter(&content)),
                ApiOutcome::RateLimited => {
                    if mode == BlobApiAuthMode::Unauth {
                        RATE_LIMITED_THIS_SESSION.store(true, Ordering::Relaxed);
                    }
                    stopped.store(true, Ordering::SeqCst);
                    (*index, None)
                }
                ApiOutcome::AuthRetryable => {
                    stopped.store(true, Ordering::SeqCst);
                    (*index, None)
                }
                ApiOutcome::Failed => (*index, None),
            }
        },
    );
    for (index, frontmatter) in outcomes {
        results[index] = frontmatter;
    }
    results
}

fn tree_fetch_failed() -> Diagnostic {
    Diagnostic::new(
        "SKILLS_SOURCE_FETCH_FAILED",
        "Failed to fetch the repository tree from the GitHub API.".to_owned(),
    )
}

fn parse_tree_entry(value: &Value) -> Option<TreeEntry> {
    let obj = value.as_object()?;
    let mode = match obj.get("mode") {
        Some(Value::String(s)) => Some(s.clone()),
        Some(Value::Number(n)) => Some(n.to_string()),
        _ => None,
    };
    Some(TreeEntry {
        path: obj.get("path")?.as_str()?.to_owned(),
        ty: obj.get("type")?.as_str()?.to_owned(),
        sha: obj.get("sha")?.as_str()?.to_owned(),
        size: obj.get("size").and_then(Value::as_u64),
        mode,
    })
}

/// A usable answer from the recursive Trees API.
#[derive(Debug, Clone, PartialEq)]
pub enum TreeAnswer {
    Complete(RepoTree),
    /// The branch exists, but GitHub left out part of the tree.
    Truncated,
}

pub fn parse_repo_tree(branch: &str, body: &[u8]) -> Option<TreeAnswer> {
    let value: Value = serde_json::from_slice(body).ok()?;
    // A truncated response confirms the branch exists. Do not try another branch.
    if value.get("truncated").and_then(Value::as_bool) == Some(true) {
        return Some(TreeAnswer::Truncated);
    }
    let sha = value.get("sha")?.as_str()?.to_owned();
    let entries = value.get("tree")?.as_array()?;
    let tree = entries.iter().filter_map(parse_tree_entry).collect();
    Some(TreeAnswer::Complete(RepoTree {
        sha,
        branch: branch.to_owned(),
        tree,
    }))
}

fn branches_for(r: Option<&str>) -> Vec<String> {
    match r {
        Some(branch) if !branch.is_empty() => vec![branch.to_owned()],
        _ => vec!["HEAD".to_owned(), "main".to_owned(), "master".to_owned()],
    }
}

fn fetch_repo_tree_with_host(owner_repo: &str, r: Option<&str>, host: &str) -> Option<RepoTree> {
    let targets: Vec<ApiTarget<TreeAnswer>> = branches_for(r)
        .into_iter()
        .map(|branch| {
            let endpoint = format!(
                "repos/{owner_repo}/git/trees/{}?recursive=1",
                crate::utils::url::encode_uri_component(&branch)
            );
            let parser_branch = branch.clone();
            (
                endpoint,
                Box::new(move |body: &[u8]| parse_repo_tree(&parser_branch, body))
                    as Box<dyn Fn(&[u8]) -> Option<TreeAnswer>>,
            )
        })
        .collect();
    match fetch_first_github_api(owner_repo, &targets, host, None)? {
        TreeAnswer::Complete(tree) => Some(tree),
        TreeAnswer::Truncated => None,
    }
}

/// Fetch a GitHub repository's visibility and canonical name. The live
/// lookup (with its scoped memo) is implemented by `sources::parser`.
pub fn fetch_repo_info(owner_repo: &str, fresh: bool) -> Result<Option<GitHubRepoInfo>> {
    let Some((owner, repo)) = crate::sources::parser::parse_owner_repo(owner_repo) else {
        return Ok(None);
    };
    crate::sources::parser::fetch_github_repo_info(&owner, &repo, fresh)
}

/// Fetch the full recursive tree for a GitHub repo (host from `GH_HOST`).
/// Tries branches in order: ref (if specified), then HEAD, main, and master.
pub fn fetch_repo_tree(owner_repo: &str, r: Option<&str>) -> Result<RepoTree> {
    let host = get_github_host();
    fetch_repo_tree_with_host(owner_repo, r, &host).ok_or_else(tree_fetch_failed)
}

/// Fetch the full recursive tree for a Gitea/Forgejo repo over its v1 API.
pub fn fetch_gitea_repo_tree(origin: &str, owner_repo: &str, r: Option<&str>) -> Result<RepoTree> {
    let authorization = crate::lock::global::gitea_authorization_header(
        crate::lock::global::get_gitea_token().as_deref(),
    );
    let origin = origin.strip_suffix('/').unwrap_or(origin);
    let owner_repo_path = owner_repo
        .split('/')
        .map(crate::utils::url::encode_uri_component)
        .collect::<Vec<_>>()
        .join("/");
    let base = format!("{origin}/api/v1/repos/{owner_repo_path}/git/trees");
    for branch in branches_for(r) {
        let url = format!(
            "{base}/{}?recursive=true",
            crate::utils::url::encode_uri_component(&branch)
        );
        let mut headers: Vec<(&str, &str)> = vec![("Accept", "application/json")];
        if let Some(auth) = &authorization {
            headers.push(("Authorization", auth));
        }
        let Some(response) = http_get(&url, &headers) else {
            continue;
        };
        if !(200..300).contains(&response.status) {
            continue;
        }
        let Ok(value) = serde_json::from_slice::<Value>(&response.body) else {
            continue;
        };
        let (Some(sha), Some(entries)) = (
            value.get("sha").and_then(Value::as_str),
            value.get("tree").and_then(Value::as_array),
        ) else {
            continue;
        };
        let tree = entries
            .iter()
            .filter_map(|entry| {
                let parsed = parse_tree_entry(entry)?;
                if parsed.ty == "blob" || parsed.ty == "tree" {
                    Some(parsed)
                } else {
                    None
                }
            })
            .collect();
        return Ok(RepoTree {
            sha: sha.to_owned(),
            branch,
            tree,
        });
    }
    Err(tree_fetch_failed())
}

fn is_commit_sha(value: &str) -> bool {
    value.len() == 40 && value.chars().all(|c| c.is_ascii_hexdigit())
}

fn fetch_tree_commit_with_host(owner_repo: &str, tree: &RepoTree, host: &str) -> Option<String> {
    let branch_query = if tree.branch == "HEAD" {
        String::new()
    } else {
        format!(
            "&sha={}",
            crate::utils::url::encode_uri_component(&tree.branch)
        )
    };
    let endpoint = format!("repos/{owner_repo}/commits?per_page=1{branch_query}");
    let tree_sha = tree.sha.clone();
    let targets: Vec<ApiTarget<String>> = vec![(
        endpoint,
        Box::new(move |body: &[u8]| {
            let value: Value = serde_json::from_slice(body).ok()?;
            let latest = value.as_array()?.first()?;
            let sha = latest.get("sha")?.as_str()?;
            if !is_commit_sha(sha) {
                return None;
            }
            let commit_tree_sha = latest
                .get("commit")
                .and_then(|c| c.get("tree"))
                .and_then(|t| t.get("sha"))
                .and_then(Value::as_str);
            if sha == tree_sha || commit_tree_sha == Some(tree_sha.as_str()) {
                Some(sha.to_lowercase())
            } else {
                None
            }
        }),
    )];
    fetch_first_github_api(owner_repo, &targets, host, None)
}

/// GitHub's record of a commit signature.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CommitVerification {
    pub verified: bool,
    /// When GitHub verified it, in epoch milliseconds.
    pub time: Option<i64>,
}

pub fn parse_commit_verification(sha: &str, body: &[u8]) -> Option<CommitVerification> {
    let value: Value = serde_json::from_slice(body).ok()?;
    if value.get("sha").and_then(Value::as_str) != Some(sha) {
        return None;
    }
    let record = value.get("verification")?;
    Some(CommitVerification {
        verified: record.get("verified")?.as_bool()?,
        time: record
            .get("verified_at")
            .and_then(Value::as_str)
            .and_then(crate::security::commit_policy::parse_utc_timestamp),
    })
}

pub fn fetch_commit_verification(
    owner_repo: &str,
    sha: &str,
    host: &str,
) -> Option<CommitVerification> {
    let expected = sha.to_string();
    let targets: Vec<ApiTarget<CommitVerification>> = vec![(
        format!("repos/{owner_repo}/git/commits/{sha}"),
        Box::new(move |body: &[u8]| parse_commit_verification(&expected, body)),
    )];
    fetch_first_github_api(owner_repo, &targets, host, None)
}

/// The commit at the tip of `tree.branch`, when it is still the commit
/// `tree` was read from.
pub fn fetch_tree_commit(owner_repo: &str, tree: &RepoTree) -> Result<Option<String>> {
    let host = get_github_host();
    Ok(fetch_tree_commit_with_host(owner_repo, tree, &host))
}

/// Extract the folder hash (tree SHA) for a specific skill path from a repo tree.
pub fn get_skill_folder_hash_from_tree(tree: &RepoTree, skill_path: &str) -> Option<String> {
    let mut folder_path = skill_path.replace('\\', "/");
    // /\/?skill\.md$/i, then /\/$/.
    if folder_path.len() >= 8
        && folder_path.is_char_boundary(folder_path.len() - 8)
        && folder_path[folder_path.len() - 8..].eq_ignore_ascii_case("skill.md")
    {
        folder_path.truncate(folder_path.len() - 8);
        if folder_path.ends_with('/') {
            folder_path.pop();
        }
    }
    if folder_path.ends_with('/') {
        folder_path.pop();
    }
    if folder_path.is_empty() {
        return Some(tree.sha.clone());
    }
    if let Some(exact) = tree
        .tree
        .iter()
        .find(|entry| entry.ty == "tree" && entry.path == folder_path)
    {
        return Some(exact.sha.clone());
    }
    let lower = folder_path.to_lowercase();
    let matches: Vec<&TreeEntry> = tree
        .tree
        .iter()
        .filter(|entry| entry.ty == "tree" && entry.path.to_lowercase() == lower)
        .collect();
    if matches.len() == 1 {
        Some(matches[0].sha.clone())
    } else {
        None
    }
}

fn priority_prefixes() -> Vec<String> {
    let mut prefixes: Vec<String> = vec![
        String::new(),
        "skills/".to_owned(),
        "skills/.curated/".to_owned(),
        "skills/.experimental/".to_owned(),
        "skills/.system/".to_owned(),
    ];
    for dir in crate::agents::definitions::AGENT_PROJECT_SKILL_DIRS {
        prefixes.push(format!("{dir}/"));
    }
    prefixes
}

/// Find all SKILL.md file paths in a repo tree, applying the same priority
/// directory logic as `discoverSkills()`.
pub fn find_skill_md_paths(
    tree: &RepoTree,
    subpath: Option<&str>,
    extra_containers: &[String],
) -> Vec<String> {
    let subpath_prefix = match subpath {
        Some(s) if !s.is_empty() => {
            if s.ends_with('/') {
                s.to_owned()
            } else {
                format!("{s}/")
            }
        }
        _ => String::new(),
    };
    let filtered_paths: Vec<String> = tree
        .tree
        .iter()
        .filter(|entry| {
            entry.ty == "blob"
                && entry
                    .path
                    .rsplit('/')
                    .next()
                    .is_some_and(|last| last.eq_ignore_ascii_case("skill.md"))
        })
        .map(|entry| entry.path.clone())
        .filter(|path| {
            subpath_prefix.is_empty()
                || path.starts_with(&subpath_prefix)
                || *path == format!("{subpath_prefix}SKILL.md")
        })
        .collect();
    if filtered_paths.is_empty() {
        return Vec::new();
    }

    let priorities = priority_prefixes();
    let skill_folders: HashSet<String> = filtered_paths
        .iter()
        .map(|p| get_skill_folder_path(p))
        .collect();
    let mut extra_prefixes: Vec<String> = Vec::new();
    for dir in extra_containers {
        let prefix = format!("{dir}/");
        if !priorities.contains(&prefix) && !extra_prefixes.contains(&prefix) {
            extra_prefixes.push(prefix);
        }
    }
    let subpath_is_container = (subpath_prefix == "skills/"
        || subpath_prefix.ends_with("/skills/"))
        && !tree
            .tree
            .iter()
            .any(|entry| entry.path.starts_with(&format!("{subpath_prefix}skills/")));

    let mut found: Vec<String> = Vec::new();
    let mut seen_found: HashSet<&str> = HashSet::new();
    let mut all_prefixes = priorities.clone();
    all_prefixes.extend(extra_prefixes.iter().cloned());
    for priority_prefix in &all_prefixes {
        let full_prefix = format!("{subpath_prefix}{priority_prefix}");
        let is_container = !priority_prefix.is_empty() || subpath_is_container;
        let is_extra_container = extra_prefixes.contains(priority_prefix);
        for skill_md_path in &filtered_paths {
            let Some(rest) = skill_md_path.strip_prefix(&full_prefix) else {
                continue;
            };
            let parts: Vec<&str> = rest.split('/').collect();
            if parts.len() == 1 {
                if !is_extra_container && seen_found.insert(skill_md_path.as_str()) {
                    found.push(skill_md_path.clone());
                }
            } else if parts.len() == 2 {
                if seen_found.insert(skill_md_path.as_str()) {
                    found.push(skill_md_path.clone());
                }
            } else if is_container
                && parts.len() >= 3
                && parts.len() <= DEFAULT_SKILL_CONTAINER_DEPTH + 1
            {
                let skill_dirs = &parts[..parts.len() - 1];
                let has_ancestor_skill = (0..skill_dirs.len().saturating_sub(1)).any(|index| {
                    let ancestor = skill_dirs[..=index].join("/");
                    skill_folders.contains(&format!("{full_prefix}{ancestor}"))
                });
                if skill_dirs
                    .iter()
                    .all(|dir| !CONTAINER_SKIP_DIRS.contains(dir))
                    && !has_ancestor_skill
                    && seen_found.insert(skill_md_path.as_str())
                {
                    found.push(skill_md_path.clone());
                }
            }
        }
    }
    if !found.is_empty() {
        return found;
    }
    // Match the on-disk fallback walk from the selected directory.
    filtered_paths
        .into_iter()
        .filter(|path| {
            let relative = path.strip_prefix(&subpath_prefix).unwrap_or(path);
            relative.split('/').count() <= 6
                && !relative
                    .split('/')
                    .any(|part| FALLBACK_SKIP_DIRS.contains(&part))
        })
        .collect()
}

/// upstream `selectSkills` gate in `tryBlobInstall`: selection by frontmatter
/// name is only sound when every candidate's raw SKILL.md matches its tree
/// blob SHA. Missing or stale metadata returns false (caller clones).
pub fn skill_md_contents_match_tree(owner_repo: &str, tree: &RepoTree, paths: &[String]) -> bool {
    let hashes: HashMap<&str, &str> = tree
        .tree
        .iter()
        .map(|entry| (entry.path.as_str(), entry.sha.as_str()))
        .collect();
    paths.iter().all(|path| {
        fetch_raw_content(owner_repo, &tree.branch, path).is_some_and(|content| {
            hashes
                .get(path.as_str())
                .is_some_and(|sha| git_blob_sha(&content) == *sha)
        })
    })
}

fn encode_github_ref(r: &str) -> String {
    r.split('/')
        .map(crate::utils::url::encode_uri_component)
        .collect::<Vec<_>>()
        .join("/")
}

fn encode_github_path(path: &str) -> String {
    encode_github_ref(path)
}

fn fetch_raw_content(owner_repo: &str, branch: &str, file_path: &str) -> Option<String> {
    if !crate::sources::parser::is_github_full_name(owner_repo) {
        return None;
    }
    let url = format!(
        "{}/{owner_repo}/{}/{}",
        raw_base(),
        encode_github_ref(branch),
        encode_github_path(file_path)
    );
    let response = http_get(&url, &[])?;
    if (200..300).contains(&response.status) {
        Some(String::from_utf8_lossy(&response.body).into_owned())
    } else {
        None
    }
}

fn fetch_skill_download(source: &str, slug: &str) -> Option<SkillDownloadResponse> {
    let url = if source.eq_ignore_ascii_case("zapier/connectors") {
        format!(
            "https://connectors-skills.zapier.com/download/{}/snapshot.json",
            crate::utils::url::encode_uri_component(slug)
        )
    } else {
        let (owner, repo) = source.split_once('/')?;
        format!(
            "{}/api/download/{}/{}/{}",
            download_base(),
            crate::utils::url::encode_uri_component(owner),
            crate::utils::url::encode_uri_component(repo),
            crate::utils::url::encode_uri_component(slug)
        )
    };
    let response = http_get(&url, &[])?;
    if !(200..300).contains(&response.status) {
        return None;
    }
    let value: Value = serde_json::from_slice(&response.body).ok()?;
    let files = value.get("files")?.as_array()?;
    let mut parsed = Vec::with_capacity(files.len());
    for file in files {
        parsed.push(SkillSnapshotFile {
            path: file.get("path")?.as_str()?.to_owned(),
            contents: file.get("contents")?.as_str()?.to_owned(),
        });
    }
    Some(SkillDownloadResponse {
        files: parsed,
        hash: value
            .get("hash")
            .and_then(Value::as_str)
            .unwrap_or_default()
            .to_owned(),
    })
}

fn get_skill_folder_path(skill_md_path: &str) -> String {
    if skill_md_path.eq_ignore_ascii_case("skill.md") {
        String::new()
    } else if skill_md_path.len() >= 9 && skill_md_path.is_char_boundary(skill_md_path.len() - 9) {
        skill_md_path[..skill_md_path.len() - 9].to_owned()
    } else {
        String::new()
    }
}

// SHA-1 (git blob hashing; no sha1 crate in this port's dependency set).
fn git_blob_sha(contents: &str) -> String {
    fn sha1(data: &[u8]) -> [u8; 20] {
        let mut h: [u32; 5] = [0x67452301, 0xEFCDAB89, 0x98BADCFE, 0x10325476, 0xC3D2E1F0];
        let bit_len = (data.len() as u64).wrapping_mul(8);
        let mut msg = data.to_vec();
        msg.push(0x80);
        while msg.len() % 64 != 56 {
            msg.push(0);
        }
        msg.extend_from_slice(&bit_len.to_be_bytes());
        for chunk in msg.chunks_exact(64) {
            let mut w = [0u32; 80];
            for i in 0..16 {
                w[i] = u32::from_be_bytes([
                    chunk[i * 4],
                    chunk[i * 4 + 1],
                    chunk[i * 4 + 2],
                    chunk[i * 4 + 3],
                ]);
            }
            for i in 16..80 {
                w[i] = (w[i - 3] ^ w[i - 8] ^ w[i - 14] ^ w[i - 16]).rotate_left(1);
            }
            let (mut a, mut b, mut c, mut d, mut e) = (h[0], h[1], h[2], h[3], h[4]);
            for (i, &wi) in w.iter().enumerate() {
                let (f, k) = match i {
                    0..=19 => ((b & c) | ((!b) & d), 0x5A827999u32),
                    20..=39 => (b ^ c ^ d, 0x6ED9EBA1),
                    40..=59 => ((b & c) | (b & d) | (c & d), 0x8F1BBCDC),
                    _ => (b ^ c ^ d, 0xCA62C1D6),
                };
                let temp = a
                    .rotate_left(5)
                    .wrapping_add(f)
                    .wrapping_add(e)
                    .wrapping_add(k)
                    .wrapping_add(wi);
                e = d;
                d = c;
                c = b.rotate_left(30);
                b = a;
                a = temp;
            }
            h[0] = h[0].wrapping_add(a);
            h[1] = h[1].wrapping_add(b);
            h[2] = h[2].wrapping_add(c);
            h[3] = h[3].wrapping_add(d);
            h[4] = h[4].wrapping_add(e);
        }
        let mut out = [0u8; 20];
        for (i, word) in h.iter().enumerate() {
            out[i * 4..i * 4 + 4].copy_from_slice(&word.to_be_bytes());
        }
        out
    }
    let mut buf = format!("blob {}\0", contents.len()).into_bytes();
    buf.extend_from_slice(contents.as_bytes());
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(40);
    for b in sha1(&buf) {
        out.push(HEX[usize::from(b >> 4)] as char);
        out.push(HEX[usize::from(b & 0xf)] as char);
    }
    out
}

fn has_current_snapshot(tree: &RepoTree, skill_md_path: &str, files: &[SkillSnapshotFile]) -> bool {
    let folder_path = get_skill_folder_path(skill_md_path);
    let folder_prefix = if folder_path.is_empty() {
        String::new()
    } else {
        format!("{folder_path}/")
    };
    let tree_blobs: HashMap<String, String> = tree
        .tree
        .iter()
        .filter(|entry| entry.ty == "blob" && entry.path.starts_with(&folder_prefix))
        .map(|entry| {
            (
                entry.path[folder_prefix.len()..].to_owned(),
                entry.sha.clone(),
            )
        })
        .collect();
    // Root skills install only SKILL.md; nested skills need every installable blob.
    let required_paths: Vec<String> = if !folder_path.is_empty() {
        tree_blobs
            .keys()
            .filter(|path| !is_excluded_path(path))
            .cloned()
            .collect()
    } else {
        vec![skill_md_path.to_owned()]
    };
    let snapshot_paths: HashSet<&str> = files.iter().map(|f| f.path.as_str()).collect();
    if !required_paths
        .iter()
        .all(|path| snapshot_paths.contains(path.as_str()))
    {
        return false;
    }
    files.iter().all(|file| {
        tree_blobs
            .get(&file.path)
            .is_some_and(|sha| sha == &git_blob_sha(&file.contents))
    })
}

struct ParsedSkill {
    repo_path: String,
    name: String,
    description: String,
    raw_content: String,
    slug: String,
    metadata: Option<serde_json::Map<String, Value>>,
}

/// Attempt to resolve skills from a GitHub repo via the blob fast path
/// instead of cloning. Returns `None` when the caller should fall back to
/// git clone. Token auth comes from `GITHUB_TOKEN`/`GH_TOKEN` env (with a
/// `gh api` fallback), never from a callback in this port.
pub fn try_blob_install(
    owner_repo: &str,
    options: &TryBlobInstallOptions,
) -> Result<Option<BlobInstallResult>> {
    clear_fallback();
    // Snapshot downloads are keyed only by owner, repository, and skill
    // slug. They are not bound to the requested ref, so an explicit ref
    // must use git clone.
    if options.r#ref.is_some() || !crate::sources::parser::is_github_full_name(owner_repo) {
        return Ok(None);
    }

    // 1. Fetch the full repo tree (github.com only; GH_HOST must not decide
    // where the API request or its token goes).
    let Some(tree) = fetch_repo_tree_with_host(owner_repo, None, "github.com") else {
        record_fallback(if is_rate_limited_this_session() {
            BlobFallbackReason::RateLimited
        } else {
            BlobFallbackReason::TreeUnavailable
        });
        return Ok(None);
    };

    // 2. Discover SKILL.md paths, including container dirs declared in
    // skills.sh.json (checked against the tree first to avoid a request
    // when the repo has no config file).
    let trimmed_subpath = options
        .subpath
        .as_deref()
        .map(|s| s.trim_end_matches('/'))
        .unwrap_or_default();
    let config_path = if trimmed_subpath.is_empty() {
        crate::sources::skills_sh::SKILLS_SH_CONFIG_FILE.to_owned()
    } else {
        format!(
            "{trimmed_subpath}/{}",
            crate::sources::skills_sh::SKILLS_SH_CONFIG_FILE
        )
    };
    let config_content = if tree
        .tree
        .iter()
        .any(|entry| entry.ty == "blob" && entry.path == config_path)
    {
        fetch_raw_content(owner_repo, &tree.branch, &config_path)
    } else {
        None
    };
    let extra_containers = config_content
        .as_deref()
        .map(parse_skills_sh_paths)
        .unwrap_or_default();
    let mut skill_md_paths =
        find_skill_md_paths(&tree, options.subpath.as_deref(), &extra_containers);
    if skill_md_paths.is_empty() {
        return Ok(None);
    }

    // 3. Narrow down by folder name when a skill filter is set.
    let filter_slug = options
        .skill_filter
        .as_deref()
        .map(to_skill_slug)
        .filter(|s| !s.is_empty());
    if let Some(filter) = &filter_slug {
        let matched: Vec<String> = skill_md_paths
            .iter()
            .filter(|path| {
                let segments: Vec<&str> = path.split('/').collect();
                segments.len() >= 2 && to_skill_slug(segments[segments.len() - 2]) == *filter
            })
            .cloned()
            .collect();
        if !matched.is_empty() {
            skill_md_paths = matched;
        }
    }

    // 4. Fetch SKILL.md content anonymously from the raw host. Do not
    // contact the download API before this succeeds: an authenticated tree
    // fetch can resolve a private repo, and the anonymous raw fetch
    // prevents leaking private repo/skill identifiers to skills.sh.
    let mut parsed_skills: Vec<ParsedSkill> = Vec::new();
    for md_path in &skill_md_paths {
        let Some(content) = fetch_raw_content(owner_repo, &tree.branch, md_path) else {
            continue;
        };
        let Ok(parsed) = parse_frontmatter(&content) else {
            continue;
        };
        let (Some(name), Some(description)) = (
            parsed.data.get("name").and_then(Value::as_str),
            parsed.data.get("description").and_then(Value::as_str),
        ) else {
            continue;
        };
        if name.is_empty() || description.is_empty() {
            continue;
        }
        let metadata_value = parsed.data.get("metadata").cloned().unwrap_or(Value::Null);
        if is_internal_skill(&metadata_value) && !options.include_internal {
            continue;
        }
        let name = sanitize_metadata(name);
        parsed_skills.push(ParsedSkill {
            repo_path: md_path.clone(),
            slug: to_skill_slug(&name),
            name,
            description: sanitize_metadata(description),
            raw_content: content,
            metadata: metadata_value.as_object().cloned(),
        });
    }
    if parsed_skills.is_empty() {
        return Ok(None);
    }

    let filtered_skills: Vec<ParsedSkill> = if let Some(filter) = &filter_slug {
        let matched: Vec<ParsedSkill> = parsed_skills
            .iter()
            .filter(|skill| &skill.slug == filter)
            .map(|skill| ParsedSkill {
                repo_path: skill.repo_path.clone(),
                name: skill.name.clone(),
                description: skill.description.clone(),
                raw_content: skill.raw_content.clone(),
                slug: skill.slug.clone(),
                metadata: skill.metadata.clone(),
            })
            .collect();
        if matched.is_empty() {
            parsed_skills
        } else {
            matched
        }
    } else {
        parsed_skills
    };

    // 5. Fetch full snapshots from the download API.
    let source = owner_repo.to_lowercase();
    let mut downloads: Vec<SkillDownloadResponse> = Vec::with_capacity(filtered_skills.len());
    for skill in &filtered_skills {
        let Some(download) = fetch_skill_download(&source, &skill.slug) else {
            return Ok(None);
        };
        downloads.push(download);
    }
    let commit = fetch_tree_commit_with_host(owner_repo, &tree, "github.com");

    // 6. Convert to BlobSkill objects.
    let mut blob_skills: Vec<BlobSkill> = Vec::with_capacity(filtered_skills.len());
    for (skill, download) in filtered_skills.iter().zip(downloads) {
        let folder_path = get_skill_folder_path(&skill.repo_path);
        // A root-level SKILL.md means the repository root is a skill
        // entrypoint, not that the entire repo is installable payload.
        let files: Vec<SkillSnapshotFile> = if folder_path.is_empty() {
            download
                .files
                .into_iter()
                .filter(|file| file.path.eq_ignore_ascii_case("skill.md"))
                .collect()
        } else {
            download.files
        };
        let folder_prefix = if folder_path.is_empty() {
            String::new()
        } else {
            format!("{folder_path}/")
        };
        let executables: HashSet<String> = tree
            .tree
            .iter()
            .filter(|entry| entry.mode.as_deref() == Some("100755"))
            .filter(|entry| entry.path.starts_with(&folder_prefix))
            .map(|entry| entry.path[folder_prefix.len()..].to_owned())
            .collect();
        // Hash locally rather than trusting download.hash, so the lock
        // records the same computedHash a clone install would.
        let hashed: Vec<HashedFile> = files
            .iter()
            .filter(|file| !is_excluded_path(&file.path))
            .map(|file| HashedFile {
                path: file.path.clone(),
                content: file.contents.clone().into_bytes(),
            })
            .collect();
        blob_skills.push(BlobSkill {
            name: skill.name.clone(),
            description: skill.description.clone(),
            raw_content: skill.raw_content.clone(),
            metadata: skill.metadata.clone(),
            files,
            executables,
            snapshot_hash: hash_skill_files(&hashed).unwrap_or_default(),
            repo_path: skill.repo_path.clone(),
        });
    }

    // A successful response can still be incomplete or stale. Only install
    // bytes that match the tree used for update tracking.
    if !blob_skills
        .iter()
        .all(|skill| has_current_snapshot(&tree, &skill.repo_path, &skill.files))
    {
        return Ok(None);
    }

    Ok(Some(BlobInstallResult {
        skills: blob_skills,
        tree,
        commit,
    }))
}
