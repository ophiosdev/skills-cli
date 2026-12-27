use crate::agents::definitions::{
    agent_display_name, detect_installed_agents, get_agent, get_agent_ids,
    get_agent_skills_dir_map, get_all_subagent_skills_dirs, get_eve_subagent_skills_dir,
    get_eve_subagents, get_subagent_agents,
};
use crate::agents::detect::detect_agent;
use crate::agents::installer::{
    get_canonical_path, get_canonical_skills_dir, get_install_path, is_dir_entry_or_symlink_to_dir,
    paths_overlap, remove_path, resolve_parent_symlinks, sanitize_name, InstallOptions,
};
use crate::commands::args::{
    bool_spec, spec, value_bool, value_list, verify_cli_args, OptionSpec, ParseCliArgsOptions,
};
use crate::config::loader::{load_config_layers, InternalLoadConfigOptions};
use crate::diagnostics::{format_error, warn, Diagnostic, Result};
use crate::lock::local::{
    compute_skill_folder_hash, read_local_lock, remove_skill_from_local_lock, LocalSkillLockEntry,
};
use crate::skills::discovery::has_skill_md;
use crate::skills::sanitize::sanitize_metadata;
use crate::types::{agent_allowed, agents_cfg, AgentType, SkillsConfig};
use crate::ui::color::PC;
use crate::ui::prompts::{
    agent_detected_note, clack_blank_line, clack_cancel, clack_diagnostic_detail, clack_log_error,
    clack_log_info, clack_log_message, clack_log_success, clack_log_warn, clack_outro, is_quiet,
    prompt_confirm, prompt_read_key, with_quiet_output, ClackSpinner, Key,
};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoveOptions {
    pub global: bool,
    pub agent: Option<Vec<String>>,
    pub yes: bool,
    pub all: bool,
    pub fail_on_agent_error: bool,
    pub quiet: bool,
    pub json: bool,
    pub lockfile: bool,
    pub no_config: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoveSkillResult {
    pub skill: String,
    pub success: bool,
    pub source: Option<String>,
    pub source_type: Option<String>,
    pub skill_name: Option<String>,
    pub kept_by_agents: Vec<AgentType>,
    pub error: Option<String>,
}

// ---------------------------------------------------------------------------
// Config helpers (agents rules)
// ---------------------------------------------------------------------------

fn load_config_silent(cwd: &Path, no_config: bool) -> Option<SkillsConfig> {
    if no_config {
        return None;
    }
    let layer = Some("none".to_string());
    let loaded = crate::diagnostics::with_warnings(|| {
        load_config_layers(&InternalLoadConfigOptions {
            cwd: Some(cwd.to_path_buf()),
            layer: if no_config { layer } else { None },
            ..Default::default()
        })
    });
    loaded.ok().map(|l| l.config)
}

fn config_scope_global(config: &Option<SkillsConfig>) -> bool {
    config
        .as_ref()
        .and_then(|c| c.extra.get("scope"))
        .and_then(|v| v.as_str())
        .map(|s| s == "global")
        .unwrap_or(false)
}

fn config_lockfile(config: &Option<SkillsConfig>) -> bool {
    config
        .as_ref()
        .and_then(|c| c.extra.get("lockfile"))
        .and_then(|v| v.as_bool())
        .unwrap_or(true)
}

// ---------------------------------------------------------------------------
// Output helpers (quiet routing mirrors ui/prompts)
// ---------------------------------------------------------------------------

fn out_line(message: &str) {
    clack_log_info(message);
}

fn out_error_line(message: &str) {
    clack_log_error(message);
}

fn out_warn_line(message: &str) {
    clack_log_warn(message);
}

fn out_success_line(message: &str) {
    clack_log_success(message);
}

fn out_cancel_line(message: &str) {
    clack_cancel(message);
}

fn out_outro_line(message: &str) {
    clack_outro(message);
}

fn invalid_agents_diag(invalid: &[String], valid: &[String]) -> Diagnostic {
    let mut message = format!("Invalid agents: {}", invalid.join(", "));
    message.push_str(&format!("\n╰▶ fix: Valid agents: {}", valid.join(", ")));
    Diagnostic::new("SKILLS_INVALID_AGENTS", message)
}

/// Print a fail-and-exit diagnostic (upstream `failAndExit`) and return it as Err
/// so the CLI layer exits 1.
fn fail_and_exit(error: Diagnostic) -> Diagnostic {
    out_error_line(&format_error(&error));
    error
}

// ---------------------------------------------------------------------------
// Stdin prompt reading (byte-wise; shared across prompts in this command)
// ---------------------------------------------------------------------------

/// Clack-style confirm: y/n submit immediately, arrows/tab/h/l toggle,
/// Enter submits the current value (default true). Returns None on cancel.
/// Clack-style multiselect (non-searchable). Space toggles, arrows /
/// Ctrl-N / Ctrl-P move, Enter submits (ignored while empty when required),
/// Ctrl-C / EOF cancels (None).
fn prompt_multiselect(message: &str, items: &[String]) -> Option<Vec<String>> {
    let _raw_guard = crate::ui::prompts::RawModeGuard::new();
    crate::ui::prompts::discard_pending_terminal_events();
    let mut selected: HashSet<usize> = HashSet::new();
    let mut cursor = 0usize;
    let tty = crate::ui::prompts::stdout_is_tty();
    let eol = if tty { "\r\n" } else { "\n" };
    let render = |selected: &HashSet<usize>, cursor: usize| {
        if tty {
            // In-place redraw: cursor-up over the previous frame (no stacking).
            let mut lines: Vec<String> = vec![format!("◇  {message}")];
            for (i, item) in items.iter().enumerate() {
                let pointer = if i == cursor { "❯" } else { " " };
                let mark = if selected.contains(&i) { "◉" } else { "○" };
                lines.push(format!("│  {} {} {}", pointer, mark, item));
            }
            lines.push("└".to_string());
            crate::ui::prompts::print_frame_tty(&lines);
        } else {
            print!("◇  {}{eol}", message);
            for (i, item) in items.iter().enumerate() {
                let pointer = if i == cursor { "❯" } else { " " };
                let mark = if selected.contains(&i) { "◉" } else { "○" };
                print!("│  {} {} {}{eol}", pointer, mark, item);
            }
            print!("└{eol}");
            let _ = std::io::stdout().flush();
        }
    };
    if items.is_empty() {
        return None;
    }
    render(&selected, cursor);
    loop {
        match prompt_read_key() {
            Key::CtrlC | Key::Eof | Key::Escape => {
                if tty {
                    crate::ui::prompts::finish_frame_tty(&[]);
                }
                return None;
            }
            Key::Down | Key::CtrlN => {
                if cursor + 1 < items.len() {
                    cursor += 1;
                }
            }
            Key::Up => cursor = cursor.saturating_sub(1),
            Key::Space | Key::Char(' ') => {
                if !selected.remove(&cursor) {
                    selected.insert(cursor);
                }
            }
            Key::Enter => {
                if selected.is_empty() {
                    continue;
                }
                let mut idx: Vec<usize> = selected.into_iter().collect();
                idx.sort_unstable();
                if tty {
                    let labels: Vec<&str> = idx.iter().map(|&i| items[i].as_str()).collect();
                    crate::ui::prompts::finish_frame_tty(&[
                        format!("◇  {message}"),
                        format!("│  {}", labels.join(", ")),
                    ]);
                }
                return Some(idx.into_iter().map(|i| items[i].clone()).collect());
            }
            _ => continue,
        }
        render(&selected, cursor);
    }
}

// ---------------------------------------------------------------------------
// Pure resolution helpers
// ---------------------------------------------------------------------------

pub fn resolve_skills_to_remove(
    requested: &[String],
    folder_names: &[String],
    lock_keys: &[String],
    source_by_key: &HashMap<String, Option<String>>,
) -> Vec<String> {
    let mut identity: HashMap<String, String> = HashMap::new();
    for folder in folder_names {
        identity.insert(sanitize_name(folder), folder.clone());
    }
    for key in lock_keys {
        identity.insert(sanitize_name(key), key.clone());
    }
    let mut matched: Vec<String> = Vec::new();
    for name in requested {
        if let Some(hit) = identity.get(&sanitize_name(name)) {
            if !matched.contains(hit) {
                matched.push(hit.clone());
            }
            continue;
        }
        for key in lock_keys {
            if source_by_key.get(key).and_then(|v| v.as_deref()) == Some(name.as_str())
                && !matched.contains(key)
            {
                matched.push(key.clone());
            }
        }
    }
    matched
}

pub fn find_untracked_skills(folder_names: &[String], lock_keys: &[String]) -> Vec<String> {
    let tracked: HashSet<String> = lock_keys.iter().map(|k| sanitize_name(k)).collect();
    folder_names
        .iter()
        .filter(|f| !tracked.contains(&sanitize_name(f)))
        .cloned()
        .collect()
}

pub fn scan_installed_skill_names(is_global: bool, cwd: &Path) -> Result<Vec<String>> {
    let mut skill_names: HashSet<String> = HashSet::new();
    let mut dirs: Vec<PathBuf> = Vec::new();
    dirs.push(get_canonical_skills_dir(is_global, Some(cwd)));
    let map = get_agent_skills_dir_map(is_global, Some(cwd));
    let mut map_values: Vec<PathBuf> = map.values().map(PathBuf::from).collect();
    map_values.sort();
    dirs.extend(map_values);
    if !is_global {
        for (_, dir) in get_all_subagent_skills_dirs(Some(cwd)) {
            dirs.push(dir);
        }
    }
    for dir in &dirs {
        match std::fs::read_dir(dir) {
            Ok(entries) => {
                for entry in entries.flatten() {
                    let name = entry.file_name().to_string_lossy().into_owned();
                    if name.starts_with('.') {
                        continue;
                    }
                    let entry_path = dir.join(&name);
                    if is_dir_entry_or_symlink_to_dir(&entry_path) && has_skill_md(&entry_path) {
                        skill_names.insert(name);
                    }
                }
            }
            Err(e) => {
                if e.kind() != std::io::ErrorKind::NotFound {
                    out_warn_line(&format!(
                        "Could not scan directory {}: {}",
                        dir.display(),
                        e
                    ));
                }
            }
        }
    }
    let mut out: Vec<String> = skill_names.into_iter().collect();
    out.sort();
    Ok(out)
}

fn is_same_path(a: &Path, b: &Path) -> bool {
    match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
        (Ok(x), Ok(y)) => x == y,
        _ => false,
    }
}

fn homedir_path() -> PathBuf {
    if let Some(v) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(v);
    }
    #[allow(deprecated)]
    std::env::home_dir().unwrap_or_default()
}

/// Project and global installs share folders when cwd === home.
fn shares_global_dirs(cwd: &Path) -> bool {
    is_same_path(cwd, &homedir_path())
        || is_same_path(
            &get_canonical_skills_dir(false, Some(cwd)),
            &get_canonical_skills_dir(true, None),
        )
}

/// Refuse locked skills whose folder also belongs to a differently named
/// skill in the other scope's lock.
pub fn check_other_scope_names(selected: &[String], is_global: bool, cwd: &Path) -> Result<()> {
    if !is_global && !shares_global_dirs(cwd) {
        return Ok(());
    }
    let home = homedir_path();
    let project_dir = if is_global { home.as_path() } else { cwd };
    let project_names: Vec<String> = read_local_lock(Some(project_dir), false)?
        .skills
        .keys()
        .cloned()
        .collect();
    let global_names: Vec<String> = crate::lock::global::read_skill_lock()?
        .skills
        .keys()
        .cloned()
        .collect();
    let (own, other) = if is_global {
        (&global_names, &project_names)
    } else {
        (&project_names, &global_names)
    };
    let filtered: Vec<String> = selected
        .iter()
        .filter(|s| own.contains(s))
        .cloned()
        .collect();
    crate::commands::add::pipeline::check_install_names(&filtered, other)
}

pub fn find_globally_tracked_skills(selected: &[String], cwd: &Path) -> Result<Vec<String>> {
    let canonical_project = get_canonical_skills_dir(false, Some(cwd));
    let canonical_global = get_canonical_skills_dir(true, None);
    let same = match (
        std::fs::canonicalize(&canonical_project),
        std::fs::canonicalize(&canonical_global),
    ) {
        (Ok(a), Ok(b)) => a == b,
        _ => false,
    };
    if !same {
        return Ok(Vec::new());
    }
    let local_skills = read_local_lock(Some(cwd), false)?.skills;
    let global_names: HashSet<String> = crate::lock::global::read_skill_lock()?
        .skills
        .keys()
        .map(|k| sanitize_name(k))
        .collect();
    Ok(selected
        .iter()
        .filter(|skill| {
            !local_skills.contains_key(*skill) && global_names.contains(&sanitize_name(skill))
        })
        .cloned()
        .collect())
}

// ---------------------------------------------------------------------------
// Removal core
// ---------------------------------------------------------------------------

fn first_relative_segment(cwd: &Path, path: &Path) -> String {
    // Lexical relative components (both usually absolute under cwd).
    let mut cwd_parts: Vec<String> = Vec::new();
    for c in cwd.components() {
        if let std::path::Component::Normal(s) = c {
            cwd_parts.push(s.to_string_lossy().into_owned());
        }
    }
    let mut path_parts: Vec<String> = Vec::new();
    for c in path.components() {
        if let std::path::Component::Normal(s) = c {
            path_parts.push(s.to_string_lossy().into_owned());
        }
    }
    let common = cwd_parts
        .iter()
        .zip(&path_parts)
        .take_while(|(a, b)| a == b)
        .count();
    if common < path_parts.len() {
        path_parts[common].clone()
    } else {
        String::new()
    }
}

fn is_unmanaged_project_dir(path: &Path, cwd: &Path, entry: Option<&LocalSkillLockEntry>) -> bool {
    let first = first_relative_segment(cwd, path);
    if first.starts_with('.') {
        return false;
    }
    let Some(entry) = entry else {
        return true;
    };
    if entry.source_type == "local" && paths_overlap(Path::new(&entry.source), path) {
        return true;
    }
    let hash = compute_skill_folder_hash(path).ok();
    hash.as_deref() != Some(entry.computed_hash.as_str())
}

fn clean_agent_path(
    path: &Path,
    canonical: &Path,
    cwd: &Path,
    lock_entry: Option<&LocalSkillLockEntry>,
    check_unmanaged: bool,
) -> Result<()> {
    let Ok(stats) = std::fs::symlink_metadata(path) else {
        return Ok(());
    };
    if !stats.file_type().is_symlink() {
        if let (Ok(real_path), Ok(real_canonical)) = (
            std::fs::canonicalize(path),
            std::fs::canonicalize(canonical),
        ) {
            if real_path == real_canonical {
                return Ok(());
            }
        }
        if check_unmanaged && is_unmanaged_project_dir(path, cwd, lock_entry) {
            warn(&Diagnostic::new(
                "SKILLS_REMOVE_UNMANAGED_DIR_KEPT",
                format!(
                    "Kept {}: it is not an unmodified copy installed by skills",
                    path.display()
                ),
            ));
            return Ok(());
        }
    } else if resolve_parent_symlinks(path) == resolve_parent_symlinks(canonical) {
        return Ok(());
    }
    remove_path(path).map_err(|e| Diagnostic::new("SKILLS_REMOVE_FAILED", e.to_string()))
}

/// True when `agent_path` is a live directory that resolves through the
/// canonical skill entry. The final component stays unresolved so
/// independent links to the same external directory stay distinct; symlink
/// parents resolve before following `..` (the OS does this).
fn uses_canonical_entry(agent_path: &Path, canonical_path: &Path) -> bool {
    use std::path::Component;
    if !std::fs::metadata(agent_path)
        .map(|m| m.is_dir())
        .unwrap_or(false)
    {
        return false;
    }
    let canonical = resolve_parent_symlinks(canonical_path);
    let mut current = resolve_parent_symlinks(agent_path);
    let mut seen: HashSet<PathBuf> = HashSet::new();
    while current != canonical && !seen.contains(&current) {
        seen.insert(current.clone());
        let Ok(target) = std::fs::read_link(&current) else {
            return false;
        };
        let path = if target.is_absolute() {
            target
        } else {
            current
                .parent()
                .map(|p| p.join(&target))
                .unwrap_or_else(|| PathBuf::from(&target))
        };
        let (dir, base) = match path.components().last() {
            Some(Component::Normal(s)) => (
                path.parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| PathBuf::from("/")),
                s.to_os_string(),
            ),
            Some(Component::ParentDir) => (
                path.parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| PathBuf::from("/")),
                std::ffi::OsString::from(".."),
            ),
            Some(Component::CurDir) => (
                path.parent()
                    .map(|p| p.to_path_buf())
                    .unwrap_or_else(|| PathBuf::from("/")),
                std::ffi::OsString::from("."),
            ),
            _ => return false,
        };
        let Ok(parent) = std::fs::canonicalize(&dir) else {
            return false;
        };
        current = if base == ".." {
            parent
                .parent()
                .map(|p| p.to_path_buf())
                .unwrap_or_else(|| parent.clone())
        } else if base == "." {
            parent
        } else {
            parent.join(&base)
        };
    }
    current == canonical
}

fn remove_installed_inner(
    skills: &[String],
    is_global: bool,
    cwd: &Path,
    target_agents: &[AgentType],
    update_lock: bool,
    fail_on_agent_error: bool,
    clean_legacy: bool,
) -> Result<Vec<RemoveSkillResult>> {
    let supports_scope = |agent: AgentType| -> bool {
        !is_global || get_agent(agent).and_then(|c| c.global_skills_dir).is_some()
    };
    let target_agents: Vec<AgentType> = target_agents
        .iter()
        .copied()
        .filter(|a| supports_scope(*a))
        .collect();
    if target_agents.is_empty() {
        return Err(Diagnostic::new(
            "SKILLS_NO_TARGET_AGENTS",
            "No allowed agents to target.".to_string(),
        ));
    }
    let project_lock: HashMap<String, LocalSkillLockEntry> = if is_global {
        HashMap::new()
    } else {
        read_local_lock(Some(cwd), false)?.skills
    };
    let scope_options = InstallOptions {
        global: is_global,
        cwd: Some(cwd.to_path_buf()),
        ..Default::default()
    };

    let mut results: Vec<RemoveSkillResult> = Vec::new();
    for skill_name in skills {
        let attempt: Result<RemoveSkillResult> = (|| {
            let canonical_path = get_canonical_path(skill_name, &scope_options);
            let sanitized = sanitize_name(skill_name);

            for agent_key in &target_agents {
                let agent_cfg = get_agent(*agent_key).unwrap_or_default();
                let install_path = get_install_path(skill_name, *agent_key, &scope_options);
                let native_dir: PathBuf = if is_global {
                    match &agent_cfg.global_skills_dir {
                        Some(d) => PathBuf::from(d),
                        None => cwd.join(&agent_cfg.skills_dir),
                    }
                } else {
                    cwd.join(&agent_cfg.skills_dir)
                };
                let mut paths: Vec<PathBuf> = Vec::new();
                for p in [install_path, native_dir.join(&sanitized)] {
                    if !paths.contains(&p) {
                        paths.push(p);
                    }
                }
                if !is_global && get_subagent_agents().contains(agent_key) {
                    for sub in get_eve_subagents(Some(cwd)) {
                        let p = get_eve_subagent_skills_dir(&sub, Some(cwd)).join(&sanitized);
                        if !paths.contains(&p) {
                            paths.push(p);
                        }
                    }
                }
                for path in paths {
                    if path == canonical_path {
                        continue;
                    }
                    let lock_entry = project_lock.get(skill_name.as_str());
                    match clean_agent_path(&path, &canonical_path, cwd, lock_entry, !is_global) {
                        Ok(()) => {}
                        Err(e) => {
                            if fail_on_agent_error {
                                return Err(e);
                            }
                            out_warn_line(&format!(
                                "Could not remove skill from {}: {}",
                                agent_cfg.display_name, e.message
                            ));
                        }
                    }
                }
            }

            // Clean legacy agent skill dirs (agents that moved to the
            // universal `.agents/skills` dir, e.g. `.cline/skills`) so no
            // ghost links to the canonical copy survive the removal.
            if !is_global && clean_legacy {
                for legacy_dir in crate::agents::definitions::AGENT_PROJECT_SKILL_DIRS {
                    let path = cwd.join(legacy_dir).join(&sanitized);
                    if path == canonical_path {
                        continue;
                    }
                    let lock_entry = project_lock.get(skill_name.as_str());
                    if let Err(e) = clean_agent_path(&path, &canonical_path, cwd, lock_entry, true)
                    {
                        if fail_on_agent_error {
                            return Err(e);
                        }
                        out_warn_line(&format!(
                            "Could not remove skill path {}: {}",
                            path.display(),
                            e.message
                        ));
                    }
                }
            }

            let installed_agents = detect_installed_agents(Some(cwd)).unwrap_or_default();
            let remaining: Vec<AgentType> = get_agent_ids()
                .into_iter()
                .filter(|a| supports_scope(*a) && !target_agents.contains(a))
                .collect();
            let targets_canonical = target_agents
                .iter()
                .any(|a| get_install_path(skill_name, *a, &scope_options) == canonical_path);

            let mut kept: Vec<AgentType> = Vec::new();
            for agent_key in &remaining {
                let agent_path = get_install_path(skill_name, *agent_key, &scope_options);
                let detected = installed_agents.contains(agent_key);
                if agent_path == canonical_path && (targets_canonical || !detected) {
                    continue;
                }
                let keeper = if detected {
                    std::fs::symlink_metadata(&agent_path).is_ok()
                } else {
                    uses_canonical_entry(&agent_path, &canonical_path)
                };
                if keeper {
                    kept.push(*agent_key);
                }
            }
            let is_still_used = !kept.is_empty();
            if !is_still_used {
                remove_path(&canonical_path)
                    .map_err(|e| Diagnostic::new("SKILLS_REMOVE_FAILED", e.to_string()))?;
            }

            // Lock entry snapshot before removal.
            let (lock_source, lock_source_type, lock_skill_name) = if is_global {
                match crate::lock::global::get_skill_from_lock(skill_name)? {
                    Some(e) => (
                        Some(e.source),
                        Some(e.source_type),
                        Some(e.skill_name).flatten(),
                    ),
                    None => (None, None, None),
                }
            } else {
                match read_local_lock(Some(cwd), false)?
                    .skills
                    .get(skill_name.as_str())
                {
                    Some(e) => (
                        Some(e.source.clone()),
                        Some(e.source_type.clone()),
                        e.skill_name.clone(),
                    ),
                    None => (None, None, None),
                }
            };

            if update_lock && !is_still_used {
                if is_global {
                    crate::lock::global::remove_skill_from_lock(skill_name)?;
                } else {
                    remove_skill_from_local_lock(skill_name, Some(cwd))?;
                }
            }

            Ok(RemoveSkillResult {
                skill: skill_name.clone(),
                success: true,
                source: Some(lock_source.unwrap_or_else(|| "local".to_string())),
                source_type: Some(lock_source_type.unwrap_or_else(|| "local".to_string())),
                skill_name: lock_skill_name,
                kept_by_agents: kept,
                error: None,
            })
        })();

        match attempt {
            Ok(result) => results.push(result),
            Err(e) => {
                if fail_on_agent_error {
                    return Err(e);
                }
                results.push(RemoveSkillResult {
                    skill: skill_name.clone(),
                    success: false,
                    source: None,
                    source_type: None,
                    skill_name: None,
                    kept_by_agents: Vec::new(),
                    error: Some(e.message),
                });
            }
        }
    }
    Ok(results)
}

pub fn remove_installed_skills(
    skills: &[String],
    options: &RemoveOptions,
) -> Result<Vec<RemoveSkillResult>> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let target_agents: Vec<AgentType> = match &options.agent {
        Some(list) if !list.is_empty() => {
            if list.iter().any(|a| a == "*") {
                get_agent_ids()
            } else {
                list.iter()
                    .filter_map(|a| AgentType::from_str_id(a))
                    .collect()
            }
        }
        _ => get_agent_ids(),
    };
    // The parsed `lockfile` bool is false both by default and with
    // --no-lockfile (see parse_remove_options): default means update.
    let clean_legacy = match &options.agent {
        Some(list) if !list.is_empty() => list.iter().any(|a| a == "*"),
        _ => true,
    };
    remove_installed_inner(
        skills,
        options.global,
        &cwd,
        &target_agents,
        true,
        options.fail_on_agent_error,
        clean_legacy,
    )
}

// ---------------------------------------------------------------------------
// Command
// ---------------------------------------------------------------------------

fn lock_keys_and_sources<T>(
    skills: &HashMap<String, T>,
    source_of: impl Fn(&T) -> &str,
) -> (Vec<String>, HashMap<String, Option<String>>) {
    let keys: Vec<String> = skills.keys().cloned().collect();
    let map: HashMap<String, Option<String>> = skills
        .iter()
        .map(|(k, v)| {
            let source = source_of(v);
            (
                k.clone(),
                if source.is_empty() {
                    None
                } else {
                    Some(source.to_string())
                },
            )
        })
        .collect();
    (keys, map)
}

type JsonEntries = std::rc::Rc<std::cell::RefCell<Vec<serde_json::Value>>>;

fn json_fail(error: Diagnostic, json: &Option<JsonEntries>) -> Diagnostic {
    if let Some(entries) = json {
        entries.borrow_mut().push(serde_json::json!({
            "status": "failed",
            "error": error.message,
            "code": error.code,
        }));
    }
    fail_and_exit(error)
}

fn json_fail_plain(message: &str, json: &Option<JsonEntries>) -> Diagnostic {
    if let Some(entries) = json {
        entries
            .borrow_mut()
            .push(serde_json::json!({"status": "failed", "error": message}));
    }
    out_error_line(message);
    Diagnostic::new("", message.to_string())
}

pub fn remove_command(
    skill_names: &[String],
    options: &RemoveOptions,
) -> Result<Vec<RemoveSkillResult>> {
    if !options.json {
        return remove_command_inner(skill_names, options, None);
    }
    // JSON mode: stdout carries one JSON array; progress and errors go to stderr.
    let json: JsonEntries = std::rc::Rc::new(std::cell::RefCell::new(Vec::new()));
    let result =
        with_quiet_output(|| remove_command_inner(skill_names, options, Some(json.clone())));
    let entries = json.borrow();
    println!(
        "{}",
        serde_json::to_string_pretty(entries.as_slice()).unwrap_or_else(|_| "[]".to_string())
    );
    let failed = result.is_err()
        || entries.iter().any(|e| {
            matches!(
                e.get("status").and_then(|s| s.as_str()),
                Some("failed" | "not_found")
            )
        });
    drop(entries);
    if failed {
        std::process::exit(1);
    }
    result
}

fn remove_command_inner(
    skill_names: &[String],
    options: &RemoveOptions,
    json: Option<JsonEntries>,
) -> Result<Vec<RemoveSkillResult>> {
    if options.quiet && !is_quiet() {
        return with_quiet_output(|| remove_command_inner(skill_names, options, json.clone()));
    }
    if !crate::ui::prompts::is_in_clack_flow() {
        return crate::ui::prompts::with_clack_warnings(|| {
            remove_command_inner(skill_names, options, json.clone())
        });
    }

    let mut opts = options.clone();
    let mut skill_names_vec: Vec<String> = skill_names.to_vec();

    if let Some(agent) = detect_agent() {
        opts.yes = true;
        out_line(&agent_detected_note(agent.as_str(), "removing"));
    }

    if skill_names_vec.iter().any(|s| s == "*") {
        opts.all = true;
        skill_names_vec.retain(|s| s != "*");
    }

    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let config = load_config_silent(&cwd, opts.no_config);
    let agents_cfg = config.as_ref().map(agents_cfg);
    let all_agents = get_agent_ids();
    let allowed_agents: Vec<AgentType> = match &agents_cfg {
        Some(cfg) => all_agents
            .iter()
            .copied()
            .filter(|a| agent_allowed(a, cfg))
            .collect(),
        None => all_agents.clone(),
    };

    if opts
        .agent
        .as_ref()
        .map(|a| a.iter().any(|x| x == "*"))
        .unwrap_or(false)
    {
        opts.agent = Some(
            allowed_agents
                .iter()
                .map(|a| a.as_str().to_string())
                .collect(),
        );
    }

    let named_skills: Vec<String> = skill_names_vec
        .iter()
        .filter(|s| *s != "*")
        .cloned()
        .collect();
    if opts.all && !named_skills.is_empty() {
        let diag = Diagnostic::new(
            "SKILLS_REMOVE_ALL_WITH_NAMES",
            "Cannot combine --all with specific skill names.".to_string(),
        );
        return Err(json_fail(diag, &json));
    }

    if json.is_some() && opts.quiet {
        return Err(json_fail(
            Diagnostic::new(
                "SKILLS_INVALID_OPTION_VALUE",
                "--quiet must be used without --json".to_string(),
            ),
            &json,
        ));
    }
    // --json never prompts: it needs the skills to remove and confirmation up front.
    if json.is_some() && !opts.yes {
        return Err(json_fail_plain(
            "The --json flag requires --yes (or --all) to run non-interactively.",
            &json,
        ));
    }
    if json.is_some() && !opts.all && named_skills.is_empty() {
        return Err(json_fail_plain(
            "The --json flag requires skill names or --all.",
            &json,
        ));
    }

    let is_global = opts.global || config_scope_global(&config);
    let update_lock = config_lockfile(&config);

    let mut spinner = ClackSpinner::new();
    spinner.start_with("Scanning for installed skills…");
    let installed_skills = scan_installed_skill_names(is_global, &cwd)?;
    spinner.stop(&format!(
        "Found {} unique installed skill(s)",
        installed_skills.len()
    ));

    let (lock_keys, source_by_key): (Vec<String>, HashMap<String, Option<String>>) = if is_global {
        let lock = crate::lock::global::read_skill_lock()?;
        lock_keys_and_sources(&lock.skills, |v| &v.source)
    } else {
        let lock = read_local_lock(Some(&cwd), false)?;
        lock_keys_and_sources(&lock.skills, |v| &v.source)
    };

    let requested_skills: Vec<String> = if opts.all {
        lock_keys.clone()
    } else {
        skill_names_vec.clone()
    };
    let resolved_requested = if requested_skills.is_empty() {
        Vec::new()
    } else {
        resolve_skills_to_remove(
            &requested_skills,
            &installed_skills,
            &lock_keys,
            &source_by_key,
        )
    };

    if let Some(entries) = &json {
        if !opts.all {
            for name in &skill_names_vec {
                if !resolve_skills_to_remove(
                    std::slice::from_ref(name),
                    &installed_skills,
                    &lock_keys,
                    &source_by_key,
                )
                .is_empty()
                {
                    continue;
                }
                entries.borrow_mut().push(serde_json::json!({
                    "name": name,
                    "status": "not_found",
                    "error": format!("No matching skills found for: {name}"),
                    "code": "SKILLS_NO_MATCHING_SKILLS",
                }));
            }
        }
    }

    if installed_skills.is_empty()
        && resolved_requested.is_empty()
        && !(opts.quiet && !named_skills.is_empty())
    {
        out_outro_line(&PC.yellow("No skills found to remove."));
        return Ok(Vec::new());
    }

    if let Some(agent_list) = &opts.agent {
        if !agent_list.is_empty() {
            let valid_ids: Vec<String> =
                all_agents.iter().map(|a| a.as_str().to_string()).collect();
            let invalid: Vec<String> = agent_list
                .iter()
                .filter(|a| AgentType::from_str_id(a).is_none())
                .cloned()
                .collect();
            if !invalid.is_empty() {
                let diag = invalid_agents_diag(&invalid, &valid_ids);
                return Err(json_fail(diag, &json));
            }
            if let Some(cfg) = &agents_cfg {
                let disallowed: Vec<String> = agent_list
                    .iter()
                    .filter(|a| {
                        AgentType::from_str_id(a)
                            .map(|t| !agent_allowed(&t, cfg))
                            .unwrap_or(false)
                    })
                    .cloned()
                    .collect();
                if !disallowed.is_empty() {
                    let diag = Diagnostic::new(
                        "SKILLS_AGENT_NOT_ALLOWED",
                        format!("Not allowed by config.agents: {}", disallowed.join(", ")),
                    );
                    return Err(json_fail(diag, &json));
                }
            }
        }
    }

    let mut selected_skills = resolved_requested.clone();
    if opts.all {
        let untracked = find_untracked_skills(&installed_skills, &lock_keys);
        if !untracked.is_empty() {
            let diag = Diagnostic::new(
                "SKILLS_REMOVE_UNTRACKED_SKIPPED",
                format!(
                    "Skipped {} untracked skill(s) not recorded in the lock file: {}",
                    untracked.len(),
                    untracked.join(", ")
                ),
            );
            out_warn_line(&format_error(&diag));
            if let Some(entries) = &json {
                for name in &untracked {
                    entries.borrow_mut().push(serde_json::json!({
                        "name": name,
                        "status": "skipped",
                        "reason": "Not recorded in the lock file",
                        "code": "SKILLS_REMOVE_UNTRACKED_SKIPPED",
                    }));
                }
            }
        }
    } else if !skill_names_vec.is_empty() {
        if selected_skills.is_empty() {
            let diag = Diagnostic::new(
                "SKILLS_NO_MATCHING_SKILLS",
                format!(
                    "No matching skills found for: {}",
                    skill_names_vec.join(", ")
                ),
            );
            out_error_line(&format_error(&diag));
            return Ok(Vec::new());
        }
    } else {
        let picked = prompt_multiselect(
            "Select skills to remove (space to toggle)",
            &installed_skills,
        );
        let Some(picked) = picked else {
            out_cancel_line("Removal cancelled");
            return Ok(Vec::new());
        };
        selected_skills =
            resolve_skills_to_remove(&picked, &installed_skills, &lock_keys, &HashMap::new());
    }

    crate::commands::add::pipeline::check_install_names(&selected_skills, &lock_keys)
        .map_err(fail_and_exit)?;
    check_other_scope_names(&selected_skills, is_global, &cwd).map_err(fail_and_exit)?;

    if !is_global {
        let globally_tracked = find_globally_tracked_skills(&selected_skills, &cwd)?;
        if !globally_tracked.is_empty() {
            let diag = Diagnostic::new(
                "SKILLS_REMOVE_GLOBALLY_TRACKED",
                format!(
                    "Tracked in the global lock: {}",
                    globally_tracked.join(", ")
                ),
            );
            return Err(json_fail(diag, &json));
        }
    }

    if selected_skills.is_empty() {
        let scope_desc = if is_global {
            "globally managed"
        } else {
            "lock-tracked"
        };
        let message = if opts.all {
            format!("No {scope_desc} skills found to remove.")
        } else {
            "No skills found to remove.".to_string()
        };
        out_outro_line(&PC.yellow(&message));
        return Ok(Vec::new());
    }

    let target_agents: Vec<AgentType> = match &opts.agent {
        Some(list) if !list.is_empty() => list
            .iter()
            .filter_map(|a| AgentType::from_str_id(a))
            .collect(),
        _ => allowed_agents.clone(),
    };
    if opts.agent.as_ref().map(|a| a.is_empty()).unwrap_or(true) {
        // Clack: stop() on the already-stopped spinner is a no-op, so this
        // line only ever surfaces if a spinner is somehow still running.
        spinner.stop(&format!(
            "Targeting {} potential agent(s)",
            target_agents.len()
        ));
    }
    if target_agents.is_empty() {
        let diag = Diagnostic::new(
            "SKILLS_NO_TARGET_AGENTS",
            "No allowed agents to target.".to_string(),
        );
        return Err(json_fail(diag, &json));
    }

    if !opts.yes {
        clack_blank_line();
        if is_quiet() {
            eprintln!("Skills to remove:");
            for skill in &selected_skills {
                eprintln!("  • {}", sanitize_metadata(skill));
            }
        } else {
            clack_log_info("Skills to remove:");
            for skill in &selected_skills {
                clack_log_message(&format!("  {} {}", PC.red("•"), sanitize_metadata(skill)));
            }
        }
        clack_blank_line();
        let message = format!(
            "Are you sure you want to uninstall {} skill(s)?",
            selected_skills.len()
        );
        match prompt_confirm(&message, true) {
            Some(true) => {}
            _ => {
                out_cancel_line("Removal cancelled");
                return Ok(Vec::new());
            }
        }
    }

    let clean_legacy = match &options.agent {
        Some(list) if !list.is_empty() => list.iter().any(|a| a == "*"),
        _ => true,
    };
    // Record where each skill is installed before removal, matching `list --json` paths and agents.
    let installed_before: HashMap<String, crate::agents::installer::InstalledSkill> =
        if json.is_some() {
            crate::agents::installer::list_installed_skills(
                &crate::agents::installer::ListInstalledOptions {
                    global: is_global,
                    cwd: Some(cwd.clone()),
                    agent_filter: Vec::new(),
                },
            )
            .into_iter()
            .map(|skill| {
                let base = Path::new(&skill.canonical_path)
                    .file_name()
                    .map(|s| s.to_string_lossy().into_owned())
                    .unwrap_or_default();
                (sanitize_name(&base), skill)
            })
            .collect()
        } else {
            HashMap::new()
        };

    spinner.start_with("Removing skills…");
    let results = remove_installed_inner(
        &selected_skills,
        is_global,
        &cwd,
        &target_agents,
        update_lock,
        opts.fail_on_agent_error,
        clean_legacy,
    )?;
    spinner.stop("Removal process complete");

    if let Some(entries) = &json {
        for result in &results {
            if !result.success {
                let detail = result
                    .error
                    .clone()
                    .unwrap_or_else(|| "unknown error".to_string());
                entries.borrow_mut().push(serde_json::json!({
                    "name": result.skill,
                    "status": "failed",
                    "error": format!("Failed to remove {}: {detail}", result.skill),
                    "code": "SKILLS_REMOVE_FAILED",
                }));
                continue;
            }
            let installed = installed_before.get(&sanitize_name(&result.skill));
            entries.borrow_mut().push(serde_json::json!({
                "name": result.skill,
                "status": "removed",
                "source": result.source,
                "sourceType": result.source_type,
                "path": installed.map(|s| s.canonical_path.clone()),
                "scope": if is_global { "global" } else { "project" },
                "agents": installed
                    .map(|s| {
                        s.agents
                            .iter()
                            .filter(|a| target_agents.contains(a))
                            .map(|a| agent_display_name(*a))
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default(),
                "keptByAgents": result
                    .kept_by_agents
                    .iter()
                    .map(|a| agent_display_name(*a))
                    .collect::<Vec<_>>(),
            }));
        }
        return Ok(results);
    }

    let successful: Vec<&RemoveSkillResult> = results.iter().filter(|r| r.success).collect();
    let failed: Vec<&RemoveSkillResult> = results.iter().filter(|r| !r.success).collect();

    if !successful.is_empty() {
        let kept: Vec<&&RemoveSkillResult> = successful
            .iter()
            .filter(|r| !r.kept_by_agents.is_empty())
            .collect();
        let fully_removed = successful.len() - kept.len();
        if fully_removed > 0 {
            out_success_line(
                &PC.green(&format!("Successfully removed {} skill(s)", fully_removed)),
            );
        }
        let agent_names = target_agents
            .iter()
            .map(|a| agent_display_name(*a))
            .collect::<Vec<_>>()
            .join(", ");
        for result in &kept {
            let kept_names = result
                .kept_by_agents
                .iter()
                .map(|a| agent_display_name(*a))
                .collect::<Vec<_>>()
                .join(", ");
            out_line(&format!(
                "Removed {} from {}; kept canonical copy (still used by {})",
                sanitize_metadata(&result.skill),
                agent_names,
                kept_names
            ));
        }
    }

    if !failed.is_empty() {
        out_error_line(&PC.red(&format!("Failed to remove {} skill(s)", failed.len())));
        for result in &failed {
            clack_diagnostic_detail(&format!(
                "  {} {}: {}",
                PC.red("✗"),
                result.skill,
                result.error.as_deref().unwrap_or("")
            ));
        }
    }

    clack_blank_line();
    out_outro_line(&PC.green("Done!"));
    Ok(results)
}

pub(crate) fn remove_specs() -> Vec<OptionSpec> {
    vec![
        bool_spec("global", Some("g")),
        bool_spec("project", Some("p")),
        bool_spec("yes", Some("y")),
        bool_spec("all", None),
        bool_spec("quiet", Some("q")),
        bool_spec("json", None),
        bool_spec("no-lockfile", None),
        bool_spec("no-config", None),
        spec("skill", "list", Some("s"), Some("a skill name"), false),
        spec("agent", "list", Some("a"), Some("an agent name"), false),
    ]
}

pub fn parse_remove_options(args: &[String]) -> Result<(Vec<String>, RemoveOptions)> {
    let specs = remove_specs();
    let parsed = verify_cli_args(args, &specs, &ParseCliArgsOptions::default())?;
    let values = &parsed.values;
    let mut skills = value_list(values, "skill").unwrap_or_default();
    skills.extend(parsed.positionals.iter().cloned());
    Ok((
        skills,
        RemoveOptions {
            global: value_bool(values, "global"),
            agent: value_list(values, "agent"),
            yes: value_bool(values, "yes") || value_bool(values, "all"),
            all: value_bool(values, "all"),
            fail_on_agent_error: false,
            quiet: value_bool(values, "quiet"),
            json: value_bool(values, "json"),
            lockfile: false,
            no_config: value_bool(values, "no-config"),
        },
    ))
}
