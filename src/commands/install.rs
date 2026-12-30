use crate::agents::definitions::{
    agent_display_name, detect_installed_agents, get_agent_ids, get_universal_agents,
    is_universal_agent,
};
use crate::agents::installer::{
    get_canonical_path, get_install_path, install_skill_for_agent, resolve_parent_symlinks,
    InstallOptions,
};
use crate::config::loader::{get_raw_config_value, load_config_layers, InternalLoadConfigOptions};
use crate::diagnostics::{format_error, Diagnostic, Result};
use crate::lock::local::{
    add_skills_to_local_lock, get_locked_skill_state, read_local_lock, LocalSkillLockEntry,
};
use crate::skills::pipeline::{
    build_project_lock_entries, check_frozen_selection, clear_placement_side_channels,
    fetch_sources, get_skill_source_path, install_fetched_select, keep_locked_scope,
    project_placement, release_source, rename_skill, set_create_missing_roots, FetchedSource,
    ResolvedSkills, SourceRequest,
};
use crate::skills::relocation::{
    normalize_skill_path, resolve_skill_locations, DiscoveredSkillLocation, LockSkillLocation,
};
use crate::skills::sanitize::sanitize_metadata;
use crate::sources::parser::{parse_source, ParseSourceOptions};
use crate::types::{
    agent_allowed, agents_cfg, AgentType, InstallMode, ParsedSource, Skill, SkillsConfig,
    SourceKind,
};
use crate::ui::color::PC;
use crate::ui::format::format_list;
use crate::ui::prompts::{
    clack_log_error, clack_log_info, clack_log_message, clack_log_success, clack_log_warn,
};
use crate::utils::args::{value_bool, value_list, verify_cli_args, ParseCliArgsOptions};
use std::collections::{BTreeMap, HashMap};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstallFromLockOptions {
    pub agent: Option<Vec<String>>,
    pub copy: bool,
    pub dry_run: bool,
    pub frozen_lockfile: bool,
    pub force: bool,
    pub no_config: bool,
}

fn format_skill_names(names: &[String]) -> String {
    names
        .iter()
        .map(|n| PC.cyan(&sanitize_metadata(n)))
        .collect::<Vec<_>>()
        .join(", ")
}

fn format_skill_count(count: usize) -> String {
    format!(
        "{} skill{}",
        PC.cyan(&count.to_string()),
        if count == 1 { "" } else { "s" }
    )
}

pub fn resolve_restore_agents(
    requested: Option<&[String]>,
    cwd: &Path,
    agents_config: Option<&SkillsConfig>,
) -> Result<Vec<AgentType>> {
    let valid = get_agent_ids();
    let cfg = agents_config.map(agents_cfg);
    let filter_allowed = |list: &[AgentType]| -> Vec<AgentType> {
        match &cfg {
            Some(c) => list
                .iter()
                .copied()
                .filter(|a| agent_allowed(a, c))
                .collect(),
            None => list.to_vec(),
        }
    };

    if requested
        .map(|r| r.iter().any(|a| a == "*"))
        .unwrap_or(false)
    {
        return Ok(filter_allowed(&valid));
    }

    let chosen: Vec<AgentType>;
    if let Some(req) = requested.filter(|r| !r.is_empty()) {
        let invalid: Vec<String> = req
            .iter()
            .filter(|a| AgentType::from_str_id(a).is_none())
            .cloned()
            .collect();
        if !invalid.is_empty() {
            let valid_strs: Vec<String> = valid.iter().map(|a| a.as_str().to_string()).collect();
            let mut message = format!("Invalid agents: {}", invalid.join(", "));
            message.push_str(&format!(
                "\n╰▶ fix: Valid agents: {}",
                valid_strs.join(", ")
            ));
            return Err(Diagnostic::new("SKILLS_INVALID_AGENTS", message));
        }
        if let Some(c) = &cfg {
            let disallowed: Vec<String> = req
                .iter()
                .filter(|a| {
                    AgentType::from_str_id(a)
                        .map(|t| !agent_allowed(&t, c))
                        .unwrap_or(false)
                })
                .cloned()
                .collect();
            if !disallowed.is_empty() {
                return Err(Diagnostic::new(
                    "SKILLS_AGENT_NOT_ALLOWED",
                    format!("Not allowed by config.agents: {}", disallowed.join(", ")),
                ));
            }
        }
        chosen = req
            .iter()
            .filter_map(|a| AgentType::from_str_id(a))
            .collect();
    } else if let Some(c) = &cfg {
        if !c.default.is_empty() {
            let defaults: Vec<AgentType> = c
                .default
                .iter()
                .filter_map(|a| AgentType::from_str_id(a))
                .collect();
            chosen = filter_allowed(&defaults);
        } else {
            chosen = resolve_detected(cwd, &filter_allowed);
        }
    } else {
        chosen = resolve_detected(cwd, &filter_allowed);
    }

    let universal = filter_allowed(&get_universal_agents());
    let mut out: Vec<AgentType> = Vec::new();
    for agent in chosen.into_iter().chain(universal) {
        if !out.contains(&agent) {
            out.push(agent);
        }
    }
    Ok(out)
}

fn resolve_detected(
    cwd: &Path,
    filter_allowed: &dyn Fn(&[AgentType]) -> Vec<AgentType>,
) -> Vec<AgentType> {
    let last_selected = crate::lock::global::get_last_selected_agents()
        .ok()
        .flatten()
        .map(|list| {
            list.iter()
                .filter_map(|a| AgentType::from_str_id(a))
                .collect::<Vec<AgentType>>()
        })
        .filter(|v| !v.is_empty());
    let candidates = match last_selected {
        Some(v) => v,
        None => detect_installed_agents(Some(cwd)).unwrap_or_default(),
    };
    filter_allowed(&candidates)
}

fn report_restore_failure(
    group: &SourceGroup,
    install_target: &FetchedSource,
    failed_skills: &mut Vec<String>,
    message: &str,
) {
    clack_log_error(&format!(
        "Failed to restore {} from {}: {}",
        format_skill_names(&group.skills),
        PC.cyan(&sanitize_metadata(&group.source)),
        message
    ));
    failed_skills.extend(group.skills.iter().cloned());
    release_source(install_target);
}

pub fn parse_install_options(args: &[String]) -> Result<InstallFromLockOptions> {
    let specs = crate::commands::specs::install_specs();
    let parsed = verify_cli_args(args, &specs, &ParseCliArgsOptions::default())?;
    let values = &parsed.values;
    let mut frozen_lockfile = false;
    if value_bool(values, "frozen-lockfile") {
        frozen_lockfile = true;
    }
    if value_bool(values, "no-frozen-lockfile") {
        frozen_lockfile = false;
    }
    Ok(InstallFromLockOptions {
        agent: value_list(values, "agent"),
        copy: value_bool(values, "copy"),
        dry_run: value_bool(values, "dry-run"),
        frozen_lockfile,
        force: value_bool(values, "force"),
        no_config: value_bool(values, "no-config"),
    })
}

fn frozen_from_args(args: &[String]) -> bool {
    let mut last: Option<bool> = None;
    for arg in args {
        if arg == "--frozen-lockfile" {
            last = Some(true);
        } else if arg == "--no-frozen-lockfile" {
            last = Some(false);
        }
    }
    last.unwrap_or_else(crate::utils::ci::is_ci)
}

#[derive(Debug, Clone)]
struct SourceGroup {
    key: String,
    source: String,
    locked_ref: Option<Option<String>>,
    copy: bool,
    download: bool,
    well_known: bool,
    subagents: Option<Vec<String>>,
    skills: Vec<String>,
    entries: Vec<(String, LocalSkillLockEntry)>,
}

#[derive(Debug, Default)]
struct SkillResolution {
    missing: Vec<String>,
    ambiguous: Vec<String>,
    relocated: Vec<(String, String, String)>,
}

/// Locked SKILL.md paths to read directly instead of walking the repository.
/// Only usable when every entry in the group records its `skillPath`.
fn locked_skill_paths(group: &SourceGroup) -> Option<Vec<String>> {
    if group.well_known {
        return None;
    }
    let mut paths: Vec<String> = Vec::new();
    for (_, entry) in &group.entries {
        let path = entry.skill_path.as_ref()?;
        if path.is_empty() {
            return None;
        }
        if !paths.contains(path) {
            paths.push(path.clone());
        }
    }
    if paths.is_empty() {
        None
    } else {
        Some(paths)
    }
}

/// Select the locked skills a source should install. Exact locked paths win;
/// moved skills relocate by unique source name; missing or ambiguous entries
/// are reported without aborting sibling skills in the same group.
fn select_locked_skills(
    found: &[Skill],
    resolved: &crate::skills::pipeline::ResolvedSkills,
    entries: &[(String, LocalSkillLockEntry)],
) -> (Vec<Skill>, SkillResolution) {
    let mut path_to_skill: HashMap<String, Skill> = HashMap::new();
    let mut discovered: Vec<DiscoveredSkillLocation> = Vec::new();
    for skill in found {
        let Some(skill_path) = get_skill_source_path(resolved, skill) else {
            continue;
        };
        let normalized = normalize_skill_path(&skill_path);
        path_to_skill.insert(normalized.clone(), skill.clone());
        discovered.push(DiscoveredSkillLocation {
            name: skill.name.clone(),
            skill_path: normalized,
        });
    }

    let entry_keys: Vec<String> = entries.iter().map(|(name, _)| name.clone()).collect();
    let lock_locations: HashMap<String, LockSkillLocation> = entries
        .iter()
        .map(|(name, entry)| {
            (
                name.clone(),
                LockSkillLocation {
                    skill_path: entry.skill_path.clone(),
                    skill_name: entry.skill_name.clone(),
                },
            )
        })
        .collect();
    let locations = resolve_skill_locations(&entry_keys, &lock_locations, &discovered);

    let mut selected: Vec<Skill> = Vec::new();
    let mut missing = locations.deleted_skills.clone();
    let mut ambiguous = locations.ambiguous_skills.clone();
    let mut relocated: Vec<(String, String, String)> = Vec::new();

    // Bind every selected skill to its lock key so upstream frontmatter cannot
    // retarget another installed skill (and case-only renames stay preserved).
    for (lock_key, skill_path) in &locations.resolved_paths {
        let Some((_, entry)) = entries.iter().find(|(name, _)| name == lock_key) else {
            continue;
        };
        let Some(skill) = path_to_skill.get(&normalize_skill_path(skill_path)) else {
            missing.push(lock_key.clone());
            continue;
        };
        let skill = rename_skill(skill, lock_key);
        keep_locked_scope(resolved, &skill, Some(entry));
        selected.push(skill);
        if let Some(entry_path) = &entry.skill_path {
            if normalize_skill_path(entry_path) != normalize_skill_path(skill_path) {
                relocated.push((lock_key.clone(), entry_path.clone(), skill_path.clone()));
            }
        }
    }

    // Entries without a recorded skillPath (local, well-known, older locks)
    // match by name.
    for (lock_key, entry) in entries {
        if entry.skill_path.is_some() {
            continue;
        }
        let source_name = entry.skill_name.clone().unwrap_or_else(|| lock_key.clone());
        let matches = crate::skills::discovery::filter_skills(found, &[source_name]);
        if matches.is_empty() {
            missing.push(lock_key.clone());
        } else if matches.len() > 1 {
            ambiguous.push(lock_key.clone());
        } else {
            selected.push(rename_skill(&matches[0], lock_key));
        }
    }

    (
        selected,
        SkillResolution {
            missing,
            ambiguous,
            relocated,
        },
    )
}

/// Whether `install_path` is a link to the shared copy, rather than the shared
/// copy itself reached through a linked agent directory.
fn links_to_shared_copy(install_path: &Path, shared_path: &Path) -> bool {
    let is_link = std::fs::symlink_metadata(install_path)
        .map(|m| m.file_type().is_symlink())
        .unwrap_or(false);
    if !is_link || resolve_parent_symlinks(install_path) == resolve_parent_symlinks(shared_path) {
        return false;
    }
    match (
        std::fs::canonicalize(install_path),
        std::fs::canonicalize(shared_path),
    ) {
        (Ok(install_target), Ok(shared_target)) => install_target == shared_target,
        _ => false,
    }
}

/// Add missing agent symlinks/copies for already-installed skills.
fn link_installed_skills(
    skill_names: &[String],
    lock_skills: &HashMap<String, LocalSkillLockEntry>,
    target_agents: &[AgentType],
    cwd: &Path,
    override_mode: Option<InstallMode>,
) -> bool {
    let mut any_failed = false;
    for name in skill_names {
        let canonical = get_canonical_path(
            name,
            &InstallOptions {
                cwd: Some(cwd.to_path_buf()),
                ..Default::default()
            },
        );
        let locked_copy = lock_skills
            .get(name.as_str())
            .and_then(|e| e.install_mode.as_deref())
            == Some("copy");
        let mode = override_mode.unwrap_or(if locked_copy {
            InstallMode::Copy
        } else {
            InstallMode::Symlink
        });
        let subagents = lock_skills
            .get(name.as_str())
            .and_then(|e| e.subagents.clone());
        let placement =
            crate::skills::pipeline::project_placement(target_agents, mode, subagents.as_deref());
        for target in &placement.targets {
            let agent = target.agent;
            let install_path = get_install_path(
                name,
                agent,
                &InstallOptions {
                    cwd: Some(cwd.to_path_buf()),
                    subagent: target.subagent.clone(),
                    ..Default::default()
                },
            );
            if install_path.exists()
                && !(mode == InstallMode::Copy && links_to_shared_copy(&install_path, &canonical))
            {
                continue;
            }
            let skill = Skill {
                name: name.clone(),
                description: String::new(),
                path: canonical.to_string_lossy().into_owned(),
                ..Default::default()
            };
            let result = install_skill_for_agent(
                &skill,
                agent,
                &InstallOptions {
                    cwd: Some(cwd.to_path_buf()),
                    subagent: target.subagent.clone(),
                    mode: Some(mode),
                    create_missing_agent_root: true,
                    ..Default::default()
                },
            );
            if let Err(e) = result {
                clack_log_error(&format!(
                    "Failed to link {} to {}: {}",
                    PC.cyan(&sanitize_metadata(name)),
                    agent_display_name(agent),
                    e.message
                ));
                any_failed = true;
            }
        }
    }
    any_failed
}

pub fn run_install_from_lock(args: &[String]) -> Result<i32> {
    if !crate::ui::prompts::is_in_clack_flow() {
        return crate::ui::prompts::with_clack_warnings(|| run_install_from_lock(args));
    }
    let options = parse_install_options(args)?;
    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());
    let frozen = frozen_from_args(args);
    let dry_run = options.dry_run;
    let force = options.force;

    let config: Option<SkillsConfig> = if options.no_config {
        None
    } else {
        let loaded = crate::diagnostics::with_warnings(|| {
            load_config_layers(&InternalLoadConfigOptions {
                cwd: Some(cwd.clone()),
                ..Default::default()
            })
        });
        loaded.ok().map(|l| l.config)
    };
    // --copy > config.mode > each entry's locked installMode.
    let override_mode = if options.copy {
        Some(InstallMode::Copy)
    } else {
        let config_mode = config
            .as_ref()
            .and_then(|c| get_raw_config_value(c, "mode"));
        match config_mode.as_ref().and_then(|v| v.as_str()) {
            Some("copy") => Some(InstallMode::Copy),
            Some("symlink") => Some(InstallMode::Symlink),
            _ => None,
        }
    };

    let lock = read_local_lock(Some(&cwd), !frozen && !dry_run)?;
    let mut skill_entries: Vec<(String, LocalSkillLockEntry)> = lock
        .skills
        .iter()
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    skill_entries.sort_by(|a, b| a.0.cmp(&b.0));

    if skill_entries.is_empty() {
        if frozen {
            clack_log_error(
                "Cannot install with --frozen-lockfile because skills-lock.json is absent or has no skills",
            );
            return Ok(1);
        }
        clack_log_warn("No project skills found in skills-lock.json");
        clack_log_info(&format!(
            "Add project-level skills with {} (without {})",
            PC.cyan("skills add <package>"),
            PC.cyan("-g")
        ));
        return Ok(0);
    }

    let target_agents =
        match resolve_restore_agents(options.agent.as_deref(), &cwd, config.as_ref()) {
            Ok(agents) => agents,
            Err(error) => {
                clack_log_error(&format_error(&error));
                return Ok(1);
            }
        };
    let linked_agents: Vec<AgentType> = target_agents
        .iter()
        .copied()
        .filter(|a| !is_universal_agent(*a))
        .collect();

    let mut node_module_skills: Vec<String> = Vec::new();
    let mut locked_dependencies: BTreeMap<String, String> = BTreeMap::new();
    let mut already_installed: Vec<String> = Vec::new();
    let mut modified_skills: Vec<String> = Vec::new();
    let mut failed_skills: Vec<String> = Vec::new();
    let mut groups: Vec<SourceGroup> = Vec::new();

    for (skill_name, entry) in &skill_entries {
        if entry.source_type == "node_modules" {
            node_module_skills.push(skill_name.clone());
            if entry.via.is_none() {
                locked_dependencies.insert(skill_name.clone(), entry.source.clone());
            }
            continue;
        }
        if !force {
            let state = get_locked_skill_state(skill_name, entry, Some(&cwd))?;
            if state == "tracked" {
                already_installed.push(skill_name.clone());
                continue;
            }
            if state == "modified" {
                modified_skills.push(skill_name.clone());
            }
        }

        let download = entry.source_type == "download";
        let well_known = entry.source_type == "well-known";
        let copy = match override_mode {
            Some(mode) => mode == InstallMode::Copy,
            None => entry.install_mode.as_deref() == Some("copy"),
        };
        let pinned = !download && entry.commit.is_some();
        // Group Git sources by repository at their locked commit/ref.
        let install_source: Option<String> = if download {
            entry.source_url.clone().filter(|s| !s.is_empty())
        } else {
            crate::sources::update_source::build_local_clone_source(
                &crate::sources::update_source::LocalUpdateSourceEntry {
                    source: entry.source.clone(),
                    source_url: entry.source_url.clone(),
                    source_type: if entry.source_type.is_empty() {
                        None
                    } else {
                        Some(entry.source_type.clone())
                    },
                    r#ref: entry.r#ref.clone(),
                    skill_path: entry.skill_path.clone(),
                    skill_name: entry.skill_name.clone(),
                },
            )
            .map(|clone_source| {
                crate::sources::update_source::format_source_input(
                    &clone_source,
                    entry.commit.as_deref().or(entry.r#ref.as_deref()),
                )
            })
        };

        let Some(install_source) = install_source.filter(|s| !s.is_empty()) else {
            let diag = Diagnostic::new(
                "SKILLS_LOCK_MISSING_SOURCE_URL",
                format!(
                    "Cannot restore {}: skills-lock.json is missing sourceUrl for this generic Git source",
                    PC.cyan(&sanitize_metadata(skill_name))
                ),
            );
            clack_log_error(&format_error(&diag));
            failed_skills.push(skill_name.clone());
            continue;
        };

        let group_key = format!(
            "{:?}",
            (
                copy,
                entry.source_type.clone(),
                install_source.clone(),
                if pinned { entry.r#ref.clone() } else { None },
                entry.subagents.clone(),
            )
        );
        let group_index = match groups.iter().position(|g| g.key == group_key) {
            Some(i) => i,
            None => {
                groups.push(SourceGroup {
                    key: group_key,
                    source: install_source,
                    locked_ref: if pinned {
                        Some(entry.r#ref.clone())
                    } else {
                        None
                    },
                    copy,
                    download,
                    well_known,
                    subagents: entry.subagents.clone(),
                    skills: Vec::new(),
                    entries: Vec::new(),
                });
                groups.len() - 1
            }
        };
        groups[group_index].skills.push(skill_name.clone());
        groups[group_index]
            .entries
            .push((skill_name.clone(), entry.clone()));
    }

    let mut exit_code = 0;
    if !already_installed.is_empty() {
        clack_log_info(&format!(
            "{} already installed {}",
            format_skill_count(already_installed.len()),
            PC.dim("(use --force to reinstall)")
        ));
    }
    if !modified_skills.is_empty() {
        let verb = if modified_skills.len() == 1 {
            "does"
        } else {
            "do"
        };
        let action = if dry_run {
            "would restore"
        } else {
            "restoring"
        };
        clack_log_warn(&format!(
            "{} {} not match skills-lock.json; {} the locked version",
            format_skill_names(&modified_skills),
            verb,
            action
        ));
    }
    let remote_count = skill_entries.len() - node_module_skills.len() - already_installed.len();
    if remote_count > 0 {
        clack_log_info(&format!(
            "{} {} from skills-lock.json into {}",
            if dry_run {
                "Would restore"
            } else {
                "Restoring"
            },
            format_skill_count(remote_count),
            PC.dim(".agents/skills/")
        ));
    }
    if !linked_agents.is_empty() && (remote_count > 0 || !already_installed.is_empty()) {
        let agent_names: Vec<String> = linked_agents
            .iter()
            .map(|a| agent_display_name(*a))
            .collect();
        let (planned, active) = if override_mode == Some(InstallMode::Copy) {
            ("Would copy", "Copying")
        } else {
            ("Would link", "Linking")
        };
        clack_log_info(&format!(
            "{} to {}",
            if dry_run { planned } else { active },
            format_list(&agent_names, 5)
        ));
    }

    if dry_run {
        for group in &groups {
            clack_log_message(&format!(
                "{} {}",
                format_skill_names(&group.skills),
                PC.dim(&format!(
                    "from {}{}",
                    sanitize_metadata(&group.source),
                    if group.copy { " (copy)" } else { "" }
                ))
            ));
        }
        groups.clear();
    } else if link_installed_skills(
        &already_installed,
        &lock.skills,
        &linked_agents,
        &cwd,
        override_mode,
    ) {
        exit_code = 1;
    }

    // Build pipeline requests.
    let mut requests: Vec<SourceRequest> = Vec::new();
    for group in &groups {
        let parsed: ParsedSource = if group.download {
            ParsedSource {
                kind: SourceKind::Download,
                url: group.source.clone(),
                ..Default::default()
            }
        } else {
            parse_source(
                &group.source,
                &ParseSourceOptions {
                    github_host: None,
                    cwd: Some(cwd.to_string_lossy().into_owned()),
                },
            )?
        };
        let skills: Vec<String> = group
            .entries
            .iter()
            .map(|(name, entry)| entry.skill_name.clone().unwrap_or_else(|| name.clone()))
            .collect();
        let skill_paths = locked_skill_paths(group);
        requests.push(SourceRequest {
            parsed,
            skills,
            full_depth: group.download && skill_paths.is_none(),
            include_internal: true,
            include_duplicate_names: false,
            max_index_bytes: None,
            skill_paths,
        });
    }

    let fetched = fetch_sources(&requests);
    let mut restored_count = 0usize;
    let mut pending_lock_updates: Vec<(String, LocalSkillLockEntry)> = Vec::new();

    for (index, group) in groups.iter().enumerate() {
        let Some(fetched_source) = fetched.get(index) else {
            clack_log_error(&format!(
                "Failed to restore {} from {}: source could not be fetched",
                format_skill_names(&group.skills),
                PC.cyan(&sanitize_metadata(&group.source))
            ));
            failed_skills.extend(group.skills.iter().cloned());
            continue;
        };
        let mut install_target = fetched_source.clone();
        if let Some(locked_ref) = &group.locked_ref {
            install_target.parsed.r#ref = locked_ref.clone();
        }
        let mode = if group.copy {
            InstallMode::Copy
        } else {
            InstallMode::Symlink
        };
        let placement = project_placement(&target_agents, mode, group.subagents.as_deref());
        let roots: std::collections::HashSet<AgentType> =
            placement.targets.iter().map(|t| t.agent).collect();
        set_create_missing_roots(roots);
        // Selection binds locked paths to their lock keys; under
        // --frozen-lockfile, refuse changed content before writing it.
        let frozen_error: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
        let frozen_error_ref = &frozen_error;
        let resolution_cell: std::cell::RefCell<SkillResolution> =
            std::cell::RefCell::new(SkillResolution::default());
        let resolution_ref = &resolution_cell;
        let lock_ref = &lock;
        let group_entries = group.entries.clone();
        let first_agent = placement.targets.first().map(|t| t.agent);
        let select = move |found_skills: &[Skill], resolved: &ResolvedSkills| -> Vec<Skill> {
            let (selected, resolution) =
                select_locked_skills(found_skills, resolved, &group_entries);
            *resolution_ref.borrow_mut() = resolution;
            if frozen {
                if let Err(error) =
                    check_frozen_selection(&selected, resolved, lock_ref, first_agent)
                {
                    *frozen_error_ref.borrow_mut() = Some(error.message);
                    return Vec::new();
                }
            }
            selected
        };
        let outcome = install_fetched_select(&install_target, &[], &placement, Some(&select));
        clear_placement_side_channels();
        if let Some(message) = frozen_error.borrow_mut().take() {
            report_restore_failure(group, &install_target, &mut failed_skills, &message);
            continue;
        }
        let mut outcome = match outcome {
            Ok(o) => o,
            Err(e) => {
                report_restore_failure(group, &install_target, &mut failed_skills, &e.message);
                continue;
            }
        };
        if let Some(error) = &outcome.error {
            report_restore_failure(group, &install_target, &mut failed_skills, error);
            continue;
        }
        // A restore limited to another agent must not erase the locked subagent targets.
        if let Some(subagents) = &group.subagents {
            if !subagents.is_empty() {
                for item in &mut outcome.installed {
                    item.subagents = subagents.clone();
                }
            }
        }
        if !frozen && !outcome.installed.is_empty() {
            let mut updates = build_project_lock_entries(
                &install_target,
                &outcome.installed,
                Some(&|name: &str| lock.skills.get(name).and_then(|e| e.via.clone())),
                None,
                Some(&cwd),
            );
            // Overrides apply to this run only; the lock keeps its own mode.
            for (name, entry) in &mut updates {
                entry.install_mode = lock.skills.get(name).and_then(|e| e.install_mode.clone());
            }
            pending_lock_updates.extend(updates);
        }
        release_source(&install_target);

        let resolution = resolution_cell.take();
        for (name, _from, to) in &resolution.relocated {
            clack_log_info(&format!("{} moved to {}", PC.cyan(name), PC.dim(to)));
        }

        let installed_names: Vec<String> = outcome
            .installed
            .iter()
            .map(|i| i.skill.name.clone())
            .collect();
        restored_count += installed_names.len();
        if !installed_names.is_empty() {
            clack_log_success(&format!(
                "Restored {}",
                format_skill_names(&installed_names)
            ));
        }
        if !resolution.missing.is_empty() {
            clack_log_error(&format!(
                "{} not found in {}",
                format_skill_names(&resolution.missing),
                PC.cyan(&sanitize_metadata(&group.source))
            ));
            failed_skills.extend(resolution.missing.iter().cloned());
        }
        for name in &resolution.ambiguous {
            clack_log_error(&format!(
                "Cannot restore {} from {}: more than one skill in the source has that name",
                PC.cyan(name),
                PC.cyan(&sanitize_metadata(&group.source))
            ));
            failed_skills.push(name.clone());
        }
        for failure in &outcome.failed {
            clack_log_error(failure);
        }
        if !outcome.failed.is_empty() {
            exit_code = 1;
        }
    }

    // One lock write for the whole restore; a frozen lock is never touched.
    if !frozen && !dry_run && !pending_lock_updates.is_empty() {
        if let Err(error) = add_skills_to_local_lock(&pending_lock_updates, Some(&cwd)) {
            clack_log_error(&format!(
                "Failed to update skills-lock.json: {}",
                format_error(&error)
            ));
            exit_code = 1;
        }
    }

    if !frozen && !dry_run && !already_installed.is_empty() {
        let needs_pin = already_installed.iter().any(|name| {
            lock.skills
                .get(name.as_str())
                .map(|e| {
                    matches!(
                        e.source_type.as_str(),
                        "github" | "git" | "gitlab" | "gitea"
                    ) && e.skill_path.is_some()
                        && !e.computed_hash.is_empty()
                        && e.commit.is_none()
                })
                .unwrap_or(false)
        });
        if needs_pin {
            let before: HashMap<String, Option<String>> = already_installed
                .iter()
                .map(|n| {
                    (
                        n.clone(),
                        lock.skills.get(n.as_str()).and_then(|e| e.commit.clone()),
                    )
                })
                .collect();
            match crate::skills::pipeline::pin_project_skill_commits(&already_installed, &cwd) {
                Ok(()) => {
                    let after = read_local_lock(Some(&cwd), false).ok();
                    let pinned_count = match &after {
                        Some(after_lock) => already_installed
                            .iter()
                            .filter(|name| {
                                before.get(*name).cloned().flatten().is_none()
                                    && after_lock
                                        .skills
                                        .get(name.as_str())
                                        .and_then(|e| e.commit.clone())
                                        .is_some()
                            })
                            .count(),
                        None => 0,
                    };
                    if pinned_count > 0 {
                        clack_log_info(&format!(
                            "Recorded the installed commit for {} in skills-lock.json",
                            format_skill_count(pinned_count)
                        ));
                    }
                }
                Err(error) => {
                    clack_log_warn(&format!(
                        "Could not record installed commits: {}",
                        format_error(&error)
                    ));
                }
            }
        }
    }

    if !node_module_skills.is_empty() {
        clack_log_info(&format!(
            "{} from node_modules",
            format_skill_count(node_module_skills.len())
        ));
        let sync_options = crate::commands::sync::SyncOptions {
            agent: Some(
                target_agents
                    .iter()
                    .map(|a| a.as_str().to_string())
                    .collect(),
            ),
            yes: true,
            copy: options.copy,
            dry_run,
            locked_dependencies: Some(locked_dependencies),
            frozen_lockfile: frozen,
            cleanup: true,
            remote: true,
            ..Default::default()
        };
        match crate::commands::sync::run_sync(args, &sync_options) {
            Ok(code) => {
                if code != 0 {
                    exit_code = 1;
                }
            }
            Err(error) => {
                clack_log_error(&format!(
                    "Failed to sync node_modules skills: {}",
                    format_error(&error)
                ));
                failed_skills.extend(node_module_skills.iter().cloned());
            }
        }
    }

    if !failed_skills.is_empty() {
        let prefix = if restored_count > 0 {
            format!(
                "Restored {} skill{}; failed",
                restored_count,
                if restored_count == 1 { "" } else { "s" }
            )
        } else {
            "Failed".to_string()
        };
        clack_log_error(&format!(
            "{} to restore {} skill{} from skills-lock.json: {}",
            prefix,
            failed_skills.len(),
            if failed_skills.len() == 1 { "" } else { "s" },
            format_skill_names(&failed_skills)
        ));
        return Ok(1);
    }

    Ok(exit_code)
}
