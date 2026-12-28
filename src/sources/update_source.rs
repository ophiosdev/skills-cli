use crate::skills::sanitize::strip_terminal_escapes;
use crate::sources::git::is_commit_sha;
use crate::sources::parser::{parse_source, ParseSourceOptions};
use crate::types::SourceKind;
use crate::utils::url::encode_uri_component;
use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct UpdateSourceEntry {
    pub source: String,
    #[serde(rename = "sourceUrl", default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    #[serde(
        rename = "sourceType",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub source_type: Option<String>,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    #[serde(rename = "skillPath", default, skip_serializing_if = "Option::is_none")]
    pub skill_path: Option<String>,
    #[serde(
        rename = "sourceBaseUrl",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub source_base_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LocalUpdateSourceEntry {
    pub source: String,
    pub source_url: Option<String>,
    pub source_type: Option<String>,
    pub r#ref: Option<String>,
    pub skill_path: Option<String>,
    pub skill_name: Option<String>,
}

fn is_bare_shorthand(source: &str) -> bool {
    !source.contains(':') && !source.starts_with('.') && !source.starts_with('/')
}

fn is_generic_git_or_gitlab(source_type: Option<&str>) -> bool {
    matches!(source_type, Some("git") | Some("gitlab"))
}

fn non_empty(value: &Option<String>) -> Option<&str> {
    value.as_deref().filter(|s| !s.is_empty())
}

/// Collapse repeated slashes, mirroring `.replace(/\/+/g, '/')`.
fn collapse_slashes(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut prev_slash = false;
    for c in s.chars() {
        if c == '/' {
            if prev_slash {
                continue;
            }
            prev_slash = true;
        } else {
            prev_slash = false;
        }
        out.push(c);
    }
    out
}

/// Derive the skill's folder path from a SKILL.md-terminated skillPath.
/// Returns '' when the skill lives at the repo root.
fn derive_skill_folder(skill_path: &str) -> String {
    let collapsed = collapse_slashes(&skill_path.replace('\\', "/"));
    let without_file = if collapsed.len() >= 8
        && collapsed.is_char_boundary(collapsed.len() - 8)
        && collapsed[collapsed.len() - 8..].eq_ignore_ascii_case("skill.md")
    {
        let cut = collapsed.len() - 8;
        // (?:^|\/)skill\.md$ — the file must be a whole final segment.
        if cut == 0 || collapsed[..cut].ends_with('/') {
            &collapsed[..cut]
        } else {
            &collapsed[..]
        }
    } else {
        &collapsed[..]
    };
    without_file
        .strip_suffix('/')
        .unwrap_or(without_file)
        .to_string()
}

struct ParsedUrl {
    scheme: String,
    hostname: String,
    port: Option<String>,
    path: String,
    has_search: bool,
    has_hash: bool,
}

/// Minimal `URL.parse` stand-in: absolute URLs only (scheme://authority/...).
fn parse_url(url: &str) -> Option<ParsedUrl> {
    let scheme_end = url.find("://")?;
    let scheme = &url[..scheme_end];
    if scheme.is_empty()
        || !scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    {
        return None;
    }
    if url.chars().any(|c| c == ' ' || c.is_control()) {
        return None;
    }
    let rest = &url[scheme_end + 3..];
    let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
    let authority_raw = &rest[..authority_end];
    if authority_raw.is_empty() {
        return None;
    }
    let authority = match authority_raw.rfind('@') {
        Some(at) => &authority_raw[at + 1..],
        None => authority_raw,
    };
    let (hostname_raw, port) = if let Some(stripped) = authority.strip_prefix('[') {
        let end = stripped.find(']')?;
        let host = &stripped[..end];
        let after = &stripped[end + 1..];
        let port = after.strip_prefix(':').map(str::to_string);
        (host.to_string(), port)
    } else {
        match authority.rfind(':') {
            Some(colon)
                if authority[colon + 1..].chars().all(|c| c.is_ascii_digit())
                    && colon + 1 < authority.len() =>
            {
                (
                    authority[..colon].to_string(),
                    Some(authority[colon + 1..].to_string()),
                )
            }
            _ => (authority.to_string(), None),
        }
    };
    if hostname_raw.is_empty() {
        return None;
    }
    let tail = &rest[authority_end..];
    let path_end = tail.find(['?', '#']).unwrap_or(tail.len());
    let path = tail[..path_end].to_string();
    Some(ParsedUrl {
        scheme: scheme.to_ascii_lowercase(),
        hostname: hostname_raw.to_ascii_lowercase(),
        port,
        path,
        has_search: tail[path_end..].starts_with('?'),
        has_hash: tail.contains('#'),
    })
}

/// Whether a skill folder can be safely appended to the given source as a
/// subpath. Only true for folders the source-parser can tell apart from the
/// repository and ref: owner/repo shorthand or a github.com HTTPS URL. Full SSH
/// URLs and generic Git URLs cannot carry one.
fn supports_appended_subpath(source: &str, skill_path: &str) -> bool {
    // A literal # would start a Git ref fragment.
    if skill_path.contains('#') {
        return false;
    }
    // A file:// URL names a local repository root; appending the skill folder
    // would name a subdirectory that is not itself a cloneable repository.
    // Callers fall back to clone + locked-subpath discovery instead.
    if source.starts_with("git@")
        || source.starts_with("ssh://")
        || source.starts_with("file://")
        || source.ends_with(".git")
    {
        return false;
    }
    if source.starts_with("http://") || source.starts_with("https://") {
        // GitLab interprets extra path segments as nested groups.
        return parse_url(source).is_some_and(|parsed| parsed.hostname == "github.com");
    }
    true
}

/// `^[A-Za-z0-9-]+\/(?!\.\.?$)[A-Za-z0-9._-]+$` (parser::GITHUB_FULL_NAME).
fn matches_github_full_name(repo: &str) -> bool {
    let Some((owner, name)) = repo.split_once('/') else {
        return false;
    };
    if owner.is_empty() || !owner.chars().all(|c| c.is_ascii_alphanumeric() || c == '-') {
        return false;
    }
    if name.is_empty() || name == "." || name == ".." {
        return false;
    }
    name.chars()
        .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

fn normalize_github_source(source: &str, allow_shorthand: bool) -> Option<String> {
    let normalized_url =
        if source.len() >= 15 && source[..15].eq_ignore_ascii_case("git@github.com:") {
            format!("ssh://github.com/{}", &source[15..])
        } else if source.to_ascii_lowercase().starts_with("www.github.com/") {
            // Prefix replacement is case-insensitive in upstream but the remainder
            // keeps its original casing either way.
            format!("https://github.com/{}", &source["www.github.com/".len()..])
        } else if source.to_ascii_lowercase().starts_with("github.com/") {
            format!("https://github.com/{}", &source["github.com/".len()..])
        } else {
            source.to_string()
        };
    let mut repo_path = source.to_string();
    if let Some(parsed) = parse_url(&normalized_url) {
        let host = parsed.hostname.as_str();
        // URL drops default ports for special schemes (https:443, http:80).
        let port = match (parsed.scheme.as_str(), parsed.port.as_deref()) {
            ("https", Some("443")) | ("http", Some("80")) => None,
            _ => parsed.port.clone(),
        };
        let github_ssh_over_https =
            parsed.scheme == "ssh" && host == "ssh.github.com" && port.as_deref() == Some("443");
        let public_github = (host == "github.com" || host == "www.github.com")
            && matches!(parsed.scheme.as_str(), "http" | "https" | "ssh")
            && (port.is_none() || (parsed.scheme == "ssh" && port.as_deref() == Some("22")));
        if (!public_github && !github_ssh_over_https) || parsed.has_search || parsed.has_hash {
            return None;
        }
        repo_path = parsed
            .path
            .strip_prefix('/')
            .unwrap_or(&parsed.path)
            .to_string();
    } else if !allow_shorthand {
        return None;
    }
    let mut repo_name = repo_path
        .strip_suffix('/')
        .unwrap_or(&repo_path)
        .to_string();
    if repo_name.len() >= 4 && repo_name[repo_name.len() - 4..].eq_ignore_ascii_case(".git") {
        repo_name.truncate(repo_name.len() - 4);
    }
    if matches_github_full_name(&repo_name) {
        Some(repo_name.to_lowercase())
    } else {
        None
    }
}

fn kind_for(source_type: &str) -> Option<SourceKind> {
    match source_type {
        "github" => Some(SourceKind::Github),
        "gitlab" => Some(SourceKind::Gitlab),
        "git" => Some(SourceKind::Git),
        "local" => Some(SourceKind::Local),
        "well-known" => Some(SourceKind::WellKnown),
        "download" => Some(SourceKind::Download),
        _ => None,
    }
}

/// Match a source without replacing the repository URL or ref in the lock.
pub fn matches_update_source(entry: &UpdateSourceEntry, source: Option<&str>) -> bool {
    let Some(source) = source else {
        return true;
    };
    if non_empty(&entry.source_url) == Some(source)
        || non_empty(&entry.source_base_url) == Some(source)
    {
        return true;
    }

    // Older generic Git and GitLab locks could record an ambiguous owner/repo
    // in `source`. Match those entries using the original full URL instead.
    let is_ambiguous =
        is_generic_git_or_gitlab(entry.source_type.as_deref()) && is_bare_shorthand(source);
    if !is_ambiguous && source == entry.source {
        return true;
    }

    let entry_url = non_empty(&entry.source_url).unwrap_or(&entry.source);
    if matches!(entry.source_type.as_deref(), Some("github") | Some("git"))
        && !entry.source.is_empty()
    {
        let repo =
            normalize_github_source(entry_url, entry.source_type.as_deref() == Some("github"));
        if let Some(repo) = repo {
            return Some(repo.as_str()) == normalize_github_source(source, true).as_deref();
        }
    }

    if is_generic_git_or_gitlab(entry.source_type.as_deref())
        && (source.to_ascii_lowercase().starts_with("http://")
            || source.to_ascii_lowercase().starts_with("https://"))
    {
        let Ok(parsed) = parse_source(source, &ParseSourceOptions::default()) else {
            return false;
        };
        return entry.source_type.as_deref().and_then(kind_for) == Some(parsed.kind)
            && parsed.r#ref.is_none()
            && parsed.subpath.is_none()
            && parsed.skill_filter.is_none()
            && parsed.url == entry_url;
    }
    false
}

pub fn format_source_input(source_url: &str, r: Option<&str>) -> String {
    match r.filter(|v| !v.is_empty()) {
        Some(reference) => format!("{source_url}#{}", encode_uri_component(reference)),
        None => source_url.to_string(),
    }
}

/// Compare the two checked revisions, even if the upstream branch has since moved.
pub fn build_github_compare_url(
    clone_source: &str,
    installed: Option<&str>,
    upstream: Option<&str>,
) -> Option<String> {
    let installed = installed?;
    let upstream = upstream?;
    if installed == upstream || !is_commit_sha(installed) || !is_commit_sha(upstream) {
        return None;
    }
    let repo = normalize_github_source(clone_source, false)?;
    Some(format!(
        "https://github.com/{repo}/compare/{installed}..{upstream}"
    ))
}

fn get_local_source(
    source: &str,
    source_url: &Option<String>,
    source_type: Option<&str>,
) -> Option<String> {
    if let Some(url) = non_empty(source_url) {
        return Some(url.to_string());
    }
    // Older project locks normalized both generic Git and GitLab sources to an
    // owner/repo shorthand. Without the original URL, treating either one as a
    // source would incorrectly redirect the operation to GitHub.
    if is_generic_git_or_gitlab(source_type) && is_bare_shorthand(source) {
        return None;
    }
    Some(source.to_string())
}

fn get_source_for_entry(
    source: &str,
    source_url: &Option<String>,
    source_type: Option<&str>,
    prefer_source_url: bool,
) -> Option<String> {
    if let Some(kind) = source_type {
        if kind != "github" {
            return get_local_source(source, source_url, source_type);
        }
    }
    if prefer_source_url {
        if let Some(url) = non_empty(source_url) {
            return Some(url.to_string());
        }
    }
    Some(source.to_string())
}

fn format_source_with_path(
    source: Option<&str>,
    skill_path: Option<&str>,
    r: Option<&str>,
) -> Option<String> {
    let source = source?;
    let skill_path = skill_path.filter(|s| !s.is_empty());
    let Some(skill_path) = skill_path else {
        return Some(format_source_input(source, r));
    };
    if !supports_appended_subpath(source, skill_path) {
        return Some(format_source_input(source, r));
    }
    let folder = derive_skill_folder(skill_path);
    let joined = if folder.is_empty() {
        source.to_string()
    } else {
        format!("{source}/{folder}")
    };
    Some(format_source_input(&joined, r))
}

/// Build a cloneable repository URL for project update source checks.
pub fn build_local_clone_source(entry: &LocalUpdateSourceEntry) -> Option<String> {
    let source = get_local_source(
        &entry.source,
        &entry.source_url,
        entry.source_type.as_deref(),
    )?;
    if entry.source_type.as_deref() == Some("github") && is_bare_shorthand(&source) {
        let bare = source.strip_suffix(".git").unwrap_or(&source);
        return Some(format!("https://github.com/{bare}.git"));
    }
    Some(source)
}

pub fn should_use_full_depth_for_update(entry: &LocalUpdateSourceEntry) -> bool {
    let Some(skill_path) = entry.skill_path.as_deref().filter(|s| !s.is_empty()) else {
        return false;
    };
    match get_source_for_entry(
        &entry.source,
        &entry.source_url,
        entry.source_type.as_deref(),
        false,
    ) {
        Some(source) => !supports_appended_subpath(&source, skill_path),
        None => false,
    }
}

/// The locked skill folder to discover from when the install source cannot
/// carry it (generic Git and SSH URLs). The whole repository is cloned, so the
/// folder is applied after cloning instead, and a same-name mirror elsewhere in
/// the repository is never picked up.
pub fn locked_subpath_for_update(entry: &LocalUpdateSourceEntry) -> Option<String> {
    if !should_use_full_depth_for_update(entry) {
        return None;
    }
    let skill_path = entry.skill_path.as_deref().filter(|s| !s.is_empty())?;
    let folder = derive_skill_folder(skill_path);
    if folder.is_empty() {
        None
    } else {
        Some(folder)
    }
}

fn local_as_update_entry(entry: &LocalUpdateSourceEntry) -> UpdateSourceEntry {
    UpdateSourceEntry {
        source: entry.source.clone(),
        source_url: entry.source_url.clone(),
        source_type: entry.source_type.clone(),
        r#ref: entry.r#ref.clone(),
        skill_path: entry.skill_path.clone(),
        source_base_url: None,
    }
}

/// Build the source argument for `skills add` during update.
/// Uses shorthand form for path-targeted updates to avoid branch/path ambiguity.
pub fn build_update_install_source(entry: &UpdateSourceEntry) -> Option<String> {
    let prefer_source_url = entry.skill_path.as_deref().is_none_or(|s| s.is_empty());
    let source = get_source_for_entry(
        &entry.source,
        &entry.source_url,
        entry.source_type.as_deref(),
        prefer_source_url,
    );
    format_source_with_path(
        source.as_deref(),
        entry.skill_path.as_deref(),
        entry.r#ref.as_deref(),
    )
}

/// Build the source argument for `skills add` during project-level update.
/// Returns null for legacy generic-Git or GitLab lock entries whose source was
/// normalized to an ambiguous owner/repo shorthand. Those entries lack the
/// original host, so reinterpreting them as GitHub would be unsafe.
pub fn build_local_update_source(entry: &LocalUpdateSourceEntry) -> Option<String> {
    let _ = local_as_update_entry(entry);
    let source = get_local_source(
        &entry.source,
        &entry.source_url,
        entry.source_type.as_deref(),
    );
    format_source_with_path(
        source.as_deref(),
        entry.skill_path.as_deref(),
        entry.r#ref.as_deref(),
    )
}

/// Quote a value for copy-paste shell hints, or `None` when it cannot be
/// safely represented.
pub fn shell_quote(value: &str, windows: bool) -> Option<String> {
    if value.contains(['\t', '\r', '\n', '\u{2028}', '\u{2029}']) {
        return None;
    }
    let text = strip_terminal_escapes(value);
    let is_word = |c: char| c.is_ascii_alphanumeric() || c == '_';
    let starts_safely = text
        .chars()
        .next()
        .map(|c| is_word(c) || matches!(c, '.' | '/'))?;
    if starts_safely
        && text
            .chars()
            .all(|c| is_word(c) || matches!(c, '.' | '/' | ':' | '@' | '+' | '-'))
    {
        return Some(text);
    }
    if !windows {
        return Some(format!("'{}'", text.replace('\'', "'\\''")));
    }
    // Windows users may paste hints into cmd.exe or PowerShell; only
    // double-quote values safe in both.
    let safe = text.chars().all(|c| {
        c.is_alphanumeric()
            || unicode_mark(c)
            || matches!(
                c,
                ' ' | '.' | '_' | ':' | '/' | '@' | '+' | '#' | '\'' | '\\' | '-'
            )
    });
    (safe && !text.ends_with('\\')).then(|| format!("\"{text}\""))
}

/// Combining marks used by decomposed Latin names; other marks are treated as
/// unsafe, which only omits the hint.
fn unicode_mark(c: char) -> bool {
    matches!(c, '\u{300}'..='\u{36f}' | '\u{1ab0}'..='\u{1aff}' | '\u{1dc0}'..='\u{1dff}' | '\u{3099}' | '\u{309a}')
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReinstallSkill {
    pub name: String,
    pub skill_name: Option<String>,
    pub install_mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReinstallCommands {
    pub commands: Vec<String>,
    pub omitted: Vec<ReinstallSkill>,
}

fn quote_reinstall_arg(value: &str, windows: bool) -> Option<String> {
    let clean = strip_terminal_escapes(value);
    // A leading `-` would be parsed as an option, and `*` selects all skills.
    if clean.starts_with('-') || clean == "*" {
        return None;
    }
    shell_quote(value, windows)
}

/// `skills add` commands that reinstall `skills` from `source`, plus the skills
/// that no command can safely name.
pub fn build_reinstall_commands(
    source: &str,
    skills: &[ReinstallSkill],
    is_global: bool,
    windows: bool,
) -> ReinstallCommands {
    let Some(quoted_source) = quote_reinstall_arg(source, windows) else {
        return ReinstallCommands {
            commands: Vec::new(),
            omitted: skills.to_vec(),
        };
    };
    // `--rename` accepts a single skill, so each renamed skill gets its own command.
    let mut groups: Vec<Vec<&ReinstallSkill>> = Vec::new();
    for skill in skills {
        let existing = groups.iter_mut().find(|group| {
            skill.skill_name.is_none()
                && group[0].skill_name.is_none()
                && group[0].install_mode == skill.install_mode
        });
        match existing {
            Some(group) => group.push(skill),
            None => groups.push(vec![skill]),
        }
    }
    let mut result = ReinstallCommands::default();
    for group in groups {
        let first = group[0];
        let quoted_rename = if first.skill_name.is_some() {
            let Some(rename) = quote_reinstall_arg(&first.name, windows) else {
                result.omitted.extend(group.into_iter().cloned());
                continue;
            };
            Some(rename)
        } else {
            None
        };
        let mut quoted_skills: Vec<String> = Vec::new();
        for skill in &group {
            let selector = skill.skill_name.as_deref().unwrap_or(&skill.name);
            match quote_reinstall_arg(selector, windows) {
                Some(quoted) => quoted_skills.push(quoted),
                None => result.omitted.push((*skill).clone()),
            }
        }
        if quoted_skills.is_empty() {
            continue;
        }
        let mut command = format!(
            "skills add {quoted_source} --skill {}",
            quoted_skills.join(" ")
        );
        if let Some(rename) = quoted_rename {
            command.push_str(&format!(" --rename {rename}"));
        }
        if first.install_mode.as_deref() == Some("copy") {
            command.push_str(" --copy");
        }
        if is_global {
            command.push_str(" -g");
        }
        command.push_str(" -y");
        result.commands.push(command);
    }
    result
}
