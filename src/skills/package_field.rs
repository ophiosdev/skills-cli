//! Port of `src/skills/package-field` (with a local `parseSource` subset
//! mirroring `src/sources/parser`, since that module is owned separately).
use crate::diagnostics::{Diagnostic, Result};
use crate::types::{ParsedSource, SourceKind};
use serde_json::Value;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NpmSkillsEntry {
    pub package: String,
    pub skills: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteSkillsRequest {
    pub source: String,
    pub skills: Vec<String>,
    pub parsed: Option<crate::types::ParsedSource>,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedSkillsField {
    pub local: Vec<String>,
    pub npm: Vec<NpmSkillsEntry>,
    pub remote: Vec<RemoteSkillsRequest>,
    pub errors: Vec<crate::diagnostics::Diagnostic>,
}

fn diag(code: &str, message: String) -> Diagnostic {
    Diagnostic::new(code, message)
}

fn unsafe_subpath(subpath: &str) -> Diagnostic {
    diag(
        "SKILLS_UNSAFE_SUBPATH",
        format!(
            "Unsafe subpath: \"{subpath}\" contains path traversal segments. Subpaths must not contain \"..\" components."
        ),
    )
}

fn sanitize_subpath(subpath: &str) -> Result<String> {
    if subpath.replace('\\', "/").split('/').any(|seg| seg == "..") {
        return Err(unsafe_subpath(subpath));
    }
    Ok(subpath.to_string())
}

fn percent_decode(value: &str) -> String {
    let bytes = value.as_bytes();
    let mut out: Vec<u8> = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            let hex = std::str::from_utf8(&bytes[i + 1..i + 3]).unwrap_or("");
            match u8::from_str_radix(hex, 16) {
                Ok(b) => {
                    out.push(b);
                    i += 3;
                    continue;
                }
                Err(_) => return value.to_string(),
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8(out).unwrap_or_else(|_| value.to_string())
}

fn get_github_host() -> String {
    let configured = match std::env::var("GH_HOST") {
        Ok(v) => v.trim().to_string(),
        Err(_) => return "github.com".to_string(),
    };
    if configured.is_empty() {
        return "github.com".to_string();
    }
    // Must be a bare hostname (no userinfo/port/path/query/fragment).
    if configured.contains('@')
        || configured.contains(':')
        || configured.contains('/')
        || configured.contains('?')
        || configured.contains('#')
        || configured.contains('\\')
        || configured.chars().any(|c| c.is_whitespace())
    {
        return "github.com".to_string();
    }
    let host = configured.strip_suffix('.').unwrap_or(&configured);
    let valid = !host.is_empty()
        && host.len() <= 253
        && host.split('.').all(|label| {
            !label.is_empty()
                && label.len() <= 63
                && !label.starts_with('-')
                && !label.ends_with('-')
                && label.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
        });
    if valid {
        host.to_string()
    } else {
        "github.com".to_string()
    }
}

fn is_github_host(host: &str) -> bool {
    let normalized = host.to_lowercase();
    let normalized = normalized.strip_suffix('.').unwrap_or(&normalized);
    normalized == "github.com" || normalized == get_github_host().to_lowercase()
}

fn normalized_hostname(hostname: &str) -> String {
    let h = hostname.to_lowercase();
    let h = h.strip_suffix('.').unwrap_or(&h).to_string();
    h.strip_prefix("www.").map(str::to_string).unwrap_or(h)
}

fn is_gitea_host(hostname: &str) -> bool {
    let host = normalized_hostname(hostname);
    host == "codeberg.org" || host.starts_with("gitea.")
}

fn is_commit_sha(value: &str) -> bool {
    value.len() == 40 && value.chars().all(|c| c.is_ascii_hexdigit())
}

fn is_version_pin(value: &str) -> bool {
    if is_commit_sha(value) {
        return true;
    }
    let after_v = value.strip_prefix('v').unwrap_or(value);
    // ^\d+(\.\d+)+(-[0-9A-Za-z.-]+)?(\+[0-9A-Za-z.-]+)?$
    let (core, suffix) = match after_v.find(['-', '+']) {
        Some(idx) => (&after_v[..idx], &after_v[idx..]),
        None => (after_v, ""),
    };
    if !suffix.is_empty() {
        let valid = suffix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '-' || c == '+');
        if !valid {
            return false;
        }
    }
    let parts: Vec<&str> = core.split('.').collect();
    parts.len() >= 2
        && parts
            .iter()
            .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_digit()))
}

struct WebUrl {
    origin: String,
    host: String,
    hostname: String,
    segments: Vec<String>,
}

fn split_web_url(input: &str, require_scheme: bool) -> Option<WebUrl> {
    let lower = input.to_lowercase();
    let (scheme, rest) = if lower.starts_with("https://") {
        (Some("https"), &input["https://".len()..])
    } else if lower.starts_with("http://") {
        (Some("http"), &input["http://".len()..])
    } else {
        (None, input)
    };
    if require_scheme && scheme.is_none() {
        return None;
    }
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    if authority.is_empty() {
        return None;
    }
    let after_authority = &rest[authority_end..];
    let path_end = after_authority
        .find(['?', '#'])
        .unwrap_or(after_authority.len());
    let path = &after_authority[..path_end];
    let host_raw = match authority.find('@') {
        Some(idx) => &authority[idx + 1..],
        None => authority,
    };
    let host = host_raw.to_lowercase();
    let hostname = match host.rsplit_once(':') {
        Some((h, port)) if !port.is_empty() && port.chars().all(|c| c.is_ascii_digit()) => {
            h.to_string()
        }
        _ => host.clone(),
    };
    let segments: Vec<String> = path
        .split('/')
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .collect();
    Some(WebUrl {
        origin: format!("{}://{}", scheme.unwrap_or("https"), authority),
        host,
        hostname,
        segments,
    })
}

fn web_url_on_host(input: &str, host: &str) -> Option<WebUrl> {
    let url = split_web_url(input, false)?;
    if url.hostname == host || url.hostname == format!("www.{host}") {
        Some(url)
    } else {
        None
    }
}

fn tree_ref_and_subpath(segments: &[String]) -> Result<(String, Option<String>)> {
    let decoded: Vec<String> = segments.iter().map(|s| percent_decode(s)).collect();
    let r = decoded[0].clone();
    let subpath = if decoded.len() > 1 {
        Some(sanitize_subpath(&decoded[1..].join("/"))?)
    } else {
        None
    };
    Ok((r, subpath))
}

fn build_source(
    kind: SourceKind,
    url: String,
    r#ref: Option<String>,
    subpath: Option<String>,
    skill_filter: Option<String>,
) -> ParsedSource {
    ParsedSource {
        kind,
        url,
        subpath,
        local_path: None,
        r#ref,
        skill_filter,
    }
}

fn parse_github_web_url(
    url: &WebUrl,
    kind: SourceKind,
    fragment_ref: Option<&str>,
    fragment_skill: Option<&str>,
) -> Result<Option<ParsedSource>> {
    let (Some(owner), Some(raw_repo)) = (url.segments.first(), url.segments.get(1)) else {
        return Ok(None);
    };
    let repo = raw_repo.strip_suffix(".git").unwrap_or(raw_repo);
    if owner.is_empty() || repo.is_empty() {
        return Ok(None);
    }
    let (tree_ref, tree_subpath) =
        if url.segments.get(2).map(|s| s.as_str()) == Some("tree") && url.segments.len() > 3 {
            let (r, sp) = tree_ref_and_subpath(&url.segments[3..])?;
            (Some(r), sp)
        } else {
            (None, None)
        };
    let origin = if kind == SourceKind::Github {
        "https://github.com".to_string()
    } else {
        url.origin.clone()
    };
    Ok(Some(build_source(
        kind,
        format!("{origin}/{owner}/{repo}.git"),
        tree_ref.or_else(|| fragment_ref.map(str::to_string)),
        tree_subpath,
        fragment_skill.map(str::to_string),
    )))
}

fn parse_gitlab_web_url(
    url: &WebUrl,
    any_page: bool,
    fragment_ref: Option<&str>,
    fragment_skill: Option<&str>,
) -> Result<Option<ParsedSource>> {
    let dash = url.segments.iter().position(|s| s == "-");
    let repo_segments: &[String] = match dash {
        Some(d) => &url.segments[..d],
        None => &url.segments[..],
    };
    let is_tree = matches!(dash, Some(d) if d > 0
        && url.segments.get(d + 1).map(|s| s.as_str()) == Some("tree")
        && url.segments.len() > d + 2);
    if !is_tree && !(any_page && repo_segments.len() >= 2) {
        return Ok(None);
    }
    let (tree_ref, tree_subpath) = match dash {
        Some(d) if is_tree => {
            let (r, sp) = tree_ref_and_subpath(&url.segments[d + 2..])?;
            (Some(r), sp)
        }
        _ => (None, None),
    };
    let repo_path = repo_segments.join("/");
    let repo_path = repo_path.strip_suffix(".git").unwrap_or(&repo_path);
    Ok(Some(build_source(
        SourceKind::Gitlab,
        format!("{}/{repo_path}.git", url.origin),
        tree_ref.or_else(|| fragment_ref.map(str::to_string)),
        tree_subpath,
        fragment_skill.map(str::to_string),
    )))
}

fn find_gitea_tree_index(segments: &[String]) -> Option<usize> {
    if segments.len() < 4 {
        return None;
    }
    let mut i = 2usize;
    while i + 2 < segments.len() {
        if segments[i] == "src" && matches!(segments[i + 1].as_str(), "branch" | "tag" | "commit") {
            return Some(i);
        }
        i += 1;
    }
    None
}

fn parse_gitea_web_url(
    url: &WebUrl,
    bare_mode: u8, // 0 none, 1 repo, 2 complete
    fragment_ref: Option<&str>,
    fragment_skill: Option<&str>,
) -> Result<Option<ParsedSource>> {
    let ends_with_git = url
        .segments
        .last()
        .map(|s| s.to_lowercase().ends_with(".git"))
        .unwrap_or(false);
    let fixed_layout = normalized_hostname(&url.hostname) == "codeberg.org";
    let mut src_index = find_gitea_tree_index(&url.segments);
    if ends_with_git && (!fixed_layout || src_index != Some(2)) {
        src_index = None;
    }
    let is_tree = src_index.is_some();
    let has_src_marker = url
        .segments
        .iter()
        .enumerate()
        .any(|(i, s)| i >= 2 && s == "src");
    if !is_tree && bare_mode != 0 && has_src_marker && !(bare_mode == 2 && ends_with_git) {
        return Ok(None);
    }
    let known_host = is_gitea_host(&url.hostname);
    let is_bare_repo = !is_tree
        && url.segments.len() >= 2
        && ((bare_mode == 0 && known_host)
            || bare_mode == 2
            || (bare_mode == 1 && url.segments.len() == 2));
    if !is_tree && !is_bare_repo {
        return Ok(None);
    }
    let (tree_ref, tree_subpath) = if let Some(idx) = src_index {
        let (r, sp) = tree_ref_and_subpath(&url.segments[idx + 2..])?;
        (Some(r), sp)
    } else {
        (None, None)
    };
    let repo_segments: &[String] = if let Some(idx) = src_index {
        &url.segments[..idx]
    } else if ends_with_git || bare_mode == 2 {
        &url.segments[..]
    } else {
        &url.segments[..2]
    };
    let repo_path = repo_segments.join("/");
    let repo_path = if repo_path.to_lowercase().ends_with(".git") {
        &repo_path[..repo_path.len() - 4]
    } else {
        &repo_path
    };
    Ok(Some(build_source(
        SourceKind::Git,
        format!("{}/{repo_path}.git", url.origin),
        tree_ref.or_else(|| fragment_ref.map(str::to_string)),
        tree_subpath,
        fragment_skill.map(str::to_string),
    )))
}

fn is_gitea_artifact_path(segments: &[String]) -> bool {
    if segments
        .last()
        .map(|s| s.to_lowercase().ends_with(".git"))
        .unwrap_or(false)
    {
        return false;
    }
    let mut i = 2usize;
    while i < segments.len() {
        let kind = segments.get(i + 1).map(|s| s.as_str());
        if segments[i] == "src" && matches!(kind, Some("branch" | "tag" | "commit")) {
            return false;
        }
        if segments[i] == "archive"
            && segments.len() > i + 1
            && segments
                .last()
                .map(|s| {
                    let l = s.to_lowercase();
                    l.ends_with(".zip") || l.ends_with(".tar.gz") || l.ends_with(".tgz")
                })
                .unwrap_or(false)
        {
            return true;
        }
        if segments[i] == "raw" {
            let typed = matches!(kind, Some("branch" | "tag" | "commit"));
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
                && segments.get(i + 2).map(|s| s.as_str()) == Some("download")
                && segments.len() >= i + 4
            {
                return true;
            }
        }
        i += 1;
    }
    false
}

fn parse_azure_repos_source(
    input: &str,
    fragment_ref: Option<&str>,
    fragment_skill: Option<&str>,
) -> Result<Option<ParsedSource>> {
    let parsed = split_web_url(input, true);
    let Some(url) = parsed else { return Ok(None) };
    if !input.to_lowercase().starts_with("http") {
        return Ok(None);
    }
    let git_index = url.segments.iter().position(|s| s == "_git");
    let Some(gi) = git_index else { return Ok(None) };
    if gi + 1 >= url.segments.len() {
        return Ok(None);
    }
    let repo = url.segments[gi + 1]
        .strip_suffix(".git")
        .unwrap_or(&url.segments[gi + 1])
        .to_string();
    if repo.is_empty() {
        return Ok(None);
    }
    // Query handling: version=GB|GT<ref>, path=<subpath>.
    let query = input
        .split_once('?')
        .map(|(_, q)| q.split('#').next().unwrap_or(q))
        .unwrap_or("");
    let mut version_ref: Option<String> = None;
    let mut subpath: Option<String> = None;
    for pair in query.split('&') {
        if let Some((k, v)) = pair.split_once('=') {
            let v_dec = percent_decode(&v.replace('+', " "));
            if k == "version" {
                let lower = v_dec.to_lowercase();
                if let Some(r) = lower
                    .strip_prefix("gb")
                    .or_else(|| lower.strip_prefix("gt"))
                {
                    version_ref = Some(r.to_string());
                }
            } else if k == "path" {
                let sp = v_dec.trim_start_matches('/');
                if !sp.is_empty() {
                    subpath = Some(sanitize_subpath(sp)?);
                }
            }
        }
    }
    let mut clone_segments: Vec<String> = url.segments[..gi].to_vec();
    clone_segments.push("_git".to_string());
    clone_segments.push(repo);
    let clone_path = format!("/{}", clone_segments.join("/"));
    let scheme = if url.origin.starts_with("https") {
        "https"
    } else {
        "http"
    };
    let authority = url
        .origin
        .split("://")
        .nth(1)
        .unwrap_or(&url.origin)
        .to_string();
    Ok(Some(build_source(
        SourceKind::Git,
        format!("{scheme}://{authority}{clone_path}"),
        version_ref.or_else(|| fragment_ref.map(str::to_string)),
        subpath,
        fragment_skill.map(str::to_string),
    )))
}

fn is_local_path(input: &str) -> bool {
    if input.starts_with('/') {
        return true;
    }
    if input == "." || input == ".." || input.starts_with("./") || input.starts_with("../") {
        return true;
    }
    let b = input.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'/' || b[2] == b'\\')
}

fn resolve_lexical(cwd: &Path, input: &str) -> String {
    use std::path::PathBuf;
    let joined: PathBuf = if input.starts_with('/') {
        PathBuf::from(input)
    } else {
        cwd.join(input)
    };
    let mut out: Vec<String> = Vec::new();
    for comp in joined.components() {
        use std::path::Component;
        match comp {
            Component::RootDir => {}
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(s) => out.push(s.to_string_lossy().into_owned()),
            Component::Prefix(p) => out.push(p.as_os_str().to_string_lossy().into_owned()),
        }
    }
    format!("/{}", out.join("/"))
}

fn looks_like_git_source(input: &str) -> bool {
    let lower = input.to_lowercase();
    if lower.starts_with("github:")
        || lower.starts_with("gitlab:")
        || lower.starts_with("gitea:")
        || lower.starts_with("git@")
    {
        return true;
    }
    if (lower.starts_with("ssh://")
        || lower.starts_with("http://")
        || lower.starts_with("https://"))
        && lower.contains(".git")
    {
        // `.git` followed by end or [/?] roughly.
        if let Some(idx) = lower.find(".git") {
            let after = &lower[idx + 4..];
            if after.is_empty() || after.starts_with('/') || after.starts_with('?') {
                return true;
            }
        }
    }
    if lower.starts_with("http://") || lower.starts_with("https://") {
        if let Some(url) = split_web_url(input, false) {
            let path = format!("/{}", url.segments.join("/"));
            if is_github_host(&url.host) {
                return web_path_is_github_repo(&path);
            }
            if url.hostname == "gitlab.com" {
                return path_has_gitlab_repo(&path);
            }
            if is_gitea_host(&url.hostname) {
                return url.segments.len() >= 2 && !is_gitea_artifact_path(&url.segments);
            }
            if path.contains("/-/tree/") {
                return true;
            }
            if find_gitea_tree_index(&url.segments).is_some() {
                return true;
            }
            if let Some(gi) = url.segments.iter().position(|s| s == "_git") {
                if gi + 1 < url.segments.len() {
                    return true;
                }
            }
        }
        return false;
    }
    !input.contains(':') && !input.starts_with('.') && !input.starts_with('/') && {
        let mut parts = input.splitn(2, '/');
        matches!(
            (parts.next(), parts.next()),
            (Some(a), Some(b)) if !a.is_empty() && !b.is_empty()
        )
    }
}

fn web_path_is_github_repo(path: &str) -> bool {
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    if segs.len() < 2 {
        return false;
    }
    if segs.len() == 2 {
        return true;
    }
    segs.len() >= 4 && segs[2] == "tree"
}

fn path_has_gitlab_repo(path: &str) -> bool {
    // ^/.+?/[^/]+(?:\.git)?(?:/-/tree/[^/]+(?:/.*)?)?/?$
    if let Some(dash) = path.find("/-/tree/") {
        return dash > 1;
    }
    let segs: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();
    segs.len() >= 2
}

fn is_hosted_artifact_url(input: &str) -> bool {
    let Some(url) = split_web_url(input, false) else {
        return false;
    };
    // Must be a real URL for tryParseUrl semantics.
    let lower = input.to_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) {
        return false;
    }
    let host = url.hostname.as_str();
    if matches!(
        host,
        "raw.githubusercontent.com" | "codeload.github.com" | "objects.githubusercontent.com"
    ) {
        return true;
    }
    if host == "github.com" && url.segments.len() >= 3 {
        let third = url.segments[2].as_str();
        if matches!(third, "archive" | "raw") {
            return true;
        }
        if third == "releases" && url.segments.len() >= 5 {
            let fourth = url.segments[3].as_str();
            if fourth == "download" {
                return true;
            }
            if fourth == "latest" && url.segments[4] == "download" {
                return true;
            }
        }
        return false;
    }
    if is_gitea_host(host) {
        return is_gitea_artifact_path(&url.segments);
    }
    host == "gitlab.com"
        && url
            .segments
            .windows(2)
            .any(|w| w[0] == "-" && (w[1] == "archive" || w[1] == "raw"))
}

fn is_well_known_url(input: &str) -> bool {
    let lower = input.to_lowercase();
    if !(lower.starts_with("http://") || lower.starts_with("https://")) || input.ends_with(".git") {
        return false;
    }
    match split_web_url(input, true) {
        Some(url) => !matches!(
            url.hostname.as_str(),
            "github.com" | "gitlab.com" | "raw.githubusercontent.com"
        ),
        None => false,
    }
}

fn parse_fragment(input: &str) -> (String, bool, Option<String>, Option<String>) {
    // Returns (effective_input, fragment_applied, ref, skill_filter).
    let Some(idx) = input.find('#') else {
        return (input.to_string(), false, None, None);
    };
    let without = &input[..idx];
    let fragment = &input[idx + 1..];
    if fragment.is_empty() || !looks_like_git_source(without) {
        return (input.to_string(), false, None, None);
    }
    if let Some(at) = fragment.find('@') {
        let r = &fragment[..at];
        let s = &fragment[at + 1..];
        return (
            without.to_string(),
            true,
            if r.is_empty() {
                None
            } else {
                Some(percent_decode(r))
            },
            if s.is_empty() {
                None
            } else {
                Some(percent_decode(s))
            },
        );
    }
    (
        without.to_string(),
        true,
        Some(percent_decode(fragment)),
        None,
    )
}

const SOURCE_ALIASES: &[(&str, &str)] = &[
    ("coinbase/agentWallet", "coinbase/agentic-wallet-skills"),
    ("vercel-labs/vercel-skills", "vercel-labs/agent-skills"),
];

fn parse_source_inner(
    input_in: &str,
    fragment_ref: Option<String>,
    fragment_skill: Option<String>,
    effective_input: &str,
) -> Result<ParsedSource> {
    let input = effective_input;
    let frag_ref = fragment_ref.as_deref();
    let frag_skill = fragment_skill.as_deref();
    let lower = input.to_lowercase();

    if lower.starts_with("gitea:") {
        let invalid = || {
            diag(
                "SKILLS_INVALID_OPTION_VALUE",
                "gitea: must be a repository such as gitea:owner/repo, gitea:git.example.com/owner/repo, or gitea:git.example.com/owner/repo/src/branch/main/skills/my-skill".to_string(),
            )
        };
        let Some(colon) = input.find(':') else {
            return Err(invalid());
        };
        let rest = &input[colon + 1..];
        if rest.is_empty() || rest.chars().any(|c| c.is_whitespace()) {
            return Err(invalid());
        }
        let has_scheme = rest.to_lowercase().starts_with("http://")
            || rest.to_lowercase().starts_with("https://");
        let scheme_match = {
            let rlower = rest.to_lowercase();
            let mut end = rlower.len();
            if let Some(idx) = rlower.find("://") {
                let scheme_part = &rlower[..idx];
                if !scheme_part.is_empty()
                    && scheme_part
                        .chars()
                        .next()
                        .map(|c| c.is_ascii_alphabetic())
                        .unwrap_or(false)
                    && scheme_part
                        .chars()
                        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '.' | '-'))
                {
                    end = idx;
                }
            }
            end != rlower.len()
        };
        if scheme_match && !has_scheme {
            return Err(invalid());
        }
        let authority = if has_scheme {
            rest.to_string()
        } else {
            rest.split('/').next().unwrap_or("").to_string()
        };
        let has_explicit_host = has_scheme || authority.contains('.') || authority.contains(':');
        let candidate_text = if has_scheme {
            rest.to_string()
        } else if has_explicit_host {
            format!("https://{rest}")
        } else {
            format!("https://gitea.com/{rest}")
        };
        let candidate = split_web_url(&candidate_text, true);
        if let Some(cand) = &candidate {
            if is_gitea_artifact_path(&cand.segments) {
                return Ok(build_source(
                    SourceKind::Download,
                    candidate_text,
                    None,
                    None,
                    None,
                ));
            }
        }
        let bare_mode = if has_explicit_host { 2 } else { 1 };
        match candidate {
            Some(cand) => match parse_gitea_web_url(&cand, bare_mode, frag_ref, frag_skill)? {
                Some(parsed) => return Ok(parsed),
                None => return Err(invalid()),
            },
            None => return Err(invalid()),
        }
    }

    // github:/gitlab: prefixes.
    let prefix = if lower.starts_with("github:") {
        Some(("github", &input["github:".len()..]))
    } else if lower.starts_with("gitlab:") {
        Some(("gitlab", &input["gitlab:".len()..]))
    } else {
        None
    };
    if let Some((kind, rest)) = prefix {
        let expanded = if kind == "gitlab" {
            format!("https://gitlab.com/{rest}")
        } else {
            rest.to_string()
        };
        // Re-run fragment handling on the expanded form with the same fragment.
        let mut parsed = parse_source_inner(&expanded, fragment_ref, fragment_skill, &expanded)?;
        // The recursive call used the same fragment values; expanded input had
        // no `#`, so local/fragment logic is identical to upstream's string round-trip.
        let _ = &mut parsed;
        return Ok(parsed);
    }

    if is_hosted_artifact_url(input) {
        return Ok(build_source(
            SourceKind::Download,
            input.to_string(),
            None,
            None,
            None,
        ));
    }

    // Explicit GitHub Enterprise URL as generic git.
    if let Some(ent) = split_web_url(input, true) {
        if ent.host != "github.com" && is_github_host(&ent.host) {
            if let Some(parsed) =
                parse_github_web_url(ent_ref(&ent), SourceKind::Git, frag_ref, frag_skill)?
            {
                return Ok(parsed);
            }
        }
    }

    // SSH tree URL.
    if let Some(parsed) = parse_ssh_tree(input, frag_skill)? {
        return Ok(parsed);
    }

    let github_url = web_url_on_host(input, "github.com");
    let gitlab_com_url = web_url_on_host(input, "gitlab.com");
    let gitlab_url = if gitlab_com_url.is_some() {
        web_url_on_host(input, "gitlab.com")
    } else {
        split_web_url(input, true)
    };
    let gitea_url = split_web_url(input, false);

    if let Some(gu) = &github_url {
        if let Some(parsed) = parse_github_web_url(gu, SourceKind::Github, frag_ref, frag_skill)? {
            return Ok(parsed);
        }
    }
    if let Some(gu) = &gitlab_url {
        let mut gu2 = WebUrl {
            origin: if gitlab_com_url.is_some() {
                "https://gitlab.com".to_string()
            } else {
                gu.origin.clone()
            },
            host: gu.host.clone(),
            hostname: gu.hostname.clone(),
            segments: gu.segments.clone(),
        };
        let _ = &mut gu2;
        if let Some(parsed) =
            parse_gitlab_web_url(&gu2, gitlab_com_url.is_some(), frag_ref, frag_skill)?
        {
            return Ok(parsed);
        }
    }
    if let Some(gu) = &gitea_url {
        if lower.starts_with("http://")
            || lower.starts_with("https://")
            || is_gitea_host(&gu.hostname)
        {
            if let Some(parsed) = parse_gitea_web_url(gu, 0, frag_ref, frag_skill)? {
                return Ok(parsed);
            }
        }
    }
    if let Some(parsed) = parse_azure_repos_source(input, frag_ref, frag_skill)? {
        return Ok(parsed);
    }

    // Shorthand owner/repo[@skill|/subpath].
    let github_host = get_github_host();
    let shorthand_kind = if github_host == "github.com" {
        SourceKind::Github
    } else {
        SourceKind::Git
    };
    if !input.contains(':') && !input.starts_with('.') && !input.starts_with('/') {
        // owner/repo@skill
        if let Some(parsed) = parse_shorthand_at(
            input,
            &github_host,
            shorthand_kind.clone(),
            frag_ref,
            frag_skill,
        ) {
            return Ok(parsed);
        }
        // owner/repo[/subpath]
        let trimmed = input.strip_suffix('/').unwrap_or(input);
        let parts: Vec<&str> = trimmed.split('/').collect();
        if parts.len() >= 2
            && !parts[0].is_empty()
            && !parts[1].is_empty()
            && !trimmed.contains('@')
        {
            let owner = parts[0];
            let repo = parts[1];
            let subpath = if parts.len() > 2 {
                Some(sanitize_subpath(&parts[2..].join("/"))?)
            } else {
                None
            };
            // upstream regex `^([^/]+)\/([^/]+)(?:\/(.+?))?\/?$` requires a non-empty
            // subpath when there are extra segments beyond a trailing slash.
            let has_extra = parts.len() > 2 && parts[2..].iter().any(|s| !s.is_empty());
            if parts.len() == 2 || has_extra {
                return Ok(build_source(
                    shorthand_kind.clone(),
                    format!("https://{github_host}/{owner}/{repo}.git"),
                    frag_ref.map(str::to_string),
                    subpath,
                    frag_skill.map(str::to_string),
                ));
            }
        }
    }

    if is_well_known_url(input) {
        return Ok(build_source(
            SourceKind::WellKnown,
            input.to_string(),
            None,
            None,
            None,
        ));
    }

    let _ = input_in;
    Ok(build_source(
        SourceKind::Git,
        input.to_string(),
        frag_ref.map(str::to_string),
        None,
        frag_skill.map(str::to_string),
    ))
}

fn ent_ref(url: &WebUrl) -> &WebUrl {
    url
}

fn parse_shorthand_at(
    input: &str,
    github_host: &str,
    kind: SourceKind,
    frag_ref: Option<&str>,
    frag_skill: Option<&str>,
) -> Option<ParsedSource> {
    // ^([^/]+)/([^/@]+)@(.+)$
    let first_slash = input.find('/')?;
    let owner = &input[..first_slash];
    let rest = &input[first_slash + 1..];
    let at = rest.find('@')?;
    let repo = &rest[..at];
    let skill_or_pin = &rest[at + 1..];
    if owner.is_empty() || repo.is_empty() || skill_or_pin.is_empty() || repo.contains('/') {
        return None;
    }
    let url = format!("https://{github_host}/{owner}/{repo}.git");
    if frag_ref.is_none() && frag_skill.is_none() && is_version_pin(skill_or_pin) {
        return Some(build_source(
            kind,
            url,
            Some(skill_or_pin.to_string()),
            None,
            None,
        ));
    }
    Some(build_source(
        kind,
        url,
        frag_ref.map(str::to_string),
        None,
        Some(
            frag_skill
                .map(str::to_string)
                .unwrap_or_else(|| skill_or_pin.to_string()),
        ),
    ))
}

fn parse_ssh_tree(input: &str, frag_skill: Option<&str>) -> Result<Option<ParsedSource>> {
    // ^git@([^:]+):([^/]+)/([^/]+?)(?:\.git)?/tree/([^/]+)(?:/(.+))?$
    let Some(rest) = input.strip_prefix("git@") else {
        return Ok(None);
    };
    let Some(colon) = rest.find(':') else {
        return Ok(None);
    };
    let host = &rest[..colon];
    let path = &rest[colon + 1..];
    if !is_github_host(host) {
        return Ok(None);
    }
    let Some(tree_idx) = path.find("/tree/") else {
        return Ok(None);
    };
    let repo_part = &path[..tree_idx];
    let Some(slash) = repo_part.find('/') else {
        return Ok(None);
    };
    let owner = &repo_part[..slash];
    let repo_raw = &repo_part[slash + 1..];
    let repo = repo_raw.strip_suffix(".git").unwrap_or(repo_raw);
    let after_tree = &path[tree_idx + "/tree/".len()..];
    let (r, sub) = match after_tree.find('/') {
        Some(idx) => (
            after_tree[..idx].to_string(),
            Some(sanitize_subpath(&after_tree[idx + 1..])?),
        ),
        None => (after_tree.to_string(), None),
    };
    if owner.is_empty() || repo.is_empty() || r.is_empty() {
        return Ok(None);
    }
    Ok(Some(build_source(
        SourceKind::Git,
        format!("git@{host}:{owner}/{repo}.git"),
        Some(r),
        sub,
        frag_skill.map(str::to_string),
    )))
}

fn parse_source_subset(input: &str) -> Result<ParsedSource> {
    if is_local_path(input) {
        let cwd = std::env::current_dir().unwrap_or_else(|_| std::path::PathBuf::from("/"));
        let local = resolve_lexical(&cwd, input);
        return Ok(ParsedSource {
            kind: SourceKind::Local,
            url: local.clone(),
            subpath: None,
            local_path: Some(local),
            r#ref: None,
            skill_filter: None,
        });
    }
    let (without_fragment, _applied, frag_ref, frag_skill) = parse_fragment(input);
    let aliased = SOURCE_ALIASES
        .iter()
        .find(|(from, _)| *from == without_fragment)
        .map(|(_, to)| to.to_string())
        .unwrap_or_else(|| without_fragment.clone());
    parse_source_inner(input, frag_ref, frag_skill, &aliased)
}

/// JSON.stringify equivalent; `serde_json` maps are key-sorted, so emit the
/// domain keys in authored order (`source`, `skills`, `ref`) first.
fn stringify_entry(value: &Value) -> String {
    match value {
        Value::Array(items) => {
            let inner: Vec<String> = items.iter().map(stringify_entry).collect();
            format!("[{}]", inner.join(","))
        }
        Value::Object(map) => {
            let mut keys: Vec<&String> = Vec::new();
            for preferred in ["source", "skills", "ref"] {
                if let Some((key, _)) = map.get_key_value(preferred) {
                    keys.push(key);
                }
            }
            for key in map.keys() {
                if !keys.contains(&key) {
                    keys.push(key);
                }
            }
            let inner: Vec<String> = keys
                .iter()
                .map(|k| {
                    format!(
                        "{}:{}",
                        serde_json::to_string(k.as_str()).unwrap_or_default(),
                        stringify_entry(&map[*k])
                    )
                })
                .collect();
            format!("{{{}}}", inner.join(","))
        }
        other => serde_json::to_string(other).unwrap_or_default(),
    }
}

fn is_remote_kind(kind: &SourceKind) -> bool {
    matches!(
        kind,
        SourceKind::Github | SourceKind::Gitlab | SourceKind::Git
    )
}

/// Parse a package.json `skills` array into npm/remote requests plus diagnostics.
pub fn parse_skills_field(entries: &[Value], declarer: &str) -> Result<ParsedSkillsField> {
    let mut result = ParsedSkillsField {
        local: Vec::new(),
        npm: Vec::new(),
        remote: Vec::new(),
        errors: Vec::new(),
    };
    for raw_entry in entries {
        // Validate entry shape.
        let (source, skills, entry_ref): (String, Vec<String>, Option<String>) = match raw_entry {
            Value::String(s) => (s.clone(), Vec::new(), None),
            Value::Object(map) => {
                let Some(src) = map.get("source").and_then(|v| v.as_str()) else {
                    result.errors.push(diag(
                        "SKILLS_PACKAGE_SKILLS_INVALID_ENTRY",
                        format!(
                            "{declarer}: invalid \"skills\" entry {}",
                            stringify_entry(raw_entry)
                        ),
                    ));
                    continue;
                };
                let skills_val = map.get("skills");
                let valid_skills = match skills_val {
                    None | Some(Value::Null) => false,
                    _ => false,
                };
                let _ = valid_skills;
                let skills_list: Vec<String> = match skills_val {
                    None => Vec::new(),
                    Some(Value::Array(items)) if items.iter().all(|i| i.is_string()) => items
                        .iter()
                        .filter_map(|i| i.as_str().map(str::to_string))
                        .collect(),
                    Some(_) => {
                        result.errors.push(diag(
                            "SKILLS_PACKAGE_SKILLS_INVALID_ENTRY",
                            format!(
                                "{declarer}: invalid \"skills\" entry {}",
                                stringify_entry(raw_entry)
                            ),
                        ));
                        continue;
                    }
                };
                let ref_val = match map.get("ref") {
                    None => None,
                    Some(v) => match v.as_str() {
                        Some(s) => Some(s.to_string()),
                        None => {
                            result.errors.push(diag(
                                "SKILLS_PACKAGE_SKILLS_INVALID_ENTRY",
                                format!(
                                    "{declarer}: invalid \"skills\" entry {}",
                                    stringify_entry(raw_entry)
                                ),
                            ));
                            continue;
                        }
                    },
                };
                (src.to_string(), skills_list, ref_val)
            }
            _ => {
                result.errors.push(diag(
                    "SKILLS_PACKAGE_SKILLS_INVALID_ENTRY",
                    format!(
                        "{declarer}: invalid \"skills\" entry {}",
                        stringify_entry(raw_entry)
                    ),
                ));
                continue;
            }
        };

        if let Some(pkg) = source.strip_prefix("npm:") {
            if entry_ref.is_some() {
                result.errors.push(diag(
                    "SKILLS_PACKAGE_SKILLS_REF_NOT_ALLOWED",
                    format!("{declarer}: \"ref\" cannot be used with \"{source}\""),
                ));
            } else {
                result.npm.push(NpmSkillsEntry {
                    package: pkg.to_string(),
                    skills,
                });
            }
            continue;
        }

        let parsed = parse_source_subset(&source)?;
        if !is_remote_kind(&parsed.kind) {
            result.errors.push(diag(
                "SKILLS_PACKAGE_SKILLS_NOT_GIT_SOURCE",
                format!("{declarer}: \"{source}\" is not a git source"),
            ));
        } else if entry_ref.is_some() && parsed.r#ref.is_some() {
            result.errors.push(diag(
                "SKILLS_PACKAGE_SKILLS_DUPLICATE_REF",
                format!("{declarer}: \"{source}\" already has a ref; remove \"ref\""),
            ));
        } else {
            let mut skills_out = skills;
            if let Some(filter) = &parsed.skill_filter {
                skills_out.push(filter.clone());
            }
            let mut parsed_out = parsed;
            if entry_ref.is_some() {
                parsed_out.r#ref = entry_ref;
            }
            result.remote.push(RemoteSkillsRequest {
                source,
                skills: skills_out,
                parsed: Some(parsed_out),
            });
        }
    }
    Ok(result)
}
