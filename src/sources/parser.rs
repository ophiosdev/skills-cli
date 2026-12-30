use crate::diagnostics::{Diagnostic, Result};
use crate::sources::blob::GitHubRepoInfo;
use crate::sources::gitea_host::{is_gitea_host, normalized_hostname};
use crate::sources::github_host::{get_github_host, is_github_host};
use crate::types::{ParsedSource, SourceKind};
use crate::utils::url::{decode_percent_encoded, encode_uri_component};
use std::cell::RefCell;
use std::collections::HashMap;
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// A GitHub `owner/repo`: the characters GitHub allows, never a `.` or `..` repo.
/// (Pattern text of the upstream `GITHUB_FULL_NAME` RegExp; the Rust port validates by hand.)
pub const GITHUB_FULL_NAME: &str = r"^[A-Za-z0-9-]+\/(?!\.\.?$)[A-Za-z0-9._-]+$";

const SOURCE_ALIASES: &[(&str, &str)] = &[
    ("coinbase/agentWallet", "coinbase/agentic-wallet-skills"),
    ("vercel-labs/vercel-skills", "vercel-labs/agent-skills"),
];

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseSourceOptions {
    pub github_host: Option<String>,
    pub cwd: Option<String>,
}

// ---------------------------------------------------------------------------
// Small lexical helpers (no regex crate in this port; patterns are matched
// by hand following the upstream originals in parser).
// ---------------------------------------------------------------------------

fn starts_with_i(s: &str, prefix: &str) -> bool {
    let (s, prefix) = (s.as_bytes(), prefix.as_bytes());
    s.len() >= prefix.len() && s[..prefix.len()].eq_ignore_ascii_case(prefix)
}

fn is_commit_sha(value: &str) -> bool {
    // Mirrors git `isCommitSha`: /^[0-9a-f]{40}$/i. Duplicated here rather
    // than calling sources::git so this module keeps no stub dependency.
    value.len() == 40 && value.chars().all(|c| c.is_ascii_hexdigit())
}

pub(crate) fn is_github_full_name(slug: &str) -> bool {
    let Some(slash) = slug.find('/') else {
        return false;
    };
    let owner = &slug[..slash];
    let repo = &slug[slash + 1..];
    !owner.is_empty()
        && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        && !repo.is_empty()
        && repo != "."
        && repo != ".."
        && repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_' || c == '-')
}

fn decode_url_encoded_lossy(value: &str) -> String {
    // URLSearchParams decoding: '+' is a space, bytes are decoded lossily.
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                let hex = |b: u8| -> Option<u8> {
                    match b {
                        b'0'..=b'9' => Some(b - b'0'),
                        b'a'..=b'f' => Some(b - b'a' + 10),
                        b'A'..=b'F' => Some(b - b'A' + 10),
                        _ => None,
                    }
                };
                match (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                    (Some(h), Some(l)) => {
                        out.push((h << 4) | l);
                        i += 3;
                    }
                    _ => {
                        out.push(bytes[i]);
                        i += 1;
                    }
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn strip_git_suffix(s: &str) -> &str {
    s.strip_suffix(".git").unwrap_or(s)
}

fn strip_git_suffix_i(s: &str) -> &str {
    if s.len() >= 4
        && s.is_char_boundary(s.len() - 4)
        && s[s.len() - 4..].eq_ignore_ascii_case(".git")
    {
        &s[..s.len() - 4]
    } else {
        s
    }
}

fn ends_with_git_i(s: &str) -> bool {
    strip_git_suffix_i(s).len() != s.len()
}

fn non_empty(value: Option<String>) -> Option<String> {
    value.filter(|s| !s.is_empty())
}

fn build_parsed_source(
    kind: SourceKind,
    url: String,
    reference: Option<String>,
    subpath: Option<String>,
    skill_filter: Option<String>,
) -> ParsedSource {
    ParsedSource {
        kind,
        url,
        subpath: non_empty(subpath),
        local_path: None,
        r#ref: non_empty(reference),
        skill_filter: non_empty(skill_filter),
    }
}

fn current_cwd_string() -> String {
    std::env::current_dir()
        .map(|p| p.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn drive_of(s: &str) -> Option<&str> {
    let bytes = s.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        // Both bytes are ASCII, so byte index 2 is a char boundary.
        Some(&s[..2])
    } else {
        None
    }
}

/// Lexical Upstream `resolve(base, input)` semantics. Windows drive paths are
/// resolved lexically on any OS (the ported tests encode Upstream-on-Windows
/// behaviour for `C:\...` bases); POSIX paths split on `/` only.
fn resolve_lexical(base: &str, input: &str) -> String {
    #[cfg(windows)]
    if base.is_empty() {
        return crate::utils::paths::normalize_path(std::path::Path::new(input))
            .to_string_lossy()
            .into_owned();
    }

    fn push_segment(stack: &mut Vec<String>, seg: &str, absolute: bool) {
        match seg {
            "" | "." => {}
            ".." => {
                if matches!(stack.last().map(String::as_str), Some(last) if last != "..") {
                    stack.pop();
                } else if !absolute {
                    stack.push("..".to_owned());
                }
            }
            other => stack.push(other.to_owned()),
        }
    }

    let windows = drive_of(base).is_some() || drive_of(input).is_some();
    if windows {
        let mut stack: Vec<String> = Vec::new();
        let (drive, absolute): (Option<String>, bool) = if let Some(d) = drive_of(input) {
            let third = input.as_bytes().get(2).copied();
            if third == Some(b'/') || third == Some(b'\\') || input.len() == 2 {
                (Some(d.to_owned()), true)
            } else if drive_of(base) == Some(d) {
                for seg in base[2..].split(['/', '\\']) {
                    push_segment(&mut stack, seg, false);
                }
                (Some(d.to_owned()), false)
            } else {
                (Some(d.to_owned()), true)
            }
        } else if input.starts_with('/') || input.starts_with('\\') {
            (drive_of(base).map(str::to_owned), true)
        } else {
            let eff_base: String = if base.is_empty()
                || (!base.starts_with('/') && !base.starts_with('\\') && drive_of(base).is_none())
            {
                format!("{}/{}", current_cwd_string(), base)
            } else {
                base.to_owned()
            };
            let drive = drive_of(&eff_base).map(str::to_owned);
            let rest = if drive.is_some() {
                &eff_base[2..]
            } else {
                &eff_base[..]
            };
            let absolute =
                eff_base.starts_with('/') || eff_base.starts_with('\\') || drive.is_some();
            for seg in rest.split(['/', '\\']) {
                push_segment(&mut stack, seg, absolute);
            }
            (drive, absolute)
        };
        let input_rest = match drive_of(input) {
            Some(_) if absolute => &input[2..],
            Some(_) => &input[2..],
            None => input,
        };
        for seg in input_rest.split(['/', '\\']) {
            push_segment(&mut stack, seg, absolute);
        }
        return match drive {
            Some(d) => {
                if stack.is_empty() {
                    format!("{d}\\")
                } else {
                    format!("{d}\\{}", stack.join("\\"))
                }
            }
            None => {
                if absolute {
                    format!("\\{}", stack.join("\\"))
                } else if stack.is_empty() {
                    ".".to_owned()
                } else {
                    stack.join("\\")
                }
            }
        };
    }

    // POSIX.
    let eff_base: String = if base.is_empty() {
        current_cwd_string()
    } else if base.starts_with('/') {
        base.to_owned()
    } else {
        let cwd = current_cwd_string();
        if cwd.is_empty() {
            base.to_owned()
        } else {
            format!("{cwd}/{base}")
        }
    };
    let input_absolute = input.starts_with('/');
    let mut stack: Vec<String> = Vec::new();
    let absolute = input_absolute || eff_base.starts_with('/');
    if !input_absolute {
        for seg in eff_base.split('/') {
            push_segment(&mut stack, seg, absolute);
        }
    }
    for seg in input.split('/') {
        push_segment(&mut stack, seg, absolute);
    }
    if absolute {
        if stack.is_empty() {
            "/".to_owned()
        } else {
            format!("/{}", stack.join("/"))
        }
    } else if stack.is_empty() {
        ".".to_owned()
    } else {
        stack.join("/")
    }
}

fn is_local_path(input: &str) -> bool {
    if input.starts_with('/') || input.starts_with('\\') {
        return true;
    }
    if input == "." || input == ".." {
        return true;
    }
    if input.starts_with("./")
        || input.starts_with("../")
        || input.starts_with(".\\")
        || input.starts_with("..\\")
    {
        return true;
    }
    // [a-zA-Z]:[/\\]
    let bytes = input.as_bytes();
    bytes.len() >= 3
        && bytes[0].is_ascii_alphabetic()
        && bytes[1] == b':'
        && (bytes[2] == b'/' || bytes[2] == b'\\')
}

/// Extract owner/repo (or group/subgroup/repo for GitLab) from a parsed source
/// for lockfile tracking. Returns null for local/download sources.
pub fn get_owner_repo(parsed: &ParsedSource) -> Option<String> {
    if parsed.kind == SourceKind::Local || parsed.kind == SourceKind::Download {
        return None;
    }
    let url = parsed.url.as_str();
    let path: Option<String> = if let Some(rest) = url.strip_prefix("git@") {
        // /^git@[^:]+:(.+)$/
        match rest.find(':') {
            Some(colon) if colon > 0 => {
                let p = &rest[colon + 1..];
                if p.is_empty() || p.contains('\n') {
                    None
                } else {
                    Some(strip_git_suffix(p).to_owned())
                }
            }
            _ => None,
        }
    } else if url.starts_with("ssh://") || url.starts_with("http://") || url.starts_with("https://")
    {
        try_parse_url(url).map(|u| {
            let p = u.pathname.strip_prefix('/').unwrap_or(&u.pathname);
            strip_git_suffix(p).to_owned()
        })
    } else {
        None
    };
    path.filter(|p| p.contains('/'))
}

pub fn parse_owner_repo(owner_repo: &str) -> Option<(String, String)> {
    // /^([^/]+)\/([^/]+)$/
    let slash = owner_repo.find('/')?;
    let owner = &owner_repo[..slash];
    let repo = &owner_repo[slash + 1..];
    if owner.is_empty() || repo.is_empty() || repo.contains('/') {
        return None;
    }
    Some((owner.to_owned(), repo.to_owned()))
}

// ---------------------------------------------------------------------------
// GitHub repo-info fetching with scoped memoization (parser +
// blob fetchRepoInfo semantics, implemented directly here so this module
// does not depend on blob's stubs).
// ---------------------------------------------------------------------------

type RepoInfoCache = Arc<Mutex<HashMap<String, GitHubRepoInfo>>>;

thread_local! {
    static SCOPED_REPO_INFO_CACHES: RefCell<Vec<RepoInfoCache>> =
        const { RefCell::new(Vec::new()) };
}

fn scoped_repo_info_cache() -> Option<RepoInfoCache> {
    SCOPED_REPO_INFO_CACHES.with(|caches| caches.borrow().last().cloned())
}

struct RepoInfoScopeGuard;

impl Drop for RepoInfoScopeGuard {
    fn drop(&mut self) {
        let _ = SCOPED_REPO_INFO_CACHES.try_with(|caches| {
            caches.borrow_mut().pop();
        });
    }
}

/// Scope GitHub repository visibility/rename memoization to a single CLI or API
/// operation so lookups never go stale across separate operations.
pub fn with_github_repo_info_cache<T>(f: impl FnOnce() -> T) -> T {
    SCOPED_REPO_INFO_CACHES.with(|caches| {
        caches
            .borrow_mut()
            .push(Arc::new(Mutex::new(HashMap::new())));
    });
    let _guard = RepoInfoScopeGuard;
    f()
}

// Relaxed: independent session flags guarding no payload data and no
// cross-atomic ordering; only same-location coherence matters.
static RATE_LIMITED_THIS_SESSION: AtomicBool = AtomicBool::new(false);
static GH_CLI_UNAVAILABLE: AtomicBool = AtomicBool::new(false);

/// Reset the repo-info cache (scoped and in-process state) plus the
/// rate-limit / `gh`-unavailable session flags.
///
/// NOTE for the blob module owner: `blob::reset_repo_tree_auth_state` owns
/// the test-visible reset entry point, but the live cache and auth flags for
/// repo-info lookups live here (parser implements fetching). The blob reset
/// function should delegate to this function so upstream `resetRepoTreeAuthState`
/// semantics cover both modules' memo state.
pub fn reset_github_repo_info_cache() {
    RATE_LIMITED_THIS_SESSION.store(false, Ordering::Relaxed);
    GH_CLI_UNAVAILABLE.store(false, Ordering::Relaxed);
    if let Some(scoped) = scoped_repo_info_cache() {
        let mut map = scoped.lock().unwrap_or_else(|e| e.into_inner());
        map.clear();
    }
}

fn unknown_repo_info() -> Option<GitHubRepoInfo> {
    Some(GitHubRepoInfo {
        private: None,
        full_name: None,
    })
}

fn github_token_from_env() -> Option<String> {
    std::env::var("GITHUB_TOKEN")
        .ok()
        .filter(|s| !s.is_empty())
        .or_else(|| std::env::var("GH_TOKEN").ok().filter(|s| !s.is_empty()))
}

fn github_api_base() -> String {
    if let Ok(v) = std::env::var("SKILLS_GITHUB_API_URL") {
        let trimmed = v.trim().trim_end_matches('/');
        if !trimmed.is_empty() {
            return trimmed.to_owned();
        }
    }
    "https://api.github.com".to_owned()
}

enum ApiOutcome {
    Value(GitHubRepoInfo),
    RateLimited,
    AuthRetryable,
    Failed,
}

fn parse_repo_info(body: &[u8]) -> Option<GitHubRepoInfo> {
    let value: serde_json::Value = serde_json::from_slice(body).ok()?;
    let obj = value.as_object()?;
    let private = matches!(obj.get("private"), Some(serde_json::Value::Bool(true)));
    let full_name = obj
        .get("full_name")
        .and_then(|v| v.as_str())
        .filter(|s| is_github_full_name(s))
        .map(str::to_owned);
    Some(GitHubRepoInfo {
        private: Some(private),
        full_name,
    })
}

fn fetch_github_api_once(slug: &str, token: Option<&str>) -> ApiOutcome {
    let url = format!("{}/repos/{}", github_api_base(), slug);
    // Raw ureq with http_status_as_error(false): the shared http helper
    // discards headers on error statuses, but rate-limit detection needs
    // `x-ratelimit-remaining` from a 403 response.
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_secs(10)))
            .build(),
    );
    let mut request = agent
        .get(&url)
        .header("Accept", "application/vnd.github.v3+json")
        .header("User-Agent", "skills-cli");
    if let Some(token) = token {
        request = request.header("Authorization", &format!("Bearer {token}"));
    }
    let response = match request.call() {
        Ok(r) => r,
        Err(_) => return ApiOutcome::Failed,
    };
    let status = response.status().as_u16();
    let rate_limit_remaining = response
        .headers()
        .get("x-ratelimit-remaining")
        .and_then(|v| v.to_str().ok())
        .map(str::trim)
        .map(str::to_owned);
    let body = match response.into_body().read_to_vec() {
        Ok(b) => b,
        Err(_) => return ApiOutcome::Failed,
    };
    if (200..300).contains(&status) {
        return match parse_repo_info(&body) {
            Some(info) => ApiOutcome::Value(info),
            None => ApiOutcome::Failed,
        };
    }
    // GitHub signals rate-limit with 403 + X-RateLimit-Remaining: 0.
    // (A bare 403 means permission denied, which is not retryable here.)
    if status == 403 && rate_limit_remaining.as_deref() == Some("0") {
        return ApiOutcome::RateLimited;
    }
    // A private repo answers 401/404 to an anonymous request (GitHub hides its
    // existence); a token may turn that into a 200.
    if status == 401 || status == 404 {
        return ApiOutcome::AuthRetryable;
    }
    ApiOutcome::Failed
}

fn run_gh_api_repo_info(slug: &str) -> Option<GitHubRepoInfo> {
    if GH_CLI_UNAVAILABLE.load(Ordering::Relaxed) {
        return None;
    }
    let endpoint = format!("repos/{slug}");
    match Command::new("gh")
        .args([
            "api",
            endpoint.as_str(),
            "--method",
            "GET",
            "--hostname",
            "github.com",
        ])
        .env("GH_PROMPT_DISABLED", "1")
        .stderr(std::process::Stdio::null())
        .output()
    {
        Ok(output) if output.status.success() => parse_repo_info(&output.stdout),
        Ok(_) => None,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            GH_CLI_UNAVAILABLE.store(true, Ordering::Relaxed);
            None
        }
        Err(_) => None,
    }
}

/// upstream `fetchGitHubApiWithAvailableAuth` for the single repo-info target:
/// explicit token first, then `gh api` (never extracting stored credentials
/// via `gh auth token`).
fn fetch_repo_info_with_auth(slug: &str) -> Option<GitHubRepoInfo> {
    if let Some(token) = github_token_from_env() {
        if let ApiOutcome::Value(info) = fetch_github_api_once(slug, Some(&token)) {
            return Some(info);
        }
    }
    run_gh_api_repo_info(slug)
}

fn load_github_repo_info(slug: &str) -> Option<GitHubRepoInfo> {
    if !is_github_full_name(slug) {
        return None;
    }
    if RATE_LIMITED_THIS_SESSION.load(Ordering::Relaxed) {
        return fetch_repo_info_with_auth(slug).or_else(unknown_repo_info);
    }
    match fetch_github_api_once(slug, None) {
        ApiOutcome::Value(info) => Some(info),
        ApiOutcome::RateLimited => {
            // Remember an IP-level rate limit so later calls skip the
            // unauthenticated pass.
            RATE_LIMITED_THIS_SESSION.store(true, Ordering::Relaxed);
            fetch_repo_info_with_auth(slug).or_else(unknown_repo_info)
        }
        ApiOutcome::AuthRetryable => fetch_repo_info_with_auth(slug),
        ApiOutcome::Failed => unknown_repo_info(),
    }
}

/// Look up a GitHub.com repository. Returns null (None) when the repo does
/// not exist or is not visible with the available credentials, and an
/// all-unknown info record when the API is unreachable / rate-limited with
/// no working fallback (mirroring the upstream `unanswered` value).
pub fn fetch_github_repo_info(
    owner: &str,
    repo: &str,
    fresh: bool,
) -> Result<Option<GitHubRepoInfo>> {
    let slug = format!("{owner}/{repo}");
    if !is_github_full_name(&slug) {
        return Ok(None);
    }
    if fresh {
        return Ok(load_github_repo_info(&slug));
    }

    let key = slug.to_lowercase();
    if let Some(scoped) = scoped_repo_info_cache() {
        if let Some(hit) = scoped
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&key)
            .cloned()
        {
            return Ok(Some(hit));
        }
        let result = load_github_repo_info(&slug);
        // Inside a scope, still evict null/unknown results so transient HTTP
        // or network errors can retry; memoize determinative answers.
        if let Some(info) = &result {
            if info.private.is_some() {
                scoped
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(key, info.clone());
            }
        }
        return Ok(result);
    }

    // Outside a cache scope the upstream original only deduplicates in-flight
    // requests and evicts on settle; this synchronous port therefore retains
    // nothing between sequential calls.
    Ok(load_github_repo_info(&slug))
}

/// Check if a GitHub repository is private.
/// Returns true if private, false if public, null if unable to determine.
pub fn is_repo_private(owner: &str, repo: &str, fresh: bool) -> Result<Option<bool>> {
    use crate::diagnostics::Result as DiagResult;
    let result: DiagResult<Option<GitHubRepoInfo>> = fetch_github_repo_info(owner, repo, fresh);
    Ok(result?.and_then(|info| info.private))
}

/// Point a GitHub.com source at its canonical `owner/repo`, keeping ref, subpath,
/// and skill filter. Returns `parsed` itself when there is nothing to change.
pub fn with_canonical_github_repo(parsed: &ParsedSource, full_name: Option<&str>) -> ParsedSource {
    if parsed.kind != SourceKind::Github {
        return parsed.clone();
    }
    let Some(full_name) = full_name.filter(|s| !s.is_empty()) else {
        return parsed.clone();
    };
    if get_owner_repo(parsed).as_deref() == Some(full_name) {
        return parsed.clone();
    }
    let mut out = parsed.clone();
    out.url = format!("https://github.com/{full_name}.git");
    out
}

/// The GitHub API lookup for a `github` source, or null for any other source.
pub fn lookup_github_repo(parsed: &ParsedSource) -> Result<Option<GitHubRepoInfo>> {
    let owner_repo = if parsed.kind == SourceKind::Github {
        get_owner_repo(parsed).and_then(|s| parse_owner_repo(&s))
    } else {
        None
    };
    match owner_repo {
        Some((owner, repo)) => fetch_github_repo_info(&owner, &repo, false),
        None => Ok(None),
    }
}

/// Reject subpaths containing ".." segments that could escape the repository root.
pub fn sanitize_subpath(subpath: &str) -> Result<String> {
    if subpath.replace('\\', "/").split('/').any(|seg| seg == "..") {
        return Err(Diagnostic::new(
            "SKILLS_UNSAFE_SUBPATH",
            format!(
                "Unsafe subpath: \"{subpath}\" contains path traversal segments. Subpaths must not contain \"..\" components."
            ),
        ));
    }
    Ok(subpath.to_owned())
}

// ---------------------------------------------------------------------------
// Minimal URL emulation matching the upstream original.
// ---------------------------------------------------------------------------

struct SimpleUrl {
    protocol: String,
    host: String,
    hostname: String,
    pathname: String,
    search: String,
    userinfo: String,
}

impl SimpleUrl {
    fn search_param(&self, name: &str) -> Option<String> {
        let query = self.search.strip_prefix('?')?;
        for pair in query.split('&') {
            if pair.is_empty() {
                continue;
            }
            let (k, v) = match pair.split_once('=') {
                Some((k, v)) => (k, v),
                None => (pair, ""),
            };
            if decode_url_encoded_lossy(k) == name {
                return Some(decode_url_encoded_lossy(v));
            }
        }
        None
    }
}

fn url_dot_kind(segment: &str) -> u8 {
    let lower = segment.to_ascii_lowercase();
    match lower.as_str() {
        "." | "%2e" => 1,
        ".." | ".%2e" | "%2e." | "%2e%2e" => 2,
        _ => 0,
    }
}

fn normalize_url_path(pathname: &str) -> String {
    // WHATWG URL path normalization for special schemes: dot segments are
    // resolved, including their %2e spellings.
    let trailing = pathname.ends_with('/')
        || pathname
            .rsplit('/')
            .next()
            .is_some_and(|last| url_dot_kind(last) != 0);
    let mut stack: Vec<&str> = Vec::new();
    // Empty segments are preserved (WHATWG URL paths keep `//`); only the
    // leading segment before the first '/' is not a path segment.
    let body = pathname.strip_prefix('/').unwrap_or(pathname);
    for seg in body.split('/') {
        match url_dot_kind(seg) {
            1 => {}
            2 => {
                stack.pop();
            }
            _ => stack.push(seg),
        }
    }
    let mut out = format!("/{}", stack.join("/"));
    if trailing && !out.ends_with('/') {
        out.push('/');
    }
    out
}

fn try_parse_url(input: &str) -> Option<SimpleUrl> {
    if input.chars().any(|c| c == ' ' || c.is_control()) {
        return None;
    }
    let scheme_end = input.find("://")?;
    let scheme = &input[..scheme_end];
    let valid_scheme = !scheme.is_empty()
        && scheme.as_bytes()[0].is_ascii_alphabetic()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'));
    if !valid_scheme {
        return None;
    }
    let scheme_lower = scheme.to_lowercase();
    let rest = &input[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return None;
    }
    let remainder = &rest[authority_end..];
    let before_hash = match remainder.find('#') {
        Some(i) => &remainder[..i],
        None => remainder,
    };
    let (path_part, search) = match before_hash.find('?') {
        Some(i) => (&before_hash[..i], before_hash[i..].to_owned()),
        None => (before_hash, String::new()),
    };
    let special = matches!(
        scheme_lower.as_str(),
        "http" | "https" | "ws" | "wss" | "ftp" | "file"
    );
    let pathname = if path_part.is_empty() {
        "/".to_owned()
    } else if special {
        normalize_url_path(path_part)
    } else {
        path_part.to_owned()
    };

    let (userinfo, hostport) = match authority.rfind('@') {
        Some(at) => (authority[..=at].to_owned(), &authority[at + 1..]),
        None => (String::new(), authority),
    };
    let (hostname_raw, port_str): (String, Option<&str>) =
        if let Some(stripped) = hostport.strip_prefix('[') {
            let _ = stripped;
            let close = hostport.find(']')?;
            let host = hostport[..=close].to_lowercase();
            let after = &hostport[close + 1..];
            if after.is_empty() {
                (host, None)
            } else {
                let p = after.strip_prefix(':')?;
                (host, Some(p))
            }
        } else if let Some(colon) = hostport.find(':') {
            (
                hostport[..colon].to_lowercase(),
                Some(&hostport[colon + 1..]),
            )
        } else {
            (hostport.to_lowercase(), None)
        };
    if hostname_raw.is_empty() {
        return None;
    }
    let port_num: Option<u32> = match port_str {
        None | Some("") => None,
        Some(p) => {
            if !p.chars().all(|c| c.is_ascii_digit()) {
                return None;
            }
            let n: u32 = p.parse().ok()?;
            if n > 65535 {
                return None;
            }
            Some(n)
        }
    };
    let default_port = match scheme_lower.as_str() {
        "http" | "ws" => Some(80),
        "https" | "wss" => Some(443),
        "ftp" => Some(21),
        _ => None,
    };
    let host = match port_num {
        Some(n) if Some(n) != default_port => format!("{hostname_raw}:{n}"),
        _ => hostname_raw.clone(),
    };
    Some(SimpleUrl {
        protocol: format!("{scheme_lower}:"),
        host,
        hostname: hostname_raw,
        pathname,
        search,
        userinfo,
    })
}

/// An http(s) URL split into parts. The query and fragment are dropped.
#[derive(Debug, Clone)]
struct WebUrl {
    /// `scheme://authority`, userinfo and port kept; `https` when the input has no scheme.
    origin: String,
    /// Lowercase host with port, without userinfo.
    host: String,
    /// Lowercase host without port or userinfo.
    hostname: String,
    /// Raw path segments, empty ones dropped. `.` and `..` stay as-is.
    segments: Vec<String>,
}

fn split_web_url(input: &str, require_scheme: bool) -> Option<WebUrl> {
    let head_end = input.find(['?', '#']).unwrap_or(input.len());
    let head = &input[..head_end];
    let (scheme, rest): (Option<&str>, &str) = if starts_with_i(head, "https://") {
        (Some("https"), &head[8..])
    } else if starts_with_i(head, "http://") {
        (Some("http"), &head[7..])
    } else {
        (None, head)
    };
    if require_scheme && scheme.is_none() {
        return None;
    }
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return None;
    }
    let path = &rest[authority_end..];
    let host_part = match authority.find('@') {
        Some(at) => &authority[at + 1..],
        None => authority,
    };
    let host = host_part.to_lowercase();
    let hostname = match host.rfind(':') {
        Some(idx) if host[idx + 1..].chars().all(|c| c.is_ascii_digit()) => host[..idx].to_owned(),
        _ => host.clone(),
    };
    Some(WebUrl {
        origin: format!("{}://{}", scheme.unwrap_or("https"), authority),
        host,
        hostname,
        segments: path
            .split('/')
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .collect(),
    })
}

/// `scheme://authority` without any `userinfo@` prefix (embedded tokens must
/// not be rebuilt into clone URLs or persisted in lockfiles).
fn strip_userinfo_from_origin(origin: &str) -> String {
    let Some(scheme_end) = origin.find("://") else {
        return origin.to_string();
    };
    let rest = &origin[scheme_end + 3..];
    match rest.rfind('@') {
        Some(at) => format!("{}://{}", &origin[..scheme_end], &rest[at + 1..]),
        None => origin.to_string(),
    }
}

fn web_url_on_host(input: &str, host: &str) -> Option<WebUrl> {
    let url = split_web_url(input, false)?;
    if url.hostname == host || url.hostname == format!("www.{host}") {
        Some(url)
    } else {
        None
    }
}

pub(crate) fn tree_ref_and_subpath(segments: &[String]) -> Result<(String, Option<String>)> {
    let mut iter = segments.iter();
    let reference = iter
        .next()
        .map(|s| decode_percent_encoded(s))
        .unwrap_or_default();
    let rest: Vec<String> = iter.map(|s| decode_percent_encoded(s)).collect();
    let subpath = if rest.is_empty() {
        None
    } else {
        Some(sanitize_subpath(&rest.join("/"))?)
    };
    Ok((reference, subpath))
}

fn parse_github_web_url(
    url: &WebUrl,
    kind: SourceKind,
    fragment_ref: Option<&str>,
    fragment_skill_filter: Option<&str>,
) -> Result<Option<ParsedSource>> {
    let Some(owner) = url.segments.first() else {
        return Ok(None);
    };
    let Some(raw_repo) = url.segments.get(1) else {
        return Ok(None);
    };
    let repo = strip_git_suffix(raw_repo);
    if owner.is_empty() || repo.is_empty() {
        return Ok(None);
    }
    let tree = if url.segments.get(2).map(String::as_str) == Some("tree") && url.segments.len() > 3
    {
        Some(tree_ref_and_subpath(&url.segments[3..])?)
    } else {
        None
    };
    let origin_owned;
    let origin = if kind == SourceKind::Github {
        "https://github.com"
    } else if url.hostname == "gitlab.com" || url.hostname == "www.gitlab.com" {
        // Official gitlab.com rebuilds the clone URL without embedded credentials.
        origin_owned = strip_userinfo_from_origin(&url.origin);
        origin_owned.as_str()
    } else {
        url.origin.as_str()
    };
    let (tree_ref, tree_subpath) = match tree {
        Some((r, s)) => (Some(r), s),
        None => (None, None),
    };
    Ok(Some(build_parsed_source(
        kind,
        format!("{origin}/{owner}/{repo}.git"),
        tree_ref.or_else(|| fragment_ref.map(str::to_owned)),
        tree_subpath,
        fragment_skill_filter.map(str::to_owned),
    )))
}

fn parse_gitlab_web_url(
    url: &WebUrl,
    any_page: bool,
    fragment_ref: Option<&str>,
    fragment_skill_filter: Option<&str>,
) -> Result<Option<ParsedSource>> {
    let dash_index = url.segments.iter().position(|s| s == "-");
    let repo_segments: &[String] = match dash_index {
        Some(d) => &url.segments[..d],
        None => &url.segments[..],
    };
    let is_tree = dash_index.is_some_and(|d| {
        d > 0
            && url.segments.get(d + 1).map(String::as_str) == Some("tree")
            && url.segments.len() > d + 2
    });
    if !is_tree && !(any_page && repo_segments.len() >= 2) {
        return Ok(None);
    }
    let tree = match dash_index.filter(|_| is_tree) {
        Some(d) => Some(tree_ref_and_subpath(&url.segments[d + 2..])?),
        None => None,
    };
    let repo_path = strip_git_suffix(&repo_segments.join("/")).to_owned();
    let (tree_ref, tree_subpath) = match tree {
        Some((r, s)) => (Some(r), s),
        None => (None, None),
    };
    let origin = if url.hostname == "gitlab.com" || url.hostname == "www.gitlab.com" {
        strip_userinfo_from_origin(&url.origin)
    } else {
        url.origin.clone()
    };
    Ok(Some(build_parsed_source(
        SourceKind::Gitlab,
        format!("{origin}/{repo_path}.git"),
        tree_ref.or_else(|| fragment_ref.map(str::to_owned)),
        tree_subpath,
        fragment_skill_filter.map(str::to_owned),
    )))
}

fn is_gitea_ref_kind(segment: &str) -> bool {
    matches!(segment, "branch" | "tag" | "commit")
}

fn find_gitea_tree_index(segments: &[String]) -> Option<usize> {
    let end = segments.len().saturating_sub(2);
    let mut i = 2;
    while i < end {
        if segments[i] == "src" && segments.get(i + 1).is_some_and(|s| is_gitea_ref_kind(s)) {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn is_gitea_artifact_path(segments: &[String]) -> bool {
    let last = segments.last().map(String::as_str).unwrap_or("");
    // A trailing `.git` segment is an explicit clone URL.
    if ends_with_git_i(last) {
        return false;
    }
    let last_is_archive = {
        let lower = last.to_ascii_lowercase();
        lower.ends_with(".zip") || lower.ends_with(".tar.gz") || lower.ends_with(".tgz")
    };
    for i in 2..segments.len() {
        let kind = segments.get(i + 1).map(String::as_str);
        if segments[i] == "src" && kind.is_some_and(is_gitea_ref_kind) {
            return false;
        }
        if segments[i] == "archive" && segments.len() > i + 1 && last_is_archive {
            return true;
        }
        if segments[i] == "raw" {
            let typed = kind.is_some_and(is_gitea_ref_kind);
            if typed && segments.len() > i + 3 {
                return true;
            }
            if !typed && segments.len() >= i + 3 {
                return true;
            }
        }
        if segments[i] == "releases" {
            if kind == Some("download") && segments.len() >= i + 4 {
                return true;
            }
            if kind == Some("latest")
                && segments.get(i + 2).map(String::as_str) == Some("download")
                && segments.len() >= i + 4
            {
                return true;
            }
        }
    }
    false
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum BareMode {
    None,
    Repo,
    Complete,
}

fn parse_gitea_web_url(
    url: &WebUrl,
    bare_mode: BareMode,
    fragment_ref: Option<&str>,
    fragment_skill_filter: Option<&str>,
) -> Result<Option<ParsedSource>> {
    let ends_with_git = url.segments.last().is_some_and(|s| ends_with_git_i(s));
    let fixed_layout = normalized_hostname(&url.hostname) == "codeberg.org";
    let mut src_index: i64 = find_gitea_tree_index(&url.segments)
        .map(|i| i as i64)
        .unwrap_or(-1);
    if ends_with_git && (!fixed_layout || src_index != 2) {
        src_index = -1;
    }
    let is_tree = src_index >= 2;
    let has_src_marker = url
        .segments
        .iter()
        .enumerate()
        .any(|(i, s)| i >= 2 && s == "src");
    if !is_tree
        && bare_mode != BareMode::None
        && has_src_marker
        && !(bare_mode == BareMode::Complete && ends_with_git)
    {
        return Ok(None);
    }
    let known_host = is_gitea_host(&url.hostname);
    let is_bare_repo = !is_tree
        && url.segments.len() >= 2
        && ((bare_mode == BareMode::None && known_host)
            || bare_mode == BareMode::Complete
            || (bare_mode == BareMode::Repo && url.segments.len() == 2));
    if !is_tree && !is_bare_repo {
        return Ok(None);
    }
    let src_idx = src_index as usize;
    let tree = if is_tree {
        Some(tree_ref_and_subpath(&url.segments[src_idx + 2..])?)
    } else {
        None
    };
    let repo_segments: &[String] = if is_tree {
        &url.segments[..src_idx]
    } else if ends_with_git || bare_mode == BareMode::Complete {
        &url.segments[..]
    } else {
        &url.segments[..2]
    };
    let repo_path = strip_git_suffix_i(&repo_segments.join("/")).to_owned();
    let (tree_ref, tree_subpath) = match tree {
        Some((r, s)) => (Some(r), s),
        None => (None, None),
    };
    Ok(Some(build_parsed_source(
        SourceKind::Git,
        format!("{}/{repo_path}.git", url.origin),
        tree_ref.or_else(|| fragment_ref.map(str::to_owned)),
        tree_subpath,
        fragment_skill_filter.map(str::to_owned),
    )))
}

// --- Mirrored / proxy repo paths -------------------------------------------

struct MirroredRepo {
    base: String,
    reference: Option<String>,
    subpath: Option<String>,
}

fn validate_mirrored_prefix(before_host: &str) -> bool {
    // ^/(?:.*?/)?(?:https?:/\/?)?(?:www\.)?$
    if !before_host.starts_with('/') {
        return false;
    }
    let mut s = before_host;
    if s.len() >= 4
        && s.is_char_boundary(s.len() - 4)
        && s[s.len() - 4..].eq_ignore_ascii_case("www.")
    {
        s = &s[..s.len() - 4];
    }
    if s.ends_with('/') {
        return true;
    }
    let lower = s.to_ascii_lowercase();
    for scheme in ["https:", "http:"] {
        if let Some(prefix) = lower.strip_suffix(scheme) {
            return prefix == "/" || prefix.ends_with('/');
        }
    }
    false
}

fn parse_mirrored_rest(
    rest: &str,
    is_github: bool,
) -> Option<(String, Option<String>, Option<String>)> {
    let mut parts: Vec<&str> = rest.split('/').collect();
    if parts.first() != Some(&"") {
        return None;
    }
    parts.remove(0);
    if parts.len() > 1 && parts.last() == Some(&"") {
        parts.pop();
    }
    let subpath_of = |tail: &[&str]| -> Option<String> {
        if tail.is_empty() {
            None
        } else {
            let joined = tail.join("/");
            if joined.is_empty() {
                None
            } else {
                Some(joined)
            }
        }
    };
    if is_github {
        if parts.len() < 2 || parts[0].is_empty() || parts[1].is_empty() {
            return None;
        }
        let repo = strip_git_suffix(parts[1]);
        if repo.is_empty() {
            return None;
        }
        let repo_path = format!("/{}/{repo}", parts[0]);
        return match parts.len() {
            2 => Some((repo_path, None, None)),
            n if n >= 4 && parts[2] == "tree" && !parts[3].is_empty() => Some((
                repo_path,
                Some(parts[3].to_owned()),
                subpath_of(&parts[4..]),
            )),
            _ => None,
        };
    }
    // GitLab: repo segments (any depth) then optional /-/tree/ref/subpath.
    if let Some(dash) = parts.iter().position(|p| *p == "-") {
        let repo_parts = &parts[..dash];
        if repo_parts.len() < 2 || repo_parts.iter().any(|p| p.is_empty()) {
            return None;
        }
        if parts.get(dash + 1) != Some(&"tree") {
            return None;
        }
        let reference = parts.get(dash + 2)?;
        if reference.is_empty() {
            return None;
        }
        let mut owned: Vec<&str> = repo_parts.to_vec();
        let last_idx = owned.len() - 1;
        let stripped = strip_git_suffix(owned[last_idx]);
        if stripped.is_empty() {
            return None;
        }
        owned[last_idx] = stripped;
        return Some((
            format!("/{}", owned.join("/")),
            Some(reference.to_string()),
            subpath_of(&parts[dash + 3..]),
        ));
    }
    if parts.len() < 2 || parts.iter().any(|p| p.is_empty()) {
        return None;
    }
    let mut owned: Vec<&str> = parts.clone();
    let last_idx = owned.len() - 1;
    let stripped = strip_git_suffix(owned[last_idx]);
    if stripped.is_empty() {
        return None;
    }
    owned[last_idx] = stripped;
    Some((format!("/{}", owned.join("/")), None, None))
}

fn match_mirrored_repo_path(pathname: &str) -> Option<MirroredRepo> {
    let lower = pathname.to_ascii_lowercase();
    let mut candidates: Vec<(usize, bool, usize)> = Vec::new();
    for (host, is_github) in [("github.com", true), ("gitlab.com", false)] {
        for (idx, _) in lower.match_indices(host) {
            candidates.push((idx, is_github, host.len()));
        }
    }
    candidates.sort_by_key(|(idx, _, _)| *idx);
    for (idx, is_github, host_len) in candidates {
        let host_end = idx + host_len;
        let rest = &pathname[host_end..];
        if !rest.starts_with('/') {
            continue;
        }
        if !validate_mirrored_prefix(&pathname[..idx]) {
            continue;
        }
        let Some((repo_path, reference, subpath)) = parse_mirrored_rest(rest, is_github) else {
            continue;
        };
        return Some(MirroredRepo {
            base: format!("{}{repo_path}", &pathname[..host_end]),
            reference,
            subpath,
        });
    }
    None
}

fn has_http_scheme_i(input: &str) -> bool {
    starts_with_i(input, "http://") || starts_with_i(input, "https://")
}

fn parse_mirrored_repo_source(
    input: &str,
    fragment_ref: Option<&str>,
    fragment_skill_filter: Option<&str>,
) -> Result<Option<ParsedSource>> {
    if !has_http_scheme_i(input) {
        return Ok(None);
    }
    let Some(parsed) = try_parse_url(input) else {
        return Ok(None);
    };
    let Some(mirrored) = match_mirrored_repo_path(&parsed.pathname) else {
        return Ok(None);
    };
    let reference = mirrored
        .reference
        .as_ref()
        .map(|r| decode_percent_encoded(r))
        .or_else(|| fragment_ref.map(str::to_owned));
    let subpath = match &mirrored.subpath {
        Some(s) => Some(sanitize_subpath(&decode_percent_encoded(s))?),
        None => None,
    };
    // parsed.host carries the URL host (with non-default port); userinfo is
    // part of the authority in URL serialization but not in `host`.
    let host_part = format!("{}{}", parsed.userinfo, parsed.host);
    let url = format!("{}//{}{}.git", parsed.protocol, host_part, mirrored.base);
    Ok(Some(build_parsed_source(
        SourceKind::Git,
        url,
        reference,
        subpath,
        fragment_skill_filter.map(str::to_owned),
    )))
}

// --- Azure Repos ------------------------------------------------------------

fn parse_azure_repos_source(
    input: &str,
    fragment_ref: Option<&str>,
    fragment_skill_filter: Option<&str>,
) -> Result<Option<ParsedSource>> {
    // upstream regex here is case-sensitive (^https?:\/\/ without /i).
    if !(input.starts_with("http://") || input.starts_with("https://")) {
        return Ok(None);
    }
    let Some(parsed) = try_parse_url(input) else {
        return Ok(None);
    };
    let segments: Vec<String> = parsed
        .pathname
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect();
    let Some(git_index) = segments.iter().position(|s| s == "_git") else {
        return Ok(None);
    };
    if git_index >= segments.len() - 1 {
        return Ok(None);
    }
    let repo = strip_git_suffix(&segments[git_index + 1]).to_owned();
    if repo.is_empty() {
        return Ok(None);
    }
    let mut clone_parts: Vec<String> = segments[..git_index].to_vec();
    clone_parts.push("_git".to_owned());
    clone_parts.push(repo);
    let clone_path = format!(
        "/{}",
        clone_parts
            .iter()
            .map(|s| encode_uri_component(&decode_percent_encoded(s)))
            .collect::<Vec<_>>()
            .join("/")
    );
    let version_ref = parsed.search_param("version").and_then(|v| {
        let mut chars = v.chars();
        let (Some(c1), Some(c2)) = (chars.next(), chars.next()) else {
            return None;
        };
        let kind_ok = (c1 == 'G' || c1 == 'g') && matches!(c2, 'B' | 'b' | 'T' | 't');
        if !kind_ok {
            return None;
        }
        let rest: String = chars.collect();
        if rest.is_empty() {
            None
        } else {
            Some(rest)
        }
    });
    let subpath = match parsed.search_param("path") {
        Some(p) if !p.is_empty() => {
            let stripped = p.trim_start_matches('/');
            Some(sanitize_subpath(stripped)?)
        }
        _ => None,
    };
    Ok(Some(build_parsed_source(
        SourceKind::Git,
        format!("{}//{}{}", parsed.protocol, parsed.host, clone_path),
        version_ref.or_else(|| fragment_ref.map(str::to_owned)),
        subpath,
        fragment_skill_filter.map(str::to_owned),
    )))
}

// --- looksLikeGitSource / fragment handling ---------------------------------

fn path_segments_filter(pathname: &str) -> Vec<String> {
    pathname
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_owned)
        .collect()
}

fn match_two_leading_segments(pathname: &str) -> bool {
    // ^/[^/]+/[^/]+
    let Some(body) = pathname.strip_prefix('/') else {
        return false;
    };
    let Some(first_slash) = body.find('/') else {
        return false;
    };
    if first_slash == 0 {
        return false;
    }
    let rest = &body[first_slash + 1..];
    let second_len = rest.find('/').unwrap_or(rest.len());
    second_len > 0
}

fn match_github_host_path(pathname: &str) -> bool {
    // ^/[^/]+/[^/]+(?:\.git)?(?:/tree/[^/]+(?:/.*)?)?/?$
    let Some(body) = pathname.strip_prefix('/') else {
        return false;
    };
    let Some(owner_end) = body.find('/') else {
        return false;
    };
    if owner_end == 0 {
        return false;
    }
    let rest = &body[owner_end + 1..];
    let repo_end = rest.find('/').unwrap_or(rest.len());
    if repo_end == 0 {
        return false;
    }
    let suffix = &rest[repo_end..];
    if suffix.is_empty() || suffix == "/" {
        return true;
    }
    match suffix.strip_prefix("/tree/") {
        Some(after) => {
            let ref_len = after.find('/').unwrap_or(after.len());
            ref_len > 0
        }
        None => false,
    }
}

fn gitlab_head_ok(head: &str) -> bool {
    // .+?/[^/]+ anchored at the end: the final segment follows the last '/'.
    match head.rfind('/') {
        Some(last) => last >= 1 && last + 1 < head.len(),
        None => false,
    }
}

fn match_gitlab_com_path(pathname: &str) -> bool {
    // ^\/.+?\/[^/]+(?:\.git)?(?:\/-\/tree\/[^/]+(?:\/.*)?)?\/?$
    let Some(body) = pathname.strip_prefix('/') else {
        return false;
    };
    if let Some(idx) = body.find("/-/tree/") {
        let head = &body[..idx];
        let after = &body[idx + 8..];
        if !gitlab_head_ok(head) {
            return false;
        }
        let ref_len = after.find('/').unwrap_or(after.len());
        return ref_len > 0;
    }
    let head = body.strip_suffix('/').unwrap_or(body);
    gitlab_head_ok(head)
}

fn match_gitlab_generic_tree_path(pathname: &str) -> bool {
    // ^\/.+?\/-\/tree\/[^/]+(?:\/.*)?$
    let Some(body) = pathname.strip_prefix('/') else {
        return false;
    };
    let Some(idx) = body.find("/-/tree/") else {
        return false;
    };
    if idx == 0 {
        return false;
    }
    let after = &body[idx + 8..];
    let ref_len = after.find('/').unwrap_or(after.len());
    ref_len > 0
}

fn shorthand_like(input: &str) -> bool {
    // ^([^/]+)\/([^/]+)(?:\/(.*)|@(.+))?$
    let Some(slash) = input.find('/') else {
        return false;
    };
    if slash == 0 {
        return false;
    }
    let rest = &input[slash + 1..];
    !rest.is_empty() && !rest.starts_with('/')
}

/// scp-like SSH with any user, e.g. `org-123@github.com:owner/repo.git`.
/// Mirrors `/^[^@/:]+@[^/:]+:/`.
pub(crate) fn is_scp_like(input: &str) -> bool {
    let Some((user, rest)) = input.split_once('@') else {
        return false;
    };
    let host = rest.split(['/', ':']).next().unwrap_or_default();
    !user.is_empty()
        && !user.contains(['/', ':'])
        && !host.is_empty()
        && rest[host.len()..].starts_with(':')
}

fn looks_like_git_source(input: &str) -> bool {
    let lower = input.to_ascii_lowercase();
    if lower.starts_with("github:")
        || lower.starts_with("gitlab:")
        || lower.starts_with("gitea:")
        || lower.starts_with("git@")
        || lower.starts_with("ssh://")
        || is_scp_like(input)
    {
        return true;
    }
    for scheme in ["http://", "https://"] {
        if let Some(after) = lower.strip_prefix(scheme) {
            // https?:\/\/.+\.git(?:$|[/?])
            for (idx, _) in after.match_indices(".git") {
                if idx >= 1 {
                    let tail = &after[idx + 4..];
                    if tail.is_empty() || tail.starts_with('/') || tail.starts_with('?') {
                        return true;
                    }
                }
            }
        }
    }
    if input.starts_with("http://") || input.starts_with("https://") {
        if let Some(parsed) = try_parse_url(input) {
            let pathname = parsed.pathname.as_str();
            if is_github_host(&parsed.host) || parsed.hostname == "www.github.com" {
                return match_github_host_path(pathname);
            }
            if parsed.hostname == "gitlab.com" || parsed.hostname == "www.gitlab.com" {
                return match_gitlab_com_path(pathname);
            }
            if is_gitea_host(&parsed.hostname) {
                let raw_segments = split_web_url(input, false)
                    .map(|u| u.segments)
                    .unwrap_or_else(|| path_segments_filter(pathname));
                return match_two_leading_segments(pathname)
                    && !is_gitea_artifact_path(&raw_segments);
            }
            if match_gitlab_generic_tree_path(pathname)
                || find_gitea_tree_index(&path_segments_filter(pathname)).is_some()
                || match_mirrored_repo_path(pathname).is_some()
            {
                return true;
            }
            let segments = path_segments_filter(pathname);
            if let Some(gi) = segments.iter().position(|s| s == "_git") {
                if gi < segments.len() - 1 {
                    return true;
                }
            }
        }
    }
    !input.contains(':')
        && !input.starts_with('.')
        && !input.starts_with('/')
        && shorthand_like(input)
}

struct ParsedFragment {
    input_without_fragment: String,
    reference: Option<String>,
    skill_filter: Option<String>,
}

fn parse_fragment_ref(input: &str) -> ParsedFragment {
    let Some(hash) = input.find('#') else {
        return ParsedFragment {
            input_without_fragment: input.to_owned(),
            reference: None,
            skill_filter: None,
        };
    };
    let without = &input[..hash];
    let fragment = &input[hash + 1..];
    if fragment.is_empty() || !looks_like_git_source(without) {
        return ParsedFragment {
            input_without_fragment: input.to_owned(),
            reference: None,
            skill_filter: None,
        };
    }
    match fragment.find('@') {
        None => ParsedFragment {
            input_without_fragment: without.to_owned(),
            reference: Some(decode_percent_encoded(fragment)),
            skill_filter: None,
        },
        Some(at) => {
            let ref_part = &fragment[..at];
            let skill_part = &fragment[at + 1..];
            ParsedFragment {
                input_without_fragment: without.to_owned(),
                reference: if ref_part.is_empty() {
                    None
                } else {
                    Some(decode_percent_encoded(ref_part))
                },
                skill_filter: if skill_part.is_empty() {
                    None
                } else {
                    Some(decode_percent_encoded(skill_part))
                },
            }
        }
    }
}

/// Whether a GitHub repository-root web URL uses its fragment as a ref.
pub fn has_github_root_fragment_ref(input: &str) -> bool {
    let fragment = parse_fragment_ref(input);
    if fragment.reference.is_none() {
        return false;
    }
    match web_url_on_host(&fragment.input_without_fragment, "github.com") {
        Some(url) => {
            url.segments.len() == 2 && !url.segments[1].to_ascii_lowercase().ends_with(".git")
        }
        None => false,
    }
}

/// Whether a web tree URL may contain a ref with an unencoded slash: only the
/// first path segment after `/tree/` was read as the ref, and more path follows.
pub fn may_have_unencoded_ref_slash(input: &str, options: &ParseSourceOptions) -> bool {
    let without_fragment = parse_fragment_ref(input).input_without_fragment;
    let Ok(parsed) = parse_source(&without_fragment, options) else {
        return false;
    };
    let Some(reference) = parsed.r#ref.as_deref() else {
        return false;
    };
    if !has_http_scheme_i(&parsed.url)
        || parsed.subpath.is_none()
        || reference.contains('/')
        || is_commit_sha(reference)
    {
        return false;
    }
    let segments = split_web_url(&without_fragment, false)
        .map(|url| url.segments)
        .unwrap_or_default();
    segments
        .windows(2)
        .any(|pair| pair[0] == "tree" && decode_percent_encoded(&pair[1]) == reference)
}

/// `owner/repo@name` selects a skill, except a version tag (`v1.2.3`, `1.2.3`, `v1.2`)
/// or full commit SHA in that position acts as a checkout pin (`owner/repo#ref`).
/// A single number like `v2` is ambiguous and stays a skill name.
fn is_version_pin(value: &str) -> bool {
    if is_commit_sha(value) {
        return true;
    }
    // /^v?\d+(?:\.\d+)+(?:-[0-9A-Za-z.-]+)?(?:\+[0-9A-Za-z.-]+)?$/
    let bytes = value.as_bytes();
    let mut i = 0;
    if bytes.first() == Some(&b'v') {
        i += 1;
    }
    let digits_start = i;
    while i < bytes.len() && bytes[i].is_ascii_digit() {
        i += 1;
    }
    if i == digits_start {
        return false;
    }
    let mut dot_groups = 0;
    while i < bytes.len() && bytes[i] == b'.' {
        i += 1;
        let group_start = i;
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        if i == group_start {
            return false;
        }
        dot_groups += 1;
    }
    if dot_groups == 0 {
        return false;
    }
    if i < bytes.len() && bytes[i] == b'-' {
        i += 1;
        let start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'-')
        {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    if i < bytes.len() && bytes[i] == b'+' {
        i += 1;
        let start = i;
        while i < bytes.len()
            && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'.' || bytes[i] == b'-')
        {
            i += 1;
        }
        if i == start {
            return false;
        }
    }
    i == bytes.len()
}

fn is_hosted_artifact_url(input: &str) -> bool {
    let Some(parsed) = try_parse_url(input) else {
        return false;
    };
    let host = parsed.hostname.as_str();
    if matches!(
        host,
        "raw.githubusercontent.com" | "codeload.github.com" | "objects.githubusercontent.com"
    ) {
        return true;
    }
    if matches!(host, "github.com" | "www.github.com") {
        // ^/[^/]+/[^/]+/(?:archive/|raw/|releases/(?:download/|latest/download/))
        let parts: Vec<&str> = parsed.pathname.split('/').collect();
        if parts.len() >= 4 && !parts[1].is_empty() && !parts[2].is_empty() {
            let rest = parts[3..].join("/");
            return rest.starts_with("archive/")
                || rest.starts_with("raw/")
                || rest.starts_with("releases/download/")
                || rest.starts_with("releases/latest/download/");
        }
        return false;
    }
    if is_gitea_host(host) {
        // Raw segments keep `..` visible so tree-path validation can reject it.
        return split_web_url(input, true).is_some_and(|web| is_gitea_artifact_path(&web.segments));
    }
    matches!(host, "gitlab.com" | "www.gitlab.com")
        && (parsed.pathname.contains("/-/archive/") || parsed.pathname.contains("/-/raw/"))
}

fn is_well_known_url(input: &str) -> bool {
    if !(input.starts_with("http://") || input.starts_with("https://")) || input.ends_with(".git") {
        return false;
    }
    match try_parse_url(input) {
        Some(parsed) => !matches!(
            parsed.hostname.as_str(),
            "github.com" | "gitlab.com" | "raw.githubusercontent.com"
        ),
        None => false,
    }
}

fn is_domain_label(label: &str) -> bool {
    let mut chars = label.chars();
    let Some(first) = chars.next() else {
        return false;
    };
    first.is_ascii_alphanumeric()
        && label.ends_with(|c: char| c.is_ascii_alphanumeric())
        && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

fn is_bare_domain(input: &str) -> bool {
    if ends_with_git_i(input) {
        return false;
    }
    let domain: &str = match input.rfind(':') {
        Some(idx)
            if idx + 1 < input.len() && input[idx + 1..].chars().all(|c| c.is_ascii_digit()) =>
        {
            &input[..idx]
        }
        _ => input,
    };
    let labels: Vec<&str> = domain.split('.').collect();
    if labels.len() < 2 {
        return false;
    }
    let tld = labels[labels.len() - 1];
    let tld_ok = (tld.len() >= 2 && tld.chars().all(|c| c.is_ascii_alphabetic()))
        || (tld.len() >= 6
            && tld.as_bytes()[..4].eq_ignore_ascii_case(b"xn--")
            && tld.is_char_boundary(4)
            && tld[4..].len() >= 2
            && tld[4..]
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || c == '-'));
    if !tld_ok {
        return false;
    }
    if !labels[..labels.len() - 1]
        .iter()
        .all(|l| is_domain_label(l))
    {
        return false;
    }
    is_well_known_url(&format!("https://{input}"))
}

fn has_existing_local_target(input: &str, cwd: Option<&str>) -> bool {
    let base = cwd.unwrap_or("");
    [input.to_owned(), format!("{input}.git")]
        .iter()
        .any(|candidate| {
            let resolved = resolve_lexical(base, candidate);
            std::fs::symlink_metadata(resolved).is_ok()
        })
}

fn fragment_string(reference: Option<&str>, skill_filter: Option<&str>) -> String {
    let reference = reference.filter(|s| !s.is_empty());
    let skill_filter = skill_filter.filter(|s| !s.is_empty());
    if reference.is_none() && skill_filter.is_none() {
        return String::new();
    }
    let mut out = String::from("#");
    if let Some(r) = reference {
        out.push_str(&encode_uri_component(r));
    }
    if let Some(f) = skill_filter {
        out.push('@');
        out.push_str(&encode_uri_component(f));
    }
    out
}

fn invalid_gitea_error() -> Diagnostic {
    Diagnostic::new(
        "SKILLS_INVALID_OPTION_VALUE",
        "gitea: must be a repository such as gitea:owner/repo, gitea:git.example.com/owner/repo, or gitea:git.example.com/owner/repo/src/branch/main/skills/my-skill",
    )
}

fn has_other_scheme(rest: &str) -> bool {
    // /^[a-z][a-z0-9+.-]*:\/\//i
    let Some(idx) = rest.find("://") else {
        return false;
    };
    let scheme = &rest[..idx];
    !scheme.is_empty()
        && scheme.as_bytes()[0].is_ascii_alphabetic()
        && scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
}

fn parse_ssh_tree_url(
    input: &str,
    fragment_skill_filter: Option<&str>,
    configured_host: Option<&str>,
) -> Result<Option<ParsedSource>> {
    // /^git@([^:]+):([^/]+)\/([^/]+?)(?:\.git)?\/tree\/([^/]+(?:\/.*)?)$/
    let Some(rest) = input.strip_prefix("git@") else {
        return Ok(None);
    };
    let Some(colon) = rest.find(':') else {
        return Ok(None);
    };
    if colon == 0 {
        return Ok(None);
    }
    let host = &rest[..colon];
    let configured_matches = configured_host.is_some_and(|h| h.eq_ignore_ascii_case(host));
    if !configured_matches && !is_github_host(host) {
        return Ok(None);
    }
    let remainder = &rest[colon + 1..];
    let parts: Vec<&str> = remainder.split('/').collect();
    if parts.len() < 4 || parts[0].is_empty() || parts[2] != "tree" || parts[3].is_empty() {
        return Ok(None);
    }
    let repo = strip_git_suffix(parts[1]);
    if repo.is_empty() {
        return Ok(None);
    }
    // Split before decoding, so `%2F` in the ref stays part of the ref.
    let tree: Vec<String> = parts[3..]
        .iter()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string())
        .collect();
    let (reference, subpath) = tree_ref_and_subpath(&tree)?;
    Ok(Some(build_parsed_source(
        SourceKind::Git,
        format!("git@{host}:{}/{repo}.git", parts[0]),
        Some(reference),
        subpath,
        fragment_skill_filter.map(str::to_owned),
    )))
}

fn match_at_skill(input: &str) -> Option<(String, String, String)> {
    // ^([^/]+)\/([^/@]+?)(?:\.git)?@(.+)$
    let slash = input.find('/')?;
    if slash == 0 {
        return None;
    }
    let owner = &input[..slash];
    let rest = &input[slash + 1..];
    let end = rest.find(['/', '@'])?;
    if !rest[end..].starts_with('@') {
        return None;
    }
    let raw_repo = &rest[..end];
    let repo = match strip_git_suffix(raw_repo) {
        "" => raw_repo,
        stripped => stripped,
    };
    let skill = &rest[end + 1..];
    if repo.is_empty() || skill.is_empty() {
        return None;
    }
    Some((owner.to_owned(), repo.to_owned(), skill.to_owned()))
}

fn match_shorthand(input: &str) -> Option<(String, String, Option<String>)> {
    // ^([^/]+)\/([^/]+?)(?:\.git)?(?:\/(.+?))?\/?$
    let parts: Vec<&str> = input.split('/').collect();
    if parts.len() < 2 || parts[0].is_empty() || parts[1].is_empty() {
        return None;
    }
    let repo = match strip_git_suffix(parts[1]) {
        "" => parts[1],
        stripped => stripped,
    };
    let subpath = if parts.len() == 2 {
        None
    } else {
        let joined = parts[2..].join("/");
        if joined.is_empty() {
            None
        } else if joined.len() > 1 && joined.ends_with('/') {
            Some(joined[..joined.len() - 1].to_owned())
        } else {
            Some(joined)
        }
    };
    Some((parts[0].to_owned(), repo.to_owned(), subpath))
}

/// Parse a source string into a structured format.
/// `githubHost` pins `owner/repo` shorthand to a host regardless of GH_HOST,
/// for inputs known to come from github.com (e.g. a public lock entry).
pub fn parse_source(input: &str, options: &ParseSourceOptions) -> Result<ParsedSource> {
    if is_local_path(input) {
        let local_path = resolve_lexical(options.cwd.as_deref().unwrap_or(""), input);
        return Ok(ParsedSource {
            kind: SourceKind::Local,
            url: local_path.clone(),
            subpath: None,
            local_path: Some(local_path),
            r#ref: None,
            skill_filter: None,
        });
    }

    let fragment = parse_fragment_ref(input);
    let ParsedFragment {
        input_without_fragment,
        reference: fragment_ref,
        skill_filter: fragment_skill_filter,
    } = fragment;
    let input_owned: String = SOURCE_ALIASES
        .iter()
        .find(|(alias, _)| *alias == input_without_fragment)
        .map(|(_, target)| target.to_string())
        .unwrap_or(input_without_fragment);
    let input: &str = &input_owned;

    if starts_with_i(input, "gitea:") {
        let Some(rest) = input.get(6..) else {
            return Err(invalid_gitea_error());
        };
        if rest.is_empty() || rest.chars().any(|c| c.is_whitespace()) {
            return Err(invalid_gitea_error());
        }
        let has_scheme = has_http_scheme_i(rest);
        if !has_scheme && has_other_scheme(rest) {
            return Err(invalid_gitea_error());
        }
        let authority = if has_scheme {
            rest
        } else {
            rest.split('/').next().unwrap_or(rest)
        };
        let has_explicit_host = has_scheme || authority.contains('.') || authority.contains(':');
        let candidate_text: String = if has_scheme {
            rest.to_owned()
        } else if has_explicit_host {
            format!("https://{rest}")
        } else {
            format!("https://gitea.com/{rest}")
        };
        let candidate = split_web_url(&candidate_text, true);
        if let Some(cand) = &candidate {
            if is_gitea_artifact_path(&cand.segments) {
                let frag =
                    fragment_string(fragment_ref.as_deref(), fragment_skill_filter.as_deref());
                return Ok(ParsedSource {
                    kind: SourceKind::Download,
                    url: format!("{candidate_text}{frag}"),
                    subpath: None,
                    local_path: None,
                    r#ref: None,
                    skill_filter: None,
                });
            }
        }
        let parsed = match candidate {
            Some(cand) => parse_gitea_web_url(
                &cand,
                if has_explicit_host {
                    BareMode::Complete
                } else {
                    BareMode::Repo
                },
                fragment_ref.as_deref(),
                fragment_skill_filter.as_deref(),
            )?,
            None => None,
        };
        return parsed.ok_or_else(invalid_gitea_error);
    }

    // ^(github|gitlab):(.+)$ (case-sensitive in the upstream original)
    let prefixed: Option<(&str, bool)> = if let Some(rest) = input.strip_prefix("github:") {
        Some((rest, false))
    } else if let Some(rest) = input.strip_prefix("gitlab:") {
        Some((rest, true))
    } else {
        None
    };
    if let Some((rest, is_gitlab)) = prefixed {
        if !rest.is_empty() && !rest.contains('\n') {
            let expanded = if is_gitlab {
                format!("https://gitlab.com/{rest}")
            } else {
                rest.to_owned()
            };
            let frag = fragment_string(fragment_ref.as_deref(), fragment_skill_filter.as_deref());
            // Options are propagated: the ported tests pin the enterprise
            // host through ParseSourceOptions for prefixed inputs.
            return parse_source(&format!("{expanded}{frag}"), options);
        }
    }

    // Hosted raw files and archive/release assets are downloaded directly.
    if is_hosted_artifact_url(input) {
        return Ok(ParsedSource {
            kind: SourceKind::Download,
            url: input.to_owned(),
            subpath: None,
            local_path: None,
            r#ref: None,
            skill_filter: None,
        });
    }

    // Explicit GitHub Enterprise URL: generic git handling. The configured
    // host comes from GH_HOST (upstream) or the explicit `github_host` option
    // (ported tests pin the enterprise host through options).
    if let Some(enterprise_url) = split_web_url(input, true) {
        let configured_matches = options
            .github_host
            .as_deref()
            .is_some_and(|h| h.eq_ignore_ascii_case(&enterprise_url.host));
        if enterprise_url.host != "github.com"
            && (configured_matches || is_github_host(&enterprise_url.host))
        {
            if let Some(parsed) = parse_github_web_url(
                &enterprise_url,
                SourceKind::Git,
                fragment_ref.as_deref(),
                fragment_skill_filter.as_deref(),
            )? {
                return Ok(parsed);
            }
        }
    }

    if let Some(parsed) = parse_ssh_tree_url(
        input,
        fragment_skill_filter.as_deref(),
        options.github_host.as_deref(),
    )? {
        return Ok(parsed);
    }

    // Web URLs are split by hand rather than with `new URL`, which would drop
    // `..` segments before sanitize_subpath sees them.
    let github_url = web_url_on_host(input, "github.com");
    let gitlab_com_url = web_url_on_host(input, "gitlab.com");
    let gitlab_url: Option<WebUrl> = match &gitlab_com_url {
        Some(u) => {
            let mut owned = u.clone();
            owned.origin = "https://gitlab.com".to_owned();
            Some(owned)
        }
        None => split_web_url(input, true),
    };

    if let Some(url) = &github_url {
        if let Some(parsed) = parse_github_web_url(
            url,
            SourceKind::Github,
            fragment_ref.as_deref(),
            fragment_skill_filter.as_deref(),
        )? {
            return Ok(parsed);
        }
    }
    if let Some(url) = &gitlab_url {
        if let Some(parsed) = parse_gitlab_web_url(
            url,
            gitlab_com_url.is_some(),
            fragment_ref.as_deref(),
            fragment_skill_filter.as_deref(),
        )? {
            return Ok(parsed);
        }
    }
    if let Some(url) = split_web_url(input, false) {
        if has_http_scheme_i(input) || is_gitea_host(&url.hostname) {
            if let Some(parsed) = parse_gitea_web_url(
                &url,
                BareMode::None,
                fragment_ref.as_deref(),
                fragment_skill_filter.as_deref(),
            )? {
                return Ok(parsed);
            }
        }
    }
    if let Some(parsed) = parse_mirrored_repo_source(
        input,
        fragment_ref.as_deref(),
        fragment_skill_filter.as_deref(),
    )? {
        return Ok(parsed);
    }
    if let Some(parsed) = parse_azure_repos_source(
        input,
        fragment_ref.as_deref(),
        fragment_skill_filter.as_deref(),
    )? {
        return Ok(parsed);
    }

    // GitHub shorthand (owner/repo, owner/repo/subpath, owner/repo@skill).
    let github_host = options.github_host.clone().unwrap_or_else(get_github_host);
    let shorthand_type = if github_host == "github.com" {
        SourceKind::Github
    } else {
        SourceKind::Git
    };
    if !input.contains(':') && !input.starts_with('.') && !input.starts_with('/') {
        if let Some((owner, repo, skill_or_pin)) = match_at_skill(input) {
            let url = format!("https://{github_host}/{owner}/{repo}.git");
            if fragment_ref.is_none()
                && fragment_skill_filter.is_none()
                && is_version_pin(&skill_or_pin)
            {
                return Ok(ParsedSource {
                    kind: shorthand_type,
                    url,
                    subpath: None,
                    local_path: None,
                    r#ref: Some(skill_or_pin),
                    skill_filter: None,
                });
            }
            return Ok(build_parsed_source(
                shorthand_type,
                url,
                fragment_ref.clone(),
                None,
                fragment_skill_filter.clone().or(Some(skill_or_pin)),
            ));
        }
        if let Some((owner, repo, subpath)) = match_shorthand(input) {
            let subpath = match subpath {
                Some(s) => Some(sanitize_subpath(&s)?),
                None => None,
            };
            return Ok(build_parsed_source(
                shorthand_type,
                format!("https://{github_host}/{owner}/{repo}.git"),
                fragment_ref.clone(),
                subpath,
                fragment_skill_filter.clone(),
            ));
        }
    }

    // Well-known skills: arbitrary HTTP(S) URLs that aren't GitHub/GitLab.
    if is_well_known_url(input) {
        return Ok(ParsedSource {
            kind: SourceKind::WellKnown,
            url: input.to_owned(),
            subpath: None,
            local_path: None,
            r#ref: None,
            skill_filter: None,
        });
    }

    // Bare domain: route to well-known over HTTPS unless a matching local
    // entry or "<input>.git" exists in cwd.
    if is_bare_domain(input) && !has_existing_local_target(input, options.cwd.as_deref()) {
        return Ok(ParsedSource {
            kind: SourceKind::WellKnown,
            url: format!("https://{input}"),
            subpath: None,
            local_path: None,
            r#ref: None,
            skill_filter: None,
        });
    }

    Ok(build_parsed_source(
        SourceKind::Git,
        input.to_owned(),
        fragment_ref,
        None,
        fragment_skill_filter,
    ))
}

/// An HTTP pack can select a skill for `add` with a `#@name` fragment.
pub fn parse_add_source(input: &str) -> Result<ParsedSource> {
    parse_add_source_with_options(input, &ParseSourceOptions::default())
}

pub fn parse_add_source_with_options(
    input: &str,
    options: &ParseSourceOptions,
) -> Result<ParsedSource> {
    // Bare domains take a selector too: ^([^#]+)#@(.*)$
    if let Some(hash) = input.find('#').filter(|hash| *hash > 0) {
        if input[hash + 1..].starts_with('@') {
            let prefix = &input[..hash];
            if input.starts_with("http://")
                || input.starts_with("https://")
                || (is_bare_domain(prefix)
                    && !has_existing_local_target(input, options.cwd.as_deref()))
            {
                let selector = &input[hash + 2..];
                let source = parse_source(prefix, options)?;
                if source.kind == SourceKind::WellKnown {
                    let skill_filter = decode_percent_encoded(selector);
                    if skill_filter.trim().is_empty()
                        || skill_filter
                            .chars()
                            .any(|c| c.is_control() || c == '\u{2028}' || c == '\u{2029}')
                    {
                        return Err(Diagnostic::new(
                            "SKILLS_INVALID_OPTION_VALUE",
                            "#@skill must be a nonempty skill selector without control characters or line breaks",
                        ));
                    }
                    let mut out = source;
                    out.skill_filter = Some(skill_filter);
                    return Ok(out);
                }
            }
        }
    }
    parse_source(input, options)
}
