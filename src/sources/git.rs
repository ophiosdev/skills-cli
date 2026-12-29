use crate::diagnostics::{
    is_safe_ssh_host, is_safe_unquoted_arg, ssh_port_hint, Diagnostic, Result,
};
use crate::lock::global::{get_gitea_token, gitea_authorization_header};
use crate::sources::clone_marker::mark_clone;
use crate::sources::git_env::{
    git_env_for_other_repo, parse_git_config_parameters, parse_int_prefix, NO_REPO_EXECUTABLES,
};
use crate::sources::gitea_host::is_gitea_host;
use crate::sources::github_host::{get_github_host, is_github_host};
use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Read;
use std::net::Ipv6Addr;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

const DEFAULT_CLONE_TIMEOUT_MS: u64 = 300_000;
const NETWORK_GIT_PROTOCOLS: &str = "https:http:ssh:git";
// Top-level clones keep `file` so explicit local sources and user Git config
// (e.g. `url.<base>.insteadOf` pointing at a local mirror) keep working.
// Submodules get it only on explicit caller opt-in and `gh` never does.
const TOP_LEVEL_GIT_PROTOCOLS: &str = "https:http:ssh:git:file";
const MAX_SPARSE_SUBPATH_LENGTH: usize = 4096;
const MAX_SUBMODULE_DEPTH: usize = 8;
const SUBMODULE_PATH_BATCH: usize = 100;
const MAX_SUBMODULE_WARNING_URL_LENGTH: usize = 512;
pub const DEFAULT_SUBMODULES_POLICY: &str = "same-host";
static ALLOW_CROSS_HOST_SUBMODULES: AtomicBool = AtomicBool::new(false);

const GIT_CONFIG_OVERRIDES: &[&str] = &[
    "filter.lfs.required=false",
    "filter.lfs.smudge=",
    "filter.lfs.clean=",
    "filter.lfs.process=",
    "core.longpaths=true",
    // A tracked folder laid out like a bare repository must not run as one.
    "safe.bareRepository=explicit",
    // Leave no detached background gc/maintenance processes behind.
    "gc.auto=0",
    "maintenance.auto=false",
];

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GitHubRepoUrl {
    pub owner: String,
    pub repo: String,
    pub slug: String,
    pub ssh_url: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CloneOptions {
    pub subpath: Option<String>,
}

/// Set whether Git clone initializes submodules from any host.
pub(crate) fn set_submodules_policy(allow_cross_host: bool) {
    ALLOW_CROSS_HOST_SUBMODULES.store(allow_cross_host, Ordering::Relaxed);
}

fn get_submodules_policy() -> &'static str {
    if ALLOW_CROSS_HOST_SUBMODULES.load(Ordering::Relaxed) {
        "all"
    } else {
        DEFAULT_SUBMODULES_POLICY
    }
}

type EnvPairs = Vec<(String, String)>;

#[derive(Debug, Clone)]
struct Failure {
    message: String,
}

impl Failure {
    fn new(message: String) -> Self {
        Self { message }
    }
}

// ---------------------------------------------------------------------
// Diagnostics (exact messages from diagnostics)
// ---------------------------------------------------------------------

/// Shown instead of the raw spawn error when no `git` executable exists.
const GIT_NOT_FOUND: &str = "Git was not found.\n\
    Install Git or add it to your PATH, then run `git --version` to verify.";

fn clone_failed(url: &str, detail: &str) -> Diagnostic {
    with_ssh_port_hint(
        Diagnostic::new(
            "SKILLS_GIT_CLONE_FAILED",
            format!("Failed to clone {url}: {detail}"),
        ),
        url,
    )
}

fn unsupported_transport(transport: &str) -> Diagnostic {
    Diagnostic::new(
        "SKILLS_UNSUPPORTED_GIT_TRANSPORT",
        format!("Unsupported Git transport: {transport}"),
    )
}

fn clone_timeout_diag(seconds: u64) -> Diagnostic {
    Diagnostic::new(
        "SKILLS_GIT_CLONE_TIMEOUT",
        format!(
            "Clone timed out after {seconds}s. Common causes:\n  - Large repository: raise the timeout with SKILLS_CLONE_TIMEOUT_MS=600000 (10m)\n  - Slow network: retry, or clone manually and pass the local path to 'skills add'\n  - Private repo without credentials: ensure auth is configured\n      - For SSH: ssh-add -l (to check loaded keys)\n      - For HTTPS: gh auth status (if using GitHub CLI)"
        ),
    )
}

fn auth_error_diag(url: &str, repo: Option<&GitHubRepoUrl>, message: &str) -> Diagnostic {
    let ssh_url = repo.map(|r| r.ssh_url.clone());
    let host = ssh_url
        .as_deref()
        .and_then(host_from_ssh_url)
        .or_else(|| hostname_from_url(url))
        .or_else(|| git_remote_host(url).filter(|host| !host.is_empty()))
        .unwrap_or_else(|| "github.com".to_string());
    // Commands are meant to be pasted, so leave out any value a shell could act on.
    let safe_host = is_safe_ssh_host(&host).then_some(host.as_str());
    let safe_ssh_url = ssh_url.as_deref().filter(|url| is_safe_unquoted_arg(url));
    if ssh_url.is_some() && is_github_sso_auth_error(message) {
        let mut lines = vec![
            format!("GitHub blocked HTTPS access to {url} because the organization enforces SAML SSO."),
            "  skills tried your existing git credentials and available fallbacks, but none succeeded.".to_string(),
            "  - Re-authorize your GitHub credentials/app for that org's SSO policy".to_string(),
        ];
        if let Some(ssh_url) = safe_ssh_url {
            lines.push(format!("  - Or rerun with SSH: skills add {ssh_url}"));
        }
        if let Some(host) = safe_host {
            lines.push(format!(
                "  - Verify access with: gh auth status -h {host} or ssh -T git@{host}"
            ));
        }
        return Diagnostic::new("SKILLS_GIT_SAML_SSO_BLOCKED", lines.join("\n"));
    }
    let mut lines = vec![
        format!("Could not access {url}."),
        "  - Check the repository URL. The repository may have been renamed or deleted."
            .to_string(),
        "  - For private repos, ensure you have access".to_string(),
    ];
    if ssh_url.is_some() {
        if let Some(ssh_url) = safe_ssh_url {
            lines.push(format!("  - Retry with SSH: skills add {ssh_url}"));
        }
        if let Some(host) = safe_host {
            let gh_hint = if is_github_host(host) {
                format!(" or `gh auth status -h {host}`")
            } else {
                String::new()
            };
            lines.push(format!("  - Check access with: ssh -T git@{host}{gh_hint}"));
        }
        if is_gitea_host(&host) {
            lines.push("  - For HTTPS: configure git credentials or set GITEA_TOKEN".to_string());
        }
    } else {
        lines.push(match safe_host {
            Some(host) => format!("  - For SSH: Check your keys with 'ssh -T git@{host}'"),
            None => "  - For SSH: Check your SSH keys".to_string(),
        });
        let gitea_hint = if is_gitea_host(&host) {
            " or set GITEA_TOKEN"
        } else {
            ""
        };
        let github_hint = if is_github_host(&host) {
            " or run 'gh auth login'"
        } else {
            ""
        };
        lines.push(format!(
            "  - For HTTPS: configure git credentials{gitea_hint}{github_hint}"
        ));
    }
    with_ssh_port_hint(
        Diagnostic::new("SKILLS_GIT_AUTH_FAILED", lines.join("\n")),
        url,
    )
}

fn with_ssh_port_hint(diagnostic: Diagnostic, url: &str) -> Diagnostic {
    match ssh_port_hint(url) {
        Some(hint) => diagnostic.with_fix(hint),
        None => diagnostic,
    }
}

/// Reject clone URLs and refs that Git could parse as options or that carry
/// control characters.
fn assert_safe_git_arg(value: &str, label: &str, url: &str) -> Result<()> {
    if value.is_empty()
        || value.starts_with('-')
        || value
            .chars()
            .any(|c| (c as u32) <= 0x1f || (c as u32) == 0x7f)
    {
        return Err(clone_failed(url, &format!("Refusing unsafe git {label}")));
    }
    Ok(())
}

// ---------------------------------------------------------------------
// Pure helpers
// ---------------------------------------------------------------------

pub fn is_commit_sha(r: &str) -> bool {
    r.len() == 40 && r.chars().all(|c| c.is_ascii_hexdigit())
}

pub fn is_missing_ref_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    if lower.contains("couldn't find remote ref") || lower.contains("upload-pack: not our ref") {
        return true;
    }
    // /Remote branch .* not found in upstream origin/i (per line: the
    // warning line "Could not find remote branch <sha> to clone." precedes
    // the fatal line and must not shadow it)
    lower.lines().any(|line| {
        line.find("remote branch ").is_some_and(|start| {
            line[start + "remote branch ".len()..].contains(" not found in upstream origin")
        })
    })
}

pub fn is_github_sso_auth_error(message: &str) -> bool {
    let lower = message.to_lowercase();
    lower.contains("saml sso")
        || lower.contains("enforced sso")
        || lower.contains("enabled or enforced saml")
        || lower.contains("re-authorize the oauth application")
}

fn is_auth_failure(message: &str) -> bool {
    message.contains("Authentication failed")
        || message.contains("could not read Username")
        || message.contains("Permission denied")
        || message.contains("Repository not found")
        || message.contains("requested URL returned error: 403")
        || is_github_sso_auth_error(message)
}

fn starts_with_ignore_case(value: &str, prefix: &str) -> bool {
    value
        .get(..prefix.len())
        .is_some_and(|head| head.eq_ignore_ascii_case(prefix))
}

struct ParsedUrl {
    scheme: String,
    host: String,
    hostname: String,
    pathname: String,
}

fn parse_url(url: &str) -> Option<ParsedUrl> {
    let (scheme_raw, rest) = url.split_once("://")?;
    if scheme_raw.is_empty()
        || !scheme_raw
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        || !scheme_raw
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    let scheme = scheme_raw.to_lowercase();
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return None;
    }
    let after = &rest[authority_end..];
    let pathname = if after.starts_with('/') {
        let end = after.find(['?', '#']).unwrap_or(after.len());
        after[..end].to_string()
    } else {
        "/".to_string()
    };
    let hostport = authority.rsplit('@').next().unwrap_or(authority);
    if hostport.is_empty() {
        return None;
    }
    let (host_display, hostname, port) = if let Some(stripped) = hostport.strip_prefix('[') {
        let close = stripped.find(']')?;
        let inside = &stripped[..close];
        if inside.is_empty() {
            return None;
        }
        let tail = &stripped[close + 1..];
        let port = if tail.is_empty() {
            None
        } else {
            let p = tail.strip_prefix(':')?;
            Some(parse_port(p)?)
        };
        (
            format!("[{inside}]").to_lowercase(),
            inside.to_string(),
            port,
        )
    } else {
        match hostport.split_once(':') {
            Some((host, port_raw)) => {
                if host.is_empty() {
                    return None;
                }
                (
                    host.to_lowercase(),
                    host.to_lowercase(),
                    Some(parse_port(port_raw)?),
                )
            }
            None => (hostport.to_lowercase(), hostport.to_lowercase(), None),
        }
    };
    if hostname.is_empty() {
        return None;
    }
    let default_port: Option<u32> = match scheme.as_str() {
        "https" | "wss" => Some(443),
        "http" | "ws" => Some(80),
        "ftp" => Some(21),
        _ => None,
    };
    let host = match port {
        Some(p) if Some(p) != default_port => format!("{host_display}:{p}"),
        _ => host_display,
    };
    Some(ParsedUrl {
        scheme,
        host,
        hostname,
        pathname,
    })
}

fn normalized_host(host: &str) -> Option<String> {
    let host = host.trim_end_matches('.').to_lowercase();
    if host.is_empty() {
        return None;
    }
    if host.starts_with('[') && host.ends_with(']') {
        return host[1..host.len() - 1]
            .parse::<Ipv6Addr>()
            .ok()
            .map(|address| format!("[{address}]"));
    }
    Some(host)
}

fn has_ambiguous_url_chars(url: &str) -> bool {
    url.chars()
        .any(|ch| ch == '\\' || ch.is_whitespace() || (ch as u32) <= 0x1f || ch == '\u{7f}')
}

/// Return remote host, `None` for ambiguous URLs, or empty host for local sources.
pub fn git_remote_host(url: &str) -> Option<String> {
    if url.trim().is_empty() {
        return None;
    }
    if let Some((scheme, rest)) = url.split_once("://") {
        if scheme.is_empty()
            || !scheme
                .chars()
                .next()
                .is_some_and(|ch| ch.is_ascii_alphabetic())
            || !scheme
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '+' | '-' | '.'))
            || has_ambiguous_url_chars(url)
        {
            return None;
        }
        let scheme = scheme.to_ascii_lowercase();
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority = &rest[..authority_end];
        let hostport = authority.rsplit('@').next().unwrap_or(authority);
        if scheme == "file" {
            return if hostport.is_empty() || hostport.eq_ignore_ascii_case("localhost") {
                Some(String::new())
            } else {
                None
            };
        }
        if hostport.is_empty() {
            return None;
        }
        let hostname = if hostport.starts_with('[') {
            let close = hostport.find(']')?;
            let tail = &hostport[close + 1..];
            if !tail.is_empty() {
                let port = tail.strip_prefix(':')?;
                parse_port(port)?;
            }
            normalized_host(&hostport[..=close])?
        } else {
            let host = match hostport.rsplit_once(':') {
                Some((host, _port)) if host.contains(':') => return None,
                Some((host, port)) => {
                    parse_port(port)?;
                    host
                }
                None => hostport,
            };
            normalized_host(host)?
        };
        if scheme == "file" {
            return None;
        }
        return Some(hostname);
    }

    let trimmed = url.trim_start();
    if trimmed.starts_with('/')
        || trimmed.starts_with("./")
        || trimmed.starts_with("../")
        || trimmed == "."
        || trimmed == ".."
        || (trimmed.len() >= 3
            && trimmed.as_bytes()[0].is_ascii_alphabetic()
            && trimmed.as_bytes()[1] == b':'
            && matches!(trimmed.as_bytes()[2], b'/' | b'\\'))
    {
        return Some(String::new());
    }
    if url.starts_with('-') || has_ambiguous_url_chars(url) {
        return None;
    }
    if url.split_once("::").is_some_and(|(prefix, _)| {
        !prefix.is_empty()
            && prefix
                .chars()
                .all(|ch| ch.is_ascii_alphanumeric() || matches!(ch, '.' | '_' | '+' | '-'))
    }) {
        return None;
    }

    let first_slash = url.find('/').unwrap_or(url.len());
    let head = &url[..first_slash];
    let address = match head.rsplit_once('@') {
        Some((user, address)) if !user.is_empty() && !user.contains('@') => address,
        Some(_) => return None,
        None => head,
    };
    let host = if address.starts_with('[') {
        let close = address.find(']')?;
        if address.as_bytes().get(close + 1) != Some(&b':') {
            return None;
        }
        normalized_host(&address[..=close])?
    } else {
        let (raw_host, _) = address.split_once(':')?;
        if raw_host.is_empty() || raw_host.contains(':') || raw_host.contains('@') {
            return None;
        }
        normalized_host(raw_host)?
    };
    if host.is_empty() {
        return None;
    }
    Some(host)
}

/// Check whether a submodule URL resolves to the parent repository's host.
pub fn is_same_host_submodule_url(submodule_url: &str, repo_host: Option<&str>) -> bool {
    let Some(repo_host) = repo_host else {
        return false;
    };
    git_remote_host(submodule_url).as_deref() == Some(repo_host)
}

fn redact_submodule_url_userinfo(url: &str) -> String {
    let start = url.find("://").map(|index| index + 3).unwrap_or(0);
    let scheme_url = start > 0;
    let authority_end = if scheme_url {
        url[start..]
            .find(['/', '?', '#'])
            .map(|index| start + index)
            .unwrap_or(url.len())
    } else {
        url.find('/').unwrap_or(url.len())
    };
    if authority_end <= start {
        return url.to_string();
    }
    if let Some(at) = url[..authority_end].rfind('@') {
        if at >= start {
            let prefix = if scheme_url { &url[..start] } else { "" };
            return format!("{prefix}{}", &url[at + 1..]);
        }
    }
    if !scheme_url {
        let first_slash = url.find('/').unwrap_or(url.len());
        if let Some(colon) = url[..first_slash].rfind(':') {
            if let Some(at) = url[..colon].rfind('@') {
                return url[at + 1..].to_string();
            }
        }
    }
    url.to_string()
}

fn format_submodule_warning_url(url: &str) -> String {
    let redacted = redact_submodule_url_userinfo(url);
    let sanitized = crate::skills::sanitize::sanitize_metadata(&redacted);
    if sanitized.len() <= MAX_SUBMODULE_WARNING_URL_LENGTH {
        return sanitized;
    }
    let mut end = MAX_SUBMODULE_WARNING_URL_LENGTH;
    while !sanitized.is_char_boundary(end) {
        end -= 1;
    }
    let prefix = &sanitized[..end];
    format!("{prefix}...")
}

fn parse_port(raw: &str) -> Option<u32> {
    if raw.is_empty() || !raw.chars().all(|c| c.is_ascii_digit()) {
        return None;
    }
    let value: u32 = raw.parse().ok()?;
    if value > 65535 {
        return None;
    }
    Some(value)
}

fn strip_dot_git(repo: &str) -> &str {
    if repo.len() > 4 && repo.to_lowercase().ends_with(".git") {
        &repo[..repo.len() - 4]
    } else {
        repo
    }
}

fn make_github_repo_info(host: &str, owner: &str, repo: &str) -> Option<GitHubRepoUrl> {
    let owner_ok = !owner.is_empty()
        && owner
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphanumeric())
        && owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-');
    let repo_ok = !repo.is_empty()
        && repo != "."
        && repo != ".."
        && repo
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'));
    if !owner_ok || !repo_ok {
        return None;
    }
    Some(GitHubRepoUrl {
        owner: owner.to_string(),
        repo: repo.to_string(),
        slug: format!("{owner}/{repo}"),
        ssh_url: format!("git@{host}:{owner}/{repo}.git"),
    })
}

pub fn parse_github_repo_url(url: &str) -> Option<GitHubRepoUrl> {
    // /^git@([^:]+):([^/]+)\/([^/]+?)(?:\.git)?$/i
    if starts_with_ignore_case(url, "git@") {
        let rest = &url[4..];
        if let Some(colon) = rest.find(':') {
            let host = &rest[..colon];
            let remainder = &rest[colon + 1..];
            let parts: Vec<&str> = remainder.split('/').collect();
            if parts.len() == 2
                && !parts[0].is_empty()
                && !parts[1].is_empty()
                && is_github_host(host)
            {
                return make_github_repo_info(host, parts[0], strip_dot_git(parts[1]));
            }
        }
    }
    let parsed = parse_url(url)?;
    if !is_github_host(&parsed.host) {
        return None;
    }
    let trimmed = parsed.pathname.strip_prefix('/')?;
    let trimmed = trimmed.strip_suffix('/').unwrap_or(trimmed);
    let parts: Vec<&str> = trimmed.split('/').collect();
    if parts.len() != 2 || parts[0].is_empty() || parts[1].is_empty() {
        return None;
    }
    make_github_repo_info(&parsed.host, parts[0], strip_dot_git(parts[1]))
}

pub fn is_github_https_clone_url(url: &str) -> bool {
    match parse_url(url) {
        Some(parsed) => parsed.scheme == "https" && is_github_host(&parsed.host),
        None => false,
    }
}

pub fn normalize_sparse_subpath(subpath: Option<&str>) -> Option<String> {
    let subpath = subpath?;
    if subpath.is_empty() || subpath.len() > MAX_SPARSE_SUBPATH_LENGTH {
        return None;
    }
    let start = subpath.find(|c| c != '/').unwrap_or(subpath.len());
    let end = subpath.len()
        - subpath[start..]
            .chars()
            .rev()
            .take_while(|c| *c == '/')
            .map(|c| c.len_utf8())
            .sum::<usize>();
    if start >= end {
        return None;
    }
    let trimmed = &subpath[start..end];
    if trimmed.contains('\\')
        || trimmed.starts_with('-')
        || trimmed.contains("//")
        || trimmed
            .chars()
            .any(|c| (c as u32) <= 0x1f || (c as u32) == 0x7f)
        || trimmed
            .split('/')
            .any(|segment| segment.is_empty() || segment == "." || segment == "..")
    {
        return None;
    }
    Some(trimmed.to_string())
}

fn host_from_ssh_url(url: &str) -> Option<String> {
    let rest = url.strip_prefix("git@")?;
    let host = rest.split(':').next()?;
    if host.is_empty() || !rest.contains(':') {
        return None;
    }
    Some(host.to_string())
}

fn hostname_from_url(url: &str) -> Option<String> {
    if let Some(host) = host_from_ssh_url(url) {
        return Some(host);
    }
    let parsed = parse_url(url)?;
    if parsed.hostname.is_empty() {
        None
    } else {
        Some(parsed.hostname)
    }
}

fn https_origin(url: &str) -> Option<String> {
    let parsed = parse_url(url)?;
    if parsed.scheme != "https" {
        return None;
    }
    Some(format!("https://{}", parsed.host))
}

fn url_has_userinfo(url: &str) -> bool {
    let Some((_, rest)) = url.split_once("://") else {
        return false;
    };
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    rest[..authority_end].contains('@')
}

fn get_gitlab_origin() -> Option<String> {
    let raw = std::env::var("CI_SERVER_URL")
        .ok()
        .map(|v| v.trim().to_string());
    let raw = match raw.as_deref() {
        None | Some("") => return Some("https://gitlab.com".to_string()),
        Some(v) => v.to_string(),
    };
    if has_ambiguous_url_chars(&raw) || raw.contains('?') || raw.contains('#') {
        return None;
    }
    let parsed = parse_url(&raw)?;
    if parsed.scheme != "https" || url_has_userinfo(&raw) {
        return None;
    }
    Some(format!("https://{}", parsed.host))
}

fn is_extraheader_for_origin(key: &str, origin: &str) -> bool {
    let lower = key.to_lowercase();
    lower == "http.extraheader"
        || lower == format!("http.{origin}/.extraheader")
        || lower == format!("http.{origin}.extraheader")
}

struct TokenAuth {
    token: String,
    encoded: String,
    env: EnvPairs,
}

fn env_trimmed(name: &str) -> Option<String> {
    std::env::var(name)
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty())
}

/// Build host-scoped `GIT_CONFIG_*` auth header env for GitHub/GitLab HTTPS
/// URLs without touching URLs or clobbering caller git config.
fn resolve_token_auth(url: &str) -> Option<TokenAuth> {
    if has_ambiguous_url_chars(url) || url_has_userinfo(url) {
        return None;
    }
    let parsed = parse_url(url)?;
    if parsed.scheme != "https" {
        return None;
    }
    let url_origin = format!("https://{}", parsed.host);

    let github_origin = format!("https://{}", get_github_host().to_lowercase());
    let (origin, username, token) = if url_origin == github_origin {
        let token = env_trimmed("GITHUB_TOKEN").or_else(|| env_trimmed("GH_TOKEN"))?;
        (github_origin, "x-access-token", token)
    } else {
        let gitlab_origin = get_gitlab_origin()?;
        if url_origin != gitlab_origin {
            return None;
        }
        match env_trimmed("GITLAB_TOKEN") {
            Some(token) => (gitlab_origin, "oauth2", token),
            None => (
                gitlab_origin,
                "gitlab-ci-token",
                env_trimmed("CI_JOB_TOKEN")?,
            ),
        }
    };

    // Respect existing GIT_CONFIG_COUNT entries and avoid duplicating an explicit caller extraheader.
    let raw_count = std::env::var("GIT_CONFIG_COUNT").ok();
    if let Some(raw) = &raw_count {
        if raw.is_empty() || !raw.bytes().all(|b| b.is_ascii_digit()) {
            return None;
        }
    }
    let existing_count: usize = raw_count
        .as_deref()
        .and_then(|r| r.parse().ok())
        .unwrap_or(0);
    if existing_count > 100_000 {
        return None;
    }
    for i in 0..existing_count.min(1000) {
        if let Ok(key) = std::env::var(format!("GIT_CONFIG_KEY_{i}")) {
            if is_extraheader_for_origin(&key, &origin) {
                return None;
            }
        }
    }
    if let Ok(params) = std::env::var("GIT_CONFIG_PARAMETERS") {
        if let Some(entries) = parse_git_config_parameters(&params) {
            if entries
                .iter()
                .any(|e| is_extraheader_for_origin(&e.key, &origin))
            {
                return None;
            }
        }
    }

    let encoded = crate::lock::global::base64_encode(format!("{username}:{token}").as_bytes());
    Some(TokenAuth {
        token,
        encoded: encoded.clone(),
        env: vec![
            (
                "GIT_CONFIG_COUNT".to_string(),
                (existing_count + 1).to_string(),
            ),
            (
                format!("GIT_CONFIG_KEY_{existing_count}"),
                format!("http.{origin}/.extraheader"),
            ),
            (
                format!("GIT_CONFIG_VALUE_{existing_count}"),
                format!("AUTHORIZATION: basic {encoded}"),
            ),
        ],
    })
}

fn redact_token_auth(text: &str, token_auth: Option<&TokenAuth>) -> String {
    match token_auth {
        None => text.to_string(),
        Some(auth) => text
            .replace(&auth.encoded, "[REDACTED]")
            .replace(&auth.token, "[REDACTED]"),
    }
}

fn merge_env_pairs(base: EnvPairs, extra: Option<&EnvPairs>) -> EnvPairs {
    let mut out = base;
    if let Some(pairs) = extra {
        for (k, v) in pairs {
            env_set(&mut out, k, v);
        }
    }
    out
}

// ---------------------------------------------------------------------
// Env / spawn plumbing
// ---------------------------------------------------------------------

fn env_set(env: &mut EnvPairs, key: &str, value: &str) {
    if let Some(slot) = env.iter_mut().find(|(k, _)| k == key) {
        slot.1 = value.to_string();
    } else {
        env.push((key.to_string(), value.to_string()));
    }
}

fn env_get<'a>(env: &'a EnvPairs, key: &str) -> Option<&'a str> {
    env.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())
}

fn sq_quote(value: &str) -> String {
    format!("'{}'", value.replace('\'', "'\\''"))
}

/// Append a GITEA_TOKEN Authorization header for this clone's origin. The
/// token travels only in git config env (scoped to the URL origin), never in
/// the clone URL.
fn with_gitea_auth_env(url: &str, env_in: EnvPairs) -> EnvPairs {
    let token = get_gitea_token();
    let Some(header) = gitea_authorization_header(token.as_deref()) else {
        return env_in;
    };
    let Some(origin) = https_origin(url) else {
        return env_in;
    };
    let entry = sq_quote(&format!(
        "http.{origin}.extraHeader=Authorization: {header}"
    ));
    let existing = env_get(&env_in, "GIT_CONFIG_PARAMETERS")
        .map(str::to_owned)
        .or_else(|| env_get(&git_env_for_other_repo(), "GIT_CONFIG_PARAMETERS").map(str::to_owned));
    let mut out = env_in;
    let combined = match existing {
        Some(existing) if !existing.is_empty() => format!("{existing} {entry}"),
        _ => entry,
    };
    env_set(&mut out, "GIT_CONFIG_PARAMETERS", &combined);
    out
}

fn clone_timeout_ms() -> u64 {
    std::env::var("SKILLS_CLONE_TIMEOUT_MS")
        .ok()
        .and_then(|raw| crate::utils::concurrency::parse_strict_positive(&raw))
        .unwrap_or(DEFAULT_CLONE_TIMEOUT_MS)
}

/// The `createGitClient` env in upstream: sanitized caller env plus terminal,
/// protocol, LFS-skip and locale overrides, then caller-supplied extras.
fn client_env(extra: &EnvPairs) -> EnvPairs {
    let mut env = git_env_for_other_repo();
    env_set(&mut env, "GIT_TERMINAL_PROMPT", "0");
    env_set(&mut env, "GIT_ALLOW_PROTOCOL", NETWORK_GIT_PROTOCOLS);
    env_set(&mut env, "GIT_LFS_SKIP_SMUDGE", "1");
    env_set(&mut env, "LC_ALL", "C");
    for (key, value) in extra {
        env_set(&mut env, key, value);
    }
    env
}

fn safe_git_config_args() -> Vec<String> {
    let mut args = Vec::new();
    for entry in GIT_CONFIG_OVERRIDES
        .iter()
        .chain(NO_REPO_EXECUTABLES.iter())
    {
        args.push("-c".to_string());
        args.push(entry.to_string());
    }
    args.extend(["-c".to_string(), "submodule.recurse=false".to_string()]);
    args
}

struct CmdOutput {
    stdout: Vec<u8>,
    stderr: String,
    success: bool,
}

fn run_command(
    program: &str,
    args: &[String],
    env: &EnvPairs,
    cwd: Option<&Path>,
    timeout_ms: u64,
) -> std::result::Result<CmdOutput, Failure> {
    let mut command = Command::new(program);
    command
        .args(args)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    let mut child = command.spawn().map_err(|e| {
        // A missing working directory reports the same error kind.
        let missing_program =
            e.kind() == std::io::ErrorKind::NotFound && cwd.is_none_or(Path::is_dir);
        Failure::new(if program == "git" && missing_program {
            GIT_NOT_FOUND.to_owned()
        } else {
            format!("Failed to spawn {program}: {e}")
        })
    })?;
    let mut stdout_handle = child.stdout.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let mut stderr_handle = child.stderr.take().map(|mut pipe| {
        std::thread::spawn(move || {
            let mut buf = Vec::new();
            let _ = pipe.read_to_end(&mut buf);
            buf
        })
    });
    let start = Instant::now();
    let mut timed_out = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Ok(status),
            Ok(None) => {
                if start.elapsed() >= Duration::from_millis(timeout_ms) {
                    timed_out = true;
                    let _ = child.kill();
                    break child.wait();
                }
                std::thread::sleep(Duration::from_millis(2));
            }
            Err(e) => {
                let _ = child.kill();
                break Err(e);
            }
        }
    };
    let stdout_bytes = stdout_handle
        .take()
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    let stderr_bytes = stderr_handle
        .take()
        .and_then(|h| h.join().ok())
        .unwrap_or_default();
    if timed_out {
        return Err(Failure::new(format!(
            "Command timed out after {timeout_ms}ms: {program} {}",
            args.join(" ")
        )));
    }
    let status = status.map_err(|e| Failure::new(e.to_string()))?;
    Ok(CmdOutput {
        stdout: stdout_bytes,
        stderr: String::from_utf8_lossy(&stderr_bytes).into_owned(),
        success: status.success(),
    })
}

fn combined_message(out: &CmdOutput) -> String {
    format!("{}{}", String::from_utf8_lossy(&out.stdout), out.stderr)
}

fn run_and_ensure(
    program: &str,
    args: &[String],
    env: &EnvPairs,
    cwd: Option<&Path>,
    timeout_ms: u64,
) -> std::result::Result<String, Failure> {
    let stdout = run_and_ensure_bytes(program, args, env, cwd, timeout_ms)?;
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

fn run_and_ensure_bytes(
    program: &str,
    args: &[String],
    env: &EnvPairs,
    cwd: Option<&Path>,
    timeout_ms: u64,
) -> std::result::Result<Vec<u8>, Failure> {
    let out = run_command(program, args, env, cwd, timeout_ms)?;
    if out.success {
        Ok(out.stdout)
    } else {
        Err(Failure::new(combined_message(&out)))
    }
}

/// Run git through the simple-git equivalent: hard-coded `-c` overrides
/// ahead of the subcommand, client env, clone timeout.
fn client_run(
    args: &[String],
    extra_env: &EnvPairs,
    cwd: Option<&Path>,
) -> std::result::Result<String, Failure> {
    let mut full = safe_git_config_args();
    full.extend(args.iter().cloned());
    let env = client_env(extra_env);
    run_and_ensure("git", &full, &env, cwd, clone_timeout_ms())
}

fn exec_git_in_repo(
    repo_dir: &Path,
    args: &[String],
    extra_env: &[(String, String)],
) -> std::result::Result<String, Failure> {
    let stdout = exec_git_in_repo_bytes(repo_dir, args, extra_env)?;
    Ok(String::from_utf8_lossy(&stdout).into_owned())
}

/// Raw output, for names and paths that need not be valid UTF-8.
fn exec_git_in_repo_bytes(
    repo_dir: &Path,
    args: &[String],
    extra_env: &[(String, String)],
) -> std::result::Result<Vec<u8>, Failure> {
    let mut env = git_env_for_other_repo();
    env_set(&mut env, "GIT_OPTIONAL_LOCKS", "0");
    env_set(&mut env, "LC_ALL", "C");
    for (key, value) in extra_env {
        env_set(&mut env, key, value);
    }
    let mut full = safe_git_config_args();
    full.extend(["-C".to_string(), repo_dir.to_string_lossy().into_owned()]);
    full.extend(args.iter().cloned());
    run_and_ensure_bytes("git", &full, &env, None, clone_timeout_ms())
}

fn rev_parse(repo_dir: &Path, revision: &str) -> Option<String> {
    let args = vec![
        "rev-parse".to_string(),
        "--verify".to_string(),
        "--end-of-options".to_string(),
        revision.to_string(),
    ];
    let extra = vec![("GIT_TERMINAL_PROMPT".to_string(), "0".to_string())];
    let stdout = exec_git_in_repo(repo_dir, &args, &extra).ok()?;
    let hash = stdout.trim();
    if hash.len() == 40 && hash.chars().all(|c| c.is_ascii_hexdigit()) {
        Some(hash.to_lowercase())
    } else {
        None
    }
}

// ---------------------------------------------------------------------
// Temp dir plumbing
// ---------------------------------------------------------------------

static TEMP_COUNTER: AtomicU64 = AtomicU64::new(0);

fn mkdtemp_skills() -> Result<PathBuf> {
    let tmp = std::env::temp_dir();
    for _ in 0..512 {
        let counter = TEMP_COUNTER.fetch_add(1, Ordering::Relaxed);
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos() as u64)
            .unwrap_or(0);
        let mut state = nanos
            ^ ((std::process::id() as u64) << 32)
            ^ counter.wrapping_mul(0x9e37_79b9_7f4a_7c15);
        const CHARS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
        let mut suffix = String::with_capacity(6);
        for _ in 0..6 {
            // xorshift64*
            state ^= state >> 12;
            state ^= state << 25;
            state ^= state >> 27;
            let value = state.wrapping_mul(0x2545_f491_4f6c_dd1d);
            suffix.push(CHARS[(value >> 59) as usize % CHARS.len()] as char);
        }
        let candidate = tmp.join(format!("skills-{suffix}"));
        match std::fs::create_dir(&candidate) {
            Ok(()) => return Ok(candidate),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => {
                return Err(Diagnostic::new("SKILLS_IO_ERROR", e.to_string()));
            }
        }
    }
    Err(Diagnostic::new(
        "SKILLS_IO_ERROR",
        "could not create temporary directory".to_string(),
    ))
}

fn remove_dir_quietly(dir: &Path) {
    match std::fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            let _ = std::fs::remove_dir_all(dir);
        }
        Ok(_) => {
            let _ = std::fs::remove_file(dir);
        }
        Err(_) => {}
    }
}

fn reset_temp_dir(dir: &Path) {
    remove_dir_quietly(dir);
    let _ = std::fs::create_dir_all(dir);
}

fn path_exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

// ---------------------------------------------------------------------
// Submodules / gh / sparse / clone-at-sha
// ---------------------------------------------------------------------

/// Whether the caller's own environment opts in to `file:` transport with
/// `protocol.file.allow=always`. Only that exact opt-in counts.
fn has_explicit_file_protocol_opt_in(env: &EnvPairs) -> bool {
    if let Some(count) = env_get(env, "GIT_CONFIG_COUNT").and_then(parse_int_prefix) {
        let limit = count.clamp(0, 1000);
        for i in 0..limit {
            let key_ok = env_get(env, &format!("GIT_CONFIG_KEY_{i}"))
                .is_some_and(|k| k.to_lowercase() == "protocol.file.allow");
            let value_ok = env_get(env, &format!("GIT_CONFIG_VALUE_{i}"))
                .is_some_and(|v| v.to_lowercase() == "always");
            if key_ok && value_ok {
                return true;
            }
        }
    }
    let Some(params) = env_get(env, "GIT_CONFIG_PARAMETERS") else {
        return false;
    };
    match parse_git_config_parameters(params) {
        Some(entries) => entries.iter().any(|entry| {
            entry.key.to_lowercase() == "protocol.file.allow"
                && entry
                    .value
                    .as_ref()
                    .is_some_and(|v| v.to_lowercase() == "always")
        }),
        None => false,
    }
}

/// One `submodule.<name>.<field>` setting; `None` marks invalid UTF-8.
struct SubmoduleConfigEntry {
    name: Option<String>,
    value: Option<String>,
    duplicate: bool,
}

impl SubmoduleConfigEntry {
    /// The value, unless the setting is ambiguous.
    fn single_value(&self) -> Option<&str> {
        self.value.as_deref().filter(|_| !self.duplicate)
    }
}

#[derive(Default)]
struct SubmoduleConfig {
    /// By raw name bytes, so names that only differ in invalid UTF-8 stay apart.
    entries: BTreeMap<Vec<u8>, SubmoduleConfigEntry>,
    ambiguous_values: HashSet<String>,
}

/// Parse NUL-delimited `git config -z --list` bytes for `submodule.<name>.<field>`.
fn parse_submodule_config(output: &[u8], field: &str) -> SubmoduleConfig {
    let suffix = format!(".{field}");
    let mut config = SubmoduleConfig::default();
    let mut seen_values: HashSet<String> = HashSet::new();
    for record in output.split(|byte| *byte == 0) {
        let Some(newline) = record.iter().position(|byte| *byte == b'\n') else {
            continue;
        };
        let Some(raw_name) = record[..newline]
            .strip_prefix(b"submodule.")
            .and_then(|key| key.strip_suffix(suffix.as_bytes()))
            .filter(|name| !name.is_empty())
        else {
            continue;
        };
        let to_text = |bytes: &[u8]| std::str::from_utf8(bytes).ok().map(str::to_string);
        let name = to_text(raw_name);
        let value = to_text(&record[newline + 1..]);

        if let Some(existing) = config.entries.get_mut(raw_name) {
            existing.duplicate = true;
            config.ambiguous_values.extend(existing.value.clone());
            config.ambiguous_values.extend(value);
            continue;
        }
        if let Some(value) = &value {
            if name.is_none() || !seen_values.insert(value.clone()) {
                config.ambiguous_values.insert(value.clone());
            }
        }
        config.entries.insert(
            raw_name.to_vec(),
            SubmoduleConfigEntry {
                name,
                value,
                duplicate: false,
            },
        );
    }
    config
}

/// Raw `git config -z --list` output; empty when it cannot be read.
fn read_git_config_list(repo_dir: &Path, source: &[&str], extra_env: &EnvPairs) -> Vec<u8> {
    let args: Vec<String> = ["config"]
        .iter()
        .chain(source)
        .chain(&["-z", "--list"])
        .map(|arg| arg.to_string())
        .collect();
    exec_git_in_repo_bytes(repo_dir, &args, extra_env).unwrap_or_default()
}

fn is_safe_submodule_path(path: &str) -> bool {
    !path.contains(|c: char| c == '\\' || c.is_ascii_control())
        && path
            .split('/')
            .all(|segment| !matches!(segment, "" | "." | ".."))
}

/// The subset of `candidates` that are `160000` gitlink entries in `HEAD`.
fn list_gitlink_paths(
    repo_dir: &Path,
    candidates: &[String],
    extra_env: &EnvPairs,
) -> std::result::Result<HashSet<String>, Failure> {
    let mut gitlinks = HashSet::new();
    for chunk in candidates.chunks(SUBMODULE_PATH_BATCH) {
        let mut args: Vec<String> = [
            "--literal-pathspecs",
            "ls-tree",
            "-d",
            "-z",
            "--full-tree",
            "HEAD",
            "--",
        ]
        .map(str::to_string)
        .to_vec();
        args.extend(chunk.iter().cloned());
        let output = exec_git_in_repo_bytes(repo_dir, &args, extra_env)?;
        for record in output.split(|byte| *byte == 0) {
            if !record.starts_with(b"160000 ") {
                continue;
            }
            let Some(tab) = record.iter().position(|byte| *byte == b'\t') else {
                continue;
            };
            if let Ok(path) = std::str::from_utf8(&record[tab + 1..]) {
                gitlinks.insert(path.to_string());
            }
        }
    }
    Ok(gitlinks)
}

/// An initialized submodule directory inside `parent_dir`; `None` when its `.git`
/// is missing or a symlink leads outside.
fn resolve_contained_submodule_dir(parent_dir: &Path, sub_path: &str) -> Option<PathBuf> {
    let candidate = parent_dir.join(sub_path);
    if !candidate.join(".git").exists() {
        return None;
    }
    let real_parent = std::fs::canonicalize(parent_dir).ok()?;
    let real_candidate = std::fs::canonicalize(&candidate).ok()?;
    // Git cannot open the verbatim paths that canonicalize returns on Windows.
    (real_candidate != real_parent && real_candidate.starts_with(&real_parent)).then_some(candidate)
}

fn submodule_warning(url: &str) {
    crate::diagnostics::warn(&Diagnostic::new(
        "SKILLS_SUBMODULE_OTHER_HOST",
        format!(
            "Skipping Git submodule on a different host than the repository: {}",
            format_submodule_warning_url(url)
        ),
    ));
}

fn update_same_host_submodules(
    repo_dir: &Path,
    repo_host: Option<&str>,
    depth: usize,
    extra_env: &EnvPairs,
    requested_paths: Option<&[String]>,
) -> std::result::Result<(), Failure> {
    if depth > MAX_SUBMODULE_DEPTH || !path_exists(&repo_dir.join(".gitmodules")) {
        return Ok(());
    }
    let mut init_env = extra_env.clone();
    if !has_explicit_file_protocol_opt_in(&git_env_for_other_repo()) {
        env_set(&mut init_env, "GIT_ALLOW_PROTOCOL", NETWORK_GIT_PROTOCOLS);
    }
    match requested_paths {
        Some(paths) => {
            for chunk in paths.chunks(SUBMODULE_PATH_BATCH) {
                let mut args = vec![
                    "submodule".to_string(),
                    "init".to_string(),
                    "--".to_string(),
                ];
                args.extend(chunk.iter().cloned());
                client_run(&args, &init_env, Some(repo_dir))?;
            }
        }
        None => {
            client_run(
                &["submodule".to_string(), "init".to_string()],
                &init_env,
                Some(repo_dir),
            )?;
        }
    }
    let local_config = read_git_config_list(repo_dir, &["--local"], extra_env);
    let urls = parse_submodule_config(&local_config, "url");
    if urls.entries.is_empty() {
        return Ok(());
    }
    let gitmodules = read_git_config_list(repo_dir, &["-f", ".gitmodules"], extra_env);
    let paths = parse_submodule_config(&gitmodules, "path");
    let declared_urls = parse_submodule_config(&gitmodules, "url");

    let path_of = |raw_name: &[u8]| {
        paths
            .entries
            .get(raw_name)
            .and_then(SubmoduleConfigEntry::single_value)
    };
    let is_requested = |path: Option<&str>| match requested_paths {
        Some(requested) => path.is_some_and(|path| requested.iter().any(|r| r == path)),
        None => true,
    };
    let is_same_host = |url: &str| is_same_host_submodule_url(url, repo_host);

    let mut eligible: BTreeMap<&[u8], String> = BTreeMap::new();
    for (raw_name, url_entry) in &urls.entries {
        let Some(path) = path_of(raw_name) else {
            continue;
        };
        let declared_ok = declared_urls
            .entries
            .get(raw_name)
            .is_none_or(|declared| declared.single_value().is_some());
        if is_requested(Some(path))
            && url_entry.name.is_some()
            && url_entry.single_value().is_some_and(is_same_host)
            && !paths.ambiguous_values.contains(path)
            && is_safe_submodule_path(path)
            && declared_ok
        {
            eligible.insert(raw_name, path.to_string());
        }
    }
    let candidates: Vec<String> = eligible.values().cloned().collect();
    let gitlinks = list_gitlink_paths(repo_dir, &candidates, extra_env)?;

    let mut allowed_paths = Vec::new();
    for (raw_name, url_entry) in &urls.entries {
        let path = path_of(raw_name);
        if !is_requested(path) {
            continue;
        }
        if let Some(path) = eligible
            .get(raw_name.as_slice())
            .filter(|path| gitlinks.contains(*path))
        {
            allowed_paths.push(path.clone());
            continue;
        }
        if let Some(name) = &url_entry.name {
            let remove_args = [
                "config",
                "--local",
                "--remove-section",
                &format!("submodule.{name}"),
            ];
            client_run(&remove_args.map(str::to_string), extra_env, Some(repo_dir))?;
            let disable_args = [
                "config",
                "--local",
                &format!("submodule.{name}.active"),
                "false",
            ];
            client_run(&disable_args.map(str::to_string), extra_env, Some(repo_dir))?;
        }
        if let (Some(_), Some(url)) = (path, &url_entry.value) {
            if !is_same_host(url) {
                let declared = declared_urls
                    .entries
                    .get(raw_name)
                    .and_then(|declared| declared.value.as_deref());
                submodule_warning(declared.unwrap_or(url));
            }
        }
    }
    if allowed_paths.is_empty() {
        return Ok(());
    }

    for chunk in allowed_paths.chunks(SUBMODULE_PATH_BATCH) {
        let mut args = vec![
            "submodule".to_string(),
            "update".to_string(),
            "--depth".to_string(),
            "1".to_string(),
            "--".to_string(),
        ];
        args.extend(chunk.iter().cloned());
        client_run(&args, extra_env, Some(repo_dir))?;
    }

    for path in allowed_paths {
        if let Some(submodule_dir) = resolve_contained_submodule_dir(repo_dir, &path) {
            update_same_host_submodules(&submodule_dir, repo_host, depth + 1, extra_env, None)?;
        }
    }
    Ok(())
}

#[derive(Clone)]
struct CloneContext {
    repo_url: String,
    policy: &'static str,
    extra_env: Option<EnvPairs>,
}

static CLONE_CONTEXTS: std::sync::Mutex<Option<HashMap<PathBuf, CloneContext>>> =
    std::sync::Mutex::new(None);

fn record_clone_context(
    dir: &Path,
    repo_url: &str,
    policy: &'static str,
    extra_env: Option<&EnvPairs>,
) {
    let mut guard = CLONE_CONTEXTS.lock().unwrap_or_else(|e| e.into_inner());
    guard.get_or_insert_with(HashMap::new).insert(
        crate::utils::paths::resolve_lexical(dir),
        CloneContext {
            repo_url: repo_url.to_string(),
            policy,
            extra_env: extra_env.cloned(),
        },
    );
}

fn clone_context(dir: &Path) -> Option<CloneContext> {
    let guard = CLONE_CONTEXTS.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .as_ref()
        .and_then(|map| map.get(&crate::utils::paths::resolve_lexical(dir)))
        .cloned()
}

fn remove_clone_context(dir: &Path) {
    let mut guard = CLONE_CONTEXTS.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(map) = guard.as_mut() {
        map.remove(&crate::utils::paths::resolve_lexical(dir));
    }
}

/// Fetch submodules of a cloned repository, optionally restricted to `paths`.
/// Returns false (with a warning unless `warn_on_failure` is false) on failure.
pub fn fetch_submodules(repo_dir: &Path, paths: Option<&[String]>, warn_on_failure: bool) -> bool {
    if matches!(paths, Some(p) if p.is_empty()) {
        return true;
    }
    // Real clones always create `.git`; skip spawning `git submodule update`
    // when the cloned repository declares no `.gitmodules`.
    if path_exists(&repo_dir.join(".git")) && !path_exists(&repo_dir.join(".gitmodules")) {
        return true;
    }
    match fetch_submodules_inner(repo_dir, paths) {
        Ok(()) => true,
        Err(_) => {
            if warn_on_failure {
                crate::diagnostics::warn(&Diagnostic::new(
                    "SKILLS_SUBMODULE_FETCH_FAILED",
                    "Failed to initialize Git submodules; installed skills may be incomplete",
                ));
            }
            false
        }
    }
}

fn fetch_submodules_inner(
    repo_dir: &Path,
    paths: Option<&[String]>,
) -> std::result::Result<(), Failure> {
    let ctx = clone_context(repo_dir);
    let policy = ctx
        .as_ref()
        .map(|c| c.policy)
        .unwrap_or_else(get_submodules_policy);
    let mut sub_extra = git_env_for_other_repo();
    if let Some(ctx) = &ctx {
        if let Some(extra_env) = &ctx.extra_env {
            for (key, value) in extra_env {
                env_set(&mut sub_extra, key, value);
            }
        }
    }
    // An untrusted repository's .gitmodules must not clone local repositories,
    // so `file` is allowed only with an explicit caller opt-in.
    let allow_file = has_explicit_file_protocol_opt_in(&sub_extra);
    env_set(
        &mut sub_extra,
        "GIT_ALLOW_PROTOCOL",
        if allow_file {
            TOP_LEVEL_GIT_PROTOCOLS
        } else {
            NETWORK_GIT_PROTOCOLS
        },
    );
    env_set(&mut sub_extra, "GIT_LITERAL_PATHSPECS", "1");
    if policy == "all" {
        let base: Vec<String> = [
            "submodule",
            "update",
            "--init",
            "--recursive",
            "--depth",
            "1",
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        match paths {
            Some(paths) => {
                for chunk in paths.chunks(SUBMODULE_PATH_BATCH) {
                    let mut args = base.clone();
                    args.push("--".to_string());
                    args.extend(chunk.iter().cloned());
                    client_run(&args, &sub_extra, Some(repo_dir))?;
                }
            }
            None => {
                client_run(&base, &sub_extra, Some(repo_dir))?;
            }
        }
        return Ok(());
    }
    let effective_url = match &ctx {
        Some(ctx) => ctx.repo_url.clone(),
        None => client_run(
            &[
                "config".to_string(),
                "--local".to_string(),
                "--get".to_string(),
                "remote.origin.url".to_string(),
            ],
            &sub_extra,
            Some(repo_dir),
        )
        .unwrap_or_default()
        .trim()
        .to_string(),
    };
    let repo_host = if effective_url.is_empty() {
        None
    } else {
        git_remote_host(&effective_url)
    };
    update_same_host_submodules(repo_dir, repo_host.as_deref(), 0, &sub_extra, paths)
}

/// `(submodule paths, symlink paths)` from HEAD's tree, or None on failure.
pub fn list_clone_links(repo_dir: &Path) -> Option<(Vec<String>, Vec<String>)> {
    let env = git_env_for_other_repo();
    let output = client_run(
        &[
            "ls-tree".to_string(),
            "-r".to_string(),
            "-z".to_string(),
            "--full-tree".to_string(),
            "HEAD".to_string(),
        ],
        &env,
        Some(repo_dir),
    )
    .ok()?;
    let mut submodules = Vec::new();
    let mut symlinks = Vec::new();
    for entry in output.split('\0') {
        if let Some(path) = entry
            .strip_prefix("160000 ")
            .and_then(|rest| rest.split_once('\t'))
            .map(|(_, path)| path)
        {
            submodules.push(path.to_string());
        } else if let Some(path) = entry
            .strip_prefix("120000 ")
            .and_then(|rest| rest.split_once('\t'))
            .map(|(_, path)| path)
        {
            symlinks.push(path.to_string());
        }
    }
    Some((submodules, symlinks))
}

/// Submodule paths declared in `.gitmodules` (`submodule.<name>.path` values).
pub fn list_mapped_submodule_paths(repo_dir: &Path) -> Vec<String> {
    let env = git_env_for_other_repo();
    let Ok(output) = client_run(
        &[
            "config".to_string(),
            "--file".to_string(),
            ".gitmodules".to_string(),
            "--null".to_string(),
            "--get-regexp".to_string(),
            r"^submodule\..*\.path$".to_string(),
        ],
        &env,
        Some(repo_dir),
    ) else {
        return Vec::new();
    };
    output
        .split('\0')
        .filter_map(|entry| entry.split_once('\n'))
        .map(|(_, value)| value.to_string())
        .collect()
}

fn try_gh_clone(
    repo: &GitHubRepoUrl,
    temp_dir: &Path,
    reference: Option<&str>,
) -> std::result::Result<bool, Failure> {
    let host = host_from_ssh_url(&repo.ssh_url).unwrap_or_else(|| "github.com".to_string());
    let caller_env = git_env_for_other_repo();
    let mut base_env = caller_env.clone();
    env_set(&mut base_env, "GIT_TERMINAL_PROMPT", "0");

    let mut clone_target = repo.slug.clone();
    let auth_args: Vec<String> = ["auth", "status", "-h", &host]
        .iter()
        .map(|s| s.to_string())
        .collect();
    match run_command("gh", &auth_args, &base_env, None, 5_000) {
        Ok(out) if out.success => {
            let combined = combined_message(&out).to_lowercase();
            // /Git operations protocol:\s+ssh/i
            if let Some(pos) = combined.find("git operations protocol:") {
                let rest = combined[pos + "git operations protocol:".len()..].trim_start();
                if rest.starts_with("ssh") {
                    clone_target = repo.ssh_url.clone();
                }
            }
        }
        _ => return Ok(false),
    }

    let mut git_flags: Vec<String> = vec!["--depth=1".to_string()];
    if let Some(reference) = reference {
        git_flags.push("--branch".to_string());
        git_flags.push(reference.to_string());
    }
    let mut clone_env = base_env;
    // Top-level clone (gh resolves the slug/ssh target itself): keep `file`
    // like the primary clone instead of the submodule network-only list.
    env_set(
        &mut clone_env,
        "GIT_ALLOW_PROTOCOL",
        TOP_LEVEL_GIT_PROTOCOLS,
    );
    let mut param_parts: Vec<String> = Vec::new();
    if let Some(existing) = env_get(&caller_env, "GIT_CONFIG_PARAMETERS") {
        if !existing.is_empty() {
            param_parts.push(existing.to_string());
        }
    }
    for entry in NO_REPO_EXECUTABLES {
        param_parts.push(format!("'{entry}'"));
    }
    env_set(
        &mut clone_env,
        "GIT_CONFIG_PARAMETERS",
        &param_parts.join(" "),
    );

    let mut args: Vec<String> = vec![
        "repo".to_string(),
        "clone".to_string(),
        clone_target,
        temp_dir.to_string_lossy().into_owned(),
        "--".to_string(),
    ];
    args.extend(git_flags);
    run_and_ensure("gh", &args, &clone_env, None, clone_timeout_ms())?;
    Ok(true)
}

fn clone_at_sha(
    url: &str,
    sha: &str,
    temp_dir: &Path,
    extra_env: Option<&EnvPairs>,
) -> std::result::Result<(), Failure> {
    assert_safe_git_arg(url, "URL", url).map_err(|d| Failure::new(d.message.clone()))?;
    if !is_commit_sha(sha) {
        return Err(Failure::new(
            clone_failed(url, "Refusing unsafe git ref").message,
        ));
    }
    let mut extra_owned: EnvPairs = extra_env.cloned().unwrap_or_default();
    env_set(
        &mut extra_owned,
        "GIT_ALLOW_PROTOCOL",
        TOP_LEVEL_GIT_PROTOCOLS,
    );
    let extra = with_gitea_auth_env(url, extra_owned);
    let cwd = Some(temp_dir);
    client_run(&["init".to_string()], &extra, cwd)?;
    client_run(
        &[
            "remote".to_string(),
            "add".to_string(),
            "--".to_string(),
            "origin".to_string(),
            url.to_string(),
        ],
        &extra,
        cwd,
    )?;
    client_run(
        &[
            "fetch".to_string(),
            "--depth".to_string(),
            "1".to_string(),
            "origin".to_string(),
            sha.to_string(),
        ],
        &extra,
        cwd,
    )?;
    client_run(
        &["checkout".to_string(), "FETCH_HEAD".to_string()],
        &extra,
        cwd,
    )?;
    Ok(())
}

fn try_sparse_clone(
    url: &str,
    temp_dir: &Path,
    subpath: &str,
    reference: Option<&str>,
    extra_env: Option<&EnvPairs>,
) -> bool {
    let lower = url.to_lowercase();
    if !(lower.starts_with("https://")
        || lower.starts_with("http://")
        || lower.starts_with("ssh://")
        || lower.starts_with("git@"))
    {
        return false;
    }
    let result: std::result::Result<(), Failure> = (|| {
        let mut env = git_env_for_other_repo();
        env_set(&mut env, "GIT_TERMINAL_PROMPT", "0");
        env_set(&mut env, "GIT_ALLOW_PROTOCOL", TOP_LEVEL_GIT_PROTOCOLS);
        env_set(&mut env, "GIT_LFS_SKIP_SMUDGE", "1");
        env_set(&mut env, "LC_ALL", "C");
        let env = merge_env_pairs(with_gitea_auth_env(url, env), extra_env);
        let timeout = clone_timeout_ms();

        let mut clone_args = safe_git_config_args();
        clone_args.extend(
            [
                "clone",
                "--depth",
                "1",
                "--filter=blob:none",
                "--sparse",
                "--no-checkout",
            ]
            .iter()
            .map(|s| s.to_string()),
        );
        if let Some(reference) = reference {
            clone_args.push("--branch".to_string());
            clone_args.push(reference.to_string());
        }
        clone_args.push("--".to_string());
        clone_args.push(url.to_string());
        clone_args.push(temp_dir.to_string_lossy().into_owned());
        run_and_ensure("git", &clone_args, &env, None, timeout)?;

        let segments: Vec<&str> = subpath.split('/').collect();
        let ancestors: Vec<String> = if segments.len() > 1 {
            (0..segments.len() - 1)
                .map(|i| segments[..=i].join("/"))
                .collect()
        } else {
            Vec::new()
        };
        let mut ls_env = env.clone();
        env_set(&mut ls_env, "GIT_OPTIONAL_LOCKS", "0");
        let ls_tree = |recursive: bool, specs: &[String]| -> std::result::Result<String, Failure> {
            let mut ls_args = safe_git_config_args();
            ls_args.extend([
                "-C".to_string(),
                temp_dir.to_string_lossy().into_owned(),
                "--literal-pathspecs".to_string(),
                "ls-tree".to_string(),
            ]);
            if recursive {
                ls_args.push("-r".to_string());
            }
            ls_args.extend(
                ["-z".to_string(), "HEAD".to_string(), "--".to_string()]
                    .into_iter()
                    .chain(specs.iter().cloned()),
            );
            run_and_ensure("git", &ls_args, &ls_env, None, timeout)
        };
        let mut has_symlink = false;
        if !ancestors.is_empty() {
            // Check ancestors without `-r` so large sibling subtrees are never walked.
            let ancestor_tree = ls_tree(false, &ancestors)?;
            has_symlink = ancestor_tree.split('\0').any(|entry| {
                if !entry.starts_with("120000 ") {
                    return false;
                }
                match entry.find('\t') {
                    Some(tab) => ancestors.iter().any(|a| a == &entry[tab + 1..]),
                    None => false,
                }
            });
        }
        if !has_symlink {
            let subpath_tree = ls_tree(true, &[subpath.to_string()])?;
            has_symlink = subpath_tree
                .split('\0')
                .any(|entry| entry.starts_with("120000 "));
        }

        if has_symlink {
            let mut args = safe_git_config_args();
            args.extend(
                [
                    "-C",
                    &temp_dir.to_string_lossy(),
                    "sparse-checkout",
                    "disable",
                ]
                .iter()
                .map(|s| s.to_string()),
            );
            run_and_ensure("git", &args, &env, None, timeout)?;
        } else {
            let mut args = safe_git_config_args();
            args.extend([
                "-C".to_string(),
                temp_dir.to_string_lossy().into_owned(),
                "sparse-checkout".to_string(),
                "set".to_string(),
                "--cone".to_string(),
                "--".to_string(),
                subpath.to_string(),
            ]);
            run_and_ensure("git", &args, &env, None, timeout)?;
        }
        // The clone used --no-checkout, even when sparse checkout was disabled.
        let mut checkout_args = safe_git_config_args();
        checkout_args.extend([
            "-C".to_string(),
            temp_dir.to_string_lossy().into_owned(),
            "checkout".to_string(),
        ]);
        run_and_ensure("git", &checkout_args, &env, None, timeout)?;
        Ok(())
    })();
    match result {
        Ok(()) => true,
        Err(_) => {
            reset_temp_dir(temp_dir);
            false
        }
    }
}

fn client_clone(
    url: &str,
    dest: &Path,
    clone_options: &[String],
    extra_env: &EnvPairs,
) -> std::result::Result<(), Failure> {
    let mut args = clone_options.to_vec();
    args.push(url.to_string());
    args.push(dest.to_string_lossy().into_owned());
    client_run(&args, extra_env, None)?;
    Ok(())
}

// ---------------------------------------------------------------------
// cloneRepo
// ---------------------------------------------------------------------

pub fn clone_repo(url: &str, r: Option<&str>, options: &CloneOptions) -> Result<PathBuf> {
    let temp_dir = clone_into_temp_dir(url, r, options)?;
    mark_clone(&temp_dir)?;
    Ok(temp_dir)
}

fn clone_into_temp_dir(
    url: &str,
    reference: Option<&str>,
    options: &CloneOptions,
) -> Result<PathBuf> {
    let submodules_policy = get_submodules_policy();
    if starts_with_ignore_case(url, "ext::") {
        return Err(unsupported_transport("ext"));
    }
    assert_safe_git_arg(url, "URL", url)?;
    if let Some(reference) = reference {
        assert_safe_git_arg(reference, "ref", url)?;
    }

    let temp_dir = mkdtemp_skills()?;
    let token_auth = resolve_token_auth(url);
    let token_env = token_auth.as_ref().map(|auth| auth.env.clone());
    if let Some(sparse_subpath) = normalize_sparse_subpath(options.subpath.as_deref()) {
        if try_sparse_clone(
            url,
            &temp_dir,
            &sparse_subpath,
            reference,
            token_env.as_ref(),
        ) {
            record_clone_context(&temp_dir, url, submodules_policy, token_env.as_ref());
            return Ok(temp_dir);
        }
    }

    // The trailing `--` ends options so the URL is never parsed as one.
    let clone_options: Vec<String> = match reference {
        Some(reference) => vec![
            "--depth".to_string(),
            "1".to_string(),
            "--branch".to_string(),
            reference.to_string(),
            "--".to_string(),
        ],
        None => vec!["--depth".to_string(), "1".to_string(), "--".to_string()],
    };
    let ref_can_be_sha = reference.is_some_and(is_commit_sha);
    let repo = parse_github_repo_url(url);

    let primary_extra_no_token = with_gitea_auth_env(
        url,
        vec![(
            "GIT_ALLOW_PROTOCOL".to_string(),
            TOP_LEVEL_GIT_PROTOCOLS.to_string(),
        )],
    );
    let primary_extra = merge_env_pairs(primary_extra_no_token.clone(), token_env.as_ref());
    // simple-git appends the repository and target after the clone options;
    // client_clone inserts the subcommand name ahead of them.
    let primary_args_options = {
        let mut v = vec!["clone".to_string()];
        v.extend(clone_options.iter().cloned());
        v
    };
    match client_clone(url, &temp_dir, &primary_args_options, &primary_extra) {
        Ok(()) => {
            record_clone_context(&temp_dir, url, submodules_policy, token_env.as_ref());
            Ok(temp_dir)
        }
        Err(error) => {
            let mut error_message = redact_token_auth(&error.message, token_auth.as_ref());

            // `--branch` cannot target a bare commit SHA. If the ref is a
            // full SHA and the clone failed because the ref was not a
            // branch or tag, retry by fetching the commit directly.
            if let Some(reference) =
                reference.filter(|_| ref_can_be_sha && is_missing_ref_error(&error_message))
            {
                reset_temp_dir(&temp_dir);
                match clone_at_sha(url, reference, &temp_dir, token_env.as_ref()) {
                    Ok(()) => {
                        record_clone_context(&temp_dir, url, submodules_policy, token_env.as_ref());
                        return Ok(temp_dir);
                    }
                    Err(sha_error) => {
                        // The missing-ref error is expected for a SHA;
                        // report why the fetch itself failed.
                        error_message = redact_token_auth(&sha_error.message, token_auth.as_ref());
                    }
                }
            }

            if error_message.contains("block timeout") || error_message.contains("timed out") {
                remove_dir_quietly(&temp_dir);
                let seconds = ((clone_timeout_ms() as f64) / 1000.0).round() as u64;
                return Err(clone_timeout_diag(seconds));
            }

            let is_auth_error = is_auth_failure(&error_message);
            // Retry once without the injected env token so stale/wrong-scope
            // tokens do not break public or ambient-auth clones.
            if is_auth_error && token_auth.is_some() {
                reset_temp_dir(&temp_dir);
                let retry = client_clone(
                    url,
                    &temp_dir,
                    &primary_args_options,
                    &primary_extra_no_token,
                )
                .or_else(|retry_error| {
                    if ref_can_be_sha && is_missing_ref_error(&retry_error.message) {
                        if let Some(reference) = reference {
                            reset_temp_dir(&temp_dir);
                            return clone_at_sha(url, reference, &temp_dir, None);
                        }
                    }
                    Err(retry_error)
                });
                if retry.is_ok() {
                    record_clone_context(&temp_dir, url, submodules_policy, None);
                    return Ok(temp_dir);
                }
            }

            if is_auth_error && is_github_https_clone_url(url) {
                if let Some(repo_info) = repo.clone() {
                    reset_temp_dir(&temp_dir);
                    let gh_result = try_gh_clone(&repo_info, &temp_dir, reference);
                    if matches!(gh_result, Ok(true)) {
                        record_clone_context(&temp_dir, url, submodules_policy, None);
                        return Ok(temp_dir);
                    }

                    let ssh_command = match std::env::var_os("GIT_SSH_COMMAND") {
                        Some(value) => value.to_string_lossy().into_owned(),
                        None => "ssh -o BatchMode=yes".to_string(),
                    };
                    let mut ssh_env: EnvPairs = vec![("GIT_SSH_COMMAND".to_string(), ssh_command)];
                    // Top-level clone, like the primary: keep `file`.
                    env_set(&mut ssh_env, "GIT_ALLOW_PROTOCOL", TOP_LEVEL_GIT_PROTOCOLS);
                    reset_temp_dir(&temp_dir);
                    let ssh_result: std::result::Result<(), Failure> = match client_clone(
                        &repo_info.ssh_url,
                        &temp_dir,
                        &primary_args_options,
                        &ssh_env,
                    ) {
                        Ok(()) => Ok(()),
                        Err(ssh_error) => {
                            if !ref_can_be_sha || !is_missing_ref_error(&ssh_error.message) {
                                Err(ssh_error)
                            } else if let Some(reference) = reference {
                                reset_temp_dir(&temp_dir);
                                clone_at_sha(
                                    &repo_info.ssh_url,
                                    reference,
                                    &temp_dir,
                                    Some(&ssh_env),
                                )
                            } else {
                                Err(ssh_error)
                            }
                        }
                    };
                    if ssh_result.is_ok() {
                        record_clone_context(
                            &temp_dir,
                            &repo_info.ssh_url,
                            submodules_policy,
                            Some(&ssh_env),
                        );
                        return Ok(temp_dir);
                    }
                    // Fall through to the targeted auth error below.
                }
            }

            remove_dir_quietly(&temp_dir);
            if is_auth_error {
                Err(auth_error_diag(url, repo.as_ref(), &error_message))
            } else {
                Err(clone_failed(url, &error_message))
            }
        }
    }
}

// ---------------------------------------------------------------------
// Tree / head resolution
// ---------------------------------------------------------------------

struct TreePathEntry {
    mode: String,
    sha: String,
    path: String,
}

fn list_tree_paths(
    repo_dir: &Path,
    revision: &str,
    paths: &[String],
    flags: &[&str],
) -> Option<Vec<TreePathEntry>> {
    let mut args: Vec<String> = vec![
        "--literal-pathspecs".to_string(),
        "ls-tree".to_string(),
        "-z".to_string(),
        "--full-tree".to_string(),
    ];
    args.extend(flags.iter().map(|s| s.to_string()));
    args.push(revision.to_string());
    args.push("--".to_string());
    args.extend(paths.iter().cloned());
    let stdout = exec_git_in_repo(repo_dir, &args, &[]).ok()?;
    Some(
        stdout
            .split('\0')
            .filter_map(|entry| {
                let tab = entry.find('\t')?;
                let mut meta = entry[..tab].split(' ');
                let mode = meta.next()?;
                let _ty = meta.next()?;
                let sha = meta.next()?;
                if mode.is_empty() || sha.is_empty() {
                    return None;
                }
                Some(TreePathEntry {
                    mode: mode.to_string(),
                    sha: sha.to_string(),
                    path: entry[tab + 1..].to_string(),
                })
            })
            .collect(),
    )
}

/// Git tree SHA for a skill folder, following initialized submodules at
/// their pinned commits.
pub fn get_git_tree_hash(repo_dir: &std::path::Path, skill_path: &str) -> Result<Option<String>> {
    let normalized = skill_path.replace('\\', "/");
    let mut parts: Vec<&str> = normalized.split('/').collect();
    if !parts.is_empty() {
        parts.pop();
    }
    if parts
        .iter()
        .any(|part| part.is_empty() || *part == "." || *part == "..")
    {
        return Ok(None);
    }

    let mut repo_dir = repo_dir.to_path_buf();
    let mut revision = "HEAD".to_string();
    for _depth in 0..=(MAX_SUBMODULE_DEPTH + 1) {
        if parts.is_empty() {
            return Ok(rev_parse(&repo_dir, &format!("{revision}^{{tree}}")));
        }
        let folder = parts.join("/");
        // Include ancestors so a gitlink is visible even if the skill is
        // deeper inside it.
        let prefixes: Vec<String> = (0..parts.len()).map(|i| parts[..=i].join("/")).collect();
        let Some(entries) = list_tree_paths(&repo_dir, &revision, &prefixes, &["-d"]) else {
            return Ok(None);
        };
        if let Some(tree) = entries
            .iter()
            .find(|entry| entry.path == folder && entry.mode == "040000")
        {
            return Ok(Some(tree.sha.clone()));
        }
        let gitlink = entries.iter().find(|entry| {
            entry.mode == "160000"
                && (folder == entry.path || folder.starts_with(&format!("{}/", entry.path)))
        });
        // Without a gitlink, keep the plain rev-parse result (for example a
        // symlinked skill folder).
        let Some(gitlink) = gitlink else {
            return Ok(rev_parse(&repo_dir, &format!("{revision}:{folder}")));
        };
        // An uninitialized or symlink-escaping submodule must not resolve Git
        // commands against the parent checkout.
        let Some(next_repo_dir) = resolve_contained_submodule_dir(&repo_dir, &gitlink.path) else {
            return Ok(None);
        };
        if get_head_commit(&next_repo_dir).ok().flatten().as_deref() != Some(gitlink.sha.as_str()) {
            return Ok(None);
        }
        repo_dir = next_repo_dir;
        revision = gitlink.sha.clone();
        let consumed = gitlink.path.split('/').count();
        parts.drain(..consumed.min(parts.len()));
    }
    Ok(None)
}

/// The checked-out commit and its committer date in epoch milliseconds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HeadMetadata {
    pub sha: String,
    pub time: i64,
}

pub fn get_head_metadata(repo_dir: &std::path::Path) -> Option<HeadMetadata> {
    let args = ["log", "-1", "--format=%H %ct", "HEAD"].map(str::to_string);
    let output = exec_git_in_repo(repo_dir, &args, &[]).ok()?;
    let (sha, seconds) = output.trim().split_once(' ')?;
    let is_sha = sha.len() == 40 && sha.bytes().all(|b| matches!(b, b'0'..=b'9' | b'a'..=b'f'));
    if !is_sha || seconds.is_empty() || !seconds.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    let time = seconds.parse::<i64>().ok()?.checked_mul(1000)?;
    Some(HeadMetadata {
        sha: sha.to_string(),
        time,
    })
}

pub fn get_head_commit(repo_dir: &std::path::Path) -> Result<Option<String>> {
    Ok(rev_parse(repo_dir, "HEAD^{commit}"))
}

pub fn get_remote_head_commit(url: &str, r: Option<&str>) -> Result<Option<String>> {
    if starts_with_ignore_case(url, "ext::") {
        return Err(unsupported_transport("ext"));
    }
    // upstream returns null for unsafe/unreachable/ambiguous remotes; the Rust
    // port maps null to Err (see tests/networking-perf.rs header).
    match try_get_remote_head_commit(url, r) {
        Some(sha) => Ok(Some(sha)),
        None => Err(remote_head_error(url, r)),
    }
}

fn remote_head_error(url: &str, reference: Option<&str>) -> Diagnostic {
    if starts_with_ignore_case(url, "ext::") {
        return unsupported_transport("ext");
    }
    if let Err(diag) = assert_safe_git_arg(url, "URL", url) {
        return diag;
    }
    if let Some(reference) = reference {
        if let Err(diag) = assert_safe_git_arg(reference, "ref", url) {
            return diag;
        }
        if reference
            .chars()
            .any(|c| matches!(c, '*' | '?' | '[' | ']'))
        {
            return clone_failed(url, "Refusing unsafe git ref");
        }
    }
    clone_failed(url, "Remote ref not found")
}

fn try_get_remote_head_commit(url: &str, reference: Option<&str>) -> Option<String> {
    if starts_with_ignore_case(url, "ext::") {
        return None;
    }
    assert_safe_git_arg(url, "URL", url).ok()?;
    if let Some(reference) = reference {
        assert_safe_git_arg(reference, "ref", url).ok()?;
        // `git ls-remote` interprets pattern arguments as fnmatch globs.
        if reference
            .chars()
            .any(|c| matches!(c, '*' | '?' | '[' | ']'))
        {
            return None;
        }
    }
    let patterns: Vec<String> = match reference {
        Some(reference) => vec![
            format!("refs/heads/{reference}"),
            format!("refs/tags/{reference}"),
            format!("refs/tags/{reference}^{{}}"),
        ],
        None => vec!["HEAD".to_string()],
    };
    let mut env = EnvPairs::new();
    for (key, value) in git_env_for_other_repo() {
        env.push((key, value));
    }
    env_set(&mut env, "GIT_TERMINAL_PROMPT", "0");
    env_set(&mut env, "GIT_ALLOW_PROTOCOL", TOP_LEVEL_GIT_PROTOCOLS);
    env_set(&mut env, "LC_ALL", "C");
    let token_auth = resolve_token_auth(url);
    let env = merge_env_pairs(
        with_gitea_auth_env(url, env),
        token_auth.as_ref().map(|auth| &auth.env),
    );

    let mut args: Vec<String> = vec!["ls-remote".to_string(), "--".to_string(), url.to_string()];
    args.extend(patterns);
    let timeout = clone_timeout_ms().min(15_000);
    let out = run_command("git", &args, &env, None, timeout).ok()?;
    if !out.success {
        return None;
    }
    let mut entries: Vec<(String, String)> = Vec::new();
    for line in String::from_utf8_lossy(&out.stdout).lines() {
        let line = line.trim();
        if line.is_empty() {
            continue;
        }
        let mut fields = line.split_whitespace();
        let (sha, name) = (fields.next(), fields.next());
        if let (Some(sha), Some(name)) = (sha, name) {
            if sha.len() == 40 && sha.chars().all(|c| c.is_ascii_hexdigit()) {
                entries.push((sha.to_lowercase(), name.to_string()));
            }
        }
    }
    if entries.is_empty() {
        return None;
    }
    let Some(reference) = reference else {
        return entries
            .iter()
            .find(|(_, name)| name == "HEAD")
            .map(|(sha, _)| sha.clone());
    };
    let branch = entries
        .iter()
        .find(|(_, name)| name == &format!("refs/heads/{reference}"));
    let peeled_tag = entries
        .iter()
        .find(|(_, name)| name == &format!("refs/tags/{reference}^{{}}"));
    let tag = entries
        .iter()
        .find(|(_, name)| name == &format!("refs/tags/{reference}"));
    let tag_sha = peeled_tag.or(tag).map(|(sha, _)| sha.clone());
    // If a branch and a tag share the same name with different commits,
    // let git clone decide.
    if let (Some((branch_sha, _)), Some(tag_sha_value)) = (branch, &tag_sha) {
        if branch_sha != tag_sha_value {
            return None;
        }
    }
    branch.map(|(sha, _)| sha.clone()).or(tag_sha)
}

/// A worktree can be incomplete, so verify absence against its Git tree.
pub fn is_git_path_missing(repo_dir: &std::path::Path, path: &str) -> bool {
    let parts: Vec<&str> = path.split('/').collect();
    let prefixes: Vec<String> = parts
        .iter()
        .enumerate()
        .map(|(i, _)| parts[..=i].join("/"))
        .collect();
    let Some(entries) = list_tree_paths(repo_dir, "HEAD", &prefixes, &[]) else {
        return false;
    };
    // Treat submodule (160000) or symlink (120000) ancestors as potentially
    // containing `path`.
    entries.iter().all(|entry| {
        entry.path != path
            && !((entry.mode == "160000" || entry.mode == "120000")
                && path.starts_with(&format!("{}/", entry.path)))
    })
}

pub fn cleanup_temp_dir(dir: &std::path::Path) -> Result<()> {
    // Validate that the directory path is within tmpdir to prevent deletion
    // of arbitrary paths.
    let normalized_dir = crate::utils::paths::resolve_lexical(dir);
    let normalized_tmp = crate::utils::paths::resolve_lexical(&std::env::temp_dir());
    if normalized_dir != normalized_tmp && !normalized_dir.starts_with(&normalized_tmp) {
        return Err(Diagnostic::new(
            "SKILLS_CLEANUP_OUTSIDE_TEMP_DIR",
            "Attempted to clean up directory outside of temp directory",
        ));
    }
    remove_clone_context(dir);
    crate::sources::clone_marker::unmark_clone(dir)?;
    match std::fs::symlink_metadata(dir) {
        Ok(metadata) if metadata.is_dir() && !metadata.file_type().is_symlink() => {
            std::fs::remove_dir_all(dir)
                .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
        }
        Ok(_) => {
            std::fs::remove_file(dir)
                .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
        }
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => {
            return Err(Diagnostic::new("SKILLS_IO_ERROR", e.to_string()));
        }
    }
    Ok(())
}

#[cfg(test)]
mod submodule_warning_tests {
    use super::{env_get, format_submodule_warning_url, resolve_token_auth};

    static TOKEN_ENV_LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());

    struct TokenEnvGuard {
        saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
        _lock: std::sync::MutexGuard<'static, ()>,
    }

    impl TokenEnvGuard {
        fn set(pairs: &[(&str, Option<&str>)]) -> Self {
            let lock = TOKEN_ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
            const KEYS: &[&str] = &[
                "GITHUB_TOKEN",
                "GH_TOKEN",
                "GH_HOST",
                "GITLAB_TOKEN",
                "CI_JOB_TOKEN",
                "CI_SERVER_URL",
                "GIT_CONFIG_COUNT",
                "GIT_CONFIG_KEY_0",
                "GIT_CONFIG_VALUE_0",
                "GIT_CONFIG_KEY_1",
                "GIT_CONFIG_VALUE_1",
                "GIT_CONFIG_PARAMETERS",
            ];
            let saved = KEYS
                .iter()
                .map(|k| (*k, std::env::var_os(k)))
                .collect::<Vec<_>>();
            for k in KEYS {
                std::env::remove_var(k);
            }
            for (k, v) in pairs {
                match v {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
            Self { saved, _lock: lock }
        }
    }

    impl Drop for TokenEnvGuard {
        fn drop(&mut self) {
            for (k, v) in &self.saved {
                match v {
                    Some(v) => std::env::set_var(k, v),
                    None => std::env::remove_var(k),
                }
            }
        }
    }

    fn env_value<'a>(env: &'a super::EnvPairs, key: &str) -> Option<&'a str> {
        env_get(env, key)
    }

    #[test]
    fn token_auth_github_env_token_builds_extraheader() {
        let _g = TokenEnvGuard::set(&[("GITHUB_TOKEN", Some("secret123"))]);
        let auth = resolve_token_auth("https://github.com/owner/repo.git").unwrap();
        assert_eq!(auth.token, "secret123");
        assert_eq!(env_value(&auth.env, "GIT_CONFIG_COUNT"), Some("1"));
        assert_eq!(
            env_value(&auth.env, "GIT_CONFIG_KEY_0"),
            Some("http.https://github.com/.extraheader")
        );
        assert_eq!(
            env_value(&auth.env, "GIT_CONFIG_VALUE_0").map(str::to_string),
            Some(format!("AUTHORIZATION: basic {}", auth.encoded))
        );
        assert!(!auth.encoded.contains("secret123"));
    }

    #[test]
    fn token_auth_skips_userinfo_ambiguous_and_existing_extraheader() {
        {
            let _g = TokenEnvGuard::set(&[("GITHUB_TOKEN", Some("secret123"))]);
            assert!(
                resolve_token_auth("https://x-access-token:t@github.com/owner/repo.git").is_none()
            );
            assert!(resolve_token_auth("https://github.com/owner/repo\\evil").is_none());
            assert!(resolve_token_auth("http://github.com/owner/repo.git").is_none());
            assert!(resolve_token_auth("https://gitlab.com/owner/repo.git").is_none());
        }
        {
            let _g = TokenEnvGuard::set(&[
                ("GITHUB_TOKEN", Some("secret123")),
                (
                    "GIT_CONFIG_PARAMETERS",
                    Some("'http.https://github.com/.extraheader'='AUTHORIZATION: basic abc'"),
                ),
            ]);
            assert!(resolve_token_auth("https://github.com/owner/repo.git").is_none());
        }
        {
            let _g = TokenEnvGuard::set(&[
                ("GITHUB_TOKEN", Some("secret123")),
                ("GIT_CONFIG_COUNT", Some("1")),
                (
                    "GIT_CONFIG_KEY_0",
                    Some("http.https://github.com/.extraheader"),
                ),
                ("GIT_CONFIG_VALUE_0", Some("AUTHORIZATION: basic abc")),
            ]);
            assert!(resolve_token_auth("https://github.com/owner/repo.git").is_none());
        }
        {
            let _g = TokenEnvGuard::set(&[
                ("GITHUB_TOKEN", Some("secret123")),
                ("GIT_CONFIG_COUNT", Some("bogus")),
            ]);
            assert!(resolve_token_auth("https://github.com/owner/repo.git").is_none());
        }
    }

    #[test]
    fn token_auth_gitlab_origins_and_tokens() {
        // gitlab.com default origin, GITLAB_TOKEN preferred over CI_JOB_TOKEN.
        {
            let _g = TokenEnvGuard::set(&[
                ("GITLAB_TOKEN", Some("glpat")),
                ("CI_JOB_TOKEN", Some("jobtok")),
            ]);
            let auth = resolve_token_auth("https://gitlab.com/group/repo.git").unwrap();
            assert_eq!(
                env_value(&auth.env, "GIT_CONFIG_KEY_0"),
                Some("http.https://gitlab.com/.extraheader")
            );
            assert_eq!(auth.token, "glpat");
        }

        // CI_JOB_TOKEN fallback uses gitlab-ci-token user.
        {
            let _g = TokenEnvGuard::set(&[("CI_JOB_TOKEN", Some("jobtok"))]);
            let auth = resolve_token_auth("https://gitlab.com/group/repo.git").unwrap();
            assert_eq!(auth.token, "jobtok");
        }

        // Self-hosted origin via CI_SERVER_URL.
        {
            let _g = TokenEnvGuard::set(&[
                ("CI_JOB_TOKEN", Some("jobtok")),
                ("CI_SERVER_URL", Some("https://gitlab.example.com/")),
            ]);
            assert!(resolve_token_auth("https://gitlab.example.com/group/repo.git").is_some());
            assert!(resolve_token_auth("https://gitlab.com/group/repo.git").is_none());
        }

        // Invalid CI_SERVER_URL (query) disables GitLab auth.
        {
            let _g = TokenEnvGuard::set(&[
                ("CI_JOB_TOKEN", Some("jobtok")),
                ("CI_SERVER_URL", Some("https://gitlab.example.com/?x=1")),
            ]);
            assert!(resolve_token_auth("https://gitlab.example.com/group/repo.git").is_none());
        }
    }

    #[test]
    fn token_auth_appends_after_existing_config_count() {
        let _g = TokenEnvGuard::set(&[
            ("GH_TOKEN", Some("ghtok")),
            ("GIT_CONFIG_COUNT", Some("2")),
            ("GIT_CONFIG_KEY_0", Some("user.name")),
            ("GIT_CONFIG_VALUE_0", Some("n")),
            ("GIT_CONFIG_KEY_1", Some("user.email")),
            ("GIT_CONFIG_VALUE_1", Some("e")),
        ]);
        let auth = resolve_token_auth("https://github.com/owner/repo.git").unwrap();
        assert_eq!(env_value(&auth.env, "GIT_CONFIG_COUNT"), Some("3"));
        assert_eq!(
            env_value(&auth.env, "GIT_CONFIG_KEY_2"),
            Some("http.https://github.com/.extraheader")
        );
    }

    #[test]
    fn warning_urls_redact_userinfo_and_bound_length() {
        for (url, expected) in [
            (
                "https://user:secret@example.com/repo.git",
                "https://example.com/repo.git",
            ),
            (
                "git@user:secret@example.com:org/repo.git",
                "example.com:org/repo.git",
            ),
        ] {
            let formatted = format_submodule_warning_url(url);
            assert_eq!(formatted, expected);
            assert!(!formatted.contains("secret"));
        }
        let long = format!("https://example.com/{}", "a".repeat(1_000));
        let formatted = format_submodule_warning_url(&long);
        assert!(formatted.ends_with("..."));
        assert!(formatted.chars().count() <= 515);
    }
}
