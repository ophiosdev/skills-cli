use crate::agents::definitions::{
    get_agent, get_agent_ids, get_agent_skills_dir_map, get_all_subagent_skills_dirs,
    get_own_canonical_agents, get_subagent_agents, is_universal_agent, supports_global_install,
    AGENT_PROJECT_SKILL_DIRS,
};
use crate::agents::installer::{
    get_canonical_path, get_canonical_skills_dir, get_install_path, list_installed_skills,
    should_skip_project_agent_dir, InstallOptions, ListInstalledOptions,
};
use crate::commands::remove::{remove_command, RemoveOptions};
use crate::commands::update::plugin_groups::{
    current_plugin_name, fetch_tree_plugin_groups, read_clone_plugin_groups, PluginGroups,
};
use crate::commands::update::prune::prune_skip_reason_full;
use crate::diagnostics::{format_error, warn, with_warnings, Diagnostic, Result};
use crate::lock::global::{
    add_skill_to_lock, get_skill_lock_path, read_skill_lock, SkillLockEntry,
};
use crate::lock::local::{
    add_skill_to_local_lock, add_skills_to_local_lock, compute_skill_file_hash,
    compute_skill_folder_hash, get_installed_skill_dir, get_local_lock_path,
    get_locked_skill_state, read_local_lock, LocalSkillLockEntry,
};
use crate::security::audit::{find_flagged_audits, FlaggedSkillAudit};
use crate::security::commit_policy::{check_commit_policy, commit_policy, is_commit_policy_error};
use crate::skills::discovery::{
    discover_skills, filter_skills, is_internal_skill, is_subpath_safe, parse_skill_md,
    DiscoverSkillsOptions, ParseSkillMdOptions,
};
use crate::skills::pipeline::{
    self, as_locked_skill, find_restorable_project_skill, is_git_source_type,
    local_entry_to_local_source, locked_skill_state_in_dir, source_name_of, FetchedInstallOutcome,
    FetchedSource, InstallPlacement, ResolvedSkills, SourceRequest, TargetInstallResult,
};
use crate::skills::relocation::{
    normalize_skill_path, resolve_skill_locations, resolve_tree_skill_path,
    DiscoveredSkillLocation, LockSkillLocation, SkillLocationResolution,
};
use crate::skills::sanitize::{lowercase_js, nfc, sanitize_metadata, sanitize_name};
use crate::skills::targets::{
    build_install_targets, default_install_mode, non_interactive_target_agents_filtered,
    skip_agents_without_global_dir, target_display_name, InstallTarget,
};
use crate::sources::blob::{
    fetch_gitea_repo_tree, fetch_repo_tree, fetch_tree_skill_frontmatters, find_skill_md_paths,
    get_skill_folder_hash_from_tree, RepoTree, TreeSkillCandidate, TreeSkillFrontmatter,
};
use crate::sources::git::{
    cleanup_temp_dir, clone_repo, fetch_submodules, get_git_tree_hash, get_head_commit,
    get_remote_head_commit, CloneOptions,
};
use crate::sources::gitea_host::is_gitea_host;
use crate::sources::parser::{get_owner_repo, parse_source, ParseSourceOptions};
use crate::sources::update_source::{
    build_github_compare_url, build_local_clone_source, build_local_update_source,
    build_reinstall_commands, build_update_install_source, format_source_input,
    locked_subpath_for_update, matches_update_source, should_use_full_depth_for_update,
    LocalUpdateSourceEntry, ReinstallSkill, UpdateSourceEntry,
};
use crate::sources::wellknown::{
    compute_well_known_skill_digest, get_well_known_max_index_bytes, WellKnownFileContent,
    WellKnownSkill, WellKnownSkillEntry,
};
use crate::types::{
    agent_allowed, agents_cfg, AgentType, AgentsCfg, InstallMode, ParsedSource, Skill, SourceKind,
};
use crate::ui::color::{BOLD, CLEAR_LINE, DIM, RESET, TEXT};
use crate::utils::args::{value_bool, value_string, verify_cli_args, ParseCliArgsOptions};
use crate::utils::concurrency::{
    fetch_concurrency, group_values_preserving, http_concurrency, map_concurrent,
};
use crate::utils::paths::{is_skill_within, is_within_root, try_realpath_sync};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

/// `update --json` reserves stdout for the final JSON array: while this is
/// set, this module's `println!` output goes to stderr (upstream swaps
/// `process.stdout.write` for the duration of the run).
static JSON_STDOUT_REDIRECTED: AtomicBool = AtomicBool::new(false);

macro_rules! println {
    () => {
        if JSON_STDOUT_REDIRECTED.load(Ordering::SeqCst) {
            eprintln!()
        } else {
            std::println!()
        }
    };
    ($($arg:tt)*) => {
        if JSON_STDOUT_REDIRECTED.load(Ordering::SeqCst) {
            eprintln!($($arg)*)
        } else {
            std::println!($($arg)*)
        }
    };
}

/// One reported skill in `update --json` / `check --json`.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ReportedSkill {
    pub name: String,
    pub status: String,
    pub detail: Option<String>,
    pub source: Option<String>,
    pub latest_hash: Option<String>,
    pub compare_url: Option<String>,
}

/// Per-skill outcome collector for `update --json` / `check --json`; selected
/// skills never reported are up to date. A failure stays failed even if a later
/// step reports the skill again.
#[derive(Debug, Default)]
pub struct ReportCollector {
    entries: Mutex<Vec<ReportedSkill>>,
}

impl ReportCollector {
    pub fn report(&self, item: ReportedSkill) {
        let mut guard = self.entries.lock().unwrap_or_else(|e| e.into_inner());
        match guard.iter_mut().find(|existing| existing.name == item.name) {
            Some(existing) if existing.status == "failed" => {}
            Some(existing) => *existing = item,
            None => guard.push(item),
        }
    }

    pub fn entries_in_order(&self) -> Vec<ReportedSkill> {
        self.entries
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
}

fn report_outcome(
    reporter: Option<&Arc<ReportCollector>>,
    name: &str,
    status: &str,
    detail: Option<&str>,
    source: Option<&str>,
) {
    if let Some(reporter) = reporter {
        reporter.report(ReportedSkill {
            name: name.to_string(),
            status: status.to_string(),
            detail: detail.map(str::to_string),
            source: source.map(str::to_string),
            ..Default::default()
        });
    }
}

fn report_from_options(
    options: &UpdateCheckOptions,
    name: &str,
    status: &str,
    detail: Option<&str>,
) {
    report_outcome(options.report_result.as_ref(), name, status, detail, None);
}

/// Why `check` lists a skill, with the details `check --json` prints.
#[derive(Debug, Clone, PartialEq, Default)]
struct OutdatedInfo {
    missing: bool,
    latest_hash: Option<String>,
    compare_url: Option<String>,
}

/// `source`, or `None` when it is a URL that could carry credentials.
fn sanitize_json_source(source: &str) -> Option<&str> {
    let cleaned: String = source
        .trim_matches(|c: char| c <= ' ')
        .chars()
        .filter(|c| !matches!(c, '\t' | '\n' | '\r'))
        .collect();
    let is_url = cleaned.split_once(':').filter(|(scheme, _)| {
        scheme.starts_with(|c: char| c.is_ascii_alphabetic())
            && scheme
                .chars()
                .all(|c| c.is_ascii_alphanumeric() || matches!(c, '+' | '-' | '.'))
    });
    let Some((scheme, rest)) = is_url else {
        return Some(source);
    };
    // URL parsers accept any number of slashes (either way) for web schemes.
    let is_web = matches!(
        scheme.to_ascii_lowercase().as_str(),
        "http" | "https" | "ws" | "wss" | "ftp"
    );
    let authority_start = if is_web {
        Some(rest.trim_start_matches(['/', '\\']))
    } else {
        rest.strip_prefix("//")
    };
    let has_user = authority_start.is_some_and(|after| {
        let end = after
            .find(|c| matches!(c, '/' | '?' | '#') || (is_web && c == '\\'))
            .unwrap_or(after.len());
        after[..end]
            .rsplit_once('@')
            .is_some_and(|(user, _)| !user.is_empty() && user != ":")
    });
    let (before_hash, hash) = rest.split_once('#').unwrap_or((rest, ""));
    let has_search = before_hash
        .split_once('?')
        .is_some_and(|(_, search)| !search.is_empty());
    (!has_user && !has_search && hash.is_empty()).then_some(source)
}

/// The failure detail for a source; JSON output never quotes one that could
/// carry credentials.
fn source_failure_detail<'a>(
    options: &UpdateCheckOptions,
    source: &str,
    detail: &'a str,
) -> &'a str {
    if options.json && sanitize_json_source(source).is_none() {
        "Failed to check skill source"
    } else {
        detail
    }
}

#[derive(Debug, Clone, PartialEq, Default)]
pub enum UpdateScope {
    #[default]
    All,
    Global,
    Project,
}

#[derive(Debug, Clone, Default)]
pub struct UpdateCheckOptions {
    pub global: bool,
    pub project: bool,
    pub yes: bool,
    pub prune: bool,
    pub discover: bool,
    pub bypass_audit: bool,
    pub audit: bool,
    pub no_config: bool,
    pub json: bool,
    pub source: Option<String>,
    pub skills: Vec<String>,
    pub report_result: Option<Arc<ReportCollector>>,
}

impl PartialEq for UpdateCheckOptions {
    fn eq(&self, other: &Self) -> bool {
        self.global == other.global
            && self.project == other.project
            && self.yes == other.yes
            && self.prune == other.prune
            && self.discover == other.discover
            && self.bypass_audit == other.bypass_audit
            && self.audit == other.audit
            && self.no_config == other.no_config
            && self.json == other.json
            && self.source == other.source
            && self.skills == other.skills
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SkippedSkill {
    pub name: String,
    pub reason: String,
    #[serde(rename = "sourceUrl")]
    pub source_url: String,
    #[serde(rename = "sourceType")]
    pub source_type: String,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    #[serde(rename = "skillName", default, skip_serializing_if = "Option::is_none")]
    pub skill_name: Option<String>,
    #[serde(
        rename = "installMode",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub install_mode: Option<String>,
}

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

pub fn parse_update_options(args: &[String]) -> Result<UpdateCheckOptions> {
    let specs = crate::commands::specs::update_specs();
    let parsed = verify_cli_args(args, &specs, &ParseCliArgsOptions::default())?;
    let values = &parsed.values;
    Ok(UpdateCheckOptions {
        global: value_bool(values, "global"),
        project: value_bool(values, "project"),
        yes: value_bool(values, "yes"),
        prune: value_bool(values, "prune"),
        discover: value_bool(values, "discover"),
        bypass_audit: value_bool(values, "bypass-audit"),
        audit: value_bool(values, "audit"),
        no_config: value_bool(values, "no-config"),
        json: value_bool(values, "json"),
        source: value_string(values, "source"),
        skills: parsed.positionals,
        report_result: None,
    })
}

// ---------------------------------------------------------------------------
// Small helpers
// ---------------------------------------------------------------------------

fn log_dim(message: &str) {
    println!("{DIM}{message}{RESET}");
}

fn log_text(message: &str) {
    println!("{TEXT}{message}{RESET}");
}

fn print_fetching(source_count: usize) {
    if source_count == 0 {
        return;
    }
    log_dim(&format!(
        "Fetching {source_count} source{}…",
        if source_count == 1 { "" } else { "s" }
    ));
}

fn print_checking_source(source: &str) {
    println!("{CLEAR_LINE}{DIM}Checking skills from source: {source}{RESET}");
    let _ = std::io::stdout().flush();
}

pub(crate) fn warn_skill_skipped(name: &str, reason: &str) {
    warn(&Diagnostic::new(
        "SKILLS_SKILL_SKIPPED",
        format!("⚠ Skipped {} — {}", sanitize_metadata(name), reason),
    ));
}

const COMMIT_SHA_RE_LEN: usize = 40;

fn is_commit_sha_str(value: &str) -> bool {
    value.len() == COMMIT_SHA_RE_LEN && value.chars().all(|c| c.is_ascii_hexdigit())
}

fn current_cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_default()
}

fn is_path_occupied(target: &Path) -> bool {
    match std::fs::symlink_metadata(target) {
        Ok(_) => true,
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    }
}

/// Resolve the nearest existing parent before writing into a project.
fn has_project_parent(target: &Path, project_root: &Path) -> bool {
    let mut parent = target.parent().map(|p| p.to_path_buf());
    loop {
        let Some(current) = parent else {
            return false;
        };
        if let Some(resolved) = try_realpath_sync(&current) {
            return is_within_root(project_root, &resolved);
        }
        // A dangling symlink must not be treated as an absent directory.
        if is_path_occupied(&current) {
            return false;
        }
        match current.parent() {
            Some(up) if up != current => parent = Some(up.to_path_buf()),
            _ => return false,
        }
    }
}

/// Return the resolved path of `target` when it exists and, in project scope,
/// both `target` and its parent stay strictly inside `project_root`.
fn resolve_contained_path(target: &Path, project_root: Option<&Path>) -> Option<PathBuf> {
    let real_target = try_realpath_sync(target)?;
    let Some(project_root) = project_root else {
        return Some(real_target);
    };
    let parent = target.parent()?;
    let real_parent = try_realpath_sync(parent)?;
    let is_child = |p: &Path| p != project_root && is_within_root(project_root, p);
    if is_child(&real_parent) && is_child(&real_target) {
        Some(real_target)
    } else {
        None
    }
}

fn find_skill_md_file_sync(dir: &Path) -> Option<PathBuf> {
    let exact = dir.join("SKILL.md");
    if exact.exists() {
        return Some(exact);
    }
    let entries = std::fs::read_dir(dir).ok()?;
    let mut names: Vec<String> = entries
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .filter(|name| name.to_lowercase() == "skill.md")
        .collect();
    names.sort();
    names.first().map(|name| dir.join(name))
}

/// The real path of an existing copied skill directory: a non-symlink
/// directory containing a non-symlink `SKILL.md` file, contained inside
/// `project_root` when checking project scope.
fn resolve_existing_copy(path: &Path, project_root: Option<&Path>) -> Option<PathBuf> {
    let metadata = std::fs::symlink_metadata(path).ok()?;
    if !metadata.is_dir() {
        return None;
    }
    let real = resolve_contained_path(path, project_root)?;
    let skill_md = find_skill_md_file_sync(&real)?;
    let md_metadata = std::fs::symlink_metadata(&skill_md).ok()?;
    if md_metadata.is_file() {
        Some(real)
    } else {
        None
    }
}

fn agent_supports_flat_skill(agent: AgentType) -> bool {
    get_agent(agent)
        .and_then(|c| c.supports_flat_markdown_skill)
        .unwrap_or(false)
}

fn agent_owns_canonical(agent: AgentType) -> bool {
    get_agent(agent)
        .and_then(|c| c.owns_canonical_dir)
        .unwrap_or(false)
}

fn has_own_canonical_skill(
    name: &str,
    agent: AgentType,
    subagent: Option<&str>,
    project_root: &Path,
) -> bool {
    let options = InstallOptions {
        global: false,
        cwd: None,
        subagent: subagent.map(str::to_string),
        ..Default::default()
    };
    let path = get_install_path(name, agent, &options);
    if resolve_existing_copy(&path, Some(project_root)).is_some() {
        return true;
    }
    if !agent_supports_flat_skill(agent) {
        return false;
    }
    let flat_path = PathBuf::from(format!("{}.md", path.display()));
    std::fs::symlink_metadata(&flat_path).is_ok_and(|m| m.is_file())
        && resolve_contained_path(&flat_path, Some(project_root)).is_some()
}

/// The shared (`.agents`) directory of `name`, regardless of detected agents.
fn shared_canonical_path(name: &str, global: bool) -> PathBuf {
    get_canonical_skills_dir(global, None).join(sanitize_name(name))
}

/// Restoring a missing skill can replace both the canonical directory and agent copies.
fn has_restore_conflict(name: &str, placement: &InstallPlacement) -> bool {
    let mut paths: HashSet<PathBuf> = HashSet::new();
    for target in &placement.targets {
        paths.insert(get_install_path(
            name,
            target.agent,
            &InstallOptions {
                global: placement.global,
                subagent: target.subagent.clone(),
                ..Default::default()
            },
        ));
        // An agent that owns its canonical directory installs straight into it.
        if placement.mode != InstallMode::Copy && !agent_owns_canonical(target.agent) {
            paths.insert(shared_canonical_path(name, placement.global));
        }
    }
    paths.iter().any(|path| match std::fs::read_dir(path) {
        Ok(mut entries) => entries.next().is_some(),
        Err(error) => error.kind() != std::io::ErrorKind::NotFound,
    })
}

fn has_canonical_install(name: &str, global: bool, project_root: Option<&Path>) -> bool {
    let canonical_path = shared_canonical_path(name, global);
    if !canonical_path.exists() {
        return false;
    }
    let Some(skill_md_path) = find_skill_md_file_sync(&canonical_path) else {
        return false;
    };
    if !skill_md_path.exists() {
        return false;
    }
    if global {
        return true;
    }
    let Some(project_root) = project_root else {
        return false;
    };
    resolve_contained_path(&canonical_path, Some(project_root)).is_some()
        && resolve_contained_path(&skill_md_path, Some(project_root)).is_some()
}

/// Agent folders that hold a real copy of `name` (deduplicated by real path).
fn existing_copies(
    name: &str,
    global: bool,
    subagent_targets: Option<&[InstallTarget]>,
    project_root: Option<&Path>,
) -> Vec<InstallTarget> {
    if !global && project_root.is_none() {
        return Vec::new();
    }
    let mut seen: HashSet<PathBuf> = HashSet::new();
    let mut targets: Vec<InstallTarget> = Vec::new();
    for agent in get_agent_ids() {
        if agent_owns_canonical(agent) {
            continue;
        }
        if global && !supports_global_install(agent) {
            continue;
        }
        let real = resolve_existing_copy(
            &get_install_path(
                name,
                agent,
                &InstallOptions {
                    global,
                    ..Default::default()
                },
            ),
            project_root,
        );
        if let Some(real) = real {
            if seen.insert(real) {
                targets.push(InstallTarget {
                    agent,
                    subagent: None,
                });
            }
        }
    }
    if let Some(project_root) = project_root {
        for agent in get_own_canonical_agents() {
            let matching: Vec<InstallTarget> = subagent_targets
                .unwrap_or(&[])
                .iter()
                .filter(|t| t.agent == agent)
                .cloned()
                .collect();
            if !matching.is_empty() {
                let any_own = matching.iter().any(|t| {
                    has_own_canonical_skill(name, agent, t.subagent.as_deref(), project_root)
                });
                if !targets.is_empty() || any_own {
                    targets.extend(matching);
                }
            } else if has_own_canonical_skill(name, agent, None, project_root) {
                targets.push(InstallTarget {
                    agent,
                    subagent: None,
                });
            }
        }
    }
    targets
}

fn install_mode_of_str(value: Option<&str>) -> Option<InstallMode> {
    match value {
        Some("copy") => Some(InstallMode::Copy),
        _ => None,
    }
}

/// Where an updated skill goes, keyed by its installed name (the lock key).
struct PlacementResolver {
    global: bool,
    target_agents: Option<Vec<AgentType>>,
    agents_config: Option<AgentsCfg>,
}

impl PlacementResolver {
    fn new(global: bool, agents_config: Option<AgentsCfg>) -> Self {
        Self {
            global,
            target_agents: None,
            agents_config,
        }
    }

    fn is_allowed(&self, agent: AgentType) -> bool {
        match &self.agents_config {
            Some(cfg) => agent_allowed(&agent, cfg),
            None => true,
        }
    }

    /// Keep in-place refresh targets within configured agent limits, except
    /// agents that cannot create missing roots or that already hold the skill.
    fn refresh_targets(
        &self,
        targets: Vec<InstallTarget>,
        name: &str,
        project_root: Option<&Path>,
        has_subagents: bool,
    ) -> Vec<InstallTarget> {
        targets
            .into_iter()
            .filter(|t| {
                let create_missing = has_subagents && get_subagent_agents().contains(&t.agent);
                !create_missing
                    || self.is_allowed(t.agent)
                    || project_root.is_some_and(|root| {
                        has_own_canonical_skill(name, t.agent, t.subagent.as_deref(), root)
                    })
            })
            .collect()
    }

    fn resolve(
        &mut self,
        name: Option<&str>,
        subagents: Option<&[String]>,
        install_mode: Option<InstallMode>,
    ) -> InstallPlacement {
        let global = self.global;
        let project_root = if global {
            None
        } else {
            try_realpath_sync(&current_cwd())
        };
        let has_subagents = !global && subagents.is_some_and(|s| !s.is_empty());
        let parsed_subagents: Vec<Option<String>> = if has_subagents {
            subagents
                .expect("subagents checked above")
                .iter()
                .map(|s| if s.is_empty() { None } else { Some(s.clone()) })
                .collect()
        } else {
            vec![None]
        };
        let to_targets = |agents: &[AgentType]| build_install_targets(agents, &parsed_subagents);
        let subagent_roots: Vec<AgentType> = if has_subagents {
            get_subagent_agents()
        } else {
            Vec::new()
        };
        // Refreshing an installed skill in place may also recreate the folder of
        // an agent that owns its canonical dir; a fresh placement may not.
        let refresh_roots: Vec<AgentType> = subagent_roots
            .iter()
            .copied()
            .chain(get_own_canonical_agents())
            .collect();

        let filter_project_targets =
            |targets: Vec<InstallTarget>, mode: InstallMode| -> Vec<InstallTarget> {
                if global {
                    return targets;
                }
                let Some(name) = name else {
                    return targets;
                };
                let Some(project_root) = project_root.as_deref() else {
                    return Vec::new();
                };
                if mode != InstallMode::Copy
                    && !has_project_parent(&shared_canonical_path(name, false), project_root)
                {
                    return Vec::new();
                }
                targets
                    .into_iter()
                    .filter(|t| {
                        has_project_parent(
                            &get_install_path(
                                name,
                                t.agent,
                                &InstallOptions {
                                    global: false,
                                    subagent: t.subagent.clone(),
                                    ..Default::default()
                                },
                            ),
                            project_root,
                        )
                    })
                    .collect()
            };

        if let Some(name) = name {
            if install_mode != Some(InstallMode::Copy)
                && has_canonical_install(name, global, project_root.as_deref())
            {
                let extra_own_agents: Vec<AgentType> = match project_root.as_deref() {
                    Some(root) => get_own_canonical_agents()
                        .into_iter()
                        .filter(|agent| {
                            (has_subagents && get_subagent_agents().contains(agent))
                                || has_own_canonical_skill(name, *agent, None, root)
                        })
                        .collect(),
                    None => Vec::new(),
                };
                let mut agent_list = vec![AgentType::Universal];
                agent_list.extend(extra_own_agents);
                // An `install --copy` override leaves the lock unchanged, but existing
                // copies must still be refreshed alongside the shared directory.
                let canonical = try_realpath_sync(&shared_canonical_path(name, global));
                let copies: Vec<InstallTarget> =
                    existing_copies(name, global, None, project_root.as_deref())
                        .into_iter()
                        .filter(|t| {
                            let path = get_install_path(
                                name,
                                t.agent,
                                &InstallOptions {
                                    global,
                                    ..Default::default()
                                },
                            );
                            !agent_owns_canonical(t.agent) && try_realpath_sync(&path) != canonical
                        })
                        .collect();
                let mode = if copies.is_empty() {
                    InstallMode::Symlink
                } else {
                    InstallMode::Copy
                };
                let mut targets = to_targets(&agent_list);
                targets.extend(copies);
                let targets = self.refresh_targets(
                    filter_project_targets(targets, mode),
                    name,
                    project_root.as_deref(),
                    has_subagents,
                );
                return InstallPlacement {
                    global,
                    targets,
                    mode,
                    cwd: None,
                    create_missing_roots: refresh_roots,
                };
            }
            let subagent_targets = if has_subagents {
                Some(filter_project_targets(
                    to_targets(&get_subagent_agents()),
                    InstallMode::Copy,
                ))
            } else {
                None
            };
            let targets = self.refresh_targets(
                existing_copies(
                    name,
                    global,
                    subagent_targets.as_deref(),
                    project_root.as_deref(),
                ),
                name,
                project_root.as_deref(),
                has_subagents,
            );
            if !targets.is_empty() {
                return InstallPlacement {
                    global,
                    targets,
                    mode: InstallMode::Copy,
                    cwd: None,
                    create_missing_roots: refresh_roots,
                };
            }
        }

        if self.target_agents.is_none() {
            let detected = non_interactive_target_agents_filtered(&current_cwd(), !global, &|a| {
                self.is_allowed(a)
            });
            self.target_agents = Some(skip_agents_without_global_dir(&detected, global, false));
        }
        let mut target_agents = self
            .target_agents
            .clone()
            .expect("target_agents populated above");
        if has_subagents {
            for agent in get_subagent_agents() {
                if self.is_allowed(agent) && !target_agents.contains(&agent) {
                    target_agents.push(agent);
                }
            }
        }
        let raw_targets = to_targets(&target_agents);
        let mode = install_mode.unwrap_or_else(|| default_install_mode(&raw_targets, global));
        let targets = filter_project_targets(raw_targets, mode);
        InstallPlacement {
            global,
            targets,
            mode,
            cwd: None,
            create_missing_roots: subagent_roots,
        }
    }
}

// ---------------------------------------------------------------------------
// Counts / reporter
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct Counts {
    success: usize,
    fail: usize,
    updated_names: HashSet<String>,
    json_reporter: Option<Arc<ReportCollector>>,
}

#[derive(Debug, Clone, PartialEq, Default)]
struct InstallOutcome {
    ok: bool,
    failed: Vec<String>,
    error: Option<String>,
}

#[derive(Debug, Default)]
struct Reporter {
    active: bool,
    count: usize,
    /// `check --json` collects outdated skills instead of printing them.
    json: Option<Arc<ReportCollector>>,
}

impl Reporter {
    fn report(&mut self, name: &str, info: OutdatedInfo) {
        if !self.active {
            return;
        }
        self.count += 1;
        if let Some(collector) = &self.json {
            collector.report(ReportedSkill {
                name: name.to_string(),
                status: if info.missing { "missing" } else { "outdated" }.to_string(),
                latest_hash: info.latest_hash,
                compare_url: info.compare_url,
                ..Default::default()
            });
            return;
        }
        log_text(&format!("↑ {} has an update", sanitize_metadata(name)));
        if let Some(url) = info.compare_url {
            println!("  Repository changes: {url}");
        }
    }
}

fn report_install(counts: &mut Counts, name: &str, outcome: &InstallOutcome) {
    let safe_name = sanitize_metadata(name);
    for failure in &outcome.failed {
        println!("  {DIM}✗ {failure}{RESET}");
    }
    if outcome.ok && outcome.error.is_none() {
        println!("  {TEXT}✓{RESET} Updated {safe_name}");
        counts.success += 1;
        counts.updated_names.insert(name.to_string());
        report_outcome(counts.json_reporter.as_ref(), name, "updated", None, None);
    } else {
        let detail = match &outcome.error {
            Some(error) => format!(": {error}"),
            None => String::new(),
        };
        println!("  {DIM}✗ Failed to update {safe_name}{detail}{RESET}");
        counts.fail += 1;
        let report_detail = outcome.error.clone().unwrap_or_else(|| {
            if outcome.failed.is_empty() {
                "Installation failed".to_string()
            } else {
                outcome.failed.join("; ")
            }
        });
        report_outcome(
            counts.json_reporter.as_ref(),
            name,
            "failed",
            Some(&report_detail),
            None,
        );
    }
}

fn target_outcome(results: &[TargetInstallResult]) -> InstallOutcome {
    InstallOutcome {
        ok: results.iter().any(|r| r.success),
        failed: results
            .iter()
            .filter(|r| !r.success)
            .map(|r| {
                let target = InstallTarget {
                    agent: r.agent,
                    subagent: r.subagent.clone(),
                };
                format!(
                    "{}: {}",
                    target_display_name(&target),
                    r.error
                        .clone()
                        .or_else(|| r.skip_reason.clone())
                        .unwrap_or_default()
                )
            })
            .collect(),
        error: None,
    }
}

fn install_fetched_skill(
    source: &FetchedSource,
    name: &str,
    skill_name: Option<&str>,
    placement: &InstallPlacement,
) -> Result<FetchedInstallOutcome> {
    log_text(&format!("Updating {}…", sanitize_metadata(name)));
    let select = |skills: &[Skill], _resolved: &ResolvedSkills| -> Vec<Skill> {
        skills
            .iter()
            .map(|skill| as_locked_skill(skill, name, skill_name))
            .collect()
    };
    pipeline::install_fetched_select(
        source,
        &[source_name_of(name, skill_name).to_string()],
        placement,
        Some(&select),
    )
}

/// Hold back skills the security audits flag: show the findings and, in an
/// interactive run, ask before installing each one. Block critical findings
/// without explicit `--yes`.
fn approve_flagged(
    skills: &[Skill],
    flagged: &[FlaggedSkillAudit],
    options: &UpdateCheckOptions,
) -> Result<bool> {
    let explicit_yes = options.yes;
    let prompt = !explicit_yes
        && std::io::stdin().is_terminal()
        && !crate::agents::detect::is_running_in_agent();
    for skill in skills {
        let Some(found) = flagged.iter().find(|f| f.skill.as_ref() == Some(skill)) else {
            continue;
        };
        let allowed = crate::security::audit::confirm_flagged_skill(
            Some(found),
            prompt,
            explicit_yes,
            "Install the update for {} anyway?",
            &|name| {
                println!("  {DIM}Skipped {name}{RESET}");
            },
        )?;
        if !allowed {
            return Ok(false);
        }
    }
    Ok(true)
}

fn audit_skills(
    sources: &[(ParsedSource, Vec<Skill>)],
    options: &UpdateCheckOptions,
) -> Result<Vec<FlaggedSkillAudit>> {
    if options.bypass_audit || sources.is_empty() {
        return Ok(Vec::new());
    }
    find_flagged_audits(sources)
}

/// Public GitHub lock entries use owner/repo shorthand to preserve the exact
/// skill subpath. Pin that shorthand to github.com so an ambient GH_HOST for a
/// GitHub Enterprise account cannot redirect an existing public installation.
fn parse_update_source(install_url: &str, source_type: &str) -> Result<ParsedSource> {
    let parsed = parse_source(
        install_url,
        &ParseSourceOptions {
            github_host: if source_type == "github" {
                Some("github.com".to_string())
            } else {
                None
            },
            cwd: None,
        },
    )?;
    // The source parser does not treat `file://` as a git source, so a `#ref`
    // appended by `build_update_install_source` stays in the URL and the clone
    // would try to open `<repo>#<ref>` as a path. Split it back out.
    if parsed.r#ref.is_none() && parsed.url.starts_with("file://") {
        if let Some((url, fragment)) = parsed.url.split_once('#') {
            let reference = fragment.split('@').next().unwrap_or_default();
            if !reference.is_empty() {
                return Ok(ParsedSource {
                    url: url.to_string(),
                    r#ref: Some(reference.to_string()),
                    ..parsed
                });
            }
        }
    }
    Ok(parsed)
}

// ---------------------------------------------------------------------------
// Pure helpers (ported literals)
// ---------------------------------------------------------------------------

pub fn has_project_skills(cwd: Option<&Path>) -> bool {
    let dir = cwd.map(|p| p.to_path_buf()).unwrap_or_else(current_cwd);
    if dir.join("skills-lock.json").exists() {
        return true;
    }
    let skills_dir = dir.join(".agents").join("skills");
    let Ok(entries) = std::fs::read_dir(&skills_dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let is_dir = entry.file_type().is_ok_and(|ft| ft.is_dir());
        if is_dir && skills_dir.join(entry.file_name()).join("SKILL.md").exists() {
            return true;
        }
    }
    false
}

pub fn resolve_update_scope(options: &UpdateCheckOptions) -> UpdateScope {
    if !options.skills.is_empty() {
        if options.global {
            return UpdateScope::Global;
        }
        if options.project {
            return UpdateScope::Project;
        }
        return UpdateScope::All;
    }
    if options.global && options.project {
        return UpdateScope::All;
    }
    if options.global {
        return UpdateScope::Global;
    }
    if options.project {
        return UpdateScope::Project;
    }
    // upstream: `options.yes || !stdin.isTTY` auto-detects; the TTY prompt branch
    // has no Rust seam in this port, so auto-detect in both cases.
    if has_project_skills(None) {
        UpdateScope::Project
    } else {
        UpdateScope::Global
    }
}

pub fn matches_skill_filter(name: &str, filter: Option<&[String]>) -> bool {
    let Some(filter) = filter.filter(|f| !f.is_empty()) else {
        return true;
    };
    let lower = name.to_lowercase();
    filter.iter().any(|pattern| pattern.to_lowercase() == lower)
}

/// Resolve installed folder names (`web-design`) to lock keys (`Web Design`).
/// Exact names win, and a folder shared by several entries never matches.
fn with_locked_skill_names<'a>(
    options: &UpdateCheckOptions,
    locked_names: impl Iterator<Item = &'a String>,
) -> UpdateCheckOptions {
    let names: Vec<&String> = locked_names.collect();
    let mut resolved = options.clone();
    for input in &mut resolved.skills {
        if names
            .iter()
            .any(|name| matches_skill_filter(name, Some(std::slice::from_ref(input))))
        {
            continue;
        }
        let folder = nfc(&lowercase_js(input));
        let mut matches = names.iter().filter(|name| sanitize_name(name) == folder);
        if let (Some(only), None) = (matches.next(), matches.next()) {
            *input = (*only).clone();
        }
    }
    resolved
}

pub fn get_skip_reason(entry: &SkillLockEntry) -> Option<String> {
    if entry.source_type == "local" {
        return Some("Local path".to_string());
    }
    if entry.source_type == "git" {
        return Some("Git URL".to_string());
    }
    if entry.source_type == "well-known" {
        return Some("Well-known skill".to_string());
    }
    // Checked first: a migrated pre-v3 entry has no hash but is not a private repo.
    if entry.skill_path.as_deref().is_none_or(|s| s.is_empty()) {
        return Some("No skill path recorded".to_string());
    }
    if entry.skill_folder_hash.is_empty() {
        return Some("Private or deleted repo".to_string());
    }
    Some("No version tracking".to_string())
}

pub fn get_install_source(skill: &SkippedSkill) -> String {
    let url = if skill.source_type == "well-known" {
        match skill.source_url.split_once("/.well-known/") {
            Some((head, _)) => head.to_string(),
            None => skill.source_url.clone(),
        }
    } else {
        skill.source_url.clone()
    };
    format_source_input(&url, skill.r#ref.as_deref())
}

pub fn print_skipped_skills(skipped: &[SkippedSkill], is_global: bool) {
    if skipped.is_empty() {
        return;
    }
    println!();
    log_dim(&format!(
        "{} skill(s) cannot be checked automatically:",
        skipped.len()
    ));
    let mut groups: Vec<(String, Vec<&SkippedSkill>)> = Vec::new();
    for skill in skipped {
        let key = get_install_source(skill);
        match groups.iter_mut().find(|(k, _)| *k == key) {
            Some((_, members)) => members.push(skill),
            None => groups.push((key, vec![skill])),
        }
    }
    for (source, skills) in &groups {
        let names = skills
            .iter()
            .map(|skill| sanitize_metadata(&skill.name))
            .collect::<Vec<_>>()
            .join(", ");
        println!(
            "  {TEXT}•{RESET} {names} {DIM}({}){RESET}",
            skills
                .first()
                .map(|s| s.reason.as_str())
                .unwrap_or_default()
        );
        let reinstall: Vec<ReinstallSkill> = skills
            .iter()
            .map(|skill| ReinstallSkill {
                name: skill.name.clone(),
                skill_name: skill.skill_name.clone(),
                install_mode: skill.install_mode.clone(),
            })
            .collect();
        let hints = build_reinstall_commands(source, &reinstall, is_global, cfg!(windows));
        for command in &hints.commands {
            println!("    {DIM}To update: {TEXT}{command}{RESET}");
        }
        if !hints.omitted.is_empty() {
            let target = if hints.commands.is_empty() {
                String::new()
            } else {
                let names: Vec<String> = hints
                    .omitted
                    .iter()
                    .map(|skill| sanitize_metadata(&skill.name))
                    .collect();
                format!(" {}", names.join(", "))
            };
            println!("    {DIM}To update: reinstall{target} manually; the source or skill name cannot be safely represented as a command.{RESET}");
        }
    }
}

// ---------------------------------------------------------------------------
// Unified lock entries
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
enum LockEntry {
    Global(SkillLockEntry),
    Project(LocalSkillLockEntry),
}

impl LockEntry {
    fn source(&self) -> &str {
        match self {
            LockEntry::Global(e) => &e.source,
            LockEntry::Project(e) => &e.source,
        }
    }
    /// upstream `sourceUrl || source` (empty string counts as absent).
    fn source_url_or_source(&self) -> String {
        let url = self.source_url_str();
        if url.is_empty() {
            self.source().to_string()
        } else {
            url
        }
    }
    fn source_url_str(&self) -> String {
        match self {
            LockEntry::Global(e) => e.source_url.clone(),
            LockEntry::Project(e) => e.source_url.clone().unwrap_or_default(),
        }
    }
    fn source_type(&self) -> &str {
        match self {
            LockEntry::Global(e) => &e.source_type,
            LockEntry::Project(e) => &e.source_type,
        }
    }
    fn r#ref(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.r#ref.as_deref(),
            LockEntry::Project(e) => e.r#ref.as_deref(),
        }
    }
    fn skill_path(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.skill_path.as_deref(),
            LockEntry::Project(e) => e.skill_path.as_deref(),
        }
    }
    fn skill_name(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.skill_name.as_deref(),
            LockEntry::Project(e) => e.skill_name.as_deref(),
        }
    }
    fn install_mode_str(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.install_mode.as_deref(),
            LockEntry::Project(e) => e.install_mode.as_deref(),
        }
    }
    fn install_mode(&self) -> Option<InstallMode> {
        install_mode_of_str(self.install_mode_str())
    }
    fn commit(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.commit.as_deref(),
            LockEntry::Project(e) => e.commit.as_deref(),
        }
    }
    fn well_known_digest(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.well_known_digest.as_deref(),
            LockEntry::Project(e) => e.well_known_digest.as_deref(),
        }
    }
    fn source_base_url(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.source_base_url.as_deref(),
            LockEntry::Project(_) => None,
        }
    }
    fn scope_hash(&self) -> String {
        match self {
            LockEntry::Global(e) => e.skill_folder_hash.clone(),
            LockEntry::Project(e) => e.computed_hash.clone(),
        }
    }
    fn to_update_source_entry(&self) -> UpdateSourceEntry {
        UpdateSourceEntry {
            source: self.source().to_string(),
            source_url: Some(self.source_url_str()),
            source_type: Some(self.source_type().to_string()),
            r#ref: self.r#ref().map(str::to_string),
            skill_path: self.skill_path().map(str::to_string),
            source_base_url: self.source_base_url().map(str::to_string),
        }
    }
    fn to_local_source_entry(&self) -> LocalUpdateSourceEntry {
        let url = self.source_url_str();
        LocalUpdateSourceEntry {
            source: self.source().to_string(),
            source_url: if url.is_empty() { None } else { Some(url) },
            source_type: Some(self.source_type().to_string()),
            r#ref: self.r#ref().map(str::to_string),
            skill_path: self.skill_path().map(str::to_string),
            skill_name: self.skill_name().map(str::to_string),
        }
    }
    fn to_lock_location(&self) -> LockSkillLocation {
        LockSkillLocation {
            skill_path: self.skill_path().map(str::to_string),
            skill_name: self.skill_name().map(str::to_string),
        }
    }
}

fn local_entry_to_update_source(entry: &LocalSkillLockEntry) -> UpdateSourceEntry {
    UpdateSourceEntry {
        source: entry.source.clone(),
        source_url: entry.source_url.clone(),
        source_type: Some(entry.source_type.clone()),
        r#ref: entry.r#ref.clone(),
        skill_path: entry.skill_path.clone(),
        source_base_url: None,
    }
}

fn subagents_of(entry: &LockEntry, is_global: bool) -> Option<Vec<String>> {
    if is_global {
        return None;
    }
    match entry {
        LockEntry::Project(e) => e.subagents.clone(),
        LockEntry::Global(_) => None,
    }
}

fn tracked_git_source_key(entry: &LockEntry) -> String {
    format!(
        "{}\n{}\n{}",
        entry.source_type(),
        entry.source_url_or_source(),
        entry.r#ref().unwrap_or("")
    )
}

fn read_scope_lock(is_global: bool) -> Result<HashMap<String, LockEntry>> {
    if is_global {
        match read_skill_lock() {
            Ok(lock) => Ok(lock
                .skills
                .into_iter()
                .map(|(name, entry)| (name, LockEntry::Global(entry)))
                .collect()),
            Err(error) => read_global_lock_tolerant(error),
        }
    } else {
        let lock = read_local_lock(None, false)?;
        Ok(lock
            .skills
            .into_iter()
            .map(|(name, entry)| (name, LockEntry::Project(entry)))
            .collect())
    }
}

/// The strict global lock reader rejects `null` entries; upstream update tolerates
/// them (`entry && matches...`). Re-read tolerantly, skipping null entries,
/// and surface the original diagnostic for any other malformed file.
fn read_global_lock_tolerant(original: Diagnostic) -> Result<HashMap<String, LockEntry>> {
    use crate::lock::global::SkillLockFile as LockFile;
    let path = get_skill_lock_path();
    let content = match std::fs::read_to_string(&path) {
        Ok(content) => content,
        Err(_) => return Err(original),
    };
    let value: serde_json::Value = match serde_json::from_str(&content) {
        Ok(value) => value,
        Err(_) => return Err(original),
    };
    let Some(skills) = value.get("skills").and_then(|v| v.as_object()) else {
        return Err(original);
    };
    let mut out: HashMap<String, LockEntry> = HashMap::new();
    for (name, entry_value) in skills {
        if entry_value.is_null() {
            continue;
        }
        match serde_json::from_value::<SkillLockEntry>(entry_value.clone()) {
            Ok(entry) => {
                out.insert(name.clone(), LockEntry::Global(entry));
            }
            Err(_) => return Err(original),
        }
    }
    let _ = LockFile::default();
    Ok(out)
}

fn installed_skill_names(is_global: bool) -> HashSet<String> {
    list_installed_skills(&ListInstalledOptions {
        global: is_global,
        cwd: None,
        agent_filter: Vec::new(),
    })
    .into_iter()
    .map(|skill| skill.name)
    .collect()
}

/// Well-known indexes name the install directory independently of SKILL.md
/// frontmatter, so these are directory names. A copy with invalid frontmatter
/// counts: it must not trigger a destructive reinstall.
fn installed_directory_names(is_global: bool) -> HashSet<String> {
    pipeline::scan_skill_directories(is_global, &current_cwd())
        .into_iter()
        .filter(|(dir, name)| name.is_some() || find_skill_md_file_sync(dir).is_some())
        .filter_map(|(dir, _)| dir.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect()
}

fn get_project_skills_for_update(
    locked_skills: &HashMap<String, LocalSkillLockEntry>,
    options: &UpdateCheckOptions,
) -> Vec<(String, String, LocalSkillLockEntry)> {
    locked_skills
        .iter()
        .flat_map(|(name, entry)| {
            if entry.source_type == "node_modules" {
                return None;
            }
            if !matches_skill_filter(name, Some(&options.skills)) {
                return None;
            }
            if !matches_update_source(
                &local_entry_to_update_source(entry),
                options.source.as_deref(),
            ) {
                return None;
            }
            let source = entry
                .source_url
                .clone()
                .filter(|s| !s.is_empty())
                .unwrap_or_else(|| entry.source.clone());
            Some((name.clone(), source, entry.clone()))
        })
        .collect()
}

fn print_legacy_project_skills(legacy: &[(String, LocalSkillLockEntry)]) {
    if legacy.is_empty() {
        return;
    }
    println!();
    log_dim(&format!(
        "{} project skill(s) cannot be updated automatically (installed before skillPath tracking):",
        legacy.len()
    ));
    for (name, entry) in legacy {
        let reinstall = build_local_update_source(&local_entry_to_local_source(entry));
        println!("  {TEXT}•{RESET} {}", sanitize_metadata(name));
        match reinstall {
            Some(source) => {
                let skill = ReinstallSkill {
                    name: name.clone(),
                    skill_name: entry.skill_name.clone(),
                    install_mode: entry.install_mode.clone(),
                };
                match build_reinstall_commands(&source, &[skill], false, cfg!(windows))
                    .commands
                    .first()
                {
                    Some(command) => println!("    {DIM}To refresh: {TEXT}{command}{RESET}"),
                    None => println!("    {DIM}To refresh: reinstall manually; the source or skill name cannot be safely represented as a command.{RESET}"),
                }
            }
            None => println!(
                "    {DIM}To refresh: reinstall using the original full Git URL; this lock entry only has an ambiguous shorthand.{RESET}"
            ),
        }
    }
}

fn print_prune_tip() {
    println!(
        "  {DIM}Tip: To remove verified deleted skills, run{RESET} {TEXT}skills update -p --prune{RESET}"
    );
}

#[allow(clippy::too_many_arguments)]
fn prompt_deletions(
    source: &str,
    mut deleted_skills: Vec<String>,
    is_global: bool,
    options: &UpdateCheckOptions,
    lock_skills: Option<&HashMap<String, LockEntry>>,
    current_checkout: Option<&Path>,
) -> Result<()> {
    // Without a lock map the caller already selected the well-known group.
    let by_source = options.source.is_some() && lock_skills.is_some();
    if by_source {
        if let Some(lock_skills) = lock_skills {
            deleted_skills.retain(|name| {
                let Some(entry) = lock_skills.get(name) else {
                    return false;
                };
                matches_update_source(&entry.to_update_source_entry(), options.source.as_deref())
                    && matches_skill_filter(name, Some(&options.skills))
            });
        }
    } else if options.prune && !options.skills.is_empty() {
        deleted_skills.retain(|name| matches_skill_filter(name, Some(&options.skills)));
    }
    if deleted_skills.is_empty() {
        return Ok(());
    }
    for name in &deleted_skills {
        report_from_options(options, name, "skipped", Some("Deleted upstream"));
    }

    println!();
    println!(
        "{DIM}Warning:{RESET} The following skills from {DIM}{}{RESET} appear to have been deleted upstream:",
        sanitize_metadata(source)
    );
    for skill_name in &deleted_skills {
        println!("  {DIM}•{RESET} {}", sanitize_metadata(skill_name));
    }

    let remove_skill = |name: &str, strict: bool| -> Result<()> {
        println!("{DIM}Removing{RESET} {}…", sanitize_metadata(name));
        match remove_command(
            &[name.to_string()],
            &RemoveOptions {
                yes: true,
                global: is_global,
                fail_on_agent_error: strict,
                ..Default::default()
            },
        ) {
            Ok(_) => Ok(()),
            Err(error) => {
                // upstream removeCommand records the failure, prints the summary,
                // and sets exit code 1 under failOnAgentError; surface the
                // same lines when the Rust remove aborts with Err instead.
                if strict {
                    eprintln!("Failed to remove 1 skill(s)");
                    eprintln!("  ✗ {}: {}", sanitize_metadata(name), error.message);
                }
                Err(error)
            }
        }
    };

    if options.prune {
        for name in &deleted_skills {
            let reason = if is_global {
                prune_skip_reason_full(name, true, None, None)
            } else {
                let entry = lock_skills
                    .and_then(|skills| skills.get(name))
                    .and_then(|entry| match entry {
                        LockEntry::Project(local) => Some(local),
                        LockEntry::Global(_) => None,
                    });
                prune_skip_reason_full(name, false, entry, current_checkout)
            };
            match reason {
                Some(reason) => warn_skill_skipped(name, &format!("cannot prune: {reason}")),
                None => remove_skill(name, true)?,
            }
        }
        return Ok(());
    }

    if options.yes || !std::io::stdin().is_terminal() {
        log_dim("Skipping deletion in non-interactive mode.");
        if !is_global && current_checkout.is_some() {
            print_prune_tip();
        }
        return Ok(());
    }

    // Interactive TTY confirm has no Rust seam in this port; treat as declined.
    if !is_global && current_checkout.is_some() {
        print_prune_tip();
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
fn check_and_prompt_for_deletions(
    source: &str,
    all_locked_for_source: &[String],
    lock_skills: &HashMap<String, LockEntry>,
    is_global: bool,
    options: &UpdateCheckOptions,
    discovered: &[DiscoveredSkillLocation],
    current_checkout: Option<&Path>,
) -> Result<SkillLocationResolution> {
    let lock_locations: HashMap<String, LockSkillLocation> = lock_skills
        .iter()
        .map(|(name, entry)| (name.clone(), entry.to_lock_location()))
        .collect();
    let resolution = resolve_skill_locations(all_locked_for_source, &lock_locations, discovered);

    if !resolution.ambiguous_skills.is_empty() {
        println!();
        println!(
            "{DIM}Warning:{RESET} Multiple current paths match these skills from {DIM}{}{RESET}; skipping them rather than deleting or migrating the wrong skill:",
            sanitize_metadata(source)
        );
        for name in &resolution.ambiguous_skills {
            println!("  {DIM}•{RESET} {}", sanitize_metadata(name));
            report_from_options(
                options,
                name,
                "skipped",
                Some("Multiple current paths match this skill"),
            );
        }
    }

    prompt_deletions(
        source,
        resolution.deleted_skills.clone(),
        is_global,
        options,
        Some(lock_skills),
        current_checkout,
    )?;
    Ok(resolution)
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

const WELLKNOWN_INDEX_NOT_FOUND_CODE: &str = "SKILLS_WELLKNOWN_INDEX_NOT_FOUND";

fn wellknown_index_not_found() -> Diagnostic {
    Diagnostic::new(
        WELLKNOWN_INDEX_NOT_FOUND_CODE,
        "No skills found at this URL. Make sure the server has a /.well-known/agent-skills/index.json or /.well-known/skills/index.json file.",
    )
}

fn wellknown_index_too_large(url: &str, max: u64) -> Diagnostic {
    Diagnostic::new(
        "SKILLS_WELLKNOWN_INDEX_TOO_LARGE",
        format!(
            "Well-known skills index at {} is larger than the {} limit. Set wellKnown.maxIndexSize to a larger value (for example `skills config set wellKnown.maxIndexSize 8MiB`).",
            url,
            crate::sources::wellknown::format_bytes(max)
        ),
    )
}

struct UrlParts {
    scheme: String,
    origin: String,
    hostname: String,
    path: String,
}

fn split_url_parts(url: &str) -> Option<UrlParts> {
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
struct WkEntry {
    name: String,
    description: String,
    digest: Option<String>,
    artifact_url: Option<String>,
    files: Vec<String>,
    v2: bool,
    resolved_base: String,
    wk_path: String,
}

fn wk_entry_source_url(entry: &WkEntry) -> String {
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

fn valid_wellknown_skill_name(name: &str) -> bool {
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

fn resolve_artifact_url(raw: &str, index_url: &str) -> Option<String> {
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

fn normalize_wellknown_index(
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

struct WkIndexProbe {
    entries: Vec<WkEntry>,
    scoped: bool,
}

fn probe_wellknown_index(base_url: &str) -> Result<Option<Vec<WkEntry>>> {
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

enum WkV1Fetch {
    Fetched(Box<WellKnownSkill>),
    Incomplete,
    Missing,
}

fn fetch_wellknown_text(url: &str) -> Option<String> {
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

fn fetch_wellknown_v1_skill(entry: &WkEntry) -> WkV1Fetch {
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

fn check_well_known_inner(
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

fn collection_key(url: &str) -> String {
    match split_url_parts(url) {
        Some(parts) => {
            let path = parts.path.strip_suffix('/').unwrap_or(&parts.path);
            format!("{}{path}", parts.origin)
        }
        None => url.to_string(),
    }
}

fn print_new_well_known_skills(base_url: &str, new_skills: &[String], is_global: bool) {
    if new_skills.is_empty() {
        return;
    }
    let names: Vec<String> = new_skills.iter().map(|n| sanitize_metadata(n)).collect();
    println!(
        "  {DIM}{} new skill(s) available from this source:{RESET} {}",
        new_skills.len(),
        names.join(", ")
    );
    println!(
        "    {DIM}To install: {TEXT}skills add {base_url} --skill {}{global_flag}{RESET}",
        names.join(" "),
        global_flag = if is_global { " -g" } else { "" }
    );
}

#[derive(Debug, Default)]
struct WellKnownProcessOutcome {
    changed: bool,
}

#[allow(clippy::too_many_arguments)]
fn process_well_known_updates(
    groups: &[(String, Vec<WellKnownUpdateItem>)],
    is_global: bool,
    options: &UpdateCheckOptions,
    locked_skills: &HashMap<String, LockEntry>,
    reporter: &mut Reporter,
    resolver: &mut PlacementResolver,
    counts: &mut Counts,
) -> Result<WellKnownProcessOutcome> {
    let mut outcome = WellKnownProcessOutcome::default();
    if groups.is_empty() {
        return Ok(outcome);
    }

    let mut locked_names: HashMap<String, HashSet<String>> = HashMap::new();
    let mut names_by_artifact_url: HashMap<String, HashSet<String>> = HashMap::new();
    for (name, entry) in locked_skills {
        if entry.source_type() != "well-known" {
            continue;
        }
        let source_name = source_name_of(name, entry.skill_name()).to_string();
        let collection_url: Option<String> = if is_global {
            entry
                .source_base_url()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            let url = entry.source_url_str();
            if url.is_empty() {
                None
            } else {
                Some(url)
            }
        };
        if let Some(url) = collection_url {
            locked_names
                .entry(collection_key(&url))
                .or_default()
                .insert(source_name.clone());
        }
        if is_global && !entry.source_url_str().is_empty() {
            names_by_artifact_url
                .entry(entry.source_url_str())
                .or_default()
                .insert(source_name);
        }
    }

    let on_disk = installed_directory_names(is_global);
    let project_root = if is_global {
        None
    } else {
        try_realpath_sync(&current_cwd())
    };
    let is_installed = |item: &WellKnownUpdateItem| {
        if on_disk.contains(&item.name) {
            return true;
        }
        // Explicit subagent installs can outlive detection of the parent agent.
        let Some(root) = project_root.as_deref() else {
            return false;
        };
        get_subagent_agents().into_iter().any(|agent| {
            item.subagents.iter().any(|subagent| {
                let subagent = Some(subagent.as_str()).filter(|s| !s.is_empty());
                has_own_canonical_skill(&item.name, agent, subagent, root)
            })
        })
    };
    print_fetching(groups.len());
    let group_indexes: Vec<usize> = (0..groups.len()).collect();
    let results: Vec<Result<WellKnownCheckResult>> =
        map_concurrent(&group_indexes, http_concurrency(), |index| {
            let (base_url, items) = &groups[*index];
            let default_locked: HashSet<String> = items
                .iter()
                .map(|item| source_name_of(&item.name, item.skill_name.as_deref()).to_string())
                .collect();
            let locked = locked_names
                .get(&collection_key(base_url))
                .unwrap_or(&default_locked);
            check_well_known_inner(
                base_url,
                items,
                locked,
                &names_by_artifact_url,
                &is_installed,
            )
        });

    struct PendingWellKnown {
        base_url: String,
        changed_skills: Vec<ChangedWellKnownSkill>,
    }
    let mut pending: Vec<PendingWellKnown> = Vec::new();

    for (index, (base_url, items)) in groups.iter().enumerate() {
        // JSON progress on stderr must not show credentials in the source URL.
        let display_url = if options.json && sanitize_json_source(base_url).is_none() {
            collection_key(base_url)
        } else {
            base_url.clone()
        };
        print_checking_source(&display_url);
        let result = match &results[index] {
            Ok(result) => result,
            Err(error) => {
                counts.fail += items.len();
                let detail = source_failure_detail(options, base_url, &error.message);
                for item in items {
                    report_from_options(options, &item.name, "failed", Some(detail));
                }
                println!("  {DIM}✗ Failed to check skills from {display_url}{RESET}");
                if error.code != WELLKNOWN_INDEX_NOT_FOUND_CODE {
                    println!("    {}", format_error(error).replace('\n', "\n    "));
                }
                continue;
            }
        };
        if result.status == "current" {
            print_new_well_known_skills(&display_url, &result.new_skills, is_global);
            continue;
        }

        outcome.changed = true;
        prompt_deletions(
            &display_url,
            result.removed_skills.clone(),
            is_global,
            options,
            None,
            None,
        )?;
        print_new_well_known_skills(&display_url, &result.new_skills, is_global);
        if result.changed_skills.is_empty() {
            continue;
        }

        if reporter.active {
            for changed in &result.changed_skills {
                reporter.report(
                    &changed.item.name,
                    OutdatedInfo {
                        missing: changed.missing,
                        ..Default::default()
                    },
                );
            }
        } else {
            pending.push(PendingWellKnown {
                base_url: base_url.clone(),
                changed_skills: result.changed_skills.clone(),
            });
        }
    }

    let mut requests: Vec<SourceRequest> = Vec::with_capacity(pending.len());
    for pending_group in &pending {
        let parsed = parse_source(&pending_group.base_url, &ParseSourceOptions::default())?;
        requests.push(SourceRequest {
            skills: pending_group
                .changed_skills
                .iter()
                .map(|ChangedWellKnownSkill { item, .. }| {
                    source_name_of(&item.name, item.skill_name.as_deref()).to_string()
                })
                .collect(),
            parsed,
            ..Default::default()
        });
    }
    let fetched = pipeline::fetch_sources(&requests);

    for (index, pending_group) in pending.iter().enumerate() {
        let source = &fetched[index];
        // The pipeline's well-known lock recorders read the payload registry
        // the add flow populates; mirror that registration from the fetched
        // source's resolved skills.
        if let Some(resolved) = &source.resolved {
            pipeline::register_well_known_skills(&resolved.well_known_skills);
        }
        let mut pending_error: Option<Diagnostic> = None;
        // One install per skill: each may record different Eve subagents.
        for ChangedWellKnownSkill { item, missing } in &pending_group.changed_skills {
            let subagents: Option<&[String]> = if is_global || item.subagents.is_empty() {
                None
            } else {
                Some(&item.subagents)
            };
            let placement = resolver.resolve(
                Some(&item.name),
                subagents,
                install_mode_of_str(item.install_mode.as_deref()),
            );
            if *missing && has_restore_conflict(&item.name, &placement) {
                let detail = "Install directory is not empty or cannot be inspected";
                warn_skill_skipped(&item.name, detail);
                report_from_options(options, &item.name, "skipped", Some(detail));
                continue;
            }
            let install_result =
                install_fetched_skill(source, &item.name, item.skill_name.as_deref(), &placement);
            let outcome_fetched = match install_result {
                Ok(outcome) => outcome,
                Err(error) => {
                    pending_error = Some(error);
                    break;
                }
            };
            // A restricted update can refresh only a subset of the locked subagents.
            let mut outcome_fetched = outcome_fetched;
            if !is_global && !item.subagents.is_empty() {
                for installed in &mut outcome_fetched.installed {
                    installed.subagents = item.subagents.clone();
                }
            }
            let record_result = if is_global {
                pipeline::record_global_well_known_lock_ex(
                    &pending_group.base_url,
                    &outcome_fetched.installed,
                    item.install_mode.as_deref(),
                    None,
                )
            } else {
                pipeline::record_project_lock_ex(
                    source,
                    &outcome_fetched.installed,
                    None,
                    None,
                    item.install_mode.as_deref(),
                    None,
                )
            };
            if let Err(error) = record_result {
                pending_error = Some(error);
                break;
            }
            report_install(
                counts,
                &item.name,
                &InstallOutcome {
                    ok: !outcome_fetched.installed.is_empty(),
                    failed: outcome_fetched.failed.clone(),
                    error: outcome_fetched.error.clone(),
                },
            );
        }
        pipeline::release_source(source);
        if let Some(error) = pending_error {
            return Err(error);
        }
    }

    Ok(outcome)
}

// ---------------------------------------------------------------------------
// Download updates
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
struct DownloadUpdateItem {
    name: String,
    entry: LockEntry,
    hash: String,
}

#[derive(Debug, Default)]
struct DownloadOutcomeCounts {
    fail: usize,
    up_to_date: usize,
}

fn process_download_updates(
    items: Vec<DownloadUpdateItem>,
    is_global: bool,
    options: &UpdateCheckOptions,
    reporter: &mut Reporter,
    resolver: &mut PlacementResolver,
    counts: &mut Counts,
) -> Result<DownloadOutcomeCounts> {
    let mut outcome = DownloadOutcomeCounts::default();
    if items.is_empty() {
        return Ok(outcome);
    }

    let mut groups: Vec<(String, Vec<DownloadUpdateItem>)> = Vec::new();
    for item in items {
        let url = item.entry.source_url_str();
        match groups.iter_mut().find(|(u, _)| *u == url) {
            Some((_, members)) => members.push(item),
            None => groups.push((url, vec![item])),
        }
    }
    let requests: Vec<SourceRequest> = groups
        .iter()
        .map(|(url, group)| SourceRequest {
            parsed: ParsedSource {
                kind: SourceKind::Download,
                url: url.clone(),
                ..Default::default()
            },
            skills: group
                .iter()
                .map(|item| source_name_of(&item.name, item.entry.skill_name()).to_string())
                .collect(),
            full_depth: true,
            ..Default::default()
        })
        .collect();
    let fetched = pipeline::fetch_sources(&requests);
    let on_disk = installed_skill_names(is_global);

    for (index, (url, group)) in groups.into_iter().enumerate() {
        let source = &fetched[index];
        print_checking_source(&url);
        let Some(resolved) = source.resolved.clone() else {
            outcome.fail += group.len();
            let detail = source
                .error
                .as_deref()
                .map(|error| source_failure_detail(options, &url, error));
            for item in &group {
                report_from_options(options, &item.name, "failed", detail);
            }
            println!(
                "  {DIM}✗ Failed to check skills from {url}: {}{RESET}",
                source.error.as_deref().unwrap_or_default()
            );
            continue;
        };
        let root_dir = resolved.root_dir.clone().unwrap_or_default();
        let mut group_error: Option<Diagnostic> = None;
        'items: for item in &group {
            let wanted = source_name_of(&item.name, item.entry.skill_name());
            let named: Vec<&Skill> = resolved
                .skills
                .iter()
                .filter(|skill| skill.name == wanted)
                .collect();
            let entry_skill_path = item.entry.skill_path().unwrap_or_default();
            let skill = named
                .iter()
                .find(|candidate| {
                    pipeline::download_skill_path(
                        &root_dir,
                        Path::new(&candidate.path),
                        candidate.skill_md_file.as_deref().unwrap_or("SKILL.md"),
                    ) == entry_skill_path
                })
                .copied()
                .or_else(|| named.first().copied());
            let Some(skill) = skill else {
                outcome.fail += 1;
                report_from_options(
                    options,
                    &item.name,
                    "failed",
                    Some("No longer in this download"),
                );
                println!(
                    "  {DIM}✗ {} is no longer in this download{RESET}",
                    sanitize_metadata(&item.name)
                );
                continue;
            };
            let locked = as_locked_skill(skill, &item.name, item.entry.skill_name());
            let hash = pipeline::source_skill_hash(&locked, None);
            let changed = hash != item.hash;
            if !changed && on_disk.contains(&item.name) {
                outcome.up_to_date += 1;
                continue;
            }
            if reporter.active {
                reporter.report(
                    &item.name,
                    OutdatedInfo {
                        missing: !changed,
                        latest_hash: changed.then_some(hash),
                        ..Default::default()
                    },
                );
                continue;
            }
            log_text(&format!("Updating {}…", sanitize_metadata(&item.name)));
            let placement = resolver.resolve(
                Some(&item.name),
                subagents_of(&item.entry, is_global).as_deref(),
                item.entry.install_mode(),
            );
            let install_outcome = match pipeline::install_to_targets(
                &resolved,
                std::slice::from_ref(&locked),
                &placement,
            ) {
                Ok(results) => target_outcome(&results),
                Err(error) => {
                    group_error = Some(error);
                    break 'items;
                }
            };
            if install_outcome.ok {
                let skill_path = pipeline::download_skill_path(
                    &root_dir,
                    Path::new(&skill.path),
                    skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
                );
                let record_result = match &item.entry {
                    LockEntry::Global(entry) => {
                        let mut updated = entry.clone();
                        updated.skill_path = Some(skill_path);
                        updated.skill_folder_hash = hash.clone();
                        add_skill_to_lock(&item.name, &updated)
                    }
                    LockEntry::Project(entry) => {
                        let mut updated = entry.clone();
                        updated.skill_path = Some(skill_path);
                        updated.computed_hash = hash.clone();
                        add_skill_to_local_lock(&item.name, &updated, None)
                    }
                };
                if let Err(error) = record_result {
                    group_error = Some(error);
                    break 'items;
                }
            }
            report_install(counts, &item.name, &install_outcome);
        }
        pipeline::release_source(source);
        if let Some(error) = group_error {
            return Err(error);
        }
    }
    Ok(outcome)
}

// ---------------------------------------------------------------------------
// New-skill tips / discovery
// ---------------------------------------------------------------------------

const MAX_NEW_SKILL_NAMES: usize = 5;
const MAX_TREE_TIP_CANDIDATES: usize = 20;

fn count_normalized_skill_names(skills: &[Skill]) -> HashMap<String, usize> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for skill in skills {
        *counts.entry(sanitize_name(&skill.name)).or_insert(0) += 1;
    }
    counts
}

/// Repo-relative `SKILL.md` path, with forward slashes, as the lock records it.
fn repo_skill_md_path(root: &Path, skill_dir: &str, skill_md_file: &str) -> String {
    let dir = Path::new(skill_dir);
    let relative = dir
        .strip_prefix(root)
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|_| {
            // Lexical fallback: path.relative may produce ../.. segments.
            let root_parts: Vec<String> = root
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let dir_parts: Vec<String> = dir
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let common = root_parts
                .iter()
                .zip(&dir_parts)
                .take_while(|(a, b)| a == b)
                .count();
            let mut out = PathBuf::new();
            for _ in common..root_parts.len() {
                out.push("..");
            }
            for part in &dir_parts[common..] {
                out.push(part);
            }
            out
        });
    let rel = relative.to_string_lossy().replace('\\', "/");
    if rel.is_empty() || rel == "." {
        skill_md_file.to_string()
    } else {
        format!("{rel}/{skill_md_file}")
    }
}

fn clone_skill_locations(temp_dir: &Path, skills: &[Skill]) -> Vec<DiscoveredSkillLocation> {
    skills
        .iter()
        .map(|skill| DiscoveredSkillLocation {
            name: skill.name.clone(),
            skill_path: repo_skill_md_path(
                temp_dir,
                &skill.path,
                skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
            ),
        })
        .collect()
}

fn dirname_str(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    match normalized.rfind('/') {
        Some(index) if index > 0 => normalized[..index].to_string(),
        _ => ".".to_string(),
    }
}

fn basename_str(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    match normalized.rfind('/') {
        Some(index) => normalized[index + 1..].to_string(),
        None => normalized,
    }
}

struct NewSkillContext {
    placements: HashSet<String>,
    locked_names: HashSet<String>,
    locked_source_paths: HashSet<String>,
}

fn tracked_source_new_skill_context(
    entry: &LockEntry,
    locks: &HashMap<String, LockEntry>,
    is_global: bool,
    resolved_paths: Option<&[String]>,
) -> NewSkillContext {
    let match_source = |other: &LockEntry| -> bool {
        match resolved_paths {
            Some(_) => tracked_git_source_key(other) == tracked_git_source_key(entry),
            None => other.source() == entry.source() && other.r#ref() == entry.r#ref(),
        }
    };
    let source_entries: Vec<(&String, &LockEntry)> = locks
        .iter()
        .filter(|(_, value)| match_source(value))
        .collect();
    let mut placements: HashSet<String> = HashSet::new();
    for (_, value) in &source_entries {
        let mut subagents: Vec<String> = if is_global {
            Vec::new()
        } else {
            subagents_of(value, false).unwrap_or_default()
        };
        subagents.sort();
        placements.insert(
            serde_json::json!([value.install_mode_str().unwrap_or("default"), subagents])
                .to_string(),
        );
    }
    let mut locked_names: HashSet<String> = locks.keys().map(|k| sanitize_name(k)).collect();
    for (name, value) in &source_entries {
        locked_names.insert(sanitize_name(source_name_of(name, value.skill_name())));
    }
    let mut locked_source_paths: HashSet<String> = HashSet::new();
    if let Some(paths) = resolved_paths {
        locked_source_paths.extend(paths.iter().cloned());
    }
    for (_, value) in &source_entries {
        if let Some(skill_path) = value.skill_path() {
            locked_source_paths.insert(skill_path.replace('\\', "/"));
        }
    }
    NewSkillContext {
        placements,
        locked_names,
        locked_source_paths,
    }
}

fn print_new_git_skills_tip(source: &str, new_skills: &[String], is_global: bool) {
    if new_skills.is_empty() {
        return;
    }
    let mut names: Vec<String> = new_skills
        .iter()
        .map(|n| sanitize_metadata(n))
        .filter(|n| !n.is_empty())
        .collect();
    // Discovery order is not stable across the clone scan; sort so the tip
    // (and its truncation) is deterministic.
    names.sort();
    let shown: Vec<String> = names.iter().take(MAX_NEW_SKILL_NAMES).cloned().collect();
    let extra = names.len().saturating_sub(shown.len());
    let listed = if shown.is_empty() {
        String::new()
    } else if extra > 0 {
        format!(" {}, and {extra} more", shown.join(", "))
    } else {
        format!(" {}", shown.join(", "))
    };
    let scope_flag = if is_global { "-g" } else { "-p" };
    let indent = if is_global { "  " } else { "" };
    let label = if new_skills.len() == 1 {
        "1 new skill available".to_string()
    } else {
        format!("{} new skills available", new_skills.len())
    };
    if !is_global {
        println!();
    }
    println!(
        "{indent}{DIM}{label} from {}{colon}{RESET}{listed}",
        sanitize_metadata(source),
        colon = if listed.is_empty() { "" } else { ":" }
    );
    println!(
        "{indent}  {DIM}Tip: To install new skills, run{RESET} {TEXT}skills update {scope_flag} --discover{RESET}"
    );
}

/// New skills in a GitHub repo tree that `--discover` could install.
fn find_new_github_tree_skills(
    tree: &RepoTree,
    entry: &SkillLockEntry,
    locks: &HashMap<String, LockEntry>,
    on_disk: &HashSet<String>,
) -> Vec<String> {
    let entry_lock = LockEntry::Global(entry.clone());
    let context = tracked_source_new_skill_context(&entry_lock, locks, true, None);
    if context.placements.len() > 1 {
        return Vec::new();
    }
    let skill_paths = find_skill_md_paths(tree, None, &[]);
    if skill_paths.is_empty() {
        return Vec::new();
    }

    let locked_paths: HashSet<String> = context
        .locked_source_paths
        .iter()
        .map(|p| p.to_lowercase())
        .collect();

    // Folder names of tracked skills stand in for their frontmatter names.
    let mut known_names: HashSet<String> = context.locked_names.clone();
    known_names.extend(on_disk.iter().map(|n| sanitize_name(n)));
    for path in &context.locked_source_paths {
        let dir = dirname_str(path);
        if dir != "." {
            known_names.insert(sanitize_name(&basename_str(&dir)));
        }
    }
    let blob_shas: HashMap<String, String> = tree
        .tree
        .iter()
        .filter(|item| item.ty == "blob" && item.mode.as_deref() != Some("120000"))
        .map(|item| (item.path.clone(), item.sha.clone()))
        .collect();

    // Match discoverSkills() without --full-depth: a valid, public root
    // SKILL.md hides nested skills. Read its frontmatter rather than
    // blindly suggesting an unnamed skill.
    if let Some(root_path) = skill_paths
        .iter()
        .find(|path| path.to_lowercase() == "skill.md")
    {
        if locked_paths.contains("skill.md") {
            return Vec::new();
        }
        let Some(root_sha) = blob_shas.get(root_path) else {
            return Vec::new();
        };
        let frontmatters = fetch_tree_skill_frontmatters(
            &entry.source,
            &tree.branch,
            &[TreeSkillCandidate {
                path: root_path.clone(),
                blob_sha: root_sha.clone(),
            }],
        );
        let Some(Some(root_frontmatter)) = frontmatters.first() else {
            return Vec::new();
        };
        if !is_internal_skill(&root_frontmatter.metadata) {
            return if known_names.contains(&sanitize_name(&root_frontmatter.name)) {
                Vec::new()
            } else {
                vec![root_frontmatter.name.clone()]
            };
        }
        // An internal root SKILL.md is skipped by discoverSkills(), which
        // continues to nested skills.
    }

    let has_project_lock = tree
        .tree
        .iter()
        .any(|item| item.ty == "blob" && item.path == "skills-lock.json");
    let mut pending: Vec<TreeSkillCandidate> = Vec::new();
    for skill_path in &skill_paths {
        let normalized = skill_path.replace('\\', "/");
        if normalized.to_lowercase() == "skill.md" {
            continue;
        }
        if locked_paths.contains(&normalized.to_lowercase()) {
            continue;
        }
        if has_project_lock
            && AGENT_PROJECT_SKILL_DIRS
                .iter()
                .any(|dir| normalized.starts_with(&format!("{dir}/")))
        {
            continue;
        }
        let folder_name = basename_str(&dirname_str(&normalized));
        // Cheap pre-filter: a folder already tracked or installed under its
        // name is not new.
        if known_names.contains(&sanitize_name(&folder_name)) {
            continue;
        }
        let Some(blob_sha) = blob_shas.get(skill_path) else {
            continue;
        };
        pending.push(TreeSkillCandidate {
            path: normalized,
            blob_sha: blob_sha.clone(),
        });
        if pending.len() >= MAX_TREE_TIP_CANDIDATES {
            break;
        }
    }
    if pending.is_empty() {
        return Vec::new();
    }

    let frontmatters = fetch_tree_skill_frontmatters(&entry.source, &tree.branch, &pending);
    let eligible: Vec<TreeSkillFrontmatter> = frontmatters
        .into_iter()
        .flatten()
        .filter(|frontmatter| !is_internal_skill(&frontmatter.metadata))
        .collect();
    let mut candidate_counts: HashMap<String, usize> = HashMap::new();
    for frontmatter in &eligible {
        *candidate_counts
            .entry(sanitize_name(&frontmatter.name))
            .or_insert(0) += 1;
    }
    eligible
        .iter()
        .filter(|frontmatter| {
            let key = sanitize_name(&frontmatter.name);
            !known_names.contains(&key) && candidate_counts.get(&key) == Some(&1)
        })
        .map(|frontmatter| frontmatter.name.clone())
        .collect()
}

struct CloneContext {
    temp_dir: PathBuf,
    first_entry: LockEntry,
    source: String,
    discovered: Vec<Skill>,
    locations: Vec<DiscoveredSkillLocation>,
    resolution: SkillLocationResolution,
    clone_source: Option<String>,
    commit: Option<String>,
}

/// Find (or with `--discover`, install) genuinely new skills in a cloned Git source.
#[allow(clippy::too_many_arguments)]
fn handle_new_git_skills(
    is_global: bool,
    options: &UpdateCheckOptions,
    counts: &mut Counts,
    on_disk: &HashSet<String>,
    snapshot_locks: &HashMap<String, LockEntry>,
    resolver: &mut PlacementResolver,
    clone: &CloneContext,
) -> Result<bool> {
    if !is_git_source_type(clone.first_entry.source_type()) {
        return Ok(false);
    }
    let locks = if options.discover {
        read_scope_lock(is_global)?
    } else {
        snapshot_locks.clone()
    };
    let resolved_values: Vec<String> = clone.resolution.resolved_paths.values().cloned().collect();
    let context = tracked_source_new_skill_context(
        &clone.first_entry,
        &locks,
        is_global,
        Some(&resolved_values),
    );
    if !options.discover && context.placements.len() > 1 {
        return Ok(false);
    }

    let scan_options = DiscoverSkillsOptions {
        include_duplicate_names: true,
        ..Default::default()
    };
    let candidates = if options.discover {
        discover_skills(&clone.temp_dir, None, &scan_options)?
    } else {
        with_warnings(|| discover_skills(&clone.temp_dir, None, &scan_options)).unwrap_or_default()
    };
    let real_root = std::fs::canonicalize(&clone.temp_dir)
        .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
    let all_candidates = candidates.clone();
    let candidate_counts_all = count_normalized_skill_names(&candidates);
    let unseen: Vec<Skill> = candidates
        .into_iter()
        .filter(|skill| {
            let metadata = skill
                .metadata
                .as_ref()
                .map(|m| serde_json::Value::Object(m.clone()))
                .unwrap_or(serde_json::Value::Null);
            !is_internal_skill(&metadata)
                && !context.locked_names.contains(&sanitize_name(&skill.name))
                && !context.locked_source_paths.contains(&repo_skill_md_path(
                    &clone.temp_dir,
                    &skill.path,
                    skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
                ))
        })
        .collect();

    if !options.discover {
        let candidate_counts = candidate_counts_all;
        let on_disk_names: HashSet<String> = on_disk.iter().map(|n| sanitize_name(n)).collect();
        let found: Vec<String> = unseen
            .iter()
            .filter(|skill| {
                let key = sanitize_name(&skill.name);
                !on_disk_names.contains(&key)
                    && candidate_counts.get(&key) == Some(&1)
                    && is_skill_within(
                        &real_root,
                        Path::new(&skill.path),
                        skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
                    )
            })
            .map(|skill| skill.name.clone())
            .collect();
        print_new_git_skills_tip(&clone.source, &found, is_global);
        return Ok(!found.is_empty());
    }

    let new_commit = &clone.commit;
    let discovered_counts = count_normalized_skill_names(&clone.discovered);
    let cwd = current_cwd();
    let project_root = std::fs::canonicalize(&cwd)
        .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
    let subagents = subagents_of(&clone.first_entry, is_global);
    let resolved = ResolvedSkills {
        skills: all_candidates.clone(),
        temp_dir: Some(clone.temp_dir.clone()),
        ..Default::default()
    };
    let placement = resolver.resolve(None, subagents.as_deref(), clone.first_entry.install_mode());

    for skill in &unseen {
        let sanitized_name = sanitize_name(&skill.name);
        let skill_path = repo_skill_md_path(
            &clone.temp_dir,
            &skill.path,
            skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
        );

        if context.placements.len() > 1 {
            warn_skill_skipped(
                &skill.name,
                "tracked skills from this source have different install placements",
            );
            continue;
        }
        if discovered_counts.get(&sanitized_name) != Some(&1) {
            warn_skill_skipped(
                &skill.name,
                "multiple discovered skills have the same install name",
            );
            continue;
        }
        if !is_skill_within(
            &real_root,
            Path::new(&skill.path),
            skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
        ) {
            warn_skill_skipped(&skill.name, "the source resolves outside the repository");
            continue;
        }

        let canonical_path = get_canonical_path(
            &skill.name,
            &InstallOptions {
                global: is_global,
                ..Default::default()
            },
        );
        let mut write_paths: Vec<PathBuf> = vec![canonical_path];
        for target in &placement.targets {
            write_paths.push(get_install_path(
                &skill.name,
                target.agent,
                &InstallOptions {
                    global: is_global,
                    subagent: target.subagent.clone(),
                    ..Default::default()
                },
            ));
        }
        let mut check_paths: HashSet<PathBuf> = write_paths.iter().cloned().collect();
        for dir in get_agent_skills_dir_map(is_global, Some(&cwd)).values() {
            check_paths.insert(Path::new(dir).join(&sanitized_name));
        }
        if !is_global {
            for (_agent, dir) in get_all_subagent_skills_dirs(Some(&cwd)) {
                check_paths.insert(dir.join(&sanitized_name));
            }
        }

        if !is_global
            && write_paths
                .iter()
                .any(|p| !has_project_parent(p, &project_root))
        {
            warn_skill_skipped(
                &skill.name,
                "an install path resolves outside the project or cannot be inspected",
            );
            continue;
        }
        if check_paths.iter().any(|p| is_path_occupied(p)) {
            warn_skill_skipped(&skill.name, "an install path already exists");
            continue;
        }

        let use_git_tree_hash = is_global && clone.first_entry.source_type() == "github";
        let folder_hash: Option<String> = if use_git_tree_hash {
            get_git_tree_hash(&clone.temp_dir, &skill_path)
                .ok()
                .flatten()
        } else {
            let hash = pipeline::source_skill_hash(skill, None);
            if hash.is_empty() {
                None
            } else {
                Some(hash)
            }
        };
        let Some(folder_hash) = folder_hash else {
            warn_skill_skipped(&skill.name, "the source content cannot be verified");
            continue;
        };

        let install_result: Result<()> = (|| {
            // A discovery cannot retry over its own untracked files. Check the lock
            // before installing, and record the skill only after a successful copy.
            let lock_path = if is_global {
                get_skill_lock_path()
            } else {
                get_local_lock_path(None)
            };
            let writable = std::fs::metadata(&lock_path)
                .map(|m| !m.permissions().readonly())
                .unwrap_or(false);
            if !writable {
                return Err(Diagnostic::new(
                    "SKILLS_IO_ERROR",
                    format!("lock file is not writable: {}", lock_path.display()),
                ));
            }
            let results =
                pipeline::install_to_targets(&resolved, std::slice::from_ref(skill), &placement)?;
            let outcome = target_outcome(&results);
            for failure in &outcome.failed {
                warn_skill_skipped(&skill.name, &sanitize_metadata(failure));
            }
            if !outcome.ok {
                counts.fail += 1;
                let detail = if outcome.failed.is_empty() {
                    "Installation failed".to_string()
                } else {
                    outcome.failed.join("; ")
                };
                report_outcome(
                    options.report_result.as_ref(),
                    &skill.name,
                    "failed",
                    Some(&detail),
                    Some(clone.first_entry.source()),
                );
                return Ok(());
            }
            match &clone.first_entry {
                LockEntry::Global(first) => {
                    let entry = SkillLockEntry {
                        source: first.source.clone(),
                        source_type: first.source_type.clone(),
                        source_url: first.source_url.clone(),
                        r#ref: first.r#ref.clone(),
                        commit: new_commit.clone(),
                        skill_path: Some(skill_path.clone()),
                        skill_name: None,
                        skill_folder_hash: folder_hash.clone(),
                        installed_at: String::new(),
                        updated_at: String::new(),
                        plugin_name: skill.plugin_name.as_ref().map(|p| sanitize_metadata(p)),
                        source_base_url: first.source_base_url.clone(),
                        well_known_digest: None,
                        install_mode: first.install_mode.clone(),
                    };
                    add_skill_to_lock(&skill.name, &entry)?;
                }
                LockEntry::Project(first) => {
                    let entry = LocalSkillLockEntry {
                        source: first.source.clone(),
                        source_url: first.source_url.clone(),
                        r#ref: first.r#ref.clone(),
                        commit: new_commit.clone(),
                        source_type: first.source_type.clone(),
                        skill_path: Some(skill_path.clone()),
                        skill_name: None,
                        version: None,
                        via: None,
                        computed_hash: folder_hash.clone(),
                        computed_hash_scope: None,
                        subagents: subagents.clone(),
                        eve_hash: None,
                        well_known_digest: None,
                        renamed_from: None,
                        install_mode: first.install_mode.clone(),
                    };
                    add_skill_to_local_lock(&skill.name, &entry, None)?;
                }
            }
            println!(
                "  {TEXT}✓{RESET} Installed new skill {}",
                sanitize_metadata(&skill.name)
            );
            counts.success += 1;
            report_outcome(
                options.report_result.as_ref(),
                &skill.name,
                "updated",
                None,
                Some(clone.first_entry.source()),
            );
            Ok(())
        })();
        if let Err(error) = install_result {
            let detail = format!(
                "installation or lock update failed: {}",
                sanitize_metadata(&error.to_string())
            );
            warn_skill_skipped(&skill.name, &detail);
            counts.fail += 1;
            report_outcome(
                options.report_result.as_ref(),
                &skill.name,
                "failed",
                Some(&detail),
                Some(clone.first_entry.source()),
            );
        }
    }

    Ok(false)
}

/// The clone's skills with their repo-relative SKILL.md paths, for resolving
/// locked paths against (full-depth discovery plus locked folders).
fn is_root_tree_lock(entry: &SkillLockEntry) -> bool {
    entry
        .skill_path
        .as_deref()
        .is_some_and(|p| p.to_lowercase() == "skill.md")
        && is_commit_sha_str(&entry.skill_folder_hash)
        && entry.skill_folder_hash != entry.commit.as_deref().unwrap_or("")
}

fn has_content_hash(entry: &LockEntry) -> bool {
    match entry {
        LockEntry::Global(e) => {
            e.skill_folder_hash.len() == 64
                && e.skill_folder_hash.chars().all(|c| c.is_ascii_hexdigit())
        }
        LockEntry::Project(_) => false,
    }
}

fn is_same_disk_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        // No stable dev/ino on non-unix; canonical path equality is the
        // portable same-file check (resolves case-insensitive aliases).
        match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        }
    }
}

fn discover_clone_skills(
    temp_dir: &Path,
    locked_paths: &[Option<String>],
    check_locked_paths: bool,
) -> Result<(Vec<Skill>, Vec<DiscoveredSkillLocation>)> {
    let known_skill_dirs: Vec<String> = locked_paths
        .iter()
        .filter_map(|p| p.as_deref())
        .map(dirname_str)
        .collect();
    let skills = discover_skills(
        temp_dir,
        None,
        &DiscoverSkillsOptions {
            full_depth: true,
            include_duplicate_names: true,
            known_skill_dirs,
            ..Default::default()
        },
    )?;
    // A SKILL.md linked to a host file would lend its local name and metadata to
    // the update and to the audit request that follows it.
    let real_root = std::fs::canonicalize(temp_dir)
        .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
    let mut contained: Vec<Skill> = skills
        .into_iter()
        .filter(|skill| {
            is_skill_within(
                &real_root,
                Path::new(&skill.path),
                skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
            )
        })
        .collect();
    let mut locations = clone_skill_locations(temp_dir, &contained);
    if check_locked_paths {
        // Discovery hides internal skills and deduplicates symlinks. An
        // explicit lock can name either; recheck those locked paths.
        let mut found: HashSet<String> =
            locations.iter().map(|loc| loc.skill_path.clone()).collect();
        for path in locked_paths {
            let Some(path) = path.as_deref() else {
                continue;
            };
            let skill_path = normalize_skill_path(path);
            if found.contains(&skill_path) {
                continue;
            }
            if Path::new(&skill_path)
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                != Some("skill.md".to_string())
            {
                continue;
            }
            let file = temp_dir.join(&skill_path);
            if !is_subpath_safe(temp_dir, &skill_path) {
                continue;
            }
            let (Some(parent), Some(base)) = (file.parent(), file.file_name()) else {
                continue;
            };
            if !is_skill_within(&real_root, parent, &base.to_string_lossy()) {
                continue;
            }
            // On case-insensitive filesystems, skip wrong-cased locked paths
            // that resolve to an already-discovered skill.
            if locations.iter().any(|loc| {
                loc.skill_path.to_lowercase() == skill_path.to_lowercase()
                    && is_same_disk_file(&file, &temp_dir.join(&loc.skill_path))
            }) {
                continue;
            }
            if let Ok(Some(skill)) = parse_skill_md(
                &file,
                &ParseSkillMdOptions {
                    include_internal: true,
                    silent_missing: false,
                },
            ) {
                let name = skill.name.clone();
                contained.push(skill);
                locations.push(DiscoveredSkillLocation {
                    name,
                    skill_path: skill_path.clone(),
                });
                found.insert(skill_path);
            }
        }
    }
    Ok((contained, locations))
}

fn read_locked_skills(
    temp_dir: &Path,
    lock_skills: &HashMap<String, LockEntry>,
    names: &[String],
) -> Result<Option<Vec<Skill>>> {
    let real_root = std::fs::canonicalize(temp_dir)
        .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
    let mut validated_paths: Vec<PathBuf> = Vec::new();
    for name in names {
        let Some(skill_path) = lock_skills
            .get(name)
            .and_then(|entry| entry.skill_path())
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        if !is_subpath_safe(temp_dir, skill_path) {
            return Ok(None);
        }
        let mut skill_md_path = temp_dir.join(skill_path);
        if !skill_md_path.exists() {
            return Ok(None);
        }
        // On case-insensitive filesystems, exists() matches `skill.md` via
        // `SKILL.md`. Resolve the actual filename casing so the lock heals.
        if let (Some(dir), Some(expected)) = (
            skill_md_path.parent().map(|p| p.to_path_buf()),
            skill_md_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned()),
        ) {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                let names_in_dir: Vec<String> = entries
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect();
                if !names_in_dir.contains(&expected) {
                    let lower = expected.to_lowercase();
                    let matches: Vec<&String> = names_in_dir
                        .iter()
                        .filter(|n| n.to_lowercase() == lower)
                        .collect();
                    if matches.len() != 1 {
                        return Ok(None);
                    }
                    skill_md_path = dir.join(matches[0].as_str());
                }
            }
        }
        let skill_dir = skill_md_path.parent().unwrap_or(temp_dir).to_path_buf();
        let basename = skill_md_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "SKILL.md".to_string());
        if !is_skill_within(&real_root, &skill_dir, &basename) {
            return Ok(None);
        }
        validated_paths.push(skill_md_path);
    }
    // An unparsable locked skill may have moved; let full discovery decide.
    let mut parsed_skills = Vec::with_capacity(validated_paths.len());
    for path in &validated_paths {
        // Internal skills in the lock were installed on purpose.
        let options = ParseSkillMdOptions {
            include_internal: true,
            ..Default::default()
        };
        match parse_skill_md(path, &options)? {
            Some(skill) => parsed_skills.push(skill),
            None => return Ok(None),
        }
    }
    Ok(Some(parsed_skills))
}

/// API origin and repo path for a locked Gitea/Forgejo git entry, or null.
fn gitea_entry_source(entry: &SkillLockEntry) -> Option<(String, String)> {
    let source_url = if entry.source_url.is_empty() {
        entry.source.clone()
    } else {
        entry.source_url.clone()
    };
    if source_url.is_empty() {
        return None;
    }
    let parsed = parse_source(&source_url, &ParseSourceOptions::default()).ok()?;
    if parsed.kind != SourceKind::Git {
        return None;
    }
    let parsed_url = ParsedUrlParts::parse(&parsed.url)?;
    if !is_gitea_host(&parsed_url.hostname) {
        return None;
    }
    let owner_repo = get_owner_repo(&parsed)?;
    Some((parsed_url.origin, owner_repo))
}

struct ParsedUrlParts {
    origin: String,
    hostname: String,
}

impl ParsedUrlParts {
    fn parse(url: &str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://")?;
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority_raw = &rest[..authority_end];
        let authority = match authority_raw.rfind('@') {
            Some(at) => &authority_raw[at + 1..],
            None => authority_raw,
        };
        let hostname = if let Some(stripped) = authority.strip_prefix('[') {
            stripped[..stripped.find(']')?].to_string()
        } else {
            authority
                .split(':')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
        };
        if hostname.is_empty() {
            return None;
        }
        Some(ParsedUrlParts {
            origin: format!("{scheme}://{authority}"),
            hostname,
        })
    }
}

enum SourceCheckout {
    Tree {
        tree: RepoTree,
        tree_paths: HashSet<String>,
        root_tree_hash: Option<Option<String>>,
        plugin_groups: Option<Box<PluginGroups>>,
    },
    Clone {
        temp_dir: PathBuf,
        note: Option<String>,
        clone_source: Option<String>,
    },
    Unchanged,
    Error {
        reason: &'static str,
    },
}

/// GitHub and Gitea sources are checked through their Trees APIs unless a
/// locked skill path no longer exists there (a rename), in which case the
/// repo is cloned to relocate it. Other sources are always cloned.
fn fetch_global_source(
    selected: &[SkillLockEntry],
    locked_skill_paths: &[Option<String>],
    use_tree_api: bool,
    read_plugin_groups: bool,
) -> SourceCheckout {
    let entry = &selected[0];
    let mut note: Option<String> = None;
    let gitea_source = if entry.source_type == "git" {
        gitea_entry_source(entry)
    } else {
        None
    };
    let clone_source = if entry.source_url.is_empty() {
        entry.source.clone()
    } else {
        entry.source_url.clone()
    };
    let tree = if !use_tree_api {
        None
    } else if entry.source_type == "github" {
        fetch_repo_tree(&entry.source, entry.r#ref.as_deref()).ok()
    } else if let Some((origin, owner_repo)) = &gitea_source {
        fetch_gitea_repo_tree(origin, owner_repo, entry.r#ref.as_deref()).ok()
    } else {
        None
    };
    if let Some(tree) = tree {
        let tree_paths: HashSet<String> = tree
            .tree
            .iter()
            .filter(|item| item.ty == "blob")
            .map(|item| item.path.clone())
            .collect();
        let all_resolve = locked_skill_paths.iter().all(|skill_path| {
            skill_path
                .as_deref()
                .is_none_or(|path| resolve_tree_skill_path(&tree_paths, path).is_some())
        });
        if all_resolve {
            // Trees can return the commit SHA for a root skill locked to
            // HEAD^{tree}. Only verify ambiguous root hashes via a clone.
            let mut root_tree_hash: Option<Option<String>> = None;
            if entry.source_type == "github" {
                let needs_root_tree = selected.iter().any(|e| {
                    is_root_tree_lock(e)
                        && e.commit.as_deref() != Some(tree.sha.as_str())
                        && e.skill_folder_hash != tree.sha
                });
                if needs_root_tree {
                    match clone_repo(
                        &clone_source,
                        entry.r#ref.as_deref(),
                        &CloneOptions::default(),
                    ) {
                        Ok(dir) => {
                            let hash = get_git_tree_hash(&dir, "SKILL.md").ok().flatten();
                            let _ = cleanup_temp_dir(&dir);
                            root_tree_hash = Some(hash);
                        }
                        Err(_) => {
                            return SourceCheckout::Error {
                                reason: "fetch-failed",
                            }
                        }
                    }
                }
            }
            // Manifests of a Gitea source are not read, so its groups stay as recorded.
            let plugin_groups = if read_plugin_groups && entry.source_type == "github" {
                fetch_tree_plugin_groups(&entry.source, &tree, &tree_paths).map(Box::new)
            } else {
                None
            };
            return SourceCheckout::Tree {
                tree,
                tree_paths,
                root_tree_hash,
                plugin_groups,
            };
        }
        note = Some("Skill paths changed; resolving via Git clone".to_string());
    } else if use_tree_api && entry.source_type == "github" {
        note = Some("GitHub API unavailable; checking via Git clone".to_string());
    } else if use_tree_api && gitea_source.is_some() {
        note = Some("Gitea API unavailable; checking via Git clone".to_string());
    }
    match clone_repo(
        &clone_source,
        entry.r#ref.as_deref(),
        &CloneOptions::default(),
    ) {
        Ok(temp_dir) => {
            fetch_submodules(&temp_dir, None, true);
            SourceCheckout::Clone {
                temp_dir,
                note,
                clone_source: None,
            }
        }
        Err(_) => SourceCheckout::Error {
            reason: "fetch-failed",
        },
    }
}

#[allow(clippy::too_many_arguments)]
fn apply_project_clone(
    options: &UpdateCheckOptions,
    counts: &mut Counts,
    on_disk: &HashSet<String>,
    reporter: &mut Reporter,
    resolver: &mut PlacementResolver,
    clone: &CloneContext,
    items: &[(String, LocalSkillLockEntry)],
) -> Result<usize> {
    let deleted: HashSet<&str> = clone
        .resolution
        .deleted_skills
        .iter()
        .map(|s| s.as_str())
        .collect();
    let skill_at: HashMap<&str, &Skill> = clone
        .discovered
        .iter()
        .zip(clone.locations.iter())
        .map(|(skill, location)| (location.skill_path.as_str(), skill))
        .collect();
    let resolved = ResolvedSkills {
        skills: clone.discovered.clone(),
        temp_dir: Some(clone.temp_dir.clone()),
        ..Default::default()
    };

    struct Pending {
        name: String,
        entry: LocalSkillLockEntry,
        skill_path: String,
        locked: Skill,
        initial_hash: Option<String>,
    }

    let mut pending: Vec<Pending> = Vec::new();
    let mut pins_to_write: Vec<(String, LocalSkillLockEntry)> = Vec::new();
    let mut up_to_date_count = 0usize;

    for (name, entry) in items {
        if deleted.contains(name.as_str()) {
            continue;
        }
        let Some(skill_path) = clone.resolution.resolved_paths.get(name) else {
            continue;
        };
        let Some(current) = skill_at.get(skill_path.as_str()) else {
            continue;
        };
        // Hash the clone the same way `add` records computedHash, so an
        // unchanged skill is not reinstalled. Root blob installs only record
        // SKILL.md, so compare just that file for them.
        let locked = as_locked_skill(current, name, entry.skill_name.as_deref());
        let skill_file_scope = entry.computed_hash_scope.as_deref() == Some("skill-file");
        let locked_hash: Option<String> = if skill_file_scope {
            compute_skill_file_hash(Path::new(&current.path), &basename_str(skill_path))
                .ok()
                .filter(|h| !h.is_empty())
        } else {
            let hash = pipeline::source_skill_hash(&locked, None);
            if hash.is_empty() {
                None
            } else {
                Some(hash)
            }
        };
        let changed = entry.skill_path.as_deref() != Some(skill_path.as_str())
            || locked_hash.as_deref() != Some(entry.computed_hash.as_str());

        if !changed && on_disk.contains(name) {
            up_to_date_count += 1;
            // Pin a lock written before commits were recorded.
            if clone.commit.is_some() && entry.commit.is_none() && !reporter.active {
                let commit = clone.commit.as_deref().expect("commit checked above");
                if find_restorable_project_skill(&clone.temp_dir, name, entry, commit)?.is_some() {
                    let mut pinned = entry.clone();
                    pinned.commit = Some(commit.to_string());
                    pins_to_write.push((name.clone(), pinned));
                }
            }
            continue;
        }

        if reporter.active {
            let compare_url = if changed {
                build_github_compare_url(
                    clone.clone_source.as_deref().unwrap_or_default(),
                    entry.commit.as_deref(),
                    clone.commit.as_deref(),
                )
            } else {
                None
            };
            reporter.report(
                name,
                OutdatedInfo {
                    missing: !changed,
                    latest_hash: locked_hash.filter(|_| changed),
                    compare_url,
                },
            );
            continue;
        }

        pending.push(Pending {
            name: name.clone(),
            entry: entry.clone(),
            skill_path: skill_path.clone(),
            locked,
            initial_hash: if skill_file_scope { None } else { locked_hash },
        });
    }

    if !pins_to_write.is_empty() {
        add_skills_to_local_lock(&pins_to_write, None)?;
    }

    // Check every update against the security audits before installing any.
    let flagged = if pending.is_empty() {
        Vec::new()
    } else {
        let parsed = parse_source(
            clone.clone_source.as_deref().unwrap_or_default(),
            &ParseSourceOptions::default(),
        )?;
        let skills: Vec<Skill> = pending.iter().map(|p| p.locked.clone()).collect();
        audit_skills(&[(parsed, skills)], options)?
    };

    for pending_item in &pending {
        if !approve_flagged(
            std::slice::from_ref(&pending_item.locked),
            &flagged,
            options,
        )? {
            continue;
        }
        log_text(&format!(
            "Updating {}…",
            sanitize_metadata(&pending_item.name)
        ));
        let placement = resolver.resolve(
            Some(&pending_item.name),
            pending_item.entry.subagents.as_deref(),
            install_mode_of_str(pending_item.entry.install_mode.as_deref()),
        );
        let outcome = target_outcome(&pipeline::install_to_targets(
            &resolved,
            std::slice::from_ref(&pending_item.locked),
            &placement,
        )?);
        if outcome.ok {
            // The reinstall copies the whole cloned folder, so record its folder
            // hash and drop any narrower scope from a previous blob install.
            let computed_hash =
                if pending_item.entry.computed_hash_scope.as_deref() == Some("skill-file") {
                    let hash = pipeline::source_skill_hash(&pending_item.locked, None);
                    if hash.is_empty() {
                        None
                    } else {
                        Some(hash)
                    }
                } else {
                    pending_item.initial_hash.clone()
                };
            if let Some(hash) = computed_hash {
                let mut updated = pending_item.entry.clone();
                updated.computed_hash_scope = None;
                updated.skill_path = Some(pending_item.skill_path.clone());
                updated.computed_hash = hash;
                updated.commit = clone.commit.clone();
                add_skill_to_local_lock(&pending_item.name, &updated, None)?;
            }
        }
        report_install(counts, &pending_item.name, &outcome);
    }

    Ok(up_to_date_count)
}

struct GlobalUpdate {
    name: String,
    entry: SkillLockEntry,
    skill_folder_hash: String,
    /// The content is unchanged but the skill is not installed.
    missing: bool,
}

fn apply_global_updates(
    options: &UpdateCheckOptions,
    counts: &mut Counts,
    resolver: &mut PlacementResolver,
    updates: Vec<GlobalUpdate>,
) -> Result<()> {
    log_text(&format!("Found {} global update(s)", updates.len()));
    println!();

    // Each update is fetched on its own (its skill folder as the subpath), as
    // `add` would, so eligible GitHub repos take the blob fast path.
    let mut installable: Vec<(GlobalUpdate, String)> = Vec::new();
    for update in updates {
        let source_entry = UpdateSourceEntry {
            source: update.entry.source.clone(),
            source_url: Some(update.entry.source_url.clone()),
            source_type: Some(update.entry.source_type.clone()),
            r#ref: update.entry.r#ref.clone(),
            skill_path: update.entry.skill_path.clone(),
            source_base_url: update.entry.source_base_url.clone(),
        };
        match build_update_install_source(&source_entry) {
            Some(install_url) => installable.push((update, install_url)),
            None => {
                counts.fail += 1;
                report_from_options(
                    options,
                    &update.name,
                    "failed",
                    Some("Lock file is missing sourceUrl for this generic Git source"),
                );
                println!(
                    "  {DIM}✗ Cannot update {}: lock file is missing sourceUrl for this generic Git source{RESET}",
                    sanitize_metadata(&update.name)
                );
            }
        }
    }

    let mut requests: Vec<SourceRequest> = Vec::with_capacity(installable.len());
    for (update, install_url) in &installable {
        let parsed = parse_update_source(install_url, &update.entry.source_type)?;
        let local_entry = LockEntry::Global(update.entry.clone()).to_local_source_entry();
        let locked_subpath = locked_subpath_for_update(&local_entry);
        let parsed = if let Some(subpath) = locked_subpath {
            ParsedSource {
                subpath: Some(subpath),
                ..parsed
            }
        } else {
            parsed
        };
        requests.push(SourceRequest {
            skills: vec![
                source_name_of(&update.name, update.entry.skill_name.as_deref()).to_string(),
            ],
            full_depth: should_use_full_depth_for_update(&local_entry),
            parsed,
            ..Default::default()
        });
    }
    let fetched = pipeline::fetch_sources(&requests);

    // Check every update against the security audits before installing any.
    let mut audit_sources: Vec<(ParsedSource, Vec<Skill>)> = Vec::new();
    let mut to_install: Vec<Vec<Skill>> = Vec::new();
    for (index, (update, _)) in installable.iter().enumerate() {
        let skills = match &fetched[index].resolved {
            Some(resolved) => filter_skills(
                &resolved.skills,
                &[source_name_of(&update.name, update.entry.skill_name.as_deref()).to_string()],
            )
            .iter()
            .map(|skill| as_locked_skill(skill, &update.name, update.entry.skill_name.as_deref()))
            .collect::<Vec<Skill>>(),
            None => Vec::new(),
        };
        audit_sources.push((fetched[index].parsed.clone(), skills.clone()));
        to_install.push(skills);
    }
    let flagged = audit_skills(&audit_sources, options)?;

    let mut index = 0;
    let loop_result: Result<()> = (|| {
        while index < installable.len() {
            let (update, _) = &installable[index];
            let source = &fetched[index];
            if approve_flagged(&to_install[index], &flagged, options)? {
                let placement = resolver.resolve(
                    Some(&update.name),
                    None,
                    install_mode_of_str(update.entry.install_mode.as_deref()),
                );
                let outcome = install_fetched_skill(
                    source,
                    &update.name,
                    update.entry.skill_name.as_deref(),
                    &placement,
                )?;
                if !outcome.installed.is_empty() {
                    let mut updated = update.entry.clone();
                    updated.skill_folder_hash = update.skill_folder_hash.clone();
                    updated.commit = source
                        .resolved
                        .as_ref()
                        .and_then(|resolved| resolved.commit.clone());
                    add_skill_to_lock(&update.name, &updated)?;
                }
                report_install(
                    counts,
                    &update.name,
                    &InstallOutcome {
                        ok: !outcome.installed.is_empty(),
                        failed: outcome.failed.clone(),
                        error: outcome.error.clone(),
                    },
                );
            }
            pipeline::release_source(source);
            index += 1;
        }
        Ok(())
    })();
    if loop_result.is_err() {
        for source in &fetched[index..] {
            pipeline::release_source(source);
        }
    }
    loop_result
}

/**
 * Fast path: when not discovering new skills, check remote HEAD via `git ls-remote`
 * for project groups whose locked skills all share a pinned 40-char commit and exist
 * on disk. If the remote tip still matches that commit, skip cloning completely.
 */
fn find_unchanged_project_groups(
    groups: &[GitGroup],
    current_locks: &HashMap<String, LockEntry>,
    on_disk: &HashSet<String>,
    cwd: &Path,
) -> HashSet<usize> {
    let indexed: Vec<usize> = (0..groups.len()).collect();
    let results = map_concurrent(&indexed, http_concurrency(), |index| {
        let group = &groups[*index];
        let clone_source = group.clone_source.as_ref()?;
        let pinned_commit = group.items.first()?.1.commit()?;
        if !is_commit_sha_str(pinned_commit) {
            return None;
        }
        let normalized_pin = pinned_commit.to_lowercase();
        let all_locked_match_pin = group.all_locked_for_source.iter().all(|name| {
            current_locks
                .get(name)
                .and_then(|entry| entry.commit())
                .is_some_and(|c| c.to_lowercase() == normalized_pin)
        });
        if !all_locked_match_pin {
            return None;
        }
        let all_ready_on_disk = group.items.iter().all(|(name, entry)| {
            let ready = match entry {
                LockEntry::Project(local) => !local.computed_hash.is_empty(),
                LockEntry::Global(_) => false,
            };
            ready && on_disk.contains(name)
        });
        if !all_ready_on_disk {
            return None;
        }
        // Also verify installed copies still match their locked computedHash.
        let all_tracked = group.items.iter().all(|(name, entry)| match entry {
            LockEntry::Project(local) => get_locked_skill_state(name, local, Some(cwd))
                .map(|state| state == "tracked")
                .unwrap_or(false),
            LockEntry::Global(_) => false,
        });
        if !all_tracked {
            return None;
        }
        let remote_commit = get_remote_head_commit(clone_source, group.items[0].1.r#ref())
            .ok()
            .flatten()?;
        if remote_commit.to_lowercase() == normalized_pin {
            Some(*index)
        } else {
            None
        }
    });
    results.into_iter().flatten().collect()
}

struct GitGroup {
    items: Vec<(String, LockEntry)>,
    all_locked_for_source: Vec<String>,
    clone_source: Option<String>,
    use_tree_api: bool,
    has_content_locks: bool,
}

struct ScopeResult {
    success: usize,
    fail: usize,
    count: usize,
}

/// Lock-file key order (upstream `Object.entries` order); the HashMap lock
/// readers lose it, and group/report order follows it in upstream.
fn lock_key_order(is_global: bool) -> Vec<String> {
    let path = if is_global {
        get_skill_lock_path()
    } else {
        get_local_lock_path(None)
    };
    let Ok(content) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&content) else {
        return Vec::new();
    };
    value
        .get("skills")
        .and_then(|v| v.as_object())
        .map(|obj| obj.keys().cloned().collect())
        .unwrap_or_default()
}

fn load_update_agents_config(cwd: &Path, no_config: bool) -> Option<AgentsCfg> {
    if no_config {
        return None;
    }
    let loaded = with_warnings(|| {
        crate::config::loader::load_config_layers(
            &crate::config::loader::InternalLoadConfigOptions {
                cwd: Some(cwd.to_path_buf()),
                ..Default::default()
            },
        )
    });
    loaded.ok().map(|l| agents_cfg(&l.config))
}

#[allow(clippy::too_many_arguments)]
fn compare_global_skill(
    global_updates: &mut Vec<GlobalUpdate>,
    name: &str,
    entry: &SkillLockEntry,
    skill_path: &str,
    latest_hash: Option<&str>,
    plugin_groups: Option<&PluginGroups>,
    on_disk: &HashSet<String>,
    report_outdated: bool,
) -> Result<()> {
    let path_changed = entry.skill_path.as_deref() != Some(skill_path);
    let relocated = path_changed
        && (entry.source_type != "github"
            || skill_path.to_lowercase()
                != normalize_skill_path(entry.skill_path.as_deref().unwrap_or("")).to_lowercase());
    let mut resolved = entry.clone();
    if path_changed {
        resolved.skill_path = Some(skill_path.to_string());
    }
    resolved.plugin_name = current_plugin_name(plugin_groups, name, entry, skill_path);
    let plugin_changed = resolved.plugin_name != entry.plugin_name;
    if !relocated && latest_hash.is_none() {
        return Ok(());
    }
    let changed = relocated || latest_hash != Some(entry.skill_folder_hash.as_str());
    if changed || !on_disk.contains(name) {
        global_updates.push(GlobalUpdate {
            name: name.to_string(),
            entry: resolved,
            skill_folder_hash: latest_hash.unwrap_or_default().to_string(),
            missing: !changed,
        });
    } else if (path_changed || plugin_changed) && !report_outdated {
        add_skill_to_lock(name, &resolved)?;
    }
    Ok(())
}

fn select_scope_skills(
    is_global: bool,
    all_locked: &HashMap<String, LockEntry>,
    options: &UpdateCheckOptions,
) -> Vec<(String, LockEntry)> {
    let selected: Vec<(String, LockEntry)> = if is_global {
        all_locked
            .iter()
            .filter(|(name, entry)| {
                matches_skill_filter(name, Some(&options.skills))
                    && matches_update_source(
                        &entry.to_update_source_entry(),
                        options.source.as_deref(),
                    )
            })
            .map(|(name, entry)| (name.clone(), entry.clone()))
            .collect()
    } else {
        let project_locks: HashMap<String, LocalSkillLockEntry> = all_locked
            .iter()
            .filter_map(|(name, entry)| match entry {
                LockEntry::Project(local) => Some((name.clone(), local.clone())),
                LockEntry::Global(_) => None,
            })
            .collect();
        get_project_skills_for_update(&project_locks, options)
            .into_iter()
            .map(|(name, _, entry)| (name, LockEntry::Project(entry)))
            .collect()
    };
    let mut selected = selected;
    {
        let order = lock_key_order(is_global);
        if !order.is_empty() {
            let rank = |name: &str| order.iter().position(|k| k == name).unwrap_or(usize::MAX);
            selected.sort_by_key(|(name, _)| rank(name));
        }
    }
    selected
}

fn update_scope_skills(
    is_global: bool,
    options: &UpdateCheckOptions,
    reporter: &mut Reporter,
) -> Result<ScopeResult> {
    if !crate::ui::prompts::is_in_clack_flow() {
        return crate::ui::prompts::with_clack_warnings(|| {
            update_scope_skills(is_global, options, reporter)
        });
    }
    let all_locked = read_scope_lock(is_global)?;
    let options = &with_locked_skill_names(options, all_locked.keys());
    let mut counts = Counts {
        json_reporter: options.report_result.clone(),
        ..Default::default()
    };
    let agents_config = load_update_agents_config(&current_cwd(), options.no_config);
    let mut resolver = PlacementResolver::new(is_global, agents_config);

    let selected = select_scope_skills(is_global, &all_locked, options);

    if if is_global {
        all_locked.is_empty()
    } else {
        selected.is_empty()
    } {
        if options.skills.is_empty() && options.source.is_none() {
            log_dim(if is_global {
                "No global skills tracked in lock file."
            } else {
                "No project skills to update."
            });
            let prefix = if is_global { "" } else { "project " };
            let flag = if is_global { " -g" } else { "" };
            println!(
                "{DIM}Install {prefix}skills with{RESET} {TEXT}skills add <package>{flag}{RESET}"
            );
        }
        return Ok(ScopeResult {
            success: 0,
            fail: 0,
            count: 0,
        });
    }

    let mut well_known_groups: Vec<(String, Vec<WellKnownUpdateItem>)> = Vec::new();
    let mut download_items: Vec<DownloadUpdateItem> = Vec::new();
    let mut git_items: Vec<(String, LockEntry)> = Vec::new();
    let mut skipped: Vec<SkippedSkill> = Vec::new();
    let mut legacy: Vec<(String, LocalSkillLockEntry)> = Vec::new();

    for (name, entry) in &selected {
        let well_known_url: Option<String> = if is_global {
            entry
                .source_base_url()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            let url = entry.source_url_str();
            if url.is_empty() {
                None
            } else {
                Some(url)
            }
        };
        let hash = entry.scope_hash();
        if entry.source_type() == "well-known"
            && well_known_url.is_some()
            && entry.well_known_digest().is_some()
        {
            let url = well_known_url
                .clone()
                .expect("well-known URL checked above");
            let item = WellKnownUpdateItem {
                name: name.clone(),
                skill_name: entry.skill_name().map(str::to_string),
                digest: entry.well_known_digest().unwrap_or_default().to_string(),
                subagents: subagents_of(entry, is_global).unwrap_or_default(),
                install_mode: install_mode_of_str(entry.install_mode_str())
                    .map(|_| "copy".to_string()),
            };
            match well_known_groups.iter_mut().find(|(u, _)| *u == url) {
                Some((_, members)) => members.push(item),
                None => well_known_groups.push((url, vec![item])),
            }
        } else if entry.source_type() == "download" && !entry.source_url_str().is_empty() {
            download_items.push(DownloadUpdateItem {
                name: name.clone(),
                entry: entry.clone(),
                hash,
            });
        } else if is_global
            && (entry.skill_path().is_none_or(|s| s.is_empty())
                || (hash.is_empty() && !is_git_source_type(entry.source_type())))
        {
            // A missing hash marks an entry migrated from an older lock. Git sources
            // can still be checked from their skill path, and the reinstall fills the
            // hash in. Other source types have no way to recover it.
            if let LockEntry::Global(global_entry) = entry {
                let reason = get_skip_reason(global_entry).unwrap_or_default();
                report_from_options(options, name, "skipped", Some(&reason));
                skipped.push(SkippedSkill {
                    name: name.clone(),
                    reason,
                    source_url: global_entry.source_url.clone(),
                    source_type: global_entry.source_type.clone(),
                    r#ref: global_entry.r#ref.clone(),
                    skill_name: global_entry.skill_name.clone(),
                    install_mode: global_entry.install_mode.clone(),
                });
            }
        } else if !is_global && entry.source_type() == "local" {
            // A local path has no upstream to check.
            if let LockEntry::Project(local) = entry {
                let reason = "Local path".to_string();
                report_from_options(options, name, "skipped", Some(&reason));
                skipped.push(SkippedSkill {
                    name: name.clone(),
                    reason,
                    source_url: local
                        .source_url
                        .clone()
                        .unwrap_or_else(|| local.source.clone()),
                    source_type: local.source_type.clone(),
                    r#ref: local.r#ref.clone(),
                    skill_name: local.skill_name.clone(),
                    install_mode: local.install_mode.clone(),
                });
            }
        } else if !is_global && entry.skill_path().is_none_or(|s| s.is_empty()) {
            if let LockEntry::Project(local) = entry {
                report_from_options(
                    options,
                    name,
                    "skipped",
                    Some("Installed before skillPath tracking"),
                );
                legacy.push((name.clone(), local.clone()));
            }
        } else {
            git_items.push((name.clone(), entry.clone()));
        }
    }

    let well_known_count: usize = well_known_groups.iter().map(|(_, items)| items.len()).sum();
    let cwd = current_cwd();

    if !is_global {
        if git_items.is_empty() && well_known_count == 0 && download_items.is_empty() {
            log_dim("No project skills can be updated in place.");
            print_legacy_project_skills(&legacy);
            print_skipped_skills(&skipped, is_global);
            return Ok(ScopeResult {
                success: counts.success,
                fail: counts.fail,
                count: selected.len(),
            });
        }
        let mut target_parts: Vec<String> = get_agent_ids()
            .into_iter()
            .filter(|agent| {
                !is_universal_agent(*agent)
                    && !should_skip_project_agent_dir(*agent, false, &cwd, false)
            })
            .filter_map(|agent| get_agent(agent).map(|c| c.display_name))
            .collect();
        if cwd.join(".agents").exists() {
            target_parts.insert(0, "Universal".to_string());
        }
        if !target_parts.is_empty() {
            log_text(&format!("Updating for: {}", target_parts.join(", ")));
        }
        log_text(&format!(
            "Checking {} skill(s)…",
            git_items.len() + well_known_count + download_items.len()
        ));
        println!();
    }

    let fail_before = counts.fail;
    let well_known_result = process_well_known_updates(
        &well_known_groups,
        is_global,
        options,
        &all_locked,
        reporter,
        &mut resolver,
        &mut counts,
    )?;
    let wk_fail_delta = counts.fail - fail_before;
    let download_result = process_download_updates(
        download_items.clone(),
        is_global,
        options,
        reporter,
        &mut resolver,
        &mut counts,
    )?;
    // Well-known and download installs report into `counts` directly; only
    // pre-install download failures (no resolved source / skill gone) remain.
    counts.fail += download_result.fail;

    let current_locks = if is_global {
        all_locked.clone()
    } else {
        read_scope_lock(false)?
    };
    let on_disk = if git_items.is_empty() {
        HashSet::new()
    } else {
        installed_skill_names(is_global)
    };

    // Key by source AND ref: two skills from the same repo pinned to different
    // refs must each be checked against their own ref's tree.
    let source_key_of = |entry: &LockEntry| -> String {
        if options.discover {
            tracked_git_source_key(entry)
        } else if is_global {
            format!("{}\n{}", entry.source(), entry.r#ref().unwrap_or(""))
        } else {
            format!(
                "{}\n{}",
                entry.source_url_or_source(),
                entry.r#ref().unwrap_or("")
            )
        }
    };

    // Read-only checks still report updates.
    let policy = commit_policy().filter(|_| !reporter.active);
    let git_groups = group_values_preserving(git_items.clone(), &|item| source_key_of(&item.1));
    let groups: Vec<GitGroup> = git_groups
        .into_iter()
        .map(|items| {
            let first_key = source_key_of(&items[0].1);
            let source_locks: Vec<(&String, &LockEntry)> = current_locks
                .iter()
                .filter(|(_, entry)| source_key_of(entry) == first_key)
                .collect();
            let all_locked_for_source: Vec<String> = source_locks
                .iter()
                .map(|(name, _)| name.to_string())
                .collect();
            let clone_source = if is_global {
                None
            } else {
                build_local_clone_source(&items[0].1.to_local_source_entry())
            };
            let check_github =
                is_global && !options.discover && items[0].1.source_type() == "github";
            // GitHub adds without a tree store SHA-256 content hashes, which
            // need the shared clone.
            let use_tree_api = check_github
                && policy.is_none()
                && !items.iter().any(|(_, entry)| has_content_hash(entry));
            // Content-hashed locks can point at internal or symlinked skills
            // skipped by default discovery.
            let has_content_locks = check_github
                && source_locks
                    .iter()
                    .any(|(_, entry)| has_content_hash(entry));
            GitGroup {
                items,
                all_locked_for_source,
                clone_source,
                use_tree_api,
                has_content_locks,
            }
        })
        .collect();

    let unchanged_project_groups: HashSet<usize> = if !is_global && !options.discover {
        find_unchanged_project_groups(&groups, &current_locks, &on_disk, &cwd)
    } else {
        HashSet::new()
    };

    let fetch_count = if is_global {
        groups.len()
    } else {
        groups
            .iter()
            .enumerate()
            .filter(|(index, group)| {
                group.clone_source.is_some() && !unchanged_project_groups.contains(index)
            })
            .count()
    };
    print_fetching(fetch_count);

    let group_indexes: Vec<usize> = (0..groups.len()).collect();
    let checkout_limit = if groups.iter().all(|group| group.use_tree_api) {
        http_concurrency()
    } else {
        fetch_concurrency()
    };
    let checkouts: Vec<SourceCheckout> = map_concurrent(&group_indexes, checkout_limit, |index| {
        let group = &groups[*index];
        let first_entry = &group.items[0].1;
        if is_global {
            let selected: Vec<SkillLockEntry> = group
                .items
                .iter()
                .filter_map(|(_, entry)| match entry {
                    LockEntry::Global(global) => Some(global.clone()),
                    LockEntry::Project(_) => None,
                })
                .collect();
            let locked_paths: Vec<Option<String>> = group
                .all_locked_for_source
                .iter()
                .map(|name| {
                    current_locks
                        .get(name)
                        .and_then(|e| e.skill_path().map(str::to_string))
                })
                .collect();
            return fetch_global_source(
                &selected,
                &locked_paths,
                group.use_tree_api,
                !reporter.active,
            );
        }
        if unchanged_project_groups.contains(index) {
            return SourceCheckout::Unchanged;
        }
        let Some(clone_source) = group.clone_source.clone() else {
            return SourceCheckout::Error {
                reason: "missing-source-url",
            };
        };
        match clone_repo(&clone_source, first_entry.r#ref(), &CloneOptions::default()) {
            Ok(temp_dir) => {
                fetch_submodules(&temp_dir, None, true);
                SourceCheckout::Clone {
                    temp_dir,
                    note: None,
                    clone_source: Some(clone_source),
                }
            }
            Err(_) => SourceCheckout::Error {
                reason: "fetch-failed",
            },
        }
    });

    let mut global_updates: Vec<GlobalUpdate> = Vec::new();
    let mut up_to_date_count = download_result.up_to_date;
    let mut printed_source_notice = false;

    for (index, group) in groups.iter().enumerate() {
        let checkout = &checkouts[index];
        if matches!(checkout, SourceCheckout::Unchanged) {
            up_to_date_count += group.items.len();
            continue;
        }

        let first_entry = &group.items[0].1;
        let label = if is_global {
            first_entry.source().to_string()
        } else {
            first_entry.source_url_or_source()
        };
        let source = if options.json && sanitize_json_source(&label).is_none() {
            "[redacted]".to_string()
        } else {
            label.clone()
        };
        let fail_reason = source_failure_detail(
            options,
            &label,
            &format!("Failed to check skills from {source}"),
        )
        .to_string();
        if is_global {
            print_checking_source(&source);
        }

        if let SourceCheckout::Error { reason } = checkout {
            let report_reason = if *reason == "missing-source-url" {
                "Lock file is missing sourceUrl for this generic Git source".to_string()
            } else {
                fail_reason.clone()
            };
            for (item_name, _) in &group.items {
                report_from_options(options, item_name, "failed", Some(&report_reason));
            }
            if is_global {
                counts.fail += group.items.len();
                println!("  {DIM}✗ Failed to check skills from {source}{RESET}");
            } else {
                counts.fail += group.items.len();
                let message = if *reason == "missing-source-url" {
                    format!("✗ Cannot update {source}: skills-lock.json is missing sourceUrl for this generic Git source")
                } else {
                    format!("✗ Failed to check for deleted skills from {source}")
                };
                log_dim(&message);
            }
            continue;
        }

        if let SourceCheckout::Tree {
            tree,
            tree_paths,
            root_tree_hash,
            plugin_groups,
        } = checkout
        {
            for (name, entry) in &group.items {
                let LockEntry::Global(global_entry) = entry else {
                    continue;
                };
                let entry_path = global_entry.skill_path.clone().unwrap_or_default();
                let resolved_path = resolve_tree_skill_path(tree_paths, &entry_path)
                    .unwrap_or_else(|| entry_path.clone());
                let latest_hash = if is_root_tree_lock(global_entry)
                    && (global_entry.commit.as_deref() == Some(tree.sha.as_str())
                        || root_tree_hash
                            .as_ref()
                            .and_then(|h| h.as_deref())
                            .is_some_and(|h| h == global_entry.skill_folder_hash.as_str()))
                {
                    Some(global_entry.skill_folder_hash.clone())
                } else {
                    get_skill_folder_hash_from_tree(tree, &resolved_path)
                };
                compare_global_skill(
                    &mut global_updates,
                    name,
                    global_entry,
                    &resolved_path,
                    latest_hash.as_deref(),
                    plugin_groups.as_deref(),
                    &on_disk,
                    reporter.active,
                )?;
            }
            if !options.discover {
                if let LockEntry::Global(global_entry) = first_entry {
                    let new_skills =
                        find_new_github_tree_skills(tree, global_entry, &current_locks, &on_disk);
                    print_new_git_skills_tip(&source, &new_skills, true);
                }
            }
            continue;
        }

        let SourceCheckout::Clone {
            temp_dir,
            note,
            clone_source,
        } = checkout
        else {
            continue;
        };
        if let Some(note) = note {
            println!("  {DIM}{note}{RESET}");
        }

        let mut checked = false;
        let clone_result: Result<()> = {
            let mut run = |counts: &mut Counts,
                           up_to_date_count: &mut usize,
                           printed_source_notice: &mut bool,
                           global_updates: &mut Vec<GlobalUpdate>|
             -> Result<()> {
                if let Some(policy) = &policy {
                    let url = clone_source.clone().unwrap_or_else(|| match first_entry {
                        LockEntry::Global(entry) if entry.source_url.is_empty() => {
                            entry.source.clone()
                        }
                        LockEntry::Global(entry) => entry.source_url.clone(),
                        LockEntry::Project(_) => first_entry.source_url_or_source(),
                    });
                    check_commit_policy(temp_dir, &url, policy)?;
                }
                // Every lock entry for the source must be readable at its locked path.
                let locked = if !is_global && !options.discover {
                    read_locked_skills(temp_dir, &current_locks, &group.all_locked_for_source)?
                } else {
                    None
                };
                let (discovered, discovered_locations) = match locked {
                    Some(skills) => {
                        let locations = clone_skill_locations(temp_dir, &skills);
                        (skills, locations)
                    }
                    None => {
                        let locked_paths: Vec<Option<String>> = group
                            .all_locked_for_source
                            .iter()
                            .map(|name| {
                                current_locks
                                    .get(name)
                                    .and_then(|e| e.skill_path().map(str::to_string))
                            })
                            .collect();
                        discover_clone_skills(temp_dir, &locked_paths, group.has_content_locks)?
                    }
                };

                let resolution = check_and_prompt_for_deletions(
                    &source,
                    &group.all_locked_for_source,
                    &current_locks,
                    is_global,
                    options,
                    &discovered_locations,
                    if is_global {
                        None
                    } else {
                        Some(temp_dir.as_path())
                    },
                )?;
                // SAFETY of checked flag: set after the deletion check succeeds.
                checked = true;
                if !is_global
                    && (!resolution.deleted_skills.is_empty()
                        || !resolution.ambiguous_skills.is_empty())
                {
                    *printed_source_notice = true;
                }

                let commit = if !is_global || options.discover {
                    get_head_commit(temp_dir)?.filter(|c| !c.is_empty())
                } else {
                    None
                };
                let clone_context = CloneContext {
                    temp_dir: temp_dir.clone(),
                    first_entry: first_entry.clone(),
                    source: source.clone(),
                    discovered: discovered.clone(),
                    locations: discovered_locations.clone(),
                    resolution: resolution.clone(),
                    clone_source: clone_source.clone(),
                    commit: commit.clone(),
                };
                if handle_new_git_skills(
                    is_global,
                    options,
                    counts,
                    &on_disk,
                    &current_locks,
                    &mut resolver,
                    &clone_context,
                )? {
                    *printed_source_notice = true;
                }

                if !is_global {
                    let project_items: Vec<(String, LocalSkillLockEntry)> = group
                        .items
                        .iter()
                        .filter_map(|(name, entry)| match entry {
                            LockEntry::Project(local) => Some((name.clone(), local.clone())),
                            LockEntry::Global(_) => None,
                        })
                        .collect();
                    *up_to_date_count += apply_project_clone(
                        options,
                        counts,
                        &on_disk,
                        reporter,
                        &mut resolver,
                        &clone_context,
                        &project_items,
                    )?;
                    return Ok(());
                }

                let deleted_set: HashSet<&str> = resolution
                    .deleted_skills
                    .iter()
                    .map(|s| s.as_str())
                    .collect();
                let is_github_source = first_entry.source_type() == "github";
                let plugin_groups = if reporter.active {
                    None
                } else {
                    read_clone_plugin_groups(temp_dir, &discovered)
                };
                for (name, entry) in &group.items {
                    if deleted_set.contains(name.as_str()) {
                        continue;
                    }
                    let LockEntry::Global(global_entry) = entry else {
                        continue;
                    };
                    let Some(skill_path) = resolution.resolved_paths.get(name) else {
                        continue;
                    };
                    let uses_git_tree_hash = is_github_source
                        && (global_entry.skill_folder_hash.is_empty()
                            || is_commit_sha_str(&global_entry.skill_folder_hash));
                    let mut latest_hash: Option<String> = if uses_git_tree_hash {
                        get_git_tree_hash(temp_dir, skill_path)?
                    } else {
                        let folder = temp_dir.join(dirname_str(skill_path));
                        Some(compute_skill_folder_hash(&folder)?)
                    };
                    // Preserve a matching root tree lock, otherwise use the
                    // same commit SHA as Trees.
                    if uses_git_tree_hash
                        && skill_path.to_lowercase() == "skill.md"
                        && latest_hash.as_deref() != Some(global_entry.skill_folder_hash.as_str())
                    {
                        latest_hash = get_head_commit(temp_dir).ok().flatten().or(latest_hash);
                    }
                    compare_global_skill(
                        global_updates,
                        name,
                        global_entry,
                        skill_path,
                        latest_hash.as_deref(),
                        plugin_groups.as_ref(),
                        &on_disk,
                        reporter.active,
                    )?;
                }
                Ok(())
            };
            run(
                &mut counts,
                &mut up_to_date_count,
                &mut printed_source_notice,
                &mut global_updates,
            )
        };
        let _ = cleanup_temp_dir(temp_dir);
        if let Err(error) = &clone_result {
            if is_commit_policy_error(error) {
                let reason = format_error(error);
                for (item_name, _) in &group.items {
                    report_from_options(options, item_name, "failed", Some(&reason));
                }
                log_dim(&format!("✗ {source}: {reason}"));
                counts.fail += group.items.len();
                continue;
            }
            if error.code == "SKILLS_AUDIT_BLOCKED" {
                return Err(error.clone());
            }
        }
        if clone_result.is_err() {
            if is_global || !checked {
                for (item_name, _) in &group.items {
                    report_from_options(options, item_name, "failed", Some(&fail_reason));
                }
            }
            if is_global {
                counts.fail += group.items.len();
                println!("  {DIM}✗ Failed to check skills from {source}{RESET}");
            } else {
                log_dim(&format!(
                    "✗ Failed to check for deleted skills from {source}"
                ));
                if !checked {
                    counts.fail += group.items.len();
                }
            }
        }
    }

    if !is_global {
        if !reporter.active && !counts.updated_names.is_empty() {
            let names: Vec<String> = counts.updated_names.iter().cloned().collect();
            crate::agents::migration::cleanup_legacy_skill_dirs(
                &names,
                false,
                Some(&current_cwd()),
            )?;
        }
        if up_to_date_count > 0 {
            if printed_source_notice {
                println!();
            }
            let all_up_to_date = up_to_date_count == git_items.len() + download_items.len()
                && skipped.is_empty()
                && !well_known_result.changed
                && wk_fail_delta == 0;
            if all_up_to_date {
                log_text("✓ All project skills are up to date");
            } else {
                log_dim(&format!(
                    "{up_to_date_count} project skill(s) already up to date"
                ));
            }
        }
        print_legacy_project_skills(&legacy);
        print_skipped_skills(&skipped, is_global);
        return Ok(ScopeResult {
            success: counts.success,
            fail: counts.fail,
            count: selected.len(),
        });
    }

    if !git_items.is_empty() {
        print!("{CLEAR_LINE}");
        let _ = std::io::stdout().flush();
    }

    // Remote sources other than git: well-known indexes and direct downloads.
    let other_count = well_known_count + download_items.len();
    let other_changed =
        well_known_result.changed || download_result.up_to_date < download_items.len();
    let checked_count = git_items.len() + skipped.len() + other_count;

    if checked_count == 0 {
        if options.skills.is_empty() && options.source.is_none() {
            log_dim("No global skills to check.");
        }
        return Ok(ScopeResult {
            success: counts.success,
            fail: counts.fail,
            count: 0,
        });
    }

    if global_updates.is_empty() {
        if !other_changed && skipped.is_empty() && counts.fail == 0 {
            log_text("✓ All global skills are up to date");
        }
    } else if reporter.active {
        for update in &global_updates {
            let latest = Some(update.skill_folder_hash.clone())
                .filter(|hash| !update.missing && !hash.is_empty());
            reporter.report(
                &update.name,
                OutdatedInfo {
                    missing: update.missing,
                    latest_hash: latest,
                    ..Default::default()
                },
            );
        }
    } else {
        apply_global_updates(options, &mut counts, &mut resolver, global_updates)?;
    }

    if !reporter.active && !counts.updated_names.is_empty() {
        let names: Vec<String> = counts.updated_names.iter().cloned().collect();
        crate::agents::migration::cleanup_legacy_skill_dirs(&names, true, Some(&current_cwd()))?;
    }

    print_skipped_skills(&skipped, is_global);
    Ok(ScopeResult {
        success: counts.success,
        fail: counts.fail,
        count: checked_count,
    })
}

pub fn update_global_skills(options: &UpdateCheckOptions) -> Result<i32> {
    let mut reporter = Reporter::default();
    let result = update_scope_skills(true, options, &mut reporter)?;
    Ok(i32::try_from(result.count).unwrap_or(i32::MAX))
}

pub fn update_project_skills(options: &UpdateCheckOptions) -> Result<i32> {
    let mut reporter = Reporter::default();
    let result = update_scope_skills(false, options, &mut reporter)?;
    Ok(i32::try_from(result.count).unwrap_or(i32::MAX))
}

/// Selected project skills whose installed files no longer match their
/// computedHash, in lock order.
fn find_modified_project_skills(
    lock_skills: &HashMap<String, LocalSkillLockEntry>,
    options: &UpdateCheckOptions,
) -> Vec<String> {
    let cwd = current_cwd();
    let options = &with_locked_skill_names(options, lock_skills.keys());
    let entries: Vec<(&String, &LocalSkillLockEntry)> = lock_skills
        .iter()
        .filter(|(name, entry)| {
            matches_skill_filter(name, Some(&options.skills))
                && matches_update_source(
                    &local_entry_to_update_source(entry),
                    options.source.as_deref(),
                )
        })
        .collect();
    if entries.is_empty() {
        return Vec::new();
    }
    let installed_at: HashMap<String, PathBuf> = list_installed_skills(&ListInstalledOptions {
        global: false,
        cwd: Some(cwd.clone()),
        ..Default::default()
    })
    .into_iter()
    .map(|skill| {
        (
            sanitize_name(&skill.name),
            PathBuf::from(skill.canonical_path),
        )
    })
    .collect();
    let mut modified = Vec::new();
    for (name, entry) in &entries {
        let dir = installed_at
            .get(&sanitize_name(name))
            .cloned()
            .unwrap_or_else(|| get_installed_skill_dir(name, Some(&cwd)));
        if locked_skill_state_in_dir(entry, &dir) == "modified" {
            modified.push((*name).clone());
        }
    }
    let order = lock_key_order(false);
    modified.sort_by_key(|name| order.iter().position(|key| key == name));
    modified
}

fn print_modified_skills(names: &[String]) {
    for name in names {
        log_text(&format!("✎ {} has local changes", sanitize_metadata(name)));
    }
}

/// Print each locally modified project skill and return how many there are.
/// An unreadable lock reports none.
fn report_modified_project_skills(options: &UpdateCheckOptions) -> usize {
    let Ok(lock) = read_local_lock(Some(&current_cwd()), false) else {
        return 0;
    };
    let modified = find_modified_project_skills(&lock.skills.into_iter().collect(), options);
    print_modified_skills(&modified);
    modified.len()
}

struct JsonOutputGuard {
    prev_json_mode: bool,
}

impl JsonOutputGuard {
    fn new() -> Self {
        JSON_STDOUT_REDIRECTED.store(true, Ordering::SeqCst);
        let prev_json_mode = crate::skills::targets::is_json_mode();
        crate::skills::targets::set_json_mode(true);
        Self { prev_json_mode }
    }
}

impl Drop for JsonOutputGuard {
    fn drop(&mut self) {
        JSON_STDOUT_REDIRECTED.store(false, Ordering::SeqCst);
        crate::skills::targets::set_json_mode(self.prev_json_mode);
    }
}

/// `update --json` / `check --json`: run without prompts and print one entry per
/// selected skill on stdout (all other output routed to stderr while running).
fn run_update_json(options: &UpdateCheckOptions, check_mode: bool) -> Result<i32> {
    let mut entries: Vec<serde_json::Value> = Vec::new();
    let exit_code = {
        let _guard = JsonOutputGuard::new();
        run_update_json_inner(options, check_mode, &mut entries).unwrap_or_else(|error| {
            entries.push(serde_json::json!({
                "status": "failed",
                "error": error.message,
                "code": error.code,
            }));
            eprintln!("Error: {}", format_error(&error));
            1
        })
    };
    std::println!(
        "{}",
        serde_json::to_string_pretty(&entries).unwrap_or_default()
    );
    Ok(exit_code)
}

fn run_update_json_inner(
    options: &UpdateCheckOptions,
    check_mode: bool,
    entries: &mut Vec<serde_json::Value>,
) -> Result<i32> {
    if !check_mode && !options.yes {
        eprintln!("The --json flag requires --yes to run non-interactively.");
        entries.push(serde_json::json!({
            "status": "failed",
            "error": "The --json flag requires --yes to run non-interactively.",
        }));
        return Ok(1);
    }

    let mut options = options.clone();
    if check_mode {
        options.discover = false;
        options.prune = false;
        options.yes = true;
    }
    let mut failed = false;
    let scopes: Vec<bool> = match resolve_update_scope(&options) {
        UpdateScope::All => vec![true, false],
        UpdateScope::Global => vec![true],
        UpdateScope::Project => vec![false],
    };
    for is_global in scopes {
        let initial_locks = read_scope_lock(is_global)?;
        let selected = select_scope_skills(
            is_global,
            &initial_locks,
            &with_locked_skill_names(&options, initial_locks.keys()),
        );
        let collector = Arc::new(ReportCollector::default());
        let mut scope_options = options.clone();
        scope_options.report_result = Some(collector.clone());
        let mut reporter = Reporter {
            active: check_mode,
            json: check_mode.then(|| collector.clone()),
            ..Default::default()
        };
        failed |= update_scope_skills(is_global, &scope_options, &mut reporter)?.fail > 0;

        let modified: Vec<String> = if check_mode && !is_global {
            let project_locks: HashMap<String, LocalSkillLockEntry> = initial_locks
                .iter()
                .filter_map(|(name, entry)| match entry {
                    LockEntry::Project(local) => Some((name.clone(), local.clone())),
                    LockEntry::Global(_) => None,
                })
                .collect();
            find_modified_project_skills(&project_locks, &options)
        } else {
            Vec::new()
        };
        print_modified_skills(&modified);

        let locks = if check_mode {
            initial_locks
        } else {
            read_scope_lock(is_global)?
        };
        let reported = collector.entries_in_order();
        let mut names: Vec<&String> = selected.iter().map(|(name, _)| name).collect();
        // Skills installed by --discover and locally modified skills from other
        // sources are not part of the selection.
        for item in &reported {
            if item.status != "skipped" && !names.contains(&&item.name) {
                names.push(&item.name);
            }
        }
        for name in &modified {
            if !names.contains(&name) && !reported.iter().any(|item| item.name == *name) {
                names.push(name);
            }
        }

        for name in names {
            let outcome = reported.iter().find(|item| item.name == *name);
            let is_modified = modified.contains(name);
            let status = match outcome {
                Some(item) => item.status.as_str(),
                None if is_modified => "modified",
                None => "up_to_date",
            };
            let detail = outcome.and_then(|item| item.detail.as_deref());
            if check_mode && (is_modified || !matches!(status, "up_to_date" | "skipped")) {
                failed = true;
            }
            let source = match selected.iter().find(|(key, _)| key == name) {
                Some((_, entry)) => sanitize_json_source(entry.source()),
                None => outcome
                    .and_then(|item| item.source.as_deref())
                    .or_else(|| locks.get(name).map(|entry| entry.source()))
                    .filter(|source| !source.is_empty())
                    .and_then(sanitize_json_source),
            };
            let hash = locks
                .get(name)
                .filter(|_| !matches!(status, "failed" | "skipped"))
                .map(|entry| entry.scope_hash())
                .filter(|hash| !hash.is_empty());
            let mut obj = serde_json::json!({
                "name": name,
                "scope": if is_global { "global" } else { "project" },
                "source": source,
                "status": status,
                "hash": hash,
            });
            if let Some(latest) = outcome.and_then(|item| item.latest_hash.as_deref()) {
                obj["latestHash"] = latest.into();
            }
            if let Some(url) = outcome.and_then(|item| item.compare_url.as_deref()) {
                obj["compareUrl"] = url.into();
            }
            if is_modified {
                obj["modified"] = true.into();
            }
            if status == "failed" {
                obj["error"] = detail
                    .unwrap_or(if check_mode {
                        "Check failed"
                    } else {
                        "Update failed"
                    })
                    .into();
            }
            if status == "skipped" {
                let pruned =
                    !check_mode && detail == Some("Deleted upstream") && !locks.contains_key(name);
                obj["reason"] = if pruned {
                    "Deleted upstream; removed by --prune"
                } else {
                    detail.unwrap_or_default()
                }
                .into();
            }
            entries.push(obj);
        }
    }

    Ok(i32::from(failed))
}

pub fn run_update(args: &[String], mode: &str) -> Result<i32> {
    if !crate::ui::prompts::is_in_clack_flow() {
        return crate::ui::prompts::with_clack_warnings(|| run_update(args, mode));
    }
    let mut options = parse_update_options(args)?;
    let check_mode = mode == "check";
    if options.json {
        return run_update_json(&options, check_mode);
    }
    let mut reporter = Reporter::default();
    if check_mode {
        // Check is read-only, including when an update-only option was supplied.
        options.discover = false;
        options.prune = false;
        // Never prompt: pick the scope automatically and only report upstream deletions.
        options.yes = true;
        reporter.active = true;
    }

    let scope = resolve_update_scope(&options);
    if !options.skills.is_empty() && mode == "update" {
        log_text(&format!("Updating {}…", options.skills.join(", ")));
    } else {
        log_text("Checking for skill updates…");
    }
    println!();

    let mut total_success = 0usize;
    let mut total_fail = 0usize;
    let mut total_found = 0usize;
    let mut modified_count = 0usize;
    let show_scope_headers = scope == UpdateScope::All && options.skills.is_empty();

    if scope == UpdateScope::Global || scope == UpdateScope::All {
        if show_scope_headers {
            println!("{BOLD}Global Skills{RESET}");
        }
        let result = update_scope_skills(true, &options, &mut reporter)?;
        total_success += result.success;
        total_fail += result.fail;
        total_found += result.count;
        if show_scope_headers {
            println!();
        }
    }

    if scope == UpdateScope::Project || scope == UpdateScope::All {
        if show_scope_headers {
            println!("{BOLD}Project Skills{RESET}");
        }
        let result = update_scope_skills(false, &options, &mut reporter)?;
        total_success += result.success;
        total_fail += result.fail;
        total_found += result.count;
        if check_mode {
            modified_count = report_modified_project_skills(&options);
        }
    }

    if options.source.is_some() && total_found == 0 && modified_count == 0 {
        log_dim("No installed skills found for the requested source.");
    } else if options.source.is_none() && !options.skills.is_empty() && total_found == 0 {
        log_dim(&format!(
            "No installed skills found matching: {}",
            options.skills.join(", ")
        ));
        // Skill names never contain a slash, so this looks like a source.
        if let Some(source) = options.skills.iter().find(|name| name.contains('/')) {
            println!(
                "{DIM}To filter by source, run{RESET} {TEXT}skills {mode} --source {source}{RESET}"
            );
        }
    }

    let mut exit_code = 0;
    println!();
    if total_success > 0 {
        log_text(&format!("✓ Updated {total_success} skill(s)"));
    }
    if total_fail > 0 {
        // Live upstream 1.11: `Failed to ${mode} …` ("check" in check mode).
        log_dim(&format!(
            "Failed to {} {total_fail} skill(s)",
            if check_mode { "check" } else { "update" }
        ));
        exit_code = 1;
    }
    if reporter.count > 0 {
        let command = if options.source.is_some() {
            format!("{BOLD}skills update{RESET}{TEXT} with the same filters")
        } else {
            format!("{BOLD}skills update{RESET}{TEXT}")
        };
        println!(
            "{TEXT}{} skill(s) can be updated; run {command} to install{RESET}",
            reporter.count
        );
        exit_code = 1;
    }
    if modified_count > 0 {
        let hint = if options.source.is_some() {
            ""
        } else {
            &format!("; run {BOLD}skills install --force{RESET}{TEXT} to restore them")
        };
        println!("{TEXT}{modified_count} skill(s) differ from skills-lock.json{hint}{RESET}");
        exit_code = 1;
    }

    println!();
    Ok(exit_code)
}
