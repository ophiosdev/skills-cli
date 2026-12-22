use crate::agents::definitions::{
    detect_installed_agents, get_agent, get_agent_ids, get_agent_skills_dir_map,
    get_all_subagent_skills_dirs, get_eve_subagent_skills_dir, get_eve_subagents,
    get_subagent_agents,
};
use crate::agents::detect::detect_agent;
use crate::agents::installer::{
    get_canonical_path, get_canonical_skills_dir, get_install_path, is_dir_entry_or_symlink_to_dir,
    paths_overlap, resolve_parent_symlinks, sanitize_name, InstallOptions,
};
use crate::commands::args::{
    bool_spec, spec, value_bool, value_list, verify_cli_args, ParseCliArgsOptions,
};
use crate::config::loader::{load_config_layers, InternalLoadConfigOptions};
use crate::diagnostics::{format_error, warn, Diagnostic, Result};
use crate::lock::local::{
    compute_skill_folder_hash, read_local_lock, remove_skill_from_local_lock, LocalSkillLockEntry,
};
use crate::skills::discovery::has_skill_md;
use crate::skills::sanitize::sanitize_metadata;
use crate::types::{AgentType, SkillsConfig};
use crate::ui::color::{HIDE_CURSOR, PC};
use crate::ui::prompts::{
    agent_detected_note, clack_blank_line, clack_cancel, clack_diagnostic_detail, clack_log_error,
    clack_log_info, clack_log_message, clack_log_success, clack_log_warn, clack_outro, is_quiet,
    with_quiet_output, ClackSpinner,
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

#[derive(Debug, Clone, Default)]
struct AgentsCfg {
    include: Option<Vec<String>>,
    exclude: Vec<String>,
}

fn agents_cfg(config: &SkillsConfig) -> AgentsCfg {
    let get_list = |key: &str| -> Vec<String> {
        config
            .extra
            .get("agents")
            .and_then(|v| v.get(key))
            .and_then(|v| v.as_array())
            .map(|arr| {
                arr.iter()
                    .filter_map(|v| v.as_str().map(|s| s.to_string()))
                    .collect()
            })
            .unwrap_or_default()
    };
    let include_raw = config
        .extra
        .get("agents")
        .and_then(|v| v.get("include"))
        .and_then(|v| v.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|v| v.as_str().map(|s| s.to_string()))
                .collect::<Vec<_>>()
        });
    AgentsCfg {
        include: include_raw,
        exclude: get_list("exclude"),
    }
}

fn agent_allowed(id: &AgentType, cfg: &AgentsCfg) -> bool {
    let id_str = id.as_str();
    if let Some(include) = &cfg.include {
        if !include.iter().any(|a| a == id_str) {
            return false;
        }
    }
    !cfg.exclude.iter().any(|a| a == id_str)
}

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

fn display_name(agent: AgentType) -> String {
    get_agent(agent)
        .map(|c| c.display_name)
        .unwrap_or_else(|| agent.as_str().to_string())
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

fn read_byte() -> Option<u8> {
    crate::ui::prompts::prompt_read_byte()
}

fn unread_byte(b: u8) {
    crate::ui::prompts::prompt_unread_byte(b);
}

#[derive(Debug, Clone, PartialEq)]
enum Key {
    Char(char),
    Enter,
    Space,
    Backspace,
    Up,
    Down,
    Left,
    Right,
    Tab,
    CtrlA,
    CtrlC,
    Eof,
    Other,
}

fn read_key() -> Key {
    let Some(b) = read_byte() else {
        return Key::Eof;
    };
    match b {
        0x03 => Key::CtrlC,
        0x0e => Key::Down,
        0x10 => Key::Up,
        0x01 => Key::CtrlA,
        b'\r' | b'\n' => Key::Enter,
        b' ' => Key::Space,
        0x7f | 0x08 => Key::Backspace,
        b'\t' => Key::Tab,
        0x1b => match read_byte() {
            None => Key::Eof,
            Some(b'[') => match read_byte() {
                Some(b'A') => Key::Up,
                Some(b'B') => Key::Down,
                Some(b'C') => Key::Right,
                Some(b'D') => Key::Left,
                Some(b'Z') => Key::Up,
                Some(_) => Key::Other,
                None => Key::Eof,
            },
            Some(b'O') => match read_byte() {
                Some(b'A') => Key::Up,
                Some(b'B') => Key::Down,
                Some(b'C') => Key::Right,
                Some(b'D') => Key::Left,
                _ => Key::Other,
            },
            Some(other) => {
                unread_byte(other);
                Key::Other
            }
        },
        _ if b < 0x20 => Key::Other,
        _ => {
            // Decode one UTF-8 char starting with b.
            if b < 0x80 {
                Key::Char(b as char)
            } else {
                let mut bytes = vec![b];
                let needed = if b >= 0xf0 {
                    3
                } else if b >= 0xe0 {
                    2
                } else {
                    1
                };
                for _ in 0..needed {
                    match read_byte() {
                        Some(nb) => bytes.push(nb),
                        None => break,
                    }
                }
                match std::str::from_utf8(&bytes) {
                    Ok(s) => s.chars().next().map(Key::Char).unwrap_or(Key::Other),
                    Err(_) => Key::Other,
                }
            }
        }
    }
}

/// Clack-style confirm: y/n submit immediately, arrows/tab/h/l toggle,
/// Enter submits the current value (default true). Returns None on cancel.
fn prompt_confirm(message: &str, initial: bool) -> Option<bool> {
    let _raw_guard = crate::ui::prompts::RawModeGuard::new();
    crate::ui::prompts::discard_pending_terminal_events();
    let tty = crate::ui::prompts::stdout_is_tty();
    let mut value = initial;
    // TTY: frame-managed render so toggles redraw in place instead of
    // changing state invisibly. Pipe: single static frame (unchanged bytes).
    let frame = |value: bool| -> Vec<String> {
        vec![
            format!("{HIDE_CURSOR}│"),
            format!("◆  {message}"),
            format!(
                "│  {} Yes / {} No",
                if value { "●" } else { "○" },
                if value { "○" } else { "●" }
            ),
            "└".to_string(),
        ]
    };
    if tty {
        crate::ui::prompts::print_frame_tty(&frame(value));
    } else {
        print!(
            "{HIDE_CURSOR}│\n◆  {}\n│  {} Yes / {} No\n└\n",
            message,
            if value { "●" } else { "○" },
            if value { "○" } else { "●" }
        );
        let _ = std::io::stdout().flush();
    }
    let finish = |value: bool| {
        if tty {
            crate::ui::prompts::finish_frame_tty(&[
                format!("◇  {message}"),
                format!("│  {}", if value { "Yes" } else { "No" }),
            ]);
        }
    };
    loop {
        match read_key() {
            Key::CtrlC | Key::Eof => {
                if tty {
                    crate::ui::prompts::finish_frame_tty(&[]);
                }
                return None;
            }
            Key::Char('y') | Key::Char('Y') => {
                finish(true);
                return Some(true);
            }
            Key::Char('n') | Key::Char('N') => {
                finish(false);
                return Some(false);
            }
            Key::Char('h') | Key::Char('l') | Key::Left | Key::Right | Key::Tab | Key::Space => {
                value = !value;
                if tty {
                    crate::ui::prompts::print_frame_tty(&frame(value));
                }
            }
            Key::Enter => {
                finish(value);
                return Some(value);
            }
            _ => {}
        }
    }
}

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
        match read_key() {
            Key::CtrlC | Key::Eof => {
                if tty {
                    crate::ui::prompts::finish_frame_tty(&[]);
                }
                return None;
            }
            Key::Down => {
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

fn remove_path(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(md) => {
            if md.file_type().is_symlink() || !md.is_dir() {
                // Windows DeleteFile fails on directory symlinks (including
                // broken ones); remove_dir unlinks the link itself there.
                #[cfg(windows)]
                if md.file_type().is_symlink() {
                    return match std::fs::remove_dir(path) {
                        Ok(()) => Ok(()),
                        Err(_) => std::fs::remove_file(path),
                    };
                }
                std::fs::remove_file(path)
            } else {
                std::fs::remove_dir_all(path)
            }
        }
    }
}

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
            let remaining: Vec<AgentType> = installed_agents
                .into_iter()
                .filter(|a| supports_scope(*a) && !target_agents.contains(a))
                .collect();
            let targets_canonical = target_agents
                .iter()
                .any(|a| get_install_path(skill_name, *a, &scope_options) == canonical_path);

            let mut kept: Vec<AgentType> = Vec::new();
            for agent_key in &remaining {
                let agent_path = get_install_path(skill_name, *agent_key, &scope_options);
                if targets_canonical && agent_path == canonical_path {
                    continue;
                }
                if std::fs::symlink_metadata(&agent_path).is_ok() {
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

pub fn remove_command(
    skill_names: &[String],
    options: &RemoveOptions,
) -> Result<Vec<RemoveSkillResult>> {
    if options.quiet && !is_quiet() {
        return with_quiet_output(|| remove_command(skill_names, options));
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
        return Err(fail_and_exit(diag));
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
        let keys: Vec<String> = lock.skills.keys().cloned().collect();
        let map: HashMap<String, Option<String>> = lock
            .skills
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    if v.source.is_empty() {
                        None
                    } else {
                        Some(v.source.clone())
                    },
                )
            })
            .collect();
        (keys, map)
    } else {
        let lock = read_local_lock(Some(&cwd), false)?;
        let keys: Vec<String> = lock.skills.keys().cloned().collect();
        let map: HashMap<String, Option<String>> = lock
            .skills
            .iter()
            .map(|(k, v)| {
                (
                    k.clone(),
                    if v.source.is_empty() {
                        None
                    } else {
                        Some(v.source.clone())
                    },
                )
            })
            .collect();
        (keys, map)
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
                return Err(fail_and_exit(diag));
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
                    return Err(fail_and_exit(diag));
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
            return Err(fail_and_exit(diag));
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
        return Err(fail_and_exit(diag));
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
            .map(|a| display_name(*a))
            .collect::<Vec<_>>()
            .join(", ");
        for result in &kept {
            let kept_names = result
                .kept_by_agents
                .iter()
                .map(|a| display_name(*a))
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

pub fn parse_remove_options(args: &[String]) -> Result<(Vec<String>, RemoveOptions)> {
    let specs = vec![
        bool_spec("global", Some("g")),
        bool_spec("project", Some("p")),
        bool_spec("yes", Some("y")),
        bool_spec("all", None),
        bool_spec("quiet", Some("q")),
        bool_spec("no-lockfile", None),
        bool_spec("no-config", None),
        spec("skill", "list", Some("s"), Some("a skill name"), false),
        spec("agent", "list", Some("a"), Some("an agent name"), false),
    ];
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
            lockfile: false,
            no_config: value_bool(values, "no-config"),
        },
    ))
}
