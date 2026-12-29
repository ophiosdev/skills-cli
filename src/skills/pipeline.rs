//! Fetch -> install -> lock pipeline (shared install engine).
//! Telemetry (`trackSourceInstall` and friends) is intentionally absent:
//! tracking was removed from the port; lock/install behavior otherwise
//! follows the upstream original.

use crate::agents::definitions::{get_agent_skills_dir_map, get_all_subagent_skills_dirs};
use crate::commands::update::update::warn_skill_skipped;
use crate::diagnostics::{format_error, warn, Diagnostic, Result};
use crate::lock::global::{add_skills_to_lock, get_github_token, SkillLockEntry};
use crate::lock::local::{
    add_skills_to_local_lock, compute_skill_file_hash, compute_skill_folder_hash,
    pin_local_skill_commits, read_local_lock_for_pinning, LocalSkillLockEntry,
};
use crate::security::commit_policy::{check_commit_policy, commit_policy};
use crate::skills::discovery::{
    discover_skills, filter_skills, filter_skills_for_add, get_skill_display_name,
    get_skill_search_dirs, is_skill_glob, is_subpath_safe, parse_skill_md, DiscoverSkillsOptions,
    ParseSkillMdOptions,
};
use crate::skills::frontmatter::set_frontmatter_name;
use crate::skills::hash::{
    collect_skill_folder_files, hash_skill_files, is_excluded_path, HashedFile,
};
use crate::skills::sanitize::{sanitize_metadata, sanitize_name, strip_terminal_escapes};
use crate::skills::targets::{
    diagnostic_detail, err_line, is_json_mode, log_warn, out_line, spinner_clear, spinner_start,
    spinner_stop, target_display_name, target_key, InstallTarget,
};
use crate::sources::blob::{
    fetch_repo_tree, fetch_tree_commit, find_skill_md_paths, get_skill_folder_hash_from_tree,
    skill_md_contents_match_tree, take_last_blob_fallback, to_skill_slug, try_blob_install,
    BlobFallback, BlobInstallResult, BlobSkill, SkillSnapshotFile, TryBlobInstallOptions,
    BLOB_ALLOWED_OWNERS, BLOB_ALLOWED_REPOS,
};
use crate::sources::download::{download_source, DownloadSourceOptions};
use crate::sources::git::{
    cleanup_temp_dir, clone_repo, fetch_submodules, get_head_commit, list_clone_links,
    list_mapped_submodule_paths, CloneOptions,
};
use crate::sources::parser::{get_owner_repo, parse_source, ParseSourceOptions};
use crate::sources::update_source::{
    build_local_clone_source, build_local_update_source, LocalUpdateSourceEntry,
};
use crate::sources::wellknown::{
    compute_well_known_skill_digest, WellKnownSkill, WELL_KNOWN_PROVIDER,
};
use crate::types::{AgentType, InstallMode, ParsedSource as ParsedSourceT, Skill, SourceKind};
use crate::utils::concurrency::{fetch_concurrency, group_values_preserving, map_concurrent};
use crate::utils::paths::is_skill_within;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicI32, Ordering};
use std::sync::Mutex;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DownloadRoot {
    pub url: String,
    pub root_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResolvedSkills {
    pub skills: Vec<Skill>,
    pub temp_dir: Option<PathBuf>,
    pub blob_result: Option<BlobInstallResult>,
    pub blob_fallback: Option<BlobFallback>,
    pub root_dir: Option<PathBuf>,
    pub commit: Option<String>,
    pub downloads: Vec<DownloadRoot>,
    /// Blob skills by (current) name, for install/hash via the snapshot.
    pub blob_skills: HashMap<String, BlobSkill>,
    /// Well-known skills by install name, for install/lock.
    pub well_known_skills: HashMap<String, WellKnownSkill>,
    /// Pre-selection candidates (blob path only): folder-named stand-ins so
    /// add can compute exclusions/skips before snapshot downloads.
    pub candidates: Vec<Skill>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DownloadLockFields {
    pub source: String,
    pub source_url: String,
    pub source_type: String,
    pub skill_path: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstallPlacement {
    pub global: bool,
    pub targets: Vec<InstallTarget>,
    pub mode: InstallMode,
    pub cwd: Option<PathBuf>,
    /// Agents whose missing project folder may be created (upstream
    /// `createMissingAgentRoot`), on top of `set_create_missing_roots`.
    pub create_missing_roots: Vec<AgentType>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SourceRequest {
    pub parsed: ParsedSourceT,
    pub skills: Vec<String>,
    pub full_depth: bool,
    pub include_internal: bool,
    pub include_duplicate_names: bool,
    pub max_index_bytes: Option<u64>,
    /// Locked SKILL.md paths to read directly instead of walking the repository.
    pub skill_paths: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FetchedSource {
    pub parsed: ParsedSourceT,
    pub resolved: Option<ResolvedSkills>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstalledSkill {
    pub skill: Skill,
    pub hash: String,
    pub subagents: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FetchedInstallOutcome {
    pub installed: Vec<InstalledSkill>,
    pub failed: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TargetInstallResult {
    pub skill: String,
    pub agent: AgentType,
    pub subagent: Option<String>,
    pub plugin_name: Option<String>,
    pub success: bool,
    pub error: Option<String>,
    pub path: String,
    pub canonical_path: Option<String>,
    pub mode: String,
    pub skipped: bool,
    pub skip_reason: Option<String>,
    pub symlink_failed: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResolveSkillsOptions {
    pub include_internal: bool,
    pub full_depth: bool,
    pub requested_skills: Vec<String>,
    /// `add` accepts glob selectors; internal/API callers keep exact matching.
    pub cli_skill_patterns: bool,
    /// Exclusion patterns (add path): enables pre-download blob selection.
    pub exclude: Vec<String>,
    pub include_duplicate_names: bool,
    /// Shared clone dir for a fetchSources batch (same url+ref group).
    pub shared_temp_dir: Option<PathBuf>,
    /// Commit policy result for `shared_temp_dir`, checked once per clone.
    pub shared_commit: Option<Result<String>>,
    /// Locked SKILL.md paths to read directly instead of walking the repository.
    pub skill_paths: Vec<String>,
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedUrlParts {
    pub scheme: String,
    pub username: String,
    pub password: String,
    pub hostname: String,
    pub pathname: String,
    pub search: String,
    pub origin: String,
}

/// Minimal URL splitter covering the shapes the pipeline inspects
/// (`scheme://[user[:pass]@]host[:port]/path?query#hash`).
pub(crate) fn parse_url_parts(raw: &str) -> Option<ParsedUrlParts> {
    let (scheme, rest) = raw.split_once("://")?;
    if scheme.is_empty()
        || !scheme
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
        || !scheme
            .chars()
            .next()
            .is_some_and(|c| c.is_ascii_alphabetic())
    {
        return None;
    }
    let (authority, path_and_rest) = match rest.find('/') {
        Some(i) => (&rest[..i], &rest[i..]),
        None => (rest, ""),
    };
    let (userinfo, hostport) = match authority.rsplit_once('@') {
        Some((user, host)) => (Some(user), host),
        None => (None, authority),
    };
    let (username, password) = match userinfo {
        Some(u) => match u.split_once(':') {
            Some((n, p)) => (n.to_string(), p.to_string()),
            None => (u.to_string(), String::new()),
        },
        None => (String::new(), String::new()),
    };
    let hostname = if hostport.starts_with('[') {
        hostport[..=hostport.find(']')?].to_string()
    } else {
        hostport.split(':').next().unwrap_or("").to_string()
    };
    if hostname.is_empty() {
        return None;
    }
    let no_fragment = path_and_rest.split('#').next().unwrap_or("");
    let (pathname, search) = match no_fragment.find('?') {
        Some(i) => (&no_fragment[..i], &no_fragment[i..]),
        None => (no_fragment, ""),
    };
    Some(ParsedUrlParts {
        scheme: scheme.to_string(),
        username,
        password,
        hostname,
        pathname: if pathname.is_empty() {
            "/".to_string()
        } else {
            pathname.to_string()
        },
        search: search.to_string(),
        origin: format!("{scheme}://{authority}"),
    })
}

/// SKILLS_DOWNLOAD_URL transport seam (mirrors sources/download): rewrite
/// scheme+authority only, preserving path/query. Lock identity keeps the
/// original URL; only fetches use the rewritten one.
pub(crate) fn rewrite_transport_url(url: &str) -> String {
    let Ok(seam) = std::env::var("SKILLS_DOWNLOAD_URL") else {
        return url.to_string();
    };
    let seam = seam.trim();
    if seam.is_empty() {
        return url.to_string();
    }
    let (Some(seam_parts), Some(orig)) = (parse_url_parts(seam), parse_url_parts(url)) else {
        return url.to_string();
    };
    // Rebuild seam base (scheme://authority + seam path without trailing /).
    let seam_base = format!(
        "{}{}",
        seam_parts.origin,
        seam_parts.pathname.trim_end_matches('/')
    );
    let seam_base = seam_base.trim_end_matches('/').to_string();
    let path = if orig.pathname == "/" && orig.search.is_empty() {
        "/".to_string()
    } else {
        format!("{}{}", orig.pathname, orig.search)
    };
    format!("{seam_base}{path}")
}

pub fn is_github_com_source(parsed: &ParsedSourceT) -> bool {
    if parsed.kind == SourceKind::Github {
        return true;
    }
    let host: Option<String> = if let Some(rest) = parsed.url.strip_prefix("git@") {
        rest.split(':').next().map(|s| s.to_string())
    } else {
        parse_url_parts(&parsed.url).map(|p| p.hostname)
    };
    let normalized = host.map(|h| h.to_lowercase().trim_end_matches('.').to_string());
    matches!(normalized.as_deref(), Some("github.com")) || {
        normalized
            .as_deref()
            .is_some_and(|h| h.ends_with(".github.com"))
    }
}

pub fn get_lock_source(url: &str, normalized_source: Option<&str>) -> String {
    if url.starts_with("git@") || url.starts_with("ssh://") {
        return url.to_string();
    }
    if !(url.starts_with("http://") || url.starts_with("https://")) {
        return normalized_source.unwrap_or_default().to_string();
    }
    match parse_url_parts(url) {
        Some(parts) if parts.hostname != "github.com" => url.to_string(),
        _ => normalized_source.unwrap_or_default().to_string(),
    }
}

pub(crate) fn source_kind_str(kind: &SourceKind) -> &'static str {
    match kind {
        SourceKind::Github => "github",
        SourceKind::Gitlab => "gitlab",
        SourceKind::Git => "git",
        SourceKind::Local => "local",
        SourceKind::WellKnown => "well-known",
        SourceKind::Download => "download",
    }
}

pub fn get_project_lock_source_url(source_type: &str, url: &str) -> String {
    if source_type == "git" || source_type == "gitlab" {
        url.to_string()
    } else {
        String::new()
    }
}

pub(crate) fn get_project_lock_source(parsed: &ParsedSourceT) -> String {
    let source = get_lock_source(&parsed.url, get_owner_repo(parsed).as_deref());
    if source.is_empty() {
        parsed.url.clone()
    } else {
        source
    }
}

/// Path of a skill's SKILL.md within the download unpacked at `root_dir`,
/// with `/` separators.
pub(crate) fn download_skill_path(
    root_dir: &Path,
    skill_dir: &Path,
    skill_md_file: &str,
) -> String {
    let folder = relative_posix(root_dir, skill_dir);
    if folder.is_empty() || folder == "." {
        skill_md_file.to_string()
    } else {
        format!("{folder}/{skill_md_file}")
    }
}

fn relative_posix(base: &Path, target: &Path) -> String {
    match target.strip_prefix(base) {
        Ok(rel) => rel
            .components()
            .map(|c| c.as_os_str().to_string_lossy().into_owned())
            .collect::<Vec<_>>()
            .join("/"),
        Err(_) => {
            // Lexical fallback for differing representations of the same path.
            let base_s = base.to_string_lossy().replace('\\', "/");
            let target_s = target.to_string_lossy().replace('\\', "/");
            match target_s.strip_prefix(&base_s) {
                Some(rest) => rest.trim_start_matches('/').to_string(),
                None => target_s,
            }
        }
    }
}

fn find_download_root<'a>(roots: &'a [DownloadRoot], skill: &Skill) -> Option<&'a DownloadRoot> {
    let mut matching: Option<&DownloadRoot> = None;
    for root in roots {
        if is_inside_root(&root.root_dir, &skill.path)
            && matching
                .map(|m| root.root_dir.as_os_str().len() > m.root_dir.as_os_str().len())
                .unwrap_or(true)
        {
            matching = Some(root);
        }
    }
    matching
}

fn relative_skill_path(root: &Path, skill: &Skill) -> Option<String> {
    let skill_md_file = skill.skill_md_file.as_deref().unwrap_or("SKILL.md");
    if skill.path == root.to_string_lossy() {
        return Some(skill_md_file.to_string());
    }
    let rest = Path::new(&skill.path).strip_prefix(root).ok()?;
    let rel_path = rest
        .components()
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .collect::<Vec<_>>()
        .join("/");
    if rel_path.is_empty() {
        return Some(skill_md_file.to_string());
    }
    Some(format!("{rel_path}/{skill_md_file}"))
}

fn get_skill_repo_path(resolved: &ResolvedSkills, skill: &Skill) -> Option<String> {
    if let Some(blob_result) = &resolved.blob_result {
        if let Some(blob) = blob_result.skills.iter().find(|b| {
            b.name == skill.name
                || skill
                    .renamed_from
                    .as_deref()
                    .is_some_and(|source| source == b.name)
        }) {
            return Some(blob.repo_path.clone());
        }
    }
    resolved
        .temp_dir
        .as_ref()
        .and_then(|temp_dir| relative_skill_path(temp_dir, skill))
}

/// Source-relative SKILL.md path for matching a locked `skillPath` across
/// repos, downloads, and local roots.
pub(crate) fn get_skill_source_path(resolved: &ResolvedSkills, skill: &Skill) -> Option<String> {
    if !resolved.downloads.is_empty() {
        if let Some(root) = find_download_root(&resolved.downloads, skill) {
            return Some(download_skill_path(
                &root.root_dir,
                Path::new(&skill.path),
                skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
            ));
        }
    }
    get_skill_repo_path(resolved, skill).or_else(|| {
        resolved
            .root_dir
            .as_ref()
            .and_then(|root_dir| relative_skill_path(root_dir, skill))
    })
}

fn is_inside_root(root_dir: &Path, skill_path: &str) -> bool {
    let rel = relative_posix(root_dir, Path::new(skill_path));
    !rel.starts_with("..") && !Path::new(&rel).is_absolute()
}

fn is_lockable_download_url(raw_url: &str) -> bool {
    parse_url_parts(raw_url).is_some_and(|parts| {
        parts.search.is_empty() && parts.username.is_empty() && parts.password.is_empty()
    })
}

fn redact_url(raw_url: &str) -> String {
    match parse_url_parts(raw_url) {
        Some(parts) => format!("{}{}", parts.origin, parts.pathname),
        None => raw_url.to_string(),
    }
}

fn is_notion_pack_url_local(url: &str) -> bool {
    url.starts_with("notion://packs/") && url.len() > "notion://packs/".len()
}

/// Lock fields per downloaded skill (aligned with `skills` by index).
pub(crate) fn download_lock_fields(
    roots: &[DownloadRoot],
    skills: &[Skill],
) -> Vec<Option<DownloadLockFields>> {
    let mut fields: Vec<Option<DownloadLockFields>> = vec![None; skills.len()];
    let mut unlockable: Vec<(String, Vec<String>)> = Vec::new();
    for (index, skill) in skills.iter().enumerate() {
        let Some(root) = find_download_root(roots, skill) else {
            continue;
        };
        if !is_lockable_download_url(&root.url) {
            match unlockable.iter_mut().find(|(u, _)| u == &root.url) {
                Some((_, names)) => names.push(skill.name.clone()),
                None => unlockable.push((root.url.clone(), vec![skill.name.clone()])),
            }
            continue;
        }
        let source = if is_notion_pack_url_local(&root.url) {
            "notion".to_string()
        } else {
            root.url.clone()
        };
        fields[index] = Some(DownloadLockFields {
            source,
            source_url: root.url.clone(),
            source_type: "download".to_string(),
            skill_path: download_skill_path(
                &root.root_dir,
                Path::new(&skill.path),
                skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
            ),
        });
    }
    for (url, skill_names) in unlockable {
        warn(&Diagnostic::new(
            "SKILLS_DOWNLOAD_NOT_LOCKED",
            format!(
                "Not recording {} in the lock file: {} has a query string or credentials, which may be secret",
                skill_names.join(", "),
                redact_url(&url)
            ),
        ));
    }
    fields
}

/// Exclusion flags with upstream set semantics: a pattern first tries a literal
/// (exact/slug) name match across all skills; only when nothing matches
/// literally is it treated as a glob.
pub(crate) fn excluded_skill_flags(
    skills: &[Skill],
    patterns: &[String],
    slug_literal: bool,
) -> Vec<bool> {
    let mut flags = vec![false; skills.len()];
    for pattern in patterns {
        if pattern == "*" {
            flags.iter_mut().for_each(|f| *f = true);
            continue;
        }
        let name = pattern.replace("\\,", ",");
        let mut literal =
            crate::skills::discovery::filter_skills(skills, std::slice::from_ref(&name));
        if literal.is_empty() && slug_literal {
            // Blob folder candidates: match by snapshot slug so a literal
            // frontmatter name like `core[api]` still hits folder `coreapi`.
            let wanted = to_skill_slug(&name);
            if !wanted.is_empty() {
                literal = skills
                    .iter()
                    .filter(|s| to_skill_slug(&get_skill_display_name(s)) == wanted)
                    .cloned()
                    .collect();
            }
        }
        if !literal.is_empty() {
            let literal_keys: HashSet<(&str, &str)> = literal
                .iter()
                .map(|m| (m.name.as_str(), m.path.as_str()))
                .collect();
            for (flag, skill) in flags.iter_mut().zip(skills.iter()) {
                if literal_keys.contains(&(skill.name.as_str(), skill.path.as_str())) {
                    *flag = true;
                }
            }
        } else if crate::skills::discovery::is_skill_glob(pattern) {
            for (flag, skill) in flags.iter_mut().zip(skills.iter()) {
                if crate::skills::discovery::match_skill_glob(
                    pattern,
                    &get_skill_display_name(skill),
                ) {
                    *flag = true;
                }
            }
        }
    }
    flags
}

// ---------------------------------------------------------------------------
// Ref-counted shared temp dirs + exit-code accumulator
// ---------------------------------------------------------------------------

static SHARED_TEMP_REFS: Mutex<Option<HashMap<PathBuf, usize>>> = Mutex::new(None);
static PROCESS_EXIT_CODE: AtomicI32 = AtomicI32::new(0);

pub(crate) fn note_exit_code(code: i32) {
    PROCESS_EXIT_CODE.store(code, Ordering::SeqCst);
}

pub(crate) fn take_exit_code() -> i32 {
    PROCESS_EXIT_CODE.swap(0, Ordering::SeqCst)
}

fn shared_refs() -> std::sync::MutexGuard<'static, Option<HashMap<PathBuf, usize>>> {
    SHARED_TEMP_REFS.lock().unwrap_or_else(|e| e.into_inner())
}

fn release_temp_dir(temp_dir: Option<&Path>) {
    let Some(dir) = temp_dir else { return };
    {
        let mut refs = shared_refs();
        if let Some(map) = refs.as_mut() {
            if let Some(count) = map.get(dir) {
                if *count > 1 {
                    map.insert(dir.to_path_buf(), count - 1);
                    return;
                }
                map.remove(dir);
            }
        }
    }
    cleanup(Some(dir));
}

pub fn cleanup(temp_dir: Option<&Path>) {
    if let Some(dir) = temp_dir {
        remove_shared_clone_state(dir);
        let _ = cleanup_temp_dir(dir);
    }
}

// Blob skill registry for source_skill_hash (it takes only a Skill).
static BLOB_REGISTRY: Mutex<Option<HashMap<String, BlobSkill>>> = Mutex::new(None);

fn register_blob_skills(skills: &[BlobSkill]) {
    let mut guard = BLOB_REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    let map = guard.get_or_insert_with(HashMap::new);
    for skill in skills {
        map.insert(skill.name.clone(), skill.clone());
    }
}

fn lookup_blob_skill(name: &str) -> Option<BlobSkill> {
    let guard = BLOB_REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().and_then(|m| m.get(name).cloned())
}

/// Root skills of a clone whose blob install locked only `SKILL.md`, by clone
/// folder and skill name.
static LOCKED_ROOT_FILES: Mutex<Option<HashMap<(PathBuf, String), BlobSkill>>> = Mutex::new(None);

/// Reduce a cloned root-level skill to `SKILL.md` when its blob install locked
/// only that file (upstream `withLockedScope`).
pub(crate) fn keep_locked_scope(
    resolved: &ResolvedSkills,
    skill: &Skill,
    entry: Option<&LocalSkillLockEntry>,
) {
    let Some(contents) = skill.raw_content.as_ref().filter(|c| !c.is_empty()) else {
        return;
    };
    let is_clone_root = resolved.temp_dir.as_deref() == Some(Path::new(&skill.path));
    let locked_file_only =
        entry.is_some_and(|e| e.computed_hash_scope.as_deref() == Some("skill-file"));
    if !locked_file_only || !is_clone_root {
        return;
    }
    let path = skill
        .skill_md_file
        .clone()
        .unwrap_or_else(|| "SKILL.md".to_string());
    let blob = BlobSkill {
        name: skill.name.clone(),
        description: skill.description.clone(),
        raw_content: contents.clone(),
        metadata: skill.metadata.clone(),
        files: vec![SkillSnapshotFile {
            path: path.clone(),
            contents: contents.clone(),
        }],
        executables: HashSet::new(),
        snapshot_hash: hash_skill_files(&[HashedFile {
            path: path.clone(),
            content: contents.clone().into_bytes(),
        }])
        .unwrap_or_default(),
        repo_path: path,
    };
    LOCKED_ROOT_FILES
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .get_or_insert_with(HashMap::new)
        .insert((PathBuf::from(&skill.path), skill.name.clone()), blob);
}

fn locked_root_file(skill: &Skill) -> Option<BlobSkill> {
    let guard = LOCKED_ROOT_FILES.lock().unwrap_or_else(|e| e.into_inner());
    guard
        .as_ref()?
        .get(&(PathBuf::from(&skill.path), skill.name.clone()))
        .cloned()
}

// Placement side-channels (the stub InstallPlacement has no callback fields;
// add/well-known set these around install_to_targets on the calling thread).
thread_local! {
    static CREATE_MISSING_ROOTS: RefCell<HashSet<AgentType>> = RefCell::new(HashSet::new());
    static SKIP_PAIRS: RefCell<HashSet<(String, String)>> = RefCell::new(HashSet::new());
    /// Frozen lock captured for the upstream `installFromSource` post-install
    /// check (well-known skills are hashed only once installed).
    /// shortcut: no frozenLock parameter reaches this layer in the port, so
    /// capture it from `--frozen-lockfile` argv at placement time; remove
    /// when callers pass the lock explicitly.
    static FROZEN_LOCK: RefCell<Option<crate::lock::local::LocalSkillLockFile>> =
        const { RefCell::new(None) };
}
use std::cell::RefCell;

pub(crate) fn set_create_missing_roots(roots: HashSet<AgentType>) {
    CREATE_MISSING_ROOTS.with(|c| *c.borrow_mut() = roots);
    let frozen = std::env::args_os().any(|arg| arg == "--frozen-lockfile");
    let lock = if frozen {
        crate::lock::local::read_local_lock(None, false).ok()
    } else {
        None
    };
    FROZEN_LOCK.with(|c| *c.borrow_mut() = lock);
}

pub(crate) fn set_skip_pairs(pairs: HashSet<(String, String)>) {
    SKIP_PAIRS.with(|c| *c.borrow_mut() = pairs);
}

pub(crate) fn clear_placement_side_channels() {
    CREATE_MISSING_ROOTS.with(|c| c.borrow_mut().clear());
    SKIP_PAIRS.with(|c| c.borrow_mut().clear());
    FROZEN_LOCK.with(|c| *c.borrow_mut() = None);
}

// ---------------------------------------------------------------------------
// resolveSkills
// ---------------------------------------------------------------------------

fn missing_requested_skill(found: &[Skill], options: &ResolveSkillsOptions) -> bool {
    options.requested_skills.iter().any(|name| {
        name != "*"
            && (if options.cli_skill_patterns {
                filter_skills_for_add(found, std::slice::from_ref(name))
            } else {
                filter_skills(found, std::slice::from_ref(name))
            })
            .is_empty()
    })
}

fn discover_in(
    dir: &Path,
    parsed: &ParsedSourceT,
    options: &ResolveSkillsOptions,
) -> Result<Vec<Skill>> {
    if !options.skill_paths.is_empty() {
        let (exact, missing) = crate::skills::discovery::discover_skills_at_paths(
            dir,
            &options.skill_paths,
            options.include_internal,
        )?;
        if missing.is_empty() {
            return Ok(exact);
        }
        // A locked path is gone (moved or deleted). Walk the repo so moved
        // skills can be relocated, preserving duplicate names for ambiguity
        // detection and keeping exact matches.
        let discovered = discover_skills(
            dir,
            parsed.subpath.as_deref(),
            &DiscoverSkillsOptions {
                include_internal: options.include_internal,
                full_depth: true,
                include_duplicate_names: true,
                ..Default::default()
            },
        )?;
        let exact_dirs: HashSet<PathBuf> = exact
            .iter()
            .map(|skill| crate::agents::definitions::resolve_path(Path::new(&skill.path)))
            .collect();
        let mut out = exact;
        out.extend(discovered.into_iter().filter(|skill| {
            !exact_dirs.contains(&crate::agents::definitions::resolve_path(Path::new(
                &skill.path,
            )))
        }));
        return Ok(out);
    }
    let opts = DiscoverSkillsOptions {
        include_internal: options.include_internal,
        full_depth: options.full_depth,
        include_duplicate_names: options.include_duplicate_names,
        ..Default::default()
    };
    let found = discover_skills(dir, parsed.subpath.as_deref(), &opts)?;
    if !options.full_depth && missing_requested_skill(&found, options) {
        let deep = DiscoverSkillsOptions {
            full_depth: true,
            ..opts
        };
        return discover_skills(dir, parsed.subpath.as_deref(), &deep);
    }
    Ok(found)
}

// --- lazy submodule fetching for cloned sources (upstream #2935) ---

#[derive(Default)]
struct SharedCloneSubmoduleState {
    fetched: HashSet<String>,
    fetch_failed: bool,
}

static SHARED_CLONE_LOCKS: Mutex<Option<HashMap<PathBuf, std::sync::Arc<Mutex<()>>>>> =
    Mutex::new(None);
static SHARED_CLONE_SUBMODULE_STATE: Mutex<
    Option<HashMap<PathBuf, std::sync::Arc<Mutex<SharedCloneSubmoduleState>>>>,
> = Mutex::new(None);

fn with_shared_clone_lock<T>(repo_dir: &Path, f: impl FnOnce() -> T) -> T {
    let lock = {
        let mut guard = SHARED_CLONE_LOCKS.lock().unwrap_or_else(|e| e.into_inner());
        guard
            .get_or_insert_with(HashMap::new)
            .entry(repo_dir.to_path_buf())
            .or_insert_with(|| std::sync::Arc::new(Mutex::new(())))
            .clone()
    };
    let _guard = lock.lock().unwrap_or_else(|e| e.into_inner());
    f()
}

fn shared_clone_state(repo_dir: &Path) -> std::sync::Arc<Mutex<SharedCloneSubmoduleState>> {
    let mut guard = SHARED_CLONE_SUBMODULE_STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    guard
        .get_or_insert_with(HashMap::new)
        .entry(repo_dir.to_path_buf())
        .or_insert_with(|| std::sync::Arc::new(Mutex::new(SharedCloneSubmoduleState::default())))
        .clone()
}

fn remove_shared_clone_state(dir: &Path) {
    let mut guard = SHARED_CLONE_SUBMODULE_STATE
        .lock()
        .unwrap_or_else(|e| e.into_inner());
    if let Some(map) = guard.as_mut() {
        map.remove(dir);
    }
}

fn fetch_into(
    state: &mut SharedCloneSubmoduleState,
    dir: &Path,
    submodules: &[String],
    paths: &[String],
) -> bool {
    let pending: Vec<String> = paths
        .iter()
        .filter(|p| !state.fetched.contains(*p))
        .cloned()
        .collect();
    if state.fetch_failed || pending.is_empty() {
        return !state.fetch_failed;
    }
    let all = state.fetched.is_empty() && pending.len() == submodules.len();
    for path in &pending {
        state.fetched.insert(path.clone());
    }
    if !fetch_submodules(dir, if all { None } else { Some(&pending) }, true) {
        state.fetch_failed = true;
        if !all {
            fetch_submodules(dir, None, false);
        }
    }
    !state.fetch_failed
}

/// Lexical relative path from `from_dir` to `to` (with `..` segments).
fn relative_lexical(from_dir: &Path, to: &Path) -> PathBuf {
    use std::path::Component;
    let tokens = |p: &Path| -> Vec<String> {
        p.components()
            .map(|c| match c {
                Component::RootDir => "/".to_string(),
                Component::Prefix(pr) => pr.as_os_str().to_string_lossy().into_owned(),
                Component::CurDir => ".".to_string(),
                Component::ParentDir => "..".to_string(),
                Component::Normal(s) => s.to_string_lossy().into_owned(),
            })
            .collect()
    };
    let from = tokens(from_dir);
    let dest = tokens(to);
    let mut common = 0;
    while common < from.len() && common < dest.len() && from[common] == dest[common] {
        common += 1;
    }
    let mut out = PathBuf::new();
    for _ in common..from.len() {
        out.push("..");
    }
    for seg in &dest[common..] {
        out.push(seg);
    }
    out
}

fn is_inside(path: &Path, dir: &Path) -> bool {
    let rel = relative_lexical(dir, path);
    !rel.components()
        .any(|c| matches!(c, std::path::Component::ParentDir))
        && !rel.is_absolute()
}

enum RepoPathResolution {
    Inside(PathBuf),
    Submodule,
}

fn is_windows_drive_path(s: &str) -> bool {
    let b = s.as_bytes();
    b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && (b[2] == b'\\' || b[2] == b'/')
}

/// Resolve a repo-relative path strictly within `real_repo` without probing
/// symlink targets outside the clone. `Submodule` when resolution enters an
/// unfetched submodule, `None` when a symlink escapes or cycles.
fn resolve_repo_path(
    real_repo: &Path,
    rel_path: &str,
    unfetched_submodules: &HashSet<String>,
) -> Option<RepoPathResolution> {
    use std::collections::VecDeque;
    let mut queue: VecDeque<String> = rel_path
        .split(['\\', '/'])
        .filter(|part| !part.is_empty() && *part != ".")
        .map(|s| s.to_string())
        .collect();
    let mut resolved: Vec<String> = Vec::new();
    let mut symlink_hops = 0usize;
    let mut missing = false;

    while let Some(part) = queue.pop_front() {
        if part == ".." {
            if resolved.is_empty() {
                return None;
            }
            resolved.pop();
            continue;
        }
        resolved.push(part);
        if unfetched_submodules.contains(&resolved.join("/")) {
            return Some(RepoPathResolution::Submodule);
        }
        if missing {
            continue;
        }
        let current_abs = resolved
            .iter()
            .fold(real_repo.to_path_buf(), |acc, seg| acc.join(seg));
        let Ok(entry) = std::fs::symlink_metadata(&current_abs) else {
            missing = true;
            continue;
        };
        if entry.file_type().is_symlink() {
            symlink_hops += 1;
            if symlink_hops > 40 {
                return None;
            }
            let Ok(target) = std::fs::read_link(&current_abs) else {
                return None;
            };
            let target_str = target.to_string_lossy().into_owned();
            if target.is_absolute() || is_windows_drive_path(&target_str) {
                return None;
            }
            resolved.pop();
            let target_segments: Vec<String> = target_str
                .split(['\\', '/'])
                .filter(|p| !p.is_empty() && *p != ".")
                .map(|s| s.to_string())
                .collect();
            for seg in target_segments.iter().rev() {
                queue.push_front(seg.clone());
            }
        }
    }

    Some(RepoPathResolution::Inside(
        resolved
            .iter()
            .fold(real_repo.to_path_buf(), |acc, seg| acc.join(seg)),
    ))
}

fn has_unfetched_submodule_link(
    real_repo: &Path,
    symlinks: &[String],
    submodules: &[String],
    fetched: &HashSet<String>,
) -> bool {
    let unfetched: HashSet<String> = submodules
        .iter()
        .filter(|p| !fetched.contains(*p))
        .cloned()
        .collect();
    if unfetched.is_empty() || symlinks.is_empty() {
        return false;
    }
    symlinks.iter().any(|path| {
        matches!(
            resolve_repo_path(real_repo, path, &unfetched),
            Some(RepoPathResolution::Submodule)
        )
    })
}

fn searched_submodules(
    repo_dir: &Path,
    real_repo: &Path,
    search_path: &Path,
    submodules: &[String],
) -> Vec<String> {
    let submodule_set: HashSet<String> = submodules.iter().cloned().collect();
    let mut search_dirs: Vec<(PathBuf, usize)> = Vec::new();
    for sd in get_skill_search_dirs(search_path) {
        if !is_inside(&sd.dir, repo_dir) {
            continue;
        }
        let rel = relative_lexical(repo_dir, &sd.dir)
            .to_string_lossy()
            .into_owned();
        match resolve_repo_path(real_repo, &rel, &submodule_set) {
            Some(RepoPathResolution::Submodule) => return submodules.to_vec(),
            Some(RepoPathResolution::Inside(path)) => search_dirs.push((path, sd.depth)),
            None => {}
        }
    }
    submodules
        .iter()
        .filter(|path| {
            let submodule = real_repo.join(path);
            search_dirs.iter().any(|(dir, depth)| {
                is_inside(dir, &submodule)
                    || (is_inside(&submodule, dir)
                        && relative_lexical(dir, &submodule).components().count() <= *depth)
            })
        })
        .cloned()
        .collect()
}

fn submodules_in_skills(real_repo: &Path, submodules: &[String], skills: &[Skill]) -> Vec<String> {
    let skill_dirs: Vec<PathBuf> = skills
        .iter()
        .map(|skill| {
            std::fs::canonicalize(&skill.path).unwrap_or_else(|_| PathBuf::from(&skill.path))
        })
        .collect();
    submodules
        .iter()
        .filter(|path| {
            let joined = real_repo.join(path);
            skill_dirs.iter().any(|dir| is_inside(&joined, dir))
        })
        .cloned()
        .collect()
}

fn discover_clone(
    dir: &Path,
    parsed: &ParsedSourceT,
    options: &ResolveSkillsOptions,
) -> Result<Vec<Skill>> {
    if let Some(sub) = &parsed.subpath {
        if !is_subpath_safe(dir, sub) {
            return discover_in(dir, parsed, options);
        }
    }
    let Some((submodules, symlinks)) = list_clone_links(dir) else {
        fetch_submodules(dir, None, true);
        return discover_in(dir, parsed, options);
    };
    if submodules.is_empty() {
        return discover_in(dir, parsed, options);
    }

    let mut local_state = SharedCloneSubmoduleState::default();
    let shared_arc = if options.shared_temp_dir.is_some() {
        Some(shared_clone_state(dir))
    } else {
        None
    };
    let mut shared_guard = shared_arc
        .as_ref()
        .map(|arc| arc.lock().unwrap_or_else(|e| e.into_inner()));
    let state: &mut SharedCloneSubmoduleState = match shared_guard.as_mut() {
        Some(guard) => guard,
        None => &mut local_state,
    };

    if !options.full_depth {
        let mapped: HashSet<String> = list_mapped_submodule_paths(dir).into_iter().collect();
        if submodules.iter().all(|p| mapped.contains(p)) {
            if let Ok(real_repo) = std::fs::canonicalize(dir) {
                let search_path = match &parsed.subpath {
                    Some(sub) => dir.join(sub),
                    None => dir.to_path_buf(),
                };
                let searched_paths =
                    searched_submodules(dir, &real_repo, &search_path, &submodules);
                let fetched_searched = fetch_into(state, dir, &submodules, &searched_paths);
                let fetched_snapshot = state.fetched.clone();
                if fetched_searched
                    && !has_unfetched_submodule_link(
                        &real_repo,
                        &symlinks,
                        &submodules,
                        &fetched_snapshot,
                    )
                {
                    let warnings_rc =
                        std::rc::Rc::new(std::cell::RefCell::new(Vec::<Diagnostic>::new()));
                    let warnings_handler = {
                        let rc = warnings_rc.clone();
                        move |warning: &Diagnostic| {
                            rc.borrow_mut().push(warning.clone());
                        }
                    };
                    let searched =
                        crate::diagnostics::with_warning_handler(warnings_handler, || {
                            let opts = DiscoverSkillsOptions {
                                include_internal: options.include_internal,
                                full_depth: options.full_depth,
                                include_duplicate_names: options.include_duplicate_names,
                                known_skill_dirs: Vec::new(),
                                skip_full_search: true,
                            };
                            discover_skills(dir, parsed.subpath.as_deref(), &opts)
                        })?;
                    if !searched.is_empty() && !missing_requested_skill(&searched, options) {
                        let in_skills = submodules_in_skills(&real_repo, &submodules, &searched);
                        if fetch_into(state, dir, &submodules, &in_skills) {
                            for warning in warnings_rc.borrow().iter() {
                                warn(warning);
                            }
                            return Ok(searched);
                        }
                    }
                }
            }
        }
    }

    fetch_into(state, dir, &submodules, &submodules);
    discover_in(dir, parsed, options)
}

fn blob_skill_to_skill(blob: &BlobSkill) -> Skill {
    let skill_md_file = blob
        .repo_path
        .rsplit('/')
        .next()
        .filter(|s| !s.is_empty())
        .map(|s| s.to_string());
    Skill {
        name: blob.name.clone(),
        description: blob.description.clone(),
        path: String::new(),
        raw_content: Some(blob.raw_content.clone()),
        plugin_name: None,
        plugin_names: Vec::new(),
        metadata: blob.metadata.clone(),
        renamed_from: None,
        skill_md_file,
    }
}

fn blob_candidates_from_tree(
    parsed: &ParsedSourceT,
    owner_repo: &str,
) -> Option<(crate::sources::blob::RepoTree, Vec<String>)> {
    let tree = fetch_repo_tree(owner_repo, None).ok()?;
    let paths = find_skill_md_paths(&tree, parsed.subpath.as_deref(), &[]);
    if paths.iter().any(|p| !p.contains('/')) {
        return None; // root-level skill: folder approximation unavailable
    }
    Some((tree, paths))
}

fn folder_of_repo_path(repo_path: &str) -> String {
    let segments: Vec<&str> = repo_path.split('/').collect();
    if segments.len() >= 2 {
        segments[segments.len() - 2].to_string()
    } else {
        String::new()
    }
}

/// Pre-download blob selection (add path with exclusions): enumerate tree
/// folders, select by folder name, then fetch one snapshot per selected
/// skill via skill_filter. Returns Ok(None) when the caller should use the
/// single-call blob path or clone.
enum BlobSelection {
    Resolved(Box<ResolvedSkills>),
    FallToClone,
    UseSingleCall,
}

fn try_blob_per_skill(
    parsed: &ParsedSourceT,
    owner_repo: &str,
    options: &ResolveSkillsOptions,
) -> Result<BlobSelection> {
    let Some((tree, paths)) = blob_candidates_from_tree(parsed, owner_repo) else {
        return Ok(BlobSelection::UseSingleCall);
    };
    let mut candidates: Vec<Skill> = Vec::new();
    for path in &paths {
        candidates.push(Skill {
            name: folder_of_repo_path(path),
            path: path.clone(),
            ..Default::default()
        });
    }
    let requested: &[String] = if options.requested_skills.iter().any(|s| s == "*") {
        &[]
    } else {
        &options.requested_skills
    };
    // A selector matching no candidate means the blob snapshot cannot be
    // the source of truth for selection (upstream: selectSkills returns null).
    for selector in requested {
        if filter_skills_for_add(&candidates, std::slice::from_ref(selector)).is_empty() {
            return Ok(BlobSelection::FallToClone);
        }
    }
    let excluded_flags = excluded_skill_flags(&candidates, &options.exclude, true);
    let available: Vec<Skill> = candidates
        .iter()
        .zip(excluded_flags.iter())
        .filter(|(_, ex)| !**ex)
        .map(|(s, _)| s.clone())
        .collect();
    let selected: Vec<Skill> = if requested.is_empty() {
        available.clone()
    } else {
        let mut matched: Vec<Skill> = Vec::new();
        for selector in requested {
            for m in filter_skills_for_add(&candidates, std::slice::from_ref(selector)) {
                if available
                    .iter()
                    .any(|a| a.name == m.name && a.path == m.path)
                    && !matched.iter().any(|a| a.name == m.name && a.path == m.path)
                {
                    matched.push(m);
                }
            }
        }
        // Keep candidate order.
        available
            .iter()
            .filter(|a| matched.iter().any(|m| m.name == a.name && m.path == a.path))
            .cloned()
            .collect()
    };

    // upstream selectSkills gate: every candidate's raw SKILL.md must match its
    // tree SHA before any snapshot download, or metadata could change
    // which skills a literal exclusion selects.
    if !skill_md_contents_match_tree(owner_repo, &tree, &paths) {
        return Ok(BlobSelection::FallToClone);
    }

    let commit = fetch_tree_commit(owner_repo, &tree).ok().flatten();
    if selected.is_empty() {
        return Ok(BlobSelection::Resolved(Box::new(ResolvedSkills {
            skills: Vec::new(),
            blob_result: Some(BlobInstallResult {
                skills: Vec::new(),
                tree,
                commit,
            }),
            candidates,
            ..Default::default()
        })));
    }

    let mut blob_skills: Vec<BlobSkill> = Vec::new();
    let mut last_tree: Option<crate::sources::blob::RepoTree> = None;
    let mut last_commit: Option<String> = None;
    for candidate in &selected {
        let folder = candidate.name.clone();
        let result = try_blob_install(
            owner_repo,
            &TryBlobInstallOptions {
                subpath: parsed.subpath.clone(),
                skill_filter: Some(folder),
                r#ref: parsed.r#ref.clone(),
                include_internal: options.include_internal,
            },
        );
        match result {
            Ok(Some(res)) => {
                last_commit = res.commit.clone();
                last_tree = Some(res.tree.clone());
                for skill in res.skills {
                    if !blob_skills.iter().any(|s| s.name == skill.name) {
                        blob_skills.push(skill);
                    }
                }
            }
            Ok(None) => {}
            Err(_) => {}
        }
    }
    let fallback = take_last_blob_fallback();
    if blob_skills.is_empty() {
        return Ok(BlobSelection::FallToClone);
    }
    register_blob_skills(&blob_skills);
    let skills: Vec<Skill> = blob_skills.iter().map(blob_skill_to_skill).collect();
    let mut blob_map: HashMap<String, BlobSkill> = HashMap::new();
    for skill in &blob_skills {
        blob_map.insert(skill.name.clone(), skill.clone());
    }
    Ok(BlobSelection::Resolved(Box::new(ResolvedSkills {
        skills,
        blob_result: Some(BlobInstallResult {
            skills: blob_skills,
            tree: last_tree.unwrap_or(tree),
            commit: last_commit.or(commit),
        }),
        blob_fallback: fallback,
        blob_skills: blob_map,
        candidates,
        ..Default::default()
    })))
}

pub(crate) fn resolve_skills(
    parsed: &ParsedSourceT,
    options: &ResolveSkillsOptions,
) -> Result<ResolvedSkills> {
    let mut skills: Vec<Skill> = Vec::new();
    let mut blob_result: Option<BlobInstallResult> = None;
    let mut blob_fallback: Option<BlobFallback> = None;
    let mut temp_dir: Option<PathBuf> = None;
    let mut discovered_root: Option<PathBuf> = None;
    let mut downloads: Vec<DownloadRoot> = Vec::new();
    let mut commit: Option<String> = None;
    let mut blob_skills_map: HashMap<String, BlobSkill> = HashMap::new();
    let mut candidates: Vec<Skill> = Vec::new();

    let discover = |dir: &Path,
                    parsed: &ParsedSourceT,
                    options: &ResolveSkillsOptions|
     -> Result<Vec<Skill>> {
        spinner_start("Discovering skills…");
        let found = discover_in(dir, parsed, options)?;
        Ok(found)
    };

    let clone_and_discover = |parsed: &ParsedSourceT,
                              options: &ResolveSkillsOptions,
                              temp_dir: &mut Option<PathBuf>,
                              commit: &mut Option<String>,
                              discovered_root: &mut Option<PathBuf>|
     -> Result<Vec<Skill>> {
        spinner_start("Cloning repository…");
        out_line("Cloning repository…");
        let dir = match &options.shared_temp_dir {
            Some(shared) => shared.clone(),
            None => {
                let cloned = clone_repo(
                    &parsed.url,
                    parsed.r#ref.as_deref(),
                    &CloneOptions {
                        subpath: parsed.subpath.clone(),
                    },
                )?;
                *temp_dir = Some(cloned.clone());
                cloned
            }
        };
        if options.shared_temp_dir.is_some() {
            *temp_dir = Some(dir.clone());
        }
        *commit = match (&options.shared_commit, commit_policy()) {
            (Some(checked), _) => Some(checked.clone()?),
            (None, Some(policy)) => Some(check_commit_policy(&dir, &parsed.url, &policy)?),
            (None, None) => get_head_commit(&dir).ok().flatten(),
        };
        spinner_stop("Repository cloned");
        spinner_start("Discovering skills…");
        *discovered_root = Some(dir.clone());
        if options.shared_temp_dir.is_some() {
            with_shared_clone_lock(&dir, || discover_clone(&dir, parsed, options))
        } else {
            discover_clone(&dir, parsed, options)
        }
    };

    let result: Result<()> = (|| {
        match parsed.kind {
            SourceKind::Local => {
                let local: &str = parsed.local_path.as_deref().unwrap_or(&parsed.url);
                discovered_root = Some(PathBuf::from(local));
                skills = discover(&PathBuf::from(local), parsed, options)?;
            }
            SourceKind::WellKnown | SourceKind::Download => {
                // Locked Notion URLs go through ntn (handled by the notion
                // module); everything else is a plain download.
                if is_notion_pack_url_local(&parsed.url) {
                    return Err(Diagnostic::new(
                        "SKILLS_NOTION_CLI_MISSING",
                        "Notion CLI (ntn) is required. Install it from:\nhttps://developers.notion.com/cli/get-started/overview\nThen run `ntn login`.",
                    ));
                }
                spinner_start("Downloading source...");
                let downloaded = download_source(&parsed.url, &DownloadSourceOptions::default())?;
                if !is_json_mode() {
                    spinner_stop(&format!(
                        "Downloaded {}",
                        if downloaded.kind == "skill-md" {
                            "SKILL.md file"
                        } else {
                            "archive"
                        }
                    ));
                }
                skills = discover(&downloaded.root_dir, parsed, options)?;
                temp_dir = Some(downloaded.temp_dir);
                downloads.push(DownloadRoot {
                    url: parsed.url.clone(),
                    root_dir: downloaded.root_dir.clone(),
                });
                discovered_root = Some(downloaded.root_dir);
            }
            SourceKind::Github
                if !options.full_depth
                    && options.skill_paths.is_empty()
                    // Snapshots are chosen by folder; duplicate names need every SKILL.md.
                    && !options.include_duplicate_names
                    && commit_policy().is_none() =>
            {
                let owner_repo = get_owner_repo(parsed);
                let owner = owner_repo
                    .as_deref()
                    .and_then(|s| s.split('/').next())
                    .map(|s| s.to_lowercase());
                let self_hosted = owner_repo
                    .as_deref()
                    .is_some_and(|s| BLOB_ALLOWED_REPOS.contains(&s.to_lowercase().as_str()));
                let eligible = owner_repo.is_some()
                    && owner.is_some()
                    && (self_hosted
                        || owner
                            .as_deref()
                            .is_some_and(|o| BLOB_ALLOWED_OWNERS.contains(&o)));
                let mut attempted_blob = false;
                if eligible {
                    let owner_repo =
                        owner_repo.expect("BUG: eligible requires owner_repo to be Some");
                    attempted_blob = true;
                    spinner_start("Fetching skills…");
                    if !options.exclude.is_empty() {
                        match try_blob_per_skill(parsed, &owner_repo, options)? {
                            BlobSelection::Resolved(resolved) => {
                                let resolved = *resolved;
                                skills = resolved.skills;
                                blob_result = resolved.blob_result;
                                blob_fallback = resolved.blob_fallback;
                                blob_skills_map = resolved.blob_skills;
                                candidates = resolved.candidates;
                                commit = resolved.commit;
                                return Ok(());
                            }
                            BlobSelection::FallToClone => {
                                blob_fallback = take_last_blob_fallback();
                                skills = clone_and_discover(
                                    parsed,
                                    options,
                                    &mut temp_dir,
                                    &mut commit,
                                    &mut discovered_root,
                                )?;
                                return Ok(());
                            }
                            BlobSelection::UseSingleCall => {}
                        }
                    }
                    let skill_filter = match &parsed.skill_filter {
                        Some(f) if options.cli_skill_patterns && is_skill_glob(f) => None,
                        other => other.clone(),
                    };
                    let result = try_blob_install(
                        &owner_repo,
                        &TryBlobInstallOptions {
                            subpath: parsed.subpath.clone(),
                            skill_filter,
                            r#ref: parsed.r#ref.clone(),
                            include_internal: options.include_internal,
                        },
                    )?;
                    blob_fallback = take_last_blob_fallback();
                    let mut blob_opt = result;
                    if let Some(res) = &blob_opt {
                        let converted: Vec<Skill> =
                            res.skills.iter().map(blob_skill_to_skill).collect();
                        if missing_requested_skill(&converted, options) {
                            blob_opt = None;
                        }
                    }
                    if let Some(res) = blob_opt {
                        register_blob_skills(&res.skills);
                        for skill in &res.skills {
                            blob_skills_map.insert(skill.name.clone(), skill.clone());
                        }
                        commit = res.commit.clone();
                        skills = res.skills.iter().map(blob_skill_to_skill).collect();
                        if !is_json_mode() {
                            let found = skills.len();
                            spinner_stop(&format!(
                                "Found {} skill{}",
                                crate::ui::color::PC.green(&found.to_string()),
                                if found > 1 { "s" } else { "" }
                            ));
                        }
                        blob_result = Some(res);
                        return Ok(());
                    }
                    if matches!(
                        blob_fallback.as_ref().and_then(|f| f.reason.as_ref()),
                        Some(crate::sources::blob::BlobFallbackReason::RateLimited)
                    ) {
                        let warning =
                            "GitHub API rate limit reached, falling back to git clone (slower)";
                        if crate::ui::prompts::is_quiet() {
                            log_warn(warning);
                        } else if is_json_mode() {
                            err_line(warning);
                        } else {
                            spinner_stop(warning);
                        }
                        if get_github_token().is_none() {
                            diagnostic_detail(&crate::ui::color::PC.dim(
                                "Tip: run `gh auth login` or set GITHUB_TOKEN to use the fast path.",
                            ));
                        }
                        attempted_blob = false;
                    }
                }
                let _ = attempted_blob;
                skills = clone_and_discover(
                    parsed,
                    options,
                    &mut temp_dir,
                    &mut commit,
                    &mut discovered_root,
                )?;
            }
            _ => {
                skills = clone_and_discover(
                    parsed,
                    options,
                    &mut temp_dir,
                    &mut commit,
                    &mut discovered_root,
                )?;
            }
        }
        Ok(())
    })();

    // Per-skill blob selection returns early with its own ResolvedSkills.
    // (Handled via the closure above storing into locals for other paths;
    // the per-skill branch writes through `skills`/`blob_*` locals instead
    // when it resolves — see try_blob_per_skill integration below.)
    if let Err(error) = result {
        spinner_clear();
        if options.shared_temp_dir.is_none() {
            cleanup(temp_dir.as_deref());
        }
        return Err(error);
    }

    Ok(ResolvedSkills {
        skills,
        temp_dir,
        blob_result,
        blob_fallback,
        root_dir: discovered_root,
        commit,
        downloads,
        blob_skills: blob_skills_map,
        well_known_skills: HashMap::new(),
        candidates,
    })
}

// ---------------------------------------------------------------------------
// Rename helpers
// ---------------------------------------------------------------------------

pub(crate) fn source_skill_name(skill: &Skill) -> String {
    match &skill.renamed_from {
        Some(original) => original.clone(),
        None => get_skill_display_name(skill),
    }
}

/// The lock's `skillName` for a renamed skill; empty for one installed as-is.
pub(crate) fn locked_source_name(skill: &Skill) -> String {
    skill.renamed_from.clone().unwrap_or_default()
}

pub fn rename_skill(skill: &Skill, name: &str) -> Skill {
    let original = skill
        .renamed_from
        .clone()
        .unwrap_or_else(|| get_skill_display_name(skill));
    if name == skill.name {
        return skill.clone();
    }
    let mut renamed = skill.clone();
    renamed.name = name.to_string();
    if name == original {
        renamed.renamed_from = None;
    } else {
        renamed.renamed_from = Some(original);
    }
    renamed
}

pub(crate) fn rename_multiple_error(count: usize) -> Diagnostic {
    Diagnostic::new(
        "SKILLS_RENAME_MULTIPLE_SKILLS",
        format!("--rename installs one skill under a new name, but {count} skills were selected."),
    )
}

// ---------------------------------------------------------------------------
// installToTargets
// ---------------------------------------------------------------------------

fn mode_str(mode: InstallMode) -> String {
    match mode {
        InstallMode::Symlink => "symlink".to_string(),
        InstallMode::Copy => "copy".to_string(),
    }
}

fn canonical_path_for(
    skill_name: &str,
    agent: AgentType,
    placement: &InstallPlacement,
    cwd: &Path,
) -> PathBuf {
    let owns = crate::agents::definitions::owns_canonical_dir(agent);
    if owns && placement.mode == InstallMode::Symlink {
        crate::agents::installer::get_agent_base_dir(agent, placement.global, Some(cwd), None)
            .join(sanitize_name(skill_name))
    } else {
        crate::agents::installer::get_canonical_skills_dir(placement.global, Some(cwd))
            .join(sanitize_name(skill_name))
    }
}

#[expect(
    clippy::too_many_arguments,
    reason = "internal result builder; callers pass install outcome fields directly"
)]
fn build_result(
    skill: &Skill,
    target: &InstallTarget,
    success: bool,
    error: Option<String>,
    path: String,
    canonical_path: Option<String>,
    mode: String,
    skipped: bool,
    skip_reason: Option<String>,
    symlink_failed: bool,
) -> TargetInstallResult {
    TargetInstallResult {
        skill: get_skill_display_name(skill),
        agent: target.agent,
        subagent: target.subagent.clone(),
        plugin_name: skill.plugin_name.clone(),
        success,
        error,
        path,
        canonical_path,
        mode,
        skipped,
        skip_reason,
        symlink_failed,
    }
}

fn derive_skip_state(
    skill: &Skill,
    target: &InstallTarget,
    placement: &InstallPlacement,
    cwd: &Path,
    create_missing: bool,
    returned_path: &Path,
) -> (bool, Option<String>, Option<String>, bool) {
    // Returns (skipped, skip_reason, canonical_path, symlink_failed).
    let name = get_skill_display_name(skill);
    let agent_dir = crate::agents::installer::get_install_path(
        &name,
        target.agent,
        &crate::agents::installer::InstallOptions {
            global: placement.global,
            cwd: Some(cwd.to_path_buf()),
            subagent: target.subagent.clone(),
            ..Default::default()
        },
    );
    let canonical = canonical_path_for(&name, target.agent, placement, cwd);
    let should_skip = crate::agents::installer::should_skip_project_agent_dir(
        target.agent,
        placement.global,
        cwd,
        create_missing,
    );
    if placement.mode == InstallMode::Copy {
        if should_skip && !agent_dir.exists() {
            return (
                true,
                Some("missing-agent-project-directory".to_string()),
                None,
                false,
            );
        }
        return (false, None, None, false);
    }
    // Symlink mode.
    let reads_canonical =
        placement.global && crate::agents::definitions::reads_canonical_globally(target.agent);
    if reads_canonical {
        return (
            false,
            None,
            Some(canonical.to_string_lossy().into_owned()),
            false,
        );
    }
    if should_skip && crate::agents::definitions::owns_canonical_dir(target.agent) {
        // Nothing was written, so there is no canonical copy to report.
        return (
            true,
            Some("missing-agent-project-directory".to_string()),
            None,
            false,
        );
    }
    if should_skip && returned_path == canonical {
        return (
            true,
            Some("missing-agent-project-directory".to_string()),
            Some(canonical.to_string_lossy().into_owned()),
            false,
        );
    }
    // Source-overlap skip: installer returns the agent dir untouched.
    if !skill.path.is_empty()
        && crate::agents::installer::paths_overlap(Path::new(&skill.path), &agent_dir)
    {
        return (true, None, None, false);
    }
    let symlink_failed = agent_dir.exists()
        && !std::fs::symlink_metadata(&agent_dir)
            .map(|m| m.file_type().is_symlink())
            .unwrap_or(false)
        && agent_dir != canonical;
    let canonical_opt = if canonical == agent_dir {
        None
    } else {
        Some(canonical.to_string_lossy().into_owned())
    };
    (false, None, canonical_opt, symlink_failed)
}

pub fn install_to_targets(
    resolved: &ResolvedSkills,
    skills: &[Skill],
    placement: &InstallPlacement,
) -> Result<Vec<TargetInstallResult>> {
    let cwd = placement
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    let create_roots: HashSet<AgentType> = CREATE_MISSING_ROOTS.with(|c| c.borrow().clone());
    let skip_pairs: HashSet<(String, String)> = SKIP_PAIRS.with(|c| c.borrow().clone());
    let creates_root = |agent: AgentType| {
        create_roots.contains(&agent) || placement.create_missing_roots.contains(&agent)
    };

    let mut results: Vec<TargetInstallResult> = Vec::new();
    for skill in skills {
        let targets: Vec<InstallTarget> = placement
            .targets
            .iter()
            .filter(|t| !skip_pairs.contains(&(get_skill_display_name(skill), target_key(t))))
            .cloned()
            .collect();
        if targets.is_empty() {
            continue;
        }
        let create_all_roots = placement.mode == InstallMode::Copy
            && targets.iter().all(|t| {
                crate::agents::installer::should_skip_project_agent_dir(
                    t.agent,
                    placement.global,
                    &cwd,
                    creates_root(t.agent),
                )
            });
        let mut renamed_paths: Vec<PathBuf> = Vec::new();
        for target in &targets {
            let create_missing = create_all_roots || creates_root(target.agent);
            let options = crate::agents::installer::InstallOptions {
                global: placement.global,
                cwd: Some(cwd.clone()),
                subagent: target.subagent.clone(),
                mode: Some(placement.mode),
                create_missing_agent_root: create_missing,
            };
            let install_result: crate::diagnostics::Result<PathBuf> = if let Some(wk) =
                well_known_payload(resolved, skill)
            {
                crate::agents::installer::install_well_known_skill_for_agent(
                    &wk,
                    target.agent,
                    &options,
                )
            } else if let Some(blob) = {
                let display = get_skill_display_name(skill);
                let source_name = source_skill_name(skill);
                locked_root_file(skill)
                    .or_else(|| {
                        resolved
                            .blob_skills
                            .get(&display)
                            .or_else(|| resolved.blob_skills.get(&skill.name))
                            .or_else(|| resolved.blob_skills.get(&source_name))
                            .cloned()
                    })
                    .or_else(|| {
                        if resolved.blob_result.is_some() {
                            lookup_blob_skill(&display).or_else(|| lookup_blob_skill(&source_name))
                        } else {
                            None
                        }
                    })
            } {
                let mut blob = blob;
                if blob.name != skill.name || skill.renamed_from.is_some() {
                    blob.name = skill.name.clone();
                    for file in &mut blob.files {
                        if file.path.eq_ignore_ascii_case("SKILL.md")
                            || file
                                .path
                                .rsplit('/')
                                .next()
                                .is_some_and(|b| b.eq_ignore_ascii_case("skill.md"))
                        {
                            if let Ok(updated) = set_frontmatter_name(&file.contents, &skill.name) {
                                file.contents = updated;
                            }
                        }
                    }
                }
                crate::agents::installer::install_blob_skill_for_agent(
                    &blob,
                    target.agent,
                    &options,
                )
            } else if skill.path.is_empty() && skill.raw_content.is_some() {
                // Well-known-shaped skill without a registry entry
                // (rawContent stand-in from unit-test fixtures).
                let content = skill.raw_content.clone().unwrap_or_default();
                let mut files = HashMap::new();
                files.insert(
                    "SKILL.md".to_string(),
                    crate::sources::wellknown::WellKnownFileContent {
                        content,
                        executable: false,
                    },
                );
                let wk = WellKnownSkill {
                    files,
                    executables: HashSet::new(),
                    index_entry: crate::sources::wellknown::WellKnownSkillEntry {
                        name: skill.name.clone(),
                        description: skill.description.clone(),
                        ..Default::default()
                    },
                    name: skill.name.clone(),
                };
                crate::agents::installer::install_well_known_skill_for_agent(
                    &wk,
                    target.agent,
                    &options,
                )
            } else {
                crate::agents::installer::install_skill_for_agent(skill, target.agent, &options)
            };

            let built = match install_result {
                Ok(path) => {
                    let (skipped, skip_reason, canonical_path, symlink_failed) =
                        derive_skip_state(skill, target, placement, &cwd, create_missing, &path);
                    let path_str = path.to_string_lossy().into_owned();
                    if skill.renamed_from.is_some() && !(skipped && skip_reason.is_none()) {
                        if let Some(c) = &canonical_path {
                            renamed_paths.push(PathBuf::from(c));
                        }
                        renamed_paths.push(path);
                    }
                    build_result(
                        skill,
                        target,
                        true,
                        None,
                        path_str,
                        canonical_path,
                        mode_str(placement.mode),
                        skipped,
                        skip_reason,
                        symlink_failed,
                    )
                }
                Err(error) => build_result(
                    skill,
                    target,
                    false,
                    Some(error.message),
                    String::new(),
                    None,
                    mode_str(placement.mode),
                    false,
                    None,
                    false,
                ),
            };
            results.push(built);
        }
        if skill.renamed_from.is_some() && !renamed_paths.is_empty() {
            let mut seen: HashSet<&PathBuf> = HashSet::new();
            for path in &renamed_paths {
                if seen.insert(path) {
                    let _ = crate::agents::installer::set_installed_skill_name(path, &skill.name);
                }
            }
        }
    }
    Ok(results)
}

/// The in-memory files of a well-known skill, under its (possibly renamed)
/// install name. Restores rename a skill after resolving it, so the payload is
/// looked up by source name first.
fn well_known_payload(resolved: &ResolvedSkills, skill: &Skill) -> Option<WellKnownSkill> {
    let display = get_skill_display_name(skill);
    let mut payload = skill
        .renamed_from
        .as_ref()
        .and_then(|original| resolved.well_known_skills.get(original))
        .or_else(|| resolved.well_known_skills.get(&display))?
        .clone();
    payload.name = display;
    Some(payload)
}

/// Folder hash a well-known skill will have once installed for `agent`,
/// computed in a temporary directory.
fn staged_well_known_hash(
    payload: &WellKnownSkill,
    skill: &Skill,
    agent: AgentType,
) -> Result<String> {
    let dir = crate::sources::notion::mkdtemp_prefix("skills-frozen-")?;
    let hash =
        crate::agents::installer::write_well_known_files(&dir, payload, agent).and_then(|()| {
            if skill.renamed_from.is_some() {
                crate::agents::installer::set_installed_skill_name(&dir, &skill.name)?;
            }
            compute_skill_folder_hash(&dir)
        });
    let _ = std::fs::remove_dir_all(&dir);
    hash
}

/// Under `--frozen-lockfile`, verify the whole selection against the lock
/// before any project file or link is replaced.
pub(crate) fn check_frozen_selection(
    selected: &[Skill],
    resolved: &ResolvedSkills,
    lock: &crate::lock::local::LocalSkillLockFile,
    first_agent: Option<AgentType>,
) -> Result<()> {
    let mut changes: Vec<String> = Vec::new();
    for skill in selected {
        let computed_hash = match well_known_payload(resolved, skill) {
            Some(payload) => {
                let Some(agent) = first_agent else { continue };
                staged_well_known_hash(&payload, skill, agent)?
            }
            None => source_skill_hash(skill, None),
        };
        let compare = LocalSkillLockEntry {
            computed_hash,
            ..Default::default()
        };
        if let Some(reason) = crate::lock::local::lock_change_reason(lock, &skill.name, &compare) {
            changes.push(reason);
        }
    }
    if changes.is_empty() {
        Ok(())
    } else {
        Err(crate::lock::local::frozen_lockfile_error(&changes))
    }
}

/// Repo-relative SKILL.md path map (internal, name -> path).
fn skill_repo_paths_map(resolved: &ResolvedSkills, skills: &[Skill]) -> HashMap<String, String> {
    let mut out: HashMap<String, String> = HashMap::new();
    for skill in skills {
        if let Some(repo_path) = get_skill_repo_path(resolved, skill) {
            out.insert(skill.name.clone(), repo_path);
        }
    }
    out
}

pub fn get_skill_repo_paths(resolved: &ResolvedSkills, skills: &[Skill]) -> Vec<String> {
    let map = skill_repo_paths_map(resolved, skills);
    skills
        .iter()
        .filter_map(|s| map.get(&s.name).cloned())
        .collect()
}

pub(crate) fn project_lock_entry(
    parsed: &ParsedSourceT,
    skill_path: Option<&str>,
    computed_hash: &str,
    commit: Option<&str>,
    is_blob_install: bool,
) -> LocalSkillLockEntry {
    let source = get_project_lock_source(parsed);
    let source_url = get_project_lock_source_url(source_kind_str(&parsed.kind), &parsed.url);
    LocalSkillLockEntry {
        source,
        source_url: if source_url.is_empty() {
            None
        } else {
            Some(source_url)
        },
        r#ref: parsed.r#ref.clone(),
        commit: commit.map(|s| s.to_string()),
        skill_path: skill_path.map(|s| s.to_string()),
        source_type: source_kind_str(&parsed.kind).to_string(),
        computed_hash: computed_hash.to_string(),
        computed_hash_scope: if is_blob_install && skill_path.is_some_and(|p| !p.contains('/')) {
            Some("skill-file".to_string())
        } else {
            None
        },
        ..Default::default()
    }
}

fn well_known_lock_base(base_url: &str, skill: &WellKnownSkill) -> (String, String) {
    (
        WELL_KNOWN_PROVIDER
            .source_identifier(base_url)
            .unwrap_or_default(),
        compute_well_known_skill_digest(skill),
    )
}

pub(crate) fn global_well_known_lock_entry(
    base_url: &str,
    skill: &WellKnownSkill,
    source_url: &str,
) -> SkillLockEntry {
    let (source, digest) = well_known_lock_base(base_url, skill);
    SkillLockEntry {
        source,
        source_type: "well-known".to_string(),
        source_url: source_url.to_string(),
        skill_folder_hash: String::new(),
        source_base_url: Some(base_url.to_string()),
        well_known_digest: Some(digest),
        ..Default::default()
    }
}

pub(crate) fn well_known_lock_entry(
    url: &str,
    skill: &WellKnownSkill,
    computed_hash: &str,
) -> LocalSkillLockEntry {
    let (source, digest) = well_known_lock_base(url, skill);
    LocalSkillLockEntry {
        source,
        source_type: "well-known".to_string(),
        source_url: Some(url.to_string()),
        computed_hash: computed_hash.to_string(),
        well_known_digest: Some(digest),
        ..Default::default()
    }
}

pub(crate) fn locked_subagents(results: &[TargetInstallResult], skill_name: &str) -> Vec<String> {
    let subagent_agents = crate::agents::definitions::get_subagent_agents();
    let mut out: Vec<String> = Vec::new();
    for r in results {
        if r.success && r.skill == skill_name && subagent_agents.contains(&r.agent) {
            let value = r.subagent.as_deref().unwrap_or("");
            if !out.iter().any(|o| o == value) {
                out.push(value.to_string());
            }
        }
    }
    if out.iter().any(|s| !s.is_empty()) {
        out
    } else {
        Vec::new()
    }
}

/// The skills at least one target accepted, hashed as the lock files record them.
/// Names already tracked in the global or project lock (upstream
/// `lockedSkillNames`); reading also fails fast on an unreadable lock.
pub(crate) fn locked_skill_names(global: bool, cwd: Option<&Path>) -> Result<Vec<String>> {
    if global {
        Ok(crate::lock::global::read_skill_lock()?
            .skills
            .keys()
            .cloned()
            .collect())
    } else {
        Ok(crate::lock::local::read_local_lock(cwd, false)?
            .skills
            .keys()
            .cloned()
            .collect())
    }
}

/// Reject distinct names that sanitize to the same install folder, against
/// the selected names and the locked names (upstream `checkInstallNames`).
pub(crate) fn check_install_names(names: &[String], locked: &[String]) -> Result<()> {
    let mut destinations: std::collections::HashMap<String, String> =
        std::collections::HashMap::new();
    let collision = |first: &str, second: &str, folder: &str| {
        Diagnostic::new(
            "SKILLS_INSTALL_NAME_COLLISION",
            format!(
                "\"{}\" and \"{}\" both install to \"{}\".",
                sanitize_metadata(first),
                sanitize_metadata(second),
                sanitize_metadata(folder)
            ),
        )
    };
    for name in names {
        let folder = sanitize_name(name);
        if let Some(first) = destinations.get(&folder) {
            if first != name {
                return Err(collision(first, name, &folder));
            }
        }
        destinations.insert(folder, name.clone());
    }
    // An unrelated collision in an older lock must not block this install.
    for first in locked {
        let folder = sanitize_name(first);
        if let Some(second) = destinations.get(&folder) {
            if first != second {
                return Err(collision(first, second, &folder));
            }
        }
    }
    Ok(())
}

pub fn collect_installed(skills: &[Skill], results: &[TargetInstallResult]) -> Vec<InstalledSkill> {
    let mut out = Vec::new();
    for skill in skills {
        let name = get_skill_display_name(skill);
        let target = results
            .iter()
            .find(|r| r.success && r.skill == name && (!r.skipped || r.canonical_path.is_some()))
            .or_else(|| results.iter().find(|r| r.success && r.skill == name));
        let Some(target) = target else { continue };
        let hash = if lookup_blob_skill(&name).is_some() {
            let h = source_skill_hash(skill, None);
            if h.is_empty() {
                continue;
            }
            h
        } else if skill.path.is_empty() && skill.raw_content.is_some() {
            let dir: &str = target.canonical_path.as_deref().unwrap_or(&target.path);
            match compute_skill_folder_hash(Path::new(dir)) {
                Ok(h) => h,
                Err(_) => continue,
            }
        } else {
            let h = source_skill_hash(skill, None);
            if h.is_empty() {
                continue;
            }
            h
        };
        out.push(InstalledSkill {
            skill: skill.clone(),
            hash,
            subagents: locked_subagents(results, &name),
        });
    }
    out
}

pub fn release_source(fetched: &FetchedSource) {
    let dir = fetched
        .resolved
        .as_ref()
        .and_then(|r| r.temp_dir.as_deref());
    release_temp_dir(dir);
}

// ---------------------------------------------------------------------------
// fetchSource / fetchSources
// ---------------------------------------------------------------------------

/// Load a V2 (digest-pinned) well-known entry ourselves so the
/// SKILLS_DOWNLOAD_URL transport seam applies to artifact fetches too
/// (the provider's internal fetcher does not rewrite).
pub(crate) fn load_well_known_v2_entry(
    entry: &crate::sources::wellknown::NormalizedWellKnownEntry,
) -> Result<WellKnownSkill> {
    use sha2::{Digest, Sha256};
    let fetch = |headers: &[(&str, &str)]| -> Result<Vec<u8>> {
        let target = rewrite_transport_url(&entry.source_url);
        let resp = if headers.is_empty() {
            crate::utils::http::get(&target)
        } else {
            crate::utils::http::get_with_headers(&target, headers)
        }?;
        if !(200..300).contains(&resp.status) {
            return Err(Diagnostic::new(
                "SKILLS_WELLKNOWN_INDEX_NOT_FOUND",
                "No skills found at this URL. Make sure the server has a /.well-known/agent-skills/index.json or /.well-known/skills/index.json file.",
            ));
        }
        Ok(resp.body)
    };
    let digest_of = |bytes: &[u8]| format!("sha256:{:x}", Sha256::digest(bytes));
    let mut bytes = fetch(&[])?;
    if let Some(expected) = &entry.digest {
        if digest_of(&bytes) != *expected {
            let retry = fetch(&[("Accept-Encoding", "identity")])?;
            if digest_of(&retry) != *expected {
                return Err(Diagnostic::new(
                    "SKILLS_WELLKNOWN_DIGEST_MISMATCH",
                    format!(
                        "Digest mismatch for skill '{}': expected {}, received {}.",
                        crate::skills::sanitize::sanitize_metadata(&entry.name),
                        expected,
                        digest_of(&retry)
                    ),
                ));
            }
            bytes = retry;
        }
    }
    let lower_path = entry
        .source_url
        .split(['?', '#'])
        .next()
        .unwrap_or("")
        .to_lowercase();
    let (ty, files_vec): (&str, Vec<(String, Vec<u8>)>) =
        if lower_path.ends_with(".tar.gz") || lower_path.ends_with(".tgz") {
            ("archive", WELL_KNOWN_PROVIDER.extract_tar_gz(&bytes)?)
        } else if lower_path.ends_with(".zip") {
            let limits = crate::sources::archive::ArchiveLimits {
                max_extracted_bytes: 25 * 1024 * 1024,
                max_entries: 1000,
            };
            let entries = crate::sources::archive::read_zip_archive(&bytes, &limits)?;
            (
                "archive",
                entries.into_iter().map(|e| (e.path, e.contents)).collect(),
            )
        } else {
            ("skill-md", vec![("SKILL.md".to_string(), bytes)])
        };
    let mut files: HashMap<String, crate::sources::wellknown::WellKnownFileContent> =
        HashMap::new();
    for (path, content) in files_vec {
        files.insert(
            path,
            crate::sources::wellknown::WellKnownFileContent {
                content: String::from_utf8_lossy(&content).into_owned(),
                executable: false,
            },
        );
    }
    let fm_name = files
        .iter()
        .find(|(p, _)| p.to_lowercase().ends_with("skill.md"))
        .and_then(|(_, c)| {
            crate::skills::frontmatter::parse_frontmatter(&c.content)
                .ok()
                .and_then(|parsed| {
                    parsed
                        .data
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                })
        })
        .unwrap_or_else(|| entry.name.clone());
    Ok(WellKnownSkill {
        files,
        executables: HashSet::new(),
        index_entry: crate::sources::wellknown::WellKnownSkillEntry {
            name: entry.name.clone(),
            description: entry.description.clone(),
            url: Some(entry.source_url.clone()),
            digest: entry.digest.clone(),
            ty: Some(ty.to_string()),
            ..Default::default()
        },
        name: fm_name,
    })
}

#[derive(Clone)]
struct ManualWkEntry {
    entry: crate::sources::wellknown::NormalizedWellKnownEntry,
    files: Vec<String>,
    directory_url: String,
    source_value: Option<serde_json::Value>,
    ty: Option<String>,
}

fn manual_well_known_index(url: &str) -> Result<Vec<ManualWkEntry>> {
    // Sequential scoped-first discovery (avoids the provider's parallel
    // probe fan-out so fetchSources concurrency stays bounded by
    // SKILLS_CLONE_CONCURRENCY).
    let parts = match parse_url_parts(url) {
        Some(p) => p,
        None => return Ok(Vec::new()),
    };
    let base_path = parts.pathname.trim_end_matches('/');
    let scoped_base = format!("{}{}", parts.origin, base_path);
    let root_base = parts.origin.clone();
    let mut candidates: Vec<(bool, Vec<ManualWkEntry>)> = Vec::new();
    let mut rate_limited: Option<String> = None;
    let mut probe = |base: &str, scoped: bool, out: &mut Vec<(bool, Vec<ManualWkEntry>)>| {
        for wkpath in [".well-known/agent-skills", ".well-known/skills"] {
            let index_url = format!("{base}/{wkpath}/index.json");
            let target = rewrite_transport_url(&index_url);
            let Ok(resp) = crate::utils::http::get(&target) else {
                continue;
            };
            if resp.status == 429 {
                if rate_limited.is_none() {
                    rate_limited = Some(index_url.clone());
                }
                continue;
            }
            if !(200..300).contains(&resp.status) {
                continue;
            }
            let Ok(value) = serde_json::from_slice::<serde_json::Value>(&resp.body) else {
                continue;
            };
            let Some(items) = value.get("skills").and_then(|v| v.as_array()) else {
                continue;
            };
            let directory_base = format!("{base}/{wkpath}");
            let mut entries = Vec::new();
            for item in items {
                let Some(name) = item.get("name").and_then(|v| v.as_str()) else {
                    continue;
                };
                let description = item
                    .get("description")
                    .and_then(|v| v.as_str())
                    .unwrap_or("")
                    .to_string();
                let digest = item
                    .get("digest")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let ty = item
                    .get("type")
                    .and_then(|v| v.as_str())
                    .map(|s| s.to_string());
                let files: Vec<String> = item
                    .get("files")
                    .and_then(|v| v.as_array())
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|f| f.as_str().map(|s| s.to_string()))
                            .collect()
                    })
                    .filter(|f: &Vec<String>| !f.is_empty())
                    .unwrap_or_else(|| vec!["SKILL.md".to_string()]);
                let source_url = if digest.is_some() || ty.is_some() {
                    let raw_url = item
                        .get("url")
                        .and_then(|v| v.as_str())
                        .unwrap_or("")
                        .to_string();
                    if raw_url.starts_with("http://") || raw_url.starts_with("https://") {
                        raw_url
                    } else if let Some(stripped) = raw_url.strip_prefix('/') {
                        format!("{}/{stripped}", parts.origin)
                    } else {
                        index_url.to_string()
                    }
                } else {
                    format!("{directory_base}/{name}/SKILL.md")
                };
                entries.push(ManualWkEntry {
                    entry: crate::sources::wellknown::NormalizedWellKnownEntry {
                        source: None,
                        name: name.to_string(),
                        description,
                        source_url,
                        digest,
                    },
                    files,
                    directory_url: format!("{directory_base}/{name}"),
                    source_value: item.get("source").cloned(),
                    ty,
                });
            }
            out.push((scoped, entries));
            return;
        }
    };
    probe(&scoped_base, true, &mut candidates);
    let scoped_found = !candidates.is_empty();
    if !base_path.is_empty() {
        probe(&root_base, false, &mut candidates);
    }
    if let Some(index_url) = rate_limited {
        let is_pack_page = {
            let segments: Vec<&str> = parts
                .pathname
                .split('/')
                .filter(|s| !s.is_empty())
                .collect();
            (parts.hostname == "skills.sh" || parts.hostname == "www.skills.sh")
                && segments.len() >= 2
                && segments[0] == "p"
        };
        if is_pack_page && !scoped_found {
            return Err(Diagnostic::new(
                "SKILLS_WELLKNOWN_INDEX_RATE_LIMITED",
                format!("Well-known skills index at {index_url} was rate limited (HTTP 429)."),
            ));
        }
    }
    if base_path.is_empty() {
        return Ok(candidates
            .into_iter()
            .next()
            .map(|(_, e)| e)
            .unwrap_or_default());
    }
    let candidates_empty = candidates.is_empty();
    if let Some((_, entries)) = candidates.into_iter().find(|(scoped, _)| *scoped) {
        return Ok(entries);
    }
    if candidates_empty {
        return Ok(Vec::new());
    }
    Err(Diagnostic::new(
        "SKILLS_WELLKNOWN_SCOPE_NOT_FOUND",
        format!(
            "No skills found for the scoped path '{base_path}' on {root_base}. Not falling back to the root skills index because that would install every skill the host publishes. Check the URL, or run 'skills add {root_base}' to install from the root index."
        ),
    ))
}

fn load_manual_v1_entry(manual: &ManualWkEntry) -> Result<WellKnownSkill> {
    let mut files: HashMap<String, crate::sources::wellknown::WellKnownFileContent> =
        HashMap::new();
    for file in &manual.files {
        let target = rewrite_transport_url(&format!("{}/{file}", manual.directory_url));
        let resp = crate::utils::http::get(&target).map_err(|_| {
            Diagnostic::new(
                "SKILLS_WELLKNOWN_FILE_FETCH_FAILED",
                format!(
                    "Failed to download \"{}\" for skill \"{}\". The skill cannot be installed without all listed files.",
                    crate::skills::sanitize::sanitize_metadata(file),
                    crate::skills::sanitize::sanitize_metadata(&manual.entry.name)
                ),
            )
        })?;
        if !(200..300).contains(&resp.status) {
            return Err(Diagnostic::new(
                "SKILLS_WELLKNOWN_FILE_FETCH_FAILED",
                format!(
                    "Failed to download \"{}\" for skill \"{}\" (HTTP {}). The skill cannot be installed without all listed files.",
                    crate::skills::sanitize::sanitize_metadata(file),
                    crate::skills::sanitize::sanitize_metadata(&manual.entry.name),
                    resp.status
                ),
            ));
        }
        files.insert(
            file.clone(),
            crate::sources::wellknown::WellKnownFileContent {
                content: String::from_utf8_lossy(&resp.body).into_owned(),
                executable: false,
            },
        );
    }
    let fm_name = files
        .iter()
        .find(|(p, _)| p.eq_ignore_ascii_case("SKILL.md"))
        .and_then(|(_, c)| {
            crate::skills::frontmatter::parse_frontmatter(&c.content)
                .ok()
                .and_then(|parsed| {
                    parsed
                        .data
                        .get("name")
                        .and_then(|v| v.as_str())
                        .map(|s| s.to_string())
                })
        })
        .unwrap_or_else(|| manual.entry.name.clone());
    Ok(WellKnownSkill {
        files,
        executables: HashSet::new(),
        index_entry: crate::sources::wellknown::WellKnownSkillEntry {
            name: manual.entry.name.clone(),
            description: manual.entry.description.clone(),
            url: Some(manual.entry.source_url.clone()),
            source: manual.source_value.clone(),
            ty: manual.ty.clone(),
            ..Default::default()
        },
        name: fm_name,
    })
}

fn resolve_well_known_skills(
    url: &str,
    include_internal: bool,
    max_index_bytes: Option<u64>,
) -> Result<Option<ResolvedSkills>> {
    let _ = max_index_bytes; // provider reads its runtime config cell
    let manual_entries = manual_well_known_index(url)?;
    if manual_entries.is_empty() {
        return Ok(None);
    }
    let mut skills: Vec<Skill> = Vec::new();
    let mut wk_map: HashMap<String, WellKnownSkill> = HashMap::new();
    for manual in &manual_entries {
        let entry = &manual.entry;
        let mut wk = if entry.digest.is_some() {
            load_well_known_v2_entry(entry)?
        } else {
            load_manual_v1_entry(manual)?
        };
        if !include_internal {
            let internal = wk
                .files
                .iter()
                .find(|(p, _)| p.eq_ignore_ascii_case("SKILL.md"))
                .is_some_and(|(_, c)| {
                    crate::skills::frontmatter::parse_frontmatter(&c.content)
                        .ok()
                        .and_then(|parsed| parsed.data.get("metadata").cloned())
                        .is_some_and(|meta| crate::skills::discovery::is_internal_skill(&meta))
                });
            if internal {
                continue;
            }
        }
        if wk.index_entry.url.is_none() {
            wk.index_entry.url = Some(entry.source_url.clone());
        }
        if wk.index_entry.source.is_none() {
            wk.index_entry.source = manual.source_value.clone();
        }
        let install_name = entry.name.clone();
        wk.name = install_name.clone();
        let description = if entry.description.is_empty() {
            wk.index_entry.description.clone()
        } else {
            entry.description.clone()
        };
        let raw_content = wk
            .files
            .iter()
            .find(|(p, _)| p.eq_ignore_ascii_case("SKILL.md"))
            .map(|(_, c)| c.content.clone());
        wk_map.insert(install_name.clone(), wk);
        skills.push(Skill {
            name: install_name,
            description,
            path: String::new(),
            raw_content,
            ..Default::default()
        });
    }
    if skills.is_empty() {
        return Ok(None);
    }
    Ok(Some(ResolvedSkills {
        skills,
        well_known_skills: wk_map,
        ..Default::default()
    }))
}

fn fetched_from_resolved(
    request: &SourceRequest,
    resolved: Result<ResolvedSkills>,
) -> FetchedSource {
    match resolved {
        Ok(resolved) => FetchedSource {
            parsed: request.parsed.clone(),
            resolved: Some(resolved),
            error: None,
        },
        Err(error) => FetchedSource {
            parsed: request.parsed.clone(),
            resolved: None,
            error: Some(error.message),
        },
    }
}

pub fn fetch_source(request: &SourceRequest) -> Result<FetchedSource> {
    let include_internal = request.include_internal || !request.skills.is_empty();
    let resolved = if request.parsed.kind == SourceKind::WellKnown {
        match resolve_well_known_skills(
            &request.parsed.url,
            include_internal,
            request.max_index_bytes,
        ) {
            Ok(Some(resolved)) => Ok(resolved),
            Ok(None) => resolve_skills(
                &request.parsed,
                &ResolveSkillsOptions {
                    include_internal,
                    full_depth: request.full_depth,
                    requested_skills: request.skills.clone(),
                    include_duplicate_names: request.include_duplicate_names,
                    skill_paths: request.skill_paths.clone().unwrap_or_default(),
                    ..Default::default()
                },
            ),
            Err(error) => Err(error),
        }
    } else {
        resolve_skills(
            &request.parsed,
            &ResolveSkillsOptions {
                include_internal,
                full_depth: request.full_depth,
                requested_skills: request.skills.clone(),
                include_duplicate_names: request.include_duplicate_names,
                skill_paths: request.skill_paths.clone().unwrap_or_default(),
                ..Default::default()
            },
        )
    };
    Ok(fetched_from_resolved(request, resolved))
}

pub fn fetch_sources(requests: &[SourceRequest]) -> Vec<FetchedSource> {
    if requests.is_empty() {
        return Vec::new();
    }
    let fetch_label = if requests.len() == 1 {
        "source"
    } else {
        "sources"
    };
    spinner_start(&format!("Downloading {} {fetch_label}…", requests.len()));
    // Group git requests by (url, ref) so duplicates share one clone.
    let mut counts: HashMap<(String, String), usize> = HashMap::new();
    for request in requests {
        if matches!(
            request.parsed.kind,
            SourceKind::Github | SourceKind::Gitlab | SourceKind::Git
        ) {
            *counts
                .entry((
                    request.parsed.url.clone(),
                    request.parsed.r#ref.clone().unwrap_or_default(),
                ))
                .or_insert(0) += 1;
        }
    }
    let mut shared_dirs: HashMap<(String, String), PathBuf> = HashMap::new();
    let mut shared_commits: HashMap<PathBuf, Result<String>> = HashMap::new();
    let policy = commit_policy();
    for ((url, git_ref), count) in &counts {
        if *count > 1 {
            let r = requests
                .iter()
                .find(|req| &req.parsed.url == url)
                .and_then(|req| req.parsed.r#ref.as_deref());
            if let Ok(dir) = clone_repo(url, r, &CloneOptions::default()) {
                if let Some(policy) = &policy {
                    shared_commits.insert(dir.clone(), check_commit_policy(&dir, url, policy));
                }
                shared_dirs.insert((url.clone(), git_ref.clone()), dir);
            }
        }
    }
    let shared_for: HashMap<usize, PathBuf> = requests
        .iter()
        .enumerate()
        .filter_map(|(index, req)| {
            let key = (
                req.parsed.url.clone(),
                req.parsed.r#ref.clone().unwrap_or_default(),
            );
            shared_dirs.get(&key).map(|dir| (index, dir.clone()))
        })
        .collect();

    let limit = crate::utils::concurrency::fetch_concurrency();
    let indices: Vec<usize> = (0..requests.len()).collect();
    let shared_ref = &shared_for;
    let shared_commits = &shared_commits;
    let fetched =
        crate::utils::concurrency::map_concurrent(&indices, limit, move |index: &usize| {
            let request = &requests[*index];
            match shared_ref.get(index) {
                Some(dir) => fetch_source_with_shared(
                    request,
                    Some(dir.clone()),
                    shared_commits.get(dir).cloned(),
                ),
                None => fetch_source(request).unwrap_or_else(|_| FetchedSource {
                    parsed: request.parsed.clone(),
                    resolved: None,
                    error: Some("fetch failed".to_string()),
                }),
            }
        });

    // Refcount shared dirs.
    {
        let dirs: Vec<PathBuf> = shared_dirs.into_values().collect();
        let mut to_cleanup: Vec<PathBuf> = Vec::new();
        {
            let mut refs = shared_refs();
            let map = refs.get_or_insert_with(HashMap::new);
            for dir in &dirs {
                let consumers = fetched
                    .iter()
                    .filter(|f| {
                        f.resolved
                            .as_ref()
                            .and_then(|r| r.temp_dir.as_deref())
                            .is_some_and(|d| d == dir.as_path())
                    })
                    .count();
                if consumers == 0 {
                    map.remove(dir);
                    to_cleanup.push(dir.clone());
                } else {
                    map.insert(dir.clone(), consumers);
                }
            }
        }
        for dir in to_cleanup {
            cleanup(Some(&dir));
        }
    }
    spinner_stop(&format!("Downloaded {} {fetch_label}", requests.len()));
    fetched
}

fn fetch_source_with_shared(
    request: &SourceRequest,
    shared: Option<PathBuf>,
    shared_commit: Option<Result<String>>,
) -> FetchedSource {
    if shared.is_none() {
        return fetch_source(request).unwrap_or(FetchedSource {
            parsed: request.parsed.clone(),
            resolved: None,
            error: Some("fetch failed".to_string()),
        });
    }
    let include_internal = request.include_internal || !request.skills.is_empty();
    let resolved = resolve_skills(
        &request.parsed,
        &ResolveSkillsOptions {
            include_internal,
            full_depth: request.full_depth,
            requested_skills: request.skills.clone(),
            include_duplicate_names: request.include_duplicate_names,
            shared_temp_dir: shared,
            shared_commit,
            skill_paths: request.skill_paths.clone().unwrap_or_default(),
            ..Default::default()
        },
    );
    fetched_from_resolved(request, resolved)
}

pub(crate) fn install_fetched(
    fetched: &FetchedSource,
    skills: &[String],
    placement: &InstallPlacement,
) -> Result<FetchedInstallOutcome> {
    install_fetched_select(fetched, skills, placement, None)
}

pub type SkillSelector<'a> = &'a dyn Fn(&[Skill], &ResolvedSkills) -> Vec<Skill>;

pub(crate) fn install_fetched_select(
    fetched: &FetchedSource,
    skills: &[String],
    placement: &InstallPlacement,
    select: Option<SkillSelector<'_>>,
) -> Result<FetchedInstallOutcome> {
    let Some(resolved) = &fetched.resolved else {
        return Ok(FetchedInstallOutcome {
            installed: Vec::new(),
            failed: Vec::new(),
            error: fetched.error.clone(),
        });
    };
    let mut selected: Vec<Skill> = if !skills.is_empty() {
        filter_skills(&resolved.skills, skills)
    } else {
        resolved.skills.clone()
    };
    if selected.is_empty() {
        return Ok(FetchedInstallOutcome {
            installed: Vec::new(),
            failed: Vec::new(),
            error: Some("No matching skills found".to_string()),
        });
    }
    if let Some(select) = select {
        selected = select(&selected, resolved);
    }
    let results = install_to_targets(resolved, &selected, placement)?;
    let failed: Vec<String> = results
        .iter()
        .filter(|r| !r.success)
        .map(|r| {
            format!(
                "{} → {}: {}",
                r.skill,
                target_display_name(&InstallTarget {
                    agent: r.agent,
                    subagent: r.subagent.clone(),
                }),
                r.error.clone().unwrap_or_default()
            )
        })
        .collect();
    let installed = collect_installed(&selected, &results);
    // upstream installFromSource frozen post-check: verify installed hashes
    // (well-known skills included) against the frozen lock.
    let mut error: Option<String> = None;
    FROZEN_LOCK.with(|slot| {
        if let Some(lock) = slot.borrow().as_ref() {
            let changes: Vec<String> = installed
                .iter()
                .filter_map(|item| {
                    let compare = LocalSkillLockEntry {
                        computed_hash: item.hash.clone(),
                        ..Default::default()
                    };
                    crate::lock::local::lock_change_reason(lock, &item.skill.name, &compare)
                })
                .collect();
            if !changes.is_empty() {
                let message = crate::lock::local::frozen_lockfile_error(&changes).message;
                error = Some(message);
            }
        }
    });
    Ok(FetchedInstallOutcome {
        installed,
        failed,
        error,
    })
}

pub fn project_placement(
    agents: &[AgentType],
    mode: InstallMode,
    subagents: Option<&[String]>,
) -> InstallPlacement {
    let subs: Vec<Option<String>> = match subagents {
        Some(list) if !list.is_empty() => list
            .iter()
            .map(|s| if s.is_empty() { None } else { Some(s.clone()) })
            .collect(),
        _ => vec![None],
    };
    InstallPlacement {
        global: false,
        targets: crate::skills::targets::build_install_targets(agents, &subs),
        mode,
        cwd: None,
        create_missing_roots: Vec::new(),
    }
}

pub fn install_from_source(
    fetched: &FetchedSource,
    skills: &[String],
    placement: &InstallPlacement,
) -> Result<FetchedInstallOutcome> {
    // projectPlacement semantics: create missing agent roots.
    set_create_missing_roots(placement.targets.iter().map(|t| t.agent).collect());
    let outcome = install_fetched(fetched, skills, placement);
    clear_placement_side_channels();
    let outcome = outcome?;
    if outcome.error.is_none() {
        let _ = record_project_lock_ex(
            fetched,
            &outcome.installed,
            None,
            placement.cwd.as_deref(),
            None,
            None,
        );
    }
    release_source(fetched);
    Ok(outcome)
}

// ---------------------------------------------------------------------------
// Lock recording
// ---------------------------------------------------------------------------

pub(crate) fn report_lock_write_failure(skill_name: &str, lock_path: &Path, error: &str) {
    err_line(&format!(
        "Installed {} but could not record it in {}: {}",
        strip_terminal_escapes(skill_name),
        lock_path.display(),
        error
    ));
    note_exit_code(1);
}

pub(crate) fn create_lock_write_failure_handler(lock_path: &Path) -> LockWriteFailureHandler {
    LockWriteFailureHandler {
        lock_path: lock_path.to_path_buf(),
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LockWriteFailureHandler {
    pub lock_path: PathBuf,
}
impl LockWriteFailureHandler {
    pub fn call(&self, skill_name: &str, lock_path: &Path, error: &str) {
        let path = if lock_path.as_os_str().is_empty() {
            &self.lock_path
        } else {
            lock_path
        };
        report_lock_write_failure(skill_name, path, error);
    }
}

type ResolveVia<'a> = Option<&'a dyn Fn(&str) -> Option<String>>;

/// Build the project lock entries for `installed` skills of `fetched`.
pub(crate) fn build_project_lock_entries(
    fetched: &FetchedSource,
    installed: &[InstalledSkill],
    resolve_via: ResolveVia<'_>,
    install_mode: Option<&str>,
    cwd: Option<&Path>,
) -> Vec<(String, LocalSkillLockEntry)> {
    let Some(resolved) = &fetched.resolved else {
        return Vec::new();
    };
    if installed.is_empty() {
        return Vec::new();
    }
    let skills: Vec<Skill> = installed.iter().map(|i| i.skill.clone()).collect();
    let repo_paths = skill_repo_paths_map(resolved, &skills);
    let downloaded_fields = if resolved.downloads.is_empty() {
        Vec::new()
    } else {
        download_lock_fields(&resolved.downloads, &skills)
    };
    let mut entries: Vec<(String, LocalSkillLockEntry)> = Vec::new();
    for (index, item) in installed.iter().enumerate() {
        let skill = &item.skill;
        let mut entry: LocalSkillLockEntry;
        if !downloaded_fields.is_empty() {
            let Some(fields) = downloaded_fields.get(index).cloned().flatten() else {
                continue;
            };
            entry = LocalSkillLockEntry {
                source: fields.source.clone(),
                source_url: Some(fields.source_url.clone()),
                source_type: fields.source_type.clone(),
                skill_path: Some(fields.skill_path.clone()),
                computed_hash: item.hash.clone(),
                ..Default::default()
            };
        } else if let Some(wk) = well_known_payload(resolved, skill) {
            entry = well_known_lock_entry(&fetched.parsed.url, &wk, &item.hash);
            // Restore flows carry the logical source in the existing lock
            // entry while sourceUrl may be a transport endpoint; preserve it.
            if let Ok(existing) = crate::lock::local::read_local_lock(cwd, false) {
                if let Some(prev) = existing.skills.get(&skill.name) {
                    if !prev.source.is_empty() {
                        entry.source = prev.source.clone();
                    }
                }
            }
        } else {
            entry = project_lock_entry(
                &fetched.parsed,
                repo_paths.get(&skill.name).map(|s| s.as_str()),
                &item.hash,
                resolved.commit.as_deref(),
                resolved.blob_result.is_some() || locked_root_file(skill).is_some(),
            );
        }
        let skill_name = locked_source_name(skill);
        if !skill_name.is_empty() {
            entry.skill_name = Some(skill_name);
        }
        if let Some(via) = resolve_via.and_then(|f| f(&skill.name)) {
            entry.via = Some(via);
        }
        if !item.subagents.is_empty() {
            entry.subagents = Some(item.subagents.clone());
        }
        if let Some(mode) = install_mode {
            entry.install_mode = Some(mode.to_string());
        }
        entries.push((skill.name.clone(), entry));
    }
    entries
}

pub(crate) fn record_project_lock_ex(
    fetched: &FetchedSource,
    installed: &[InstalledSkill],
    resolve_via: ResolveVia<'_>,
    cwd: Option<&Path>,
    install_mode: Option<&str>,
    on_write_failure: Option<&LockWriteFailureHandler>,
) -> Result<()> {
    let entries = build_project_lock_entries(fetched, installed, resolve_via, install_mode, cwd);
    if entries.is_empty() {
        return Ok(());
    }
    match add_skills_to_local_lock(&entries, cwd) {
        Ok(_) => Ok(()),
        Err(error) => {
            if let Some(handler) = on_write_failure {
                let lock_path = crate::lock::local::get_local_lock_path(cwd);
                for (name, _) in &entries {
                    handler.call(name, &lock_path, &error.message);
                }
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}

pub(crate) fn record_global_well_known_lock_ex(
    base_url: &str,
    installed: &[InstalledSkill],
    install_mode: Option<&str>,
    on_write_failure: Option<&LockWriteFailureHandler>,
) -> Result<()> {
    let mut entries: Vec<(String, SkillLockEntry)> = Vec::new();
    for item in installed {
        let display = get_skill_display_name(&item.skill);
        // The well-known payload comes from the thread-local registry set
        // by the well-known flow.
        let resolved_wk = lookup_well_known_skill(&display);
        let Some(wk) = resolved_wk else { continue };
        let source_url: &str = wk.index_entry.url.as_deref().unwrap_or(base_url);
        let mut entry = global_well_known_lock_entry(base_url, &wk, source_url);
        let skill_name = locked_source_name(&item.skill);
        if !skill_name.is_empty() {
            entry.skill_name = Some(skill_name);
        }
        if let Some(mode) = install_mode {
            entry.install_mode = Some(mode.to_string());
        }
        entries.push((item.skill.name.clone(), entry));
    }
    if entries.is_empty() {
        return Ok(());
    }
    match add_skills_to_lock(&entries) {
        Ok(()) => Ok(()),
        Err(error) => {
            if let Some(handler) = on_write_failure {
                let lock_path = crate::lock::global::get_skill_lock_path();
                for (name, _) in &entries {
                    handler.call(name, &lock_path, &error.message);
                }
                Ok(())
            } else {
                Err(error)
            }
        }
    }
}

// Well-known registry (name -> skill) populated by fetch/handle flows.
static WK_REGISTRY: Mutex<Option<HashMap<String, WellKnownSkill>>> = Mutex::new(None);

pub(crate) fn register_well_known_skills(map: &HashMap<String, WellKnownSkill>) {
    let mut guard = WK_REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    let target = guard.get_or_insert_with(HashMap::new);
    for (name, wk) in map {
        target.insert(name.clone(), wk.clone());
    }
}

pub(crate) fn lookup_well_known_skill(name: &str) -> Option<WellKnownSkill> {
    let guard = WK_REGISTRY.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_ref().and_then(|m| m.get(name).cloned())
}

pub(crate) fn record_global_lock_ex(
    fetched: &FetchedSource,
    skills: &[Skill],
    install_mode: Option<&str>,
    on_write_failure: Option<&LockWriteFailureHandler>,
) -> Result<()> {
    let Some(resolved) = &fetched.resolved else {
        return Ok(());
    };
    if skills.is_empty() {
        return Ok(());
    }
    let handler = |name: &str, error: &str, resolved_handler: &Option<&LockWriteFailureHandler>| {
        if let Some(h) = resolved_handler {
            let lock_path = crate::lock::global::get_skill_lock_path();
            h.call(name, &lock_path, error);
        }
    };

    if !resolved.downloads.is_empty() {
        let fields_vec = download_lock_fields(&resolved.downloads, skills);
        let mut entries: Vec<(String, SkillLockEntry)> = Vec::new();
        for (index, skill) in skills.iter().enumerate() {
            let Some(fields) = fields_vec.get(index).cloned().flatten() else {
                continue;
            };
            match source_skill_hash(skill, None) {
                hash if !hash.is_empty() => {
                    let skill_name = locked_source_name(skill);
                    entries.push((
                        skill.name.clone(),
                        SkillLockEntry {
                            source: fields.source.clone(),
                            source_type: fields.source_type.clone(),
                            source_url: fields.source_url.clone(),
                            skill_name: if skill_name.is_empty() {
                                None
                            } else {
                                Some(skill_name)
                            },
                            skill_path: Some(fields.skill_path.clone()),
                            skill_folder_hash: hash,
                            plugin_name: skill.plugin_name.clone(),
                            install_mode: install_mode.map(|s| s.to_string()),
                            ..Default::default()
                        },
                    ));
                }
                _ => handler(&skill.name, "failed to hash skill", &on_write_failure),
            }
        }
        if entries.is_empty() {
            return Ok(());
        }
        return match add_skills_to_lock(&entries) {
            Ok(()) => Ok(()),
            Err(error) => {
                for (name, _) in &entries {
                    handler(name, &error.message, &on_write_failure);
                }
                Ok(())
            }
        };
    }

    let normalized_source = get_owner_repo(&fetched.parsed);
    // file:// git sources are re-fetchable by `update` like local paths, so
    // they are tracked even though they have no owner/repo path.
    let is_file_url = fetched.parsed.url.starts_with("file://");
    if normalized_source.is_none() && fetched.parsed.kind != SourceKind::Local && !is_file_url {
        return Ok(());
    }
    let lock_source = get_lock_source(&fetched.parsed.url, normalized_source.as_deref());
    let repo_paths = skill_repo_paths_map(resolved, skills);

    let mut cached_tree: Option<crate::sources::blob::RepoTree> = None;
    if fetched.parsed.kind == SourceKind::Github && resolved.blob_result.is_none() {
        if let Some(normalized) = &normalized_source {
            cached_tree = fetch_repo_tree(normalized, fetched.parsed.r#ref.as_deref()).ok();
        }
    }

    let mut entries: Vec<(String, SkillLockEntry)> = Vec::new();
    for skill in skills {
        let skill_path_value: Option<String> = repo_paths.get(&skill.name).cloned();
        let mut skill_folder_hash = String::new();
        let mut failed: Option<String> = None;
        if let Some(blob_result) = &resolved.blob_result {
            if let Some(p) = &skill_path_value {
                if let Some(hash) = get_skill_folder_hash_from_tree(&blob_result.tree, p) {
                    skill_folder_hash = hash;
                }
            }
        }
        if skill_folder_hash.is_empty() && fetched.parsed.kind == SourceKind::Github {
            if let (Some(p), Some(tree)) = (&skill_path_value, &cached_tree) {
                // The parent GitHub tree contains gitlinks, not the skills
                // inside them; fall back to the cloned tree hash.
                skill_folder_hash = get_skill_folder_hash_from_tree(tree, p)
                    .or_else(|| {
                        resolved.temp_dir.as_ref().and_then(|dir| {
                            crate::sources::git::get_git_tree_hash(dir, p)
                                .ok()
                                .flatten()
                        })
                    })
                    .unwrap_or_default();
            }
        }
        if skill_folder_hash.is_empty()
            && !(fetched.parsed.kind == SourceKind::Github
                && cached_tree.is_some()
                && skill_path_value.is_some())
        {
            if let (Some(p), Some(temp_dir)) = (&skill_path_value, &resolved.temp_dir) {
                let skill_dir = temp_dir.join(Path::new(p).parent().unwrap_or(Path::new("")));
                match compute_skill_folder_hash(&skill_dir) {
                    Ok(hash) => skill_folder_hash = hash,
                    Err(e) => failed = Some(e.message),
                }
            } else if fetched.parsed.kind == SourceKind::Local && !skill.path.is_empty() {
                match compute_skill_folder_hash(Path::new(&skill.path)) {
                    Ok(hash) => skill_folder_hash = hash,
                    Err(e) => failed = Some(e.message),
                }
            }
        }
        if let Some(error) = failed {
            handler(&skill.name, &error, &on_write_failure);
            continue;
        }
        let skill_name = locked_source_name(skill);
        entries.push((
            skill.name.clone(),
            SkillLockEntry {
                source: if !lock_source.is_empty() {
                    lock_source.clone()
                } else if let Some(normalized) = &normalized_source {
                    normalized.clone()
                } else {
                    fetched.parsed.url.clone()
                },
                source_type: source_kind_str(&fetched.parsed.kind).to_string(),
                source_url: fetched.parsed.url.clone(),
                r#ref: fetched.parsed.r#ref.clone(),
                commit: resolved.commit.clone(),
                skill_path: skill_path_value,
                skill_name: if skill_name.is_empty() {
                    None
                } else {
                    Some(skill_name)
                },
                skill_folder_hash,
                plugin_name: skill.plugin_name.clone(),
                install_mode: install_mode.map(|s| s.to_string()),
                ..Default::default()
            },
        ));
    }
    if entries.is_empty() {
        return Ok(());
    }
    match add_skills_to_lock(&entries) {
        Ok(()) => Ok(()),
        Err(error) => {
            for (name, _) in &entries {
                handler(name, &error.message, &on_write_failure);
            }
            Ok(())
        }
    }
}

// ---------------------------------------------------------------------------
// sourceSkillHash
// ---------------------------------------------------------------------------

fn hashed_files_with_renamed_entrypoint(
    mut files: Vec<HashedFile>,
    new_name: &str,
) -> Vec<HashedFile> {
    let entrypoint = files
        .iter()
        .find(|f| f.path == "SKILL.md")
        .map(|f| f.path.clone())
        .or_else(|| {
            let mut names: Vec<&str> = files
                .iter()
                .map(|f| f.path.as_str())
                .filter(|p| p.to_lowercase() == "skill.md")
                .collect();
            names.sort();
            names.into_iter().next().map(|s| s.to_string())
        });
    if let Some(entry) = entrypoint {
        for file in &mut files {
            if file.path == entry {
                if let Ok(text) = std::str::from_utf8(&file.content) {
                    if let Ok(updated) = set_frontmatter_name(text, new_name) {
                        file.content = updated.into_bytes();
                    }
                }
            }
        }
    }
    files
}

pub fn source_skill_hash(skill: &Skill, skill_file_name: Option<&str>) -> String {
    let blob = locked_root_file(skill)
        .or_else(|| lookup_blob_skill(&get_skill_display_name(skill)))
        .or_else(|| lookup_blob_skill(&skill.name))
        .or_else(|| skill.renamed_from.as_deref().and_then(lookup_blob_skill));
    if skill.renamed_from.is_none() {
        if let Some(blob) = &blob {
            return blob.snapshot_hash.clone();
        }
        if let Some(file) = skill_file_name {
            return compute_skill_file_hash(Path::new(&skill.path), file).unwrap_or_default();
        }
        return compute_skill_folder_hash(Path::new(&skill.path)).unwrap_or_default();
    }
    // Renamed: hash as installed (frontmatter name rewritten).
    let files: Vec<HashedFile> = if let Some(blob) = blob {
        blob.files
            .into_iter()
            .filter(|f| !is_excluded_path(&f.path))
            .map(|f| HashedFile {
                path: f.path,
                content: f.contents.into_bytes(),
            })
            .collect()
    } else if let Some(file) = skill_file_name {
        match std::fs::read(Path::new(&skill.path).join(file)) {
            Ok(content) => vec![HashedFile {
                path: file.to_string(),
                content,
            }],
            Err(_) => return String::new(),
        }
    } else {
        match collect_skill_folder_files(Path::new(&skill.path)) {
            Ok(files) => files,
            Err(_) => return String::new(),
        }
    };
    let files = hashed_files_with_renamed_entrypoint(files, &skill.name);
    hash_skill_files(&files).unwrap_or_default()
}

pub(crate) fn includes_named_internal_skills(selectors: Option<&[String]>) -> bool {
    selectors.is_some_and(|list| {
        !list.iter().any(|s| s == "*") && list.iter().any(|s| !is_skill_glob(s))
    })
}

/// Blob fallback JSON value: only the rate-limited reason is surfaced
/// (tree-unavailable stays silent, matching the ported CLI cases).
pub(crate) fn blob_fallback_json(fallback: &BlobFallback) -> Option<serde_json::Value> {
    matches!(
        fallback.reason,
        Some(crate::sources::blob::BlobFallbackReason::RateLimited)
    )
    .then(|| serde_json::json!({ "reason": "rate-limited" }))
}

// Re-exported for callers that only need the diagnostic render in errors.
pub(crate) fn _format_error_ref(error: &Diagnostic) -> String {
    format_error(error)
}

// fetch_sources helper referenced by the shared-clone rerun above.
fn _unused(_: &dyn Fn(&[Skill]) -> Vec<Skill>) {}

// ---------------------------------------------------------------------------
// Project pin helpers (shared by update + install restore).
// ---------------------------------------------------------------------------

pub(crate) fn is_git_source_type(source_type: &str) -> bool {
    matches!(source_type, "github" | "gitlab" | "git")
}

pub(crate) fn source_name_of<'a>(name: &'a str, skill_name: Option<&'a str>) -> &'a str {
    skill_name.unwrap_or(name)
}

pub(crate) fn as_locked_skill(skill: &Skill, name: &str, skill_name: Option<&str>) -> Skill {
    match skill_name.filter(|s| !s.is_empty()) {
        Some(_) => rename_skill(skill, name),
        None => skill.clone(),
    }
}

pub(crate) fn local_entry_to_local_source(entry: &LocalSkillLockEntry) -> LocalUpdateSourceEntry {
    LocalUpdateSourceEntry {
        source: entry.source.clone(),
        source_url: entry.source_url.clone(),
        source_type: Some(entry.source_type.clone()),
        r#ref: entry.r#ref.clone(),
        skill_path: entry.skill_path.clone(),
        skill_name: entry.skill_name.clone(),
    }
}

fn dir_has_skill_md(dir: &Path) -> bool {
    if dir.join("SKILL.md").exists() {
        return true;
    }
    match std::fs::read_dir(dir) {
        Ok(entries) => entries.flatten().any(|entry| {
            entry
                .file_name()
                .to_string_lossy()
                .eq_ignore_ascii_case("skill.md")
        }),
        Err(_) => false,
    }
}

/// upstream `getLockedSkillState(name, entry, cwd, dir)` with an explicit install
/// dir (the Rust lock helper only checks the canonical dir, which copy-mode
/// installs do not have).
pub(crate) fn locked_skill_state_in_dir(entry: &LocalSkillLockEntry, dir: &Path) -> String {
    if !dir_has_skill_md(dir) {
        return "missing".to_string();
    }
    // Empty hash means disk could not be verified when a v1 lock was migrated.
    if entry.computed_hash.is_empty() {
        return "modified".to_string();
    }
    match compute_skill_folder_hash(dir) {
        Ok(hash) if hash == entry.computed_hash => "tracked".to_string(),
        _ => "modified".to_string(),
    }
}

/// Select from this checkout by the same subpath and requested name as a frozen restore.
pub(crate) fn find_restorable_project_skill(
    temp_dir: &Path,
    name: &str,
    entry: &LocalSkillLockEntry,
    commit: &str,
) -> Result<Option<Skill>> {
    let Some(skill_path) = entry.skill_path.as_deref().filter(|s| !s.is_empty()) else {
        return Ok(None);
    };
    if !is_subpath_safe(temp_dir, skill_path) {
        return Ok(None);
    }
    let skill_md_path = temp_dir.join(skill_path);
    let Some(skill_dir) = skill_md_path.parent() else {
        return Ok(None);
    };
    let basename = skill_md_path
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "SKILL.md".to_string());
    let real_root = std::fs::canonicalize(temp_dir)
        .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
    if !is_skill_within(&real_root, skill_dir, &basename) {
        return Ok(None);
    }

    let mut pinned = entry.clone();
    pinned.r#ref = Some(commit.to_string());
    let Some(source) = build_local_update_source(&local_entry_to_local_source(&pinned)) else {
        return Ok(None);
    };
    let restore = match parse_source(&source, &ParseSourceOptions::default()) {
        Ok(parsed) => parsed,
        Err(_) => return Ok(None),
    };
    if restore.r#ref.as_deref() != Some(commit) {
        return Ok(None);
    }

    let source_name = source_name_of(name, entry.skill_name.as_deref());
    let fetched = fetch_source(&SourceRequest {
        parsed: ParsedSourceT {
            kind: SourceKind::Local,
            url: temp_dir.to_string_lossy().into_owned(),
            local_path: Some(temp_dir.to_string_lossy().into_owned()),
            ..Default::default()
        },
        skill_paths: Some(vec![skill_path.to_string()]),
        skills: vec![source_name.to_string()],
        ..Default::default()
    })?;
    let selected = match &fetched.resolved {
        Some(resolved) => filter_skills(&resolved.skills, &[source_name.to_string()]),
        None => Vec::new(),
    };
    if selected.len() == 1 {
        let matched = &selected[0];
        let matched_md =
            Path::new(&matched.path).join(matched.skill_md_file.as_deref().unwrap_or("SKILL.md"));
        if matched.name == source_name && matched_md == skill_md_path {
            return Ok(Some(matched.clone()));
        }
    }
    Ok(None)
}

/// Every candidate skill directory of a scope with its parsed skill name, if
/// any. Unlike `list_installed_skills`, copies with a missing or invalid
/// SKILL.md are included (upstream `onSkillDirectory`).
pub(crate) fn scan_skill_directories(
    is_global: bool,
    cwd: &Path,
) -> Vec<(PathBuf, Option<String>)> {
    let mut scan_dirs: Vec<PathBuf> = vec![crate::agents::installer::get_canonical_skills_dir(
        is_global,
        Some(cwd),
    )];
    scan_dirs.extend(
        get_agent_skills_dir_map(is_global, Some(cwd))
            .into_values()
            .map(PathBuf::from),
    );
    if !is_global {
        scan_dirs.extend(
            get_all_subagent_skills_dirs(Some(cwd))
                .into_iter()
                .map(|(_, dir)| dir),
        );
    }
    scan_dirs.sort();
    scan_dirs.dedup();

    let mut found = Vec::new();
    for base in &scan_dirs {
        let Ok(entries) = std::fs::read_dir(base) else {
            continue;
        };
        for entry in entries.flatten() {
            let is_dir_like = entry
                .file_type()
                .is_ok_and(|ft| ft.is_dir() || ft.is_symlink());
            if !is_dir_like {
                continue;
            }
            let skill_dir = entry.path();
            let parsed_name = crate::skills::discovery::find_skill_md_file(&skill_dir)
                .and_then(|md| {
                    parse_skill_md(&md, &ParseSkillMdOptions::default())
                        .ok()
                        .flatten()
                })
                .map(|skill| skill.name);
            found.push((skill_dir, parsed_name));
        }
    }
    found
}

/**
 * Record the commit that installed, unpinned Git skills `names` match, so the
 * next restore is reproducible.
 */
pub(crate) fn pin_project_skill_commits(names: &[String], cwd: &Path) -> Result<()> {
    if names.is_empty() {
        return Ok(());
    }
    let lock = read_local_lock_for_pinning(Some(cwd))?;
    let entries: Vec<(String, LocalSkillLockEntry)> = lock
        .skills
        .iter()
        .filter(|(name, entry)| {
            entry.source_type != "node_modules"
                && entry.source_type != "local"
                && names.contains(name)
        })
        .filter(|(_, entry)| {
            is_git_source_type(&entry.source_type)
                && entry.skill_path.as_deref().is_some_and(|s| !s.is_empty())
                && !entry.computed_hash.is_empty()
                && entry.commit.is_none()
        })
        .map(|(name, entry)| (name.clone(), entry.clone()))
        .collect();
    if entries.is_empty() {
        return Ok(());
    }

    let mut installed_at: HashMap<String, HashSet<PathBuf>> = HashMap::new();
    for (skill_dir, parsed_name) in scan_skill_directories(false, cwd) {
        let dir_name = skill_dir
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let name_key = parsed_name.as_deref().unwrap_or(dir_name.as_str());
        for key in [sanitize_name(&dir_name), sanitize_name(name_key)] {
            installed_at
                .entry(key)
                .or_default()
                .insert(skill_dir.clone());
        }
    }

    let groups = group_values_preserving(entries, &|(_, entry)| {
        let url = entry
            .source_url
            .clone()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| entry.source.clone());
        format!(
            "{}\n{}\n{}",
            entry.source_type,
            url,
            entry.r#ref.as_deref().unwrap_or("")
        )
    });
    let group_refs: Vec<&Vec<(String, LocalSkillLockEntry)>> = groups.iter().collect();
    let groups_of_pins = map_concurrent(&group_refs, fetch_concurrency(), |group| {
        let (_, first_entry) = &group[0];
        let clone_url = build_local_clone_source(&local_entry_to_local_source(first_entry));
        // Pinning is best effort: a source that cannot be fetched stays unpinned
        let mut pins: Vec<(String, LocalSkillLockEntry, String)> = Vec::new();
        let Some(clone_url) = clone_url else {
            return pins;
        };
        let Ok(temp_dir) = clone_repo(
            &clone_url,
            first_entry.r#ref.as_deref(),
            &CloneOptions::default(),
        ) else {
            return pins;
        };
        let commit = match commit_policy() {
            Some(policy) => check_commit_policy(&temp_dir, &clone_url, &policy)
                .map_err(|error| {
                    for (name, _) in group.iter() {
                        warn_skill_skipped(name, &format_error(&error));
                    }
                })
                .ok(),
            None => get_head_commit(&temp_dir).ok().flatten(),
        };
        let Some(commit) = commit.filter(|commit| !commit.is_empty()) else {
            let _ = cleanup_temp_dir(&temp_dir);
            return pins;
        };
        fetch_submodules(&temp_dir, None, true);
        let inner = |pins: &mut Vec<(String, LocalSkillLockEntry, String)>| -> Result<()> {
            for (name, entry) in group.iter() {
                let Some(paths) = installed_at.get(&sanitize_name(name)) else {
                    continue;
                };
                let all_tracked = paths
                    .iter()
                    .all(|path| locked_skill_state_in_dir(entry, path) == "tracked");
                if !all_tracked {
                    continue;
                }
                let skill = match find_restorable_project_skill(&temp_dir, name, entry, &commit) {
                    Ok(Some(skill)) => skill,
                    Ok(None) => continue,
                    Err(_) => continue,
                };
                let locked = as_locked_skill(&skill, name, entry.skill_name.as_deref());
                let skill_file_name = entry
                    .skill_path
                    .as_deref()
                    .filter(|_| entry.computed_hash_scope.as_deref() == Some("skill-file"))
                    .and_then(|path| path.rsplit('/').next());
                let hash = source_skill_hash(&locked, skill_file_name);
                if hash == entry.computed_hash {
                    pins.push((name.clone(), entry.clone(), commit.clone()));
                }
            }
            Ok(())
        };
        let _ = inner(&mut pins);
        let _ = cleanup_temp_dir(&temp_dir);
        pins
    });

    let flat: Vec<(String, LocalSkillLockEntry, String)> =
        groups_of_pins.into_iter().flatten().collect();
    pin_local_skill_commits(&flat, Some(cwd))
}
