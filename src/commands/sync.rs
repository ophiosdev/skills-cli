use crate::agents::definitions::{
    detect_installed_agents, get_agent, get_agent_ids, get_non_universal_agents,
    get_universal_agents, get_visible_universal_agents,
};
use crate::agents::detect::detect_agent;
use crate::agents::installer::{
    get_canonical_path, get_canonical_skills_dir, get_install_path, install_skill_for_agent,
    sanitize_name, should_skip_project_agent_dir, InstallOptions,
};
use crate::commands::add::pipeline::{
    clear_placement_side_channels, fetch_sources, get_project_lock_source, install_fetched_select,
    project_placement, record_project_lock_ex, release_source, rename_skill,
    set_create_missing_roots, source_skill_hash, SourceRequest,
};
use crate::commands::args::{
    bool_spec, spec, value_bool, value_list, verify_cli_args, ParseCliArgsOptions,
};
use crate::config::loader::{get_raw_config_value, load_config_layers, InternalLoadConfigOptions};
use crate::diagnostics::{format_error, warn, Diagnostic, Result};
use crate::lock::global::{get_last_selected_agents, save_selected_agents};
use crate::lock::local::{
    add_skills_to_local_lock, compute_skill_folder_hash, frozen_lockfile_error, lock_change_reason,
    read_local_lock, remove_skill_from_local_lock, LocalSkillLockEntry, LocalSkillLockFile,
};
use crate::skills::discovery::{has_skill_md, parse_skill_md, ParseSkillMdOptions};
use crate::skills::package_field::parse_skills_field;
use crate::types::{AgentType, InstallMode, ParsedSource, Skill, SkillsConfig};
use crate::ui::color::{HIDE_CURSOR, PC};
use crate::ui::format::shorten_path;
use crate::ui::prompts::{
    agent_detected_note, clack_blank_line, clack_cancel, clack_intro, clack_log_error,
    clack_log_info, clack_log_message, clack_log_success, clack_log_warn, clack_note, clack_outro,
    ClackSpinner,
};
use crate::utils::gitignore::{
    has_symlink_parent_dir, update_sync_gitignore, GitignoreMode, SyncedSkillPath,
    UpdateSyncGitignoreOptions,
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::{Component, Path, PathBuf};
use std::time::Duration;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SyncOptions {
    pub agent: Option<Vec<String>>,
    pub yes: bool,
    pub copy: bool,
    pub symlink: bool,
    pub dry_run: bool,
    pub cleanup: bool,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub remote: bool,
    pub recursive: bool,
    pub frozen_lockfile: bool,
    pub gitignore: Option<GitignoreMode>,
    pub no_config: bool,
}

fn diag(code: &str, message: String) -> Diagnostic {
    Diagnostic::new(code, message)
}

fn display_name(agent: AgentType) -> String {
    get_agent(agent)
        .map(|c| c.display_name)
        .unwrap_or_else(|| agent.as_str().to_string())
}

// ---------------------------------------------------------------------------
// Glob matching (posix.matchesGlob subset)
// ---------------------------------------------------------------------------

fn segment_match(pattern: &str, text: &str) -> bool {
    // Expand {a,b} alternatives first.
    if let Some(open) = pattern.find('{') {
        if let Some(close_rel) = pattern[open..].find('}') {
            let close = open + close_rel;
            let inner = &pattern[open + 1..close];
            for alt in inner.split(',') {
                let expanded = format!("{}{}{}", &pattern[..open], alt, &pattern[close + 1..]);
                if segment_match(&expanded, text) {
                    return true;
                }
            }
            return false;
        }
    }
    let p: Vec<char> = pattern.chars().collect();
    let t: Vec<char> = text.chars().collect();
    fn inner(p: &[char], t: &[char]) -> bool {
        if p.is_empty() {
            return t.is_empty();
        }
        match p[0] {
            '*' => {
                for skip in 0..=t.len() {
                    if inner(&p[1..], &t[skip..]) {
                        return true;
                    }
                }
                false
            }
            '?' => !t.is_empty() && inner(&p[1..], &t[1..]),
            '[' => {
                if t.is_empty() {
                    return false;
                }
                let mut i = 1;
                let negated = i < p.len() && (p[i] == '!' || p[i] == '^');
                if negated {
                    i += 1;
                }
                let mut matched = false;
                let mut first = true;
                while i < p.len() && (p[i] != ']' || first) {
                    first = false;
                    if i + 2 < p.len() && p[i + 1] == '-' && p[i + 2] != ']' {
                        if p[i] <= t[0] && t[0] <= p[i + 2] {
                            matched = true;
                        }
                        i += 3;
                    } else {
                        if p[i] == t[0] {
                            matched = true;
                        }
                        i += 1;
                    }
                }
                if i >= p.len() {
                    return p[0] == t[0] && inner(&p[1..], &t[1..]);
                }
                (matched != negated) && inner(&p[i + 1..], &t[1..])
            }
            c => !t.is_empty() && t[0] == c && inner(&p[1..], &t[1..]),
        }
    }
    inner(&p, &t)
}

fn glob_match(pattern: &str, text: &str) -> bool {
    let pat_segs: Vec<&str> = pattern.split('/').collect();
    let text_segs: Vec<&str> = text.split('/').collect();
    fn rec(pat: &[&str], text: &[&str]) -> bool {
        if pat.is_empty() {
            return text.is_empty();
        }
        if pat[0] == "**" {
            for skip in 0..=text.len() {
                if rec(&pat[1..], &text[skip..]) {
                    return true;
                }
            }
            return false;
        }
        if text.is_empty() {
            return false;
        }
        segment_match(pat[0], text[0]) && rec(&pat[1..], &text[1..])
    }
    rec(&pat_segs, &text_segs)
}

// ---------------------------------------------------------------------------
// Path helpers
// ---------------------------------------------------------------------------

fn path_components(p: &Path) -> Vec<String> {
    p.components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            Component::RootDir => Some("/".to_string()),
            _ => None,
        })
        .collect()
}

fn relative_posix(cwd: &Path, target: &Path) -> String {
    let base = path_components(cwd);
    let tgt = path_components(target);
    let common = base.iter().zip(&tgt).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<String> = Vec::with_capacity((base.len() - common) + (tgt.len() - common));
    for _ in common..base.len() {
        parts.push("..".to_string());
    }
    for part in &tgt[common..] {
        parts.push(part.clone());
    }
    if parts.is_empty() {
        ".".to_string()
    } else {
        parts.join("/")
    }
}

fn resolve_lexical(base: &Path, target: &Path) -> PathBuf {
    let joined = if target.is_absolute() {
        target.to_path_buf()
    } else {
        base.join(target)
    };
    let mut out = PathBuf::new();
    for comp in joined.components() {
        match comp {
            Component::RootDir => out.push(Path::new("/")),
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            Component::Normal(s) => out.push(s),
            Component::Prefix(p) => out.push(p.as_os_str()),
        }
    }
    out
}

fn is_under_node_modules(path_str: &str) -> bool {
    path_str.split(['/', '\\']).any(|seg| seg == "node_modules")
}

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

// ---------------------------------------------------------------------------
// Prompt reading (shared within this command)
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

struct SelectItem {
    value: String,
    label: String,
}

fn prompt_search_multiselect(
    message: &str,
    items: &[SelectItem],
    locked: &[SelectItem],
    initial: &HashSet<String>,
) -> Option<Vec<String>> {
    let _raw_guard = crate::ui::prompts::RawModeGuard::new();
    crate::ui::prompts::discard_pending_terminal_events();
    let mut selected: HashSet<String> = initial.clone();
    let mut query = String::new();
    let mut cursor = 0usize;
    let filtered = |query: &str| -> Vec<usize> {
        if query.is_empty() {
            return (0..items.len()).collect();
        }
        let lower = query.to_lowercase();
        items
            .iter()
            .enumerate()
            .filter(|(_, it)| {
                it.label.to_lowercase().contains(&lower) || it.value.to_lowercase().contains(&lower)
            })
            .map(|(i, _)| i)
            .collect()
    };
    let tty = crate::ui::prompts::stdout_is_tty();
    let eol = if tty { "\r\n" } else { "\n" };
    let render = |selected: &HashSet<String>, query: &str, cursor: usize, filtered: &[usize]| {
        // TTY: frame-managed in-place redraw. Pipe: stacked prints (unchanged).
        let mut lines: Vec<String> = vec![format!("◆  {message}")];
        if !locked.is_empty() {
            lines.push("│".to_string());
            lines.push(
                "│  ── Universal (.agents/skills) ── always included ────────────".to_string(),
            );
            for item in locked {
                lines.push(format!("│    • {}", item.label));
            }
            lines.push("│".to_string());
            lines.push("│  ── Additional agents ──────────────────────────────".to_string());
        }
        if tty {
            lines.push(format!(
                "│  Search: {}{}",
                query,
                crate::ui::color::PC.inverse(" ")
            ));
        } else {
            lines.push(format!("│  Search: {query}"));
        }
        lines.push("│  ↑↓ move, space select, ctrl+a select all, enter confirm".to_string());
        lines.push("│".to_string());
        for (pos, idx) in filtered.iter().enumerate() {
            let item = &items[*idx];
            let pointer = if pos == cursor { "❯" } else { " " };
            let mark = if selected.contains(&item.value) {
                "●"
            } else {
                "○"
            };
            lines.push(format!("│ {} {} {}", pointer, mark, item.label));
        }
        if tty {
            crate::ui::prompts::print_frame_tty(&lines);
        } else {
            for line in &lines {
                print!("{line}{eol}");
            }
            let _ = std::io::stdout().flush();
        }
    };
    let mut filtered_list = filtered(&query);
    render(&selected, &query, cursor, &filtered_list);
    loop {
        match read_key() {
            Key::CtrlC | Key::Eof => {
                if tty {
                    crate::ui::prompts::finish_frame_tty(&[]);
                }
                return None;
            }
            Key::Enter => {
                let mut out: Vec<String> = locked.iter().map(|i| i.value.clone()).collect();
                for item in items {
                    if selected.contains(&item.value) {
                        out.push(item.value.clone());
                    }
                }
                if tty {
                    let mut labels: Vec<&str> = locked.iter().map(|i| i.label.as_str()).collect();
                    labels.extend(
                        items
                            .iter()
                            .filter(|i| selected.contains(&i.value))
                            .map(|i| i.label.as_str()),
                    );
                    crate::ui::prompts::finish_frame_tty(&[
                        format!("◆  {message}"),
                        format!("│  {}", labels.join(", ")),
                    ]);
                }
                return Some(out);
            }
            Key::Down => {
                if !filtered_list.is_empty() && cursor + 1 < filtered_list.len() {
                    cursor += 1;
                }
            }
            Key::Up => cursor = cursor.saturating_sub(1),
            Key::Space => {
                if let Some(idx) = filtered_list.get(cursor).copied() {
                    let value = items[idx].value.clone();
                    if !selected.remove(&value) {
                        selected.insert(value);
                    }
                }
            }
            Key::CtrlA => {
                let all_selected = filtered_list
                    .iter()
                    .all(|idx| selected.contains(&items[*idx].value));
                for idx in &filtered_list {
                    let value = items[*idx].value.clone();
                    if all_selected {
                        selected.remove(&value);
                    } else {
                        selected.insert(value);
                    }
                }
            }
            Key::Backspace => {
                query.pop();
                cursor = 0;
                filtered_list = filtered(&query);
            }
            Key::Char(c) => {
                query.push(c);
                cursor = 0;
                filtered_list = filtered(&query);
            }
            Key::Other => {
                // Escape key with no following sequence reads as Other via
                // unread path; treat a lone ESC byte handled in read_key as
                // cancel via Eof only. Ignore others.
                continue;
            }
            _ => continue,
        }
        render(&selected, &query, cursor, &filtered_list);
    }
}

/// Agent selection prompt mirroring add/targets promptWithUniversalLocked:
/// history preselection, locked universal agents, selection saved.
fn prompt_agents_sync(
    selectable: &[AgentType],
    fallback_selected: &[AgentType],
) -> Option<Vec<AgentType>> {
    let _raw_guard = crate::ui::prompts::RawModeGuard::new();
    crate::ui::prompts::discard_pending_terminal_events();
    let items: Vec<SelectItem> = selectable
        .iter()
        .map(|a| SelectItem {
            value: a.as_str().to_string(),
            label: display_name(*a),
        })
        .collect();
    let locked: Vec<SelectItem> = get_visible_universal_agents()
        .iter()
        .map(|a| SelectItem {
            value: a.as_str().to_string(),
            label: display_name(*a),
        })
        .collect();
    let valid_values: HashSet<String> = items.iter().map(|i| i.value.clone()).collect();
    let history = get_last_selected_agents()
        .ok()
        .flatten()
        .unwrap_or_default()
        .into_iter()
        .filter(|v| valid_values.contains(v))
        .collect::<Vec<String>>();
    let initial: HashSet<String> = if !history.is_empty() {
        history.into_iter().collect()
    } else {
        fallback_selected
            .iter()
            .map(|a| a.as_str().to_string())
            .filter(|v| valid_values.contains(v))
            .collect()
    };
    let selected = prompt_search_multiselect(
        "Which agents do you want to install to?",
        &items,
        &locked,
        &initial,
    )?;
    let _ = save_selected_agents(&selected);
    Some(
        selected
            .iter()
            .filter_map(|v| AgentType::from_str_id(v))
            .collect(),
    )
}

// ---------------------------------------------------------------------------
// Config helpers
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Default)]
struct AgentsCfg {
    include: Option<Vec<String>>,
    exclude: Vec<String>,
    default: Vec<String>,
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
        default: get_list("default"),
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
    let loaded = crate::diagnostics::with_warnings(|| {
        load_config_layers(&InternalLoadConfigOptions {
            cwd: Some(cwd.to_path_buf()),
            ..Default::default()
        })
    });
    loaded.ok().map(|l| l.config)
}

// ---------------------------------------------------------------------------
// Package discovery
// ---------------------------------------------------------------------------

const DEPENDENCY_FIELDS: &[&str] = &[
    "dependencies",
    "devDependencies",
    "optionalDependencies",
    "peerDependencies",
];

#[derive(Debug, Clone)]
struct PackageSkill {
    skill: Skill,
    package_name: String,
    package_version: Option<String>,
    skill_path: String,
    via: Option<String>,
    depth: usize,
}

#[derive(Debug, Clone)]
struct FieldReq {
    source: String,
    skills: Vec<String>,
    parsed: ParsedSource,
    via: String,
    declarers: Vec<String>,
}

type PackageJson = HashMap<String, Value>;

fn read_package_json(dir: &Path) -> Option<PackageJson> {
    let text = std::fs::read_to_string(dir.join("package.json")).ok()?;
    let value: Value = serde_json::from_str(&text).ok()?;
    value.as_object().map(|m| m.clone().into_iter().collect())
}

fn pkg_string(pkg: &PackageJson, key: &str) -> Option<String> {
    pkg.get(key).and_then(|v| v.as_str()).map(|s| s.to_string())
}

fn links_into_node_modules(dest: &Path) -> bool {
    let Ok(md) = std::fs::symlink_metadata(dest) else {
        return false;
    };
    if !md.file_type().is_symlink() {
        return false;
    }
    let Ok(target) = std::fs::read_link(dest) else {
        return false;
    };
    let parent = dest.parent().unwrap_or(Path::new(""));
    let resolved = resolve_lexical(parent, &target);
    is_under_node_modules(&resolved.to_string_lossy())
}

fn discover_package_skills(
    pkg_dir: &Path,
    package_name: &str,
    depth: usize,
    via: Option<String>,
) -> Vec<PackageSkill> {
    let Some(pkg) = read_package_json(pkg_dir) else {
        return Vec::new();
    };
    let version = pkg_string(&pkg, "version");
    if has_skill_md(pkg_dir) {
        if let Ok(Some(skill)) =
            parse_skill_md(&pkg_dir.join("SKILL.md"), &ParseSkillMdOptions::default())
        {
            return vec![PackageSkill {
                skill,
                package_name: package_name.to_string(),
                package_version: version,
                skill_path: "SKILL.md".to_string(),
                via,
                depth,
            }];
        }
    }
    let mut out = Vec::new();
    for container in ["skills", "dist/skills"] {
        let dir = pkg_dir.join(container);
        let mut names: Vec<String> = match std::fs::read_dir(&dir) {
            Ok(entries) => entries
                .flatten()
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .collect(),
            Err(_) => Vec::new(),
        };
        names.sort();
        for name in names {
            let skill_dir = dir.join(&name);
            let md = skill_dir.join("SKILL.md");
            if let Ok(Some(skill)) = parse_skill_md(
                &md,
                &ParseSkillMdOptions {
                    silent_missing: true,
                    ..Default::default()
                },
            ) {
                out.push(PackageSkill {
                    skill,
                    package_name: package_name.to_string(),
                    package_version: version.clone(),
                    skill_path: format!("{container}/{name}/SKILL.md"),
                    via: via.clone(),
                    depth,
                });
            }
        }
    }
    out
}

fn find_installed_package(from: &Path, package_name: &str) -> Option<PathBuf> {
    let mut dir = from.to_path_buf();
    loop {
        let candidate = dir.join("node_modules").join(package_name);
        if candidate.join("package.json").exists() {
            return Some(candidate);
        }
        match dir.parent() {
            Some(parent) if parent != dir => dir = parent.to_path_buf(),
            _ => return None,
        }
    }
}

fn find_workspace_packages(cwd: &Path, pkg: &PackageJson) -> Vec<PathBuf> {
    let mut patterns: Vec<String> = Vec::new();
    if let Some(ws) = pkg.get("workspaces") {
        if let Some(arr) = ws.as_array() {
            for v in arr {
                if let Some(s) = v.as_str() {
                    patterns.push(s.to_string());
                }
            }
        } else if let Some(pkgs) = ws.get("packages").and_then(|v| v.as_array()) {
            for v in pkgs {
                if let Some(s) = v.as_str() {
                    patterns.push(s.to_string());
                }
            }
        }
    }
    if let Ok(raw) = std::fs::read_to_string(cwd.join("pnpm-workspace.yaml")) {
        if let Ok(parsed) = serde_yaml::from_str::<Value>(&raw) {
            if let Some(arr) = parsed.get("packages").and_then(|v| v.as_array()) {
                for v in arr {
                    if let Some(s) = v.as_str() {
                        patterns.push(s.to_string());
                    }
                }
            }
        }
    }
    let negated: Vec<String> = patterns
        .iter()
        .filter(|p| p.starts_with('!'))
        .map(|p| p[1..].to_string())
        .collect();
    let included: Vec<String> = patterns
        .into_iter()
        .filter(|p| !p.starts_with('!'))
        .collect();
    let mut dirs: HashSet<PathBuf> = HashSet::new();
    // Walk the tree collecting dirs with package.json (bounded depth).
    fn walk(base: &Path, current: &Path, depth: usize, out: &mut Vec<PathBuf>) {
        if depth > 8 {
            return;
        }
        if current.join("package.json").exists() && current != base {
            out.push(current.to_path_buf());
        }
        if let Ok(entries) = std::fs::read_dir(current) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == "node_modules" || name.starts_with('.') {
                    continue;
                }
                let path = entry.path();
                if path.is_dir() {
                    walk(base, &path, depth + 1, out);
                }
            }
        }
    }
    let mut found_dirs: Vec<PathBuf> = Vec::new();
    walk(cwd, cwd, 0, &mut found_dirs);
    for dir in found_dirs {
        let rel = relative_posix(cwd, &dir);
        if rel == "." || rel.split('/').any(|s| s == "node_modules") {
            continue;
        }
        if negated.iter().any(|p| glob_match(p, &rel)) {
            continue;
        }
        if included.iter().any(|p| glob_match(p, &rel)) {
            dirs.insert(dir);
        }
    }
    let mut out: Vec<PathBuf> = dirs.into_iter().collect();
    out.sort();
    out
}

struct Discovery {
    skills: Vec<PackageSkill>,
    remote: Vec<FieldReq>,
    warnings: Vec<Diagnostic>,
    errors: Vec<Diagnostic>,
}

fn discover_node_modules_skills(cwd: &Path, recursive: bool) -> Discovery {
    let mut warnings: Vec<Diagnostic> = Vec::new();
    let mut errors: Vec<Diagnostic> = Vec::new();
    let mut remote_by_key: HashMap<String, FieldReq> = HashMap::new();
    let mut remote_order: Vec<String> = Vec::new();

    let Some(root_pkg) = read_package_json(cwd) else {
        return Discovery {
            skills: Vec::new(),
            remote: Vec::new(),
            warnings,
            errors,
        };
    };

    let mut skills: Vec<PackageSkill> = Vec::new();
    let mut seen_paths: HashSet<PathBuf> = HashSet::new();
    let mut add_unique = |found: Vec<PackageSkill>, skills: &mut Vec<PackageSkill>| {
        for skill in found {
            let real = std::fs::canonicalize(&skill.skill.path)
                .unwrap_or_else(|_| PathBuf::from(&skill.skill.path));
            if seen_paths.insert(real) {
                skills.push(skill);
            }
        }
    };

    struct Project {
        name: String,
        dir: PathBuf,
        depth: usize,
    }
    let mut projects: Vec<Project> = vec![Project {
        name: ".".to_string(),
        dir: cwd.to_path_buf(),
        depth: 0,
    }];
    if recursive {
        for dir in find_workspace_packages(cwd, &root_pkg) {
            if let Some(pkg) = read_package_json(&dir) {
                projects.push(Project {
                    name: pkg_string(&pkg, "name").unwrap_or_else(|| relative_posix(cwd, &dir)),
                    dir,
                    depth: 1,
                });
            }
        }
    }

    struct Declarer {
        name: String,
        dir: PathBuf,
        depth: usize,
    }
    let mut declarers: Vec<Declarer> = Vec::new();
    for project in &projects {
        let Some(pkg) = read_package_json(&project.dir) else {
            continue;
        };
        let mut dep_names: Vec<String> = Vec::new();
        for field in DEPENDENCY_FIELDS {
            if let Some(obj) = pkg.get(*field).and_then(|v| v.as_object()) {
                for key in obj.keys() {
                    if !dep_names.contains(key) {
                        dep_names.push(key.clone());
                    }
                }
            }
        }
        let mut installed: Vec<(String, PathBuf)> = Vec::new();
        for name in &dep_names {
            if let Some(dir) = find_installed_package(&project.dir, name) {
                installed.push((name.clone(), dir));
            }
        }
        let mut shipped: Vec<PackageSkill> = Vec::new();
        for (name, dir) in &installed {
            shipped.extend(discover_package_skills(dir, name, project.depth, None));
        }
        add_unique(shipped, &mut skills);
        declarers.push(Declarer {
            name: project.name.clone(),
            dir: project.dir.clone(),
            depth: project.depth,
        });
        for (name, dir) in installed {
            declarers.push(Declarer {
                name,
                dir,
                depth: project.depth + 1,
            });
        }
    }

    let mut visited: HashSet<PathBuf> = HashSet::new();
    let mut index = 0;
    while index < declarers.len() {
        let declarer_name = declarers[index].name.clone();
        let declarer_dir = declarers[index].dir.clone();
        let declarer_depth = declarers[index].depth;
        index += 1;
        let Ok(real_dir) = std::fs::canonicalize(&declarer_dir) else {
            continue;
        };
        if !visited.insert(real_dir.clone()) {
            continue;
        }
        let is_root = declarer_name == ".";
        let Some(pkg) = read_package_json(&real_dir) else {
            continue;
        };
        let Some(field) = pkg.get("skills") else {
            continue;
        };
        let Some(entries) = field.as_array() else {
            if is_root {
                errors.push(diag(
                    "SKILLS_PACKAGE_SKILLS_NOT_ARRAY",
                    "package.json: \"skills\" must be an array".to_string(),
                ));
            } else {
                warnings.push(diag(
                    "SKILLS_PACKAGE_SKILLS_NOT_ARRAY",
                    "package.json: \"skills\" must be an array".to_string(),
                ));
            }
            continue;
        };
        let parsed_field = parse_skills_field(entries, &declarer_name).unwrap_or_default();
        if is_root {
            errors.extend(parsed_field.errors.iter().cloned());
        } else {
            warnings.extend(parsed_field.errors.iter().cloned());
        }

        for request in &parsed_field.remote {
            let Some(parsed) = &request.parsed else {
                continue;
            };
            let key = serde_json::json!([parsed.url, parsed.r#ref, parsed.subpath, request.skills])
                .to_string();
            if let Some(existing) = remote_by_key.get_mut(&key) {
                if !existing.declarers.contains(&declarer_name) {
                    existing.declarers.push(declarer_name.clone());
                }
            } else {
                remote_by_key.insert(
                    key.clone(),
                    FieldReq {
                        source: request.source.clone(),
                        skills: request.skills.clone(),
                        parsed: parsed.clone(),
                        via: declarer_name.clone(),
                        declarers: vec![declarer_name.clone()],
                    },
                );
                remote_order.push(key);
            }
        }

        for request in &parsed_field.npm {
            let Some(target_dir) = find_installed_package(&real_dir, &request.package) else {
                let d = diag(
                    "SKILLS_PACKAGE_SKILLS_UNRESOLVED_NPM",
                    format!(
                        "{}: cannot resolve \"npm:{}\"; is it a dependency?",
                        declarer_name, request.package
                    ),
                );
                if is_root {
                    errors.push(d);
                } else {
                    warnings.push(d);
                }
                continue;
            };
            let found = discover_package_skills(
                &target_dir,
                &request.package,
                declarer_depth,
                Some(declarer_name.clone()),
            );
            let matching: Vec<PackageSkill> = found
                .into_iter()
                .filter(|s| {
                    request.skills.is_empty()
                        || request.skills.iter().any(|sel| {
                            sel == Path::new(&s.skill.path)
                                .file_name()
                                .map(|n| n.to_string_lossy().into_owned())
                                .as_deref()
                                .unwrap_or("")
                                || sel == &sanitize_name(&s.skill.name)
                        })
                })
                .collect();
            add_unique(matching, &mut skills);
            declarers.push(Declarer {
                name: request.package.clone(),
                dir: target_dir,
                depth: declarer_depth + 1,
            });
        }
    }

    let remote: Vec<FieldReq> = remote_order
        .iter()
        .filter_map(|k| remote_by_key.remove(k))
        .collect();
    Discovery {
        skills,
        remote,
        warnings,
        errors,
    }
}

// ---------------------------------------------------------------------------
// Lock/destination helpers
// ---------------------------------------------------------------------------

fn is_owned_by_sync(entry: &LocalSkillLockEntry) -> bool {
    entry.source_type == "node_modules" || entry.via.is_some()
}

fn matches_sync_hash(dest: &Path, entry: Option<&LocalSkillLockEntry>) -> bool {
    let Some(entry) = entry else {
        return false;
    };
    if entry.computed_hash.is_empty() && entry.eve_hash.is_none() {
        return false;
    }
    let Ok(hash) = compute_skill_folder_hash(dest) else {
        return false;
    };
    (hash == entry.computed_hash && !entry.computed_hash.is_empty())
        || entry.eve_hash.as_deref() == Some(hash.as_str())
}

fn get_skill_destinations(
    skill_name: &str,
    agent_list: &[AgentType],
    cwd: &Path,
) -> (PathBuf, Vec<PathBuf>) {
    let opts = InstallOptions {
        cwd: Some(cwd.to_path_buf()),
        ..Default::default()
    };
    let canonical = get_canonical_path(skill_name, &opts);
    let mut dests = vec![canonical.clone()];
    for agent in agent_list {
        let p = get_install_path(skill_name, *agent, &opts);
        if !dests.contains(&p) {
            dests.push(p);
        }
    }
    (canonical, dests)
}

fn foreign_dest_reason(
    dest: &Path,
    canonical_dir: &Path,
    entry: Option<&LocalSkillLockEntry>,
    cwd: &Path,
) -> Option<String> {
    let md = std::fs::symlink_metadata(dest).ok()?;
    if md.file_type().is_symlink() {
        let target = std::fs::read_link(dest).ok()?;
        let parent = dest.parent().unwrap_or(Path::new(""));
        let resolved = resolve_lexical(parent, &target);
        if is_under_node_modules(&resolved.to_string_lossy()) || resolved == canonical_dir {
            return None;
        }
        return Some(format!(
            "{} is a symlink to {}",
            shorten_path(dest, cwd),
            shorten_path(&resolved, cwd)
        ));
    }
    let basename = dest
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_default();
    let has_non_ascii = !basename.is_ascii();
    let owned = entry.map(is_owned_by_sync).unwrap_or(false);
    if owned && (!has_non_ascii || matches_sync_hash(dest, entry)) {
        return None;
    }
    Some(format!(
        "{} already exists and was not installed by sync",
        shorten_path(dest, cwd)
    ))
}

fn is_unmanaged_repo_dir(dest: &Path, cwd: &Path, entry: Option<&LocalSkillLockEntry>) -> bool {
    let rel = relative_posix(cwd, dest);
    let first = rel.split('/').next().unwrap_or("").to_string();
    if first.starts_with('.') {
        return false;
    }
    let Ok(md) = std::fs::symlink_metadata(dest) else {
        return false;
    };
    !md.file_type().is_symlink() && !matches_sync_hash(dest, entry)
}

fn lock_entries_for_skill(
    lock: &LocalSkillLockFile,
    sanitized: &str,
) -> Vec<(String, LocalSkillLockEntry)> {
    let mut out: Vec<(String, LocalSkillLockEntry)> = lock
        .skills
        .iter()
        .filter(|(k, _)| sanitize_name(k) == sanitized)
        .map(|(k, v)| (k.clone(), v.clone()))
        .collect();
    out.sort_by(|a, b| a.0.cmp(&b.0));
    out
}

fn find_lock_entry<'a>(
    lock: &'a LocalSkillLockFile,
    sanitized: &str,
) -> Option<&'a LocalSkillLockEntry> {
    let matching: Vec<&LocalSkillLockEntry> = lock
        .skills
        .iter()
        .filter(|(k, _)| sanitize_name(k) == sanitized)
        .map(|(_, v)| v)
        .collect();
    matching
        .iter()
        .find(|e| !is_owned_by_sync(e))
        .copied()
        .or_else(|| matching.into_iter().next())
}

fn blocked_reason(
    name: &str,
    agent_list: &[AgentType],
    entry: Option<&LocalSkillLockEntry>,
    cwd: &Path,
) -> Option<String> {
    if let Some(entry) = entry {
        if !is_owned_by_sync(entry) {
            return Some(format!("installed with `skills add` from {}", entry.source));
        }
    }
    let (canonical, dests) = get_skill_destinations(name, agent_list, cwd);
    for dest in &dests {
        if let Some(reason) = foreign_dest_reason(dest, &canonical, entry, cwd) {
            return Some(reason);
        }
    }
    None
}

#[derive(Debug, Clone)]
struct StaleSkill {
    name: String,
    lock_key: Option<String>,
}

fn process_stale_skills(
    cwd: &Path,
    stale: &[StaleSkill],
    lock: &LocalSkillLockFile,
    apply: bool,
) -> (Vec<String>, HashSet<String>) {
    let mut paths: Vec<String> = Vec::new();
    let mut skipped: HashSet<String> = HashSet::new();
    if stale.is_empty() {
        return (paths, skipped);
    }
    let current_lock: LocalSkillLockFile = if apply {
        read_local_lock(Some(cwd), false).unwrap_or_else(|_| lock.clone())
    } else {
        lock.clone()
    };
    let all_agents = get_agent_ids();
    for stale_skill in stale {
        let entry = stale_skill
            .lock_key
            .as_ref()
            .and_then(|k| lock.skills.get(k));
        if apply
            && lock_entries_for_skill(&current_lock, &stale_skill.name)
                != lock_entries_for_skill(lock, &stale_skill.name)
        {
            skipped.insert(stale_skill.name.clone());
            continue;
        }
        let (canonical, dests) = get_skill_destinations(&stale_skill.name, &all_agents, cwd);
        for dest in &dests {
            if std::fs::symlink_metadata(dest).is_err() {
                continue;
            }
            let unmanaged = *dest != canonical && is_unmanaged_repo_dir(dest, cwd, entry);
            if apply {
                if unmanaged && entry.map(is_owned_by_sync).unwrap_or(false) {
                    warn(&diag(
                        "SKILLS_REMOVE_UNMANAGED_DIR_KEPT",
                        format!(
                            "Kept {}: it is not an unmodified copy installed by skills",
                            shorten_path(dest, cwd)
                        ),
                    ));
                    continue;
                }
                if foreign_dest_reason(dest, &canonical, entry, cwd).is_none() {
                    let _ = remove_path(dest);
                }
            } else if !unmanaged && foreign_dest_reason(dest, &canonical, entry, cwd).is_none() {
                paths.push(relative_posix(cwd, dest));
            }
        }
        if apply {
            if let Some(lock_key) = &stale_skill.lock_key {
                let _ = remove_skill_from_local_lock(lock_key, Some(cwd));
            }
            clack_log_info(&format!(
                "Removed {} {}",
                PC.cyan(&stale_skill.name),
                PC.dim("(no longer provided by a dependency)")
            ));
        }
    }
    (paths, skipped)
}

fn warn_skipped(name: &str, reason: &str, package_name: Option<&str>) {
    match package_name {
        Some(pkg) => clack_log_warn(&format!(
            "Skipped {} {}: {}",
            PC.cyan(name),
            PC.dim(&format!("from {pkg}")),
            reason
        )),
        None => clack_log_warn(&format!("Skipped {}: {}", PC.cyan(name), reason)),
    }
}

// ---------------------------------------------------------------------------
// Pattern filtering
// ---------------------------------------------------------------------------

fn matches_skill_patterns(name: &str, package_name: &str, patterns: &[String]) -> bool {
    patterns.iter().any(|pattern| {
        let (pkg_pat, skill_pat) = match pattern.find('#') {
            Some(i) => (&pattern[..i], &pattern[i + 1..]),
            None => (pattern.as_str(), "**"),
        };
        glob_match(pkg_pat, package_name) && glob_match(skill_pat, &sanitize_name(name))
    })
}

fn allowed_by_filters(name: &str, package_name: &str, options: &SyncOptions) -> bool {
    (options.include.is_empty() || matches_skill_patterns(name, package_name, &options.include))
        && (options.exclude.is_empty()
            || !matches_skill_patterns(name, package_name, &options.exclude))
}

fn remote_allows_skill(request: &FieldReq, name: &str, options: &SyncOptions) -> bool {
    request
        .declarers
        .iter()
        .any(|pkg| allowed_by_filters(name, pkg, options))
}

fn filter_remote_requests(requests: &[FieldReq], options: &SyncOptions) -> Vec<FieldReq> {
    let mut out = Vec::new();
    for request in requests {
        let declarers: Vec<String> = request
            .declarers
            .iter()
            .filter(|name| {
                (options.include.is_empty()
                    || options
                        .include
                        .iter()
                        .any(|p| glob_match(p.split('#').next().unwrap_or(p), name)))
                    && !options
                        .exclude
                        .iter()
                        .any(|p| !p.contains('#') && glob_match(p, name))
            })
            .cloned()
            .collect();
        if declarers.is_empty() {
            continue;
        }
        let filtered = FieldReq {
            source: request.source.clone(),
            skills: request.skills.clone(),
            parsed: request.parsed.clone(),
            via: declarers[0].clone(),
            declarers: declarers.clone(),
        };
        if filtered.skills.is_empty() {
            out.push(filtered);
            continue;
        }
        let skills: Vec<String> = filtered
            .skills
            .iter()
            .filter(|name| remote_allows_skill(&filtered, name, options))
            .cloned()
            .collect();
        if !skills.is_empty() {
            out.push(FieldReq { skills, ..filtered });
        }
    }
    out
}

fn is_from_request(entry: &LocalSkillLockEntry, request: &FieldReq) -> bool {
    entry.via.is_some()
        && entry.source == get_project_lock_source(&request.parsed)
        && entry.r#ref == request.parsed.r#ref
}

fn posix_basename(p: &str) -> String {
    let trimmed = p.trim_end_matches('/');
    trimmed.rsplit('/').next().unwrap_or("").to_string()
}

fn posix_dirname(p: &str) -> String {
    let trimmed = p.trim_end_matches('/');
    match trimmed.rfind('/') {
        Some(0) => "/".to_string(),
        Some(i) => trimmed[..i].to_string(),
        None => ".".to_string(),
    }
}

fn selects_locked_skill(selected: &str, name: &str, entry: &LocalSkillLockEntry) -> bool {
    sanitize_name(selected) == sanitize_name(entry.skill_name.as_deref().unwrap_or(name))
        || selected == posix_basename(&posix_dirname(entry.skill_path.as_deref().unwrap_or("")))
}

fn requests_locked_skill(request: &FieldReq, name: &str, entry: &LocalSkillLockEntry) -> bool {
    is_from_request(entry, request)
        && (request.skills.is_empty()
            || request
                .skills
                .iter()
                .any(|s| selects_locked_skill(s, name, entry)))
}

// ---------------------------------------------------------------------------
// .gitignore sync
// ---------------------------------------------------------------------------

#[derive(Default)]
struct SyncGitignoreExtra {
    dry_run: Option<bool>,
    extra_active: Vec<String>,
    pruned_skills: Vec<String>,
    pruned_paths: Vec<String>,
    planned_paths: Vec<SyncedSkillPath>,
}

fn record_path_flag(map: &mut HashMap<String, bool>, rel: &str, is_dir: bool) {
    if !rel.is_empty() && !rel.starts_with("..") {
        let prev = map.get(rel).copied().unwrap_or(is_dir);
        map.insert(rel.to_string(), prev && is_dir);
    }
}

fn sync_gitignore(
    cwd: &Path,
    local_lock: &LocalSkillLockFile,
    gitignore_mode: GitignoreMode,
    frozen: bool,
    options: &SyncOptions,
    extra: SyncGitignoreExtra,
) {
    let dry_run = extra.dry_run.unwrap_or(options.dry_run);
    if gitignore_mode == GitignoreMode::Off || (gitignore_mode == GitignoreMode::Managed && frozen)
    {
        return;
    }
    let result_inner = {
        let current_lock = read_local_lock(Some(cwd), false).unwrap_or_else(|_| local_lock.clone());
        let mut lock_by_name: HashMap<String, LocalSkillLockEntry> = HashMap::new();
        let mut active: HashSet<String> = HashSet::new();
        let mut preserved: HashSet<String> = HashSet::new();
        for (key, entry) in &current_lock.skills {
            let sanitized = sanitize_name(key);
            lock_by_name.insert(sanitized.clone(), entry.clone());
            if is_owned_by_sync(entry) {
                active.insert(sanitized);
            } else {
                preserved.insert(sanitized);
            }
        }
        let canonical_base = get_canonical_skills_dir(false, Some(cwd));
        if let Ok(entries) = std::fs::read_dir(&canonical_base) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if links_into_node_modules(&canonical_base.join(&name)) {
                    active.insert(name);
                }
            }
        }
        for name in &extra.extra_active {
            active.insert(sanitize_name(name));
        }
        if dry_run {
            for name in &extra.pruned_skills {
                active.remove(&sanitize_name(name));
            }
        }
        let all_agents = get_agent_ids();
        let mut flags: HashMap<String, bool> = HashMap::new();
        for name in &active {
            let (canonical, dests) = get_skill_destinations(name, &all_agents, cwd);
            let entry = lock_by_name.get(name);
            for dest in &dests {
                let Ok(md) = std::fs::symlink_metadata(dest) else {
                    continue;
                };
                if has_symlink_parent_dir(dest, cwd) {
                    continue;
                }
                if foreign_dest_reason(dest, &canonical, entry, cwd).is_none() {
                    record_path_flag(&mut flags, &relative_posix(cwd, dest), md.is_dir());
                }
            }
        }
        for planned in &extra.planned_paths {
            record_path_flag(&mut flags, &planned.rel_path, planned.is_dir);
        }
        let synced_paths: Vec<SyncedSkillPath> = flags
            .into_iter()
            .map(|(rel_path, is_dir)| SyncedSkillPath { rel_path, is_dir })
            .collect();
        let mut known: HashSet<String> = HashSet::new();
        known.insert(relative_posix(cwd, &canonical_base));
        for agent in get_agent_ids() {
            let dir = get_agent(agent)
                .map(|c| c.skills_dir.trim_end_matches('/').to_string())
                .unwrap_or_default();
            known.insert(dir);
        }
        let pruned_set: HashSet<String> = extra.pruned_paths.iter().cloned().collect();
        update_sync_gitignore(&UpdateSyncGitignoreOptions {
            cwd: cwd.to_path_buf(),
            mode: gitignore_mode,
            frozen,
            dry_run,
            current_paths: synced_paths,
            active_skill_names: active,
            preserved_skill_names: preserved,
            pruned_paths: pruned_set,
            known_skills_dirs: known,
        })
    };

    match result_inner {
        Ok(result) => {
            if result.status == "malformed" {
                clack_log_warn(&format!(
                    "Skipped updating {}: found # skills:start without matching # skills:end",
                    PC.cyan(".gitignore")
                ));
                return;
            }
            if result.status != "created" && result.status != "updated" {
                return;
            }
            let mut parts: Vec<String> = Vec::new();
            if !result.added.is_empty() {
                parts.push(format!("+{}", result.added.len()));
            }
            if !result.removed.is_empty() {
                parts.push(format!("-{}", result.removed.len()));
            }
            let verb = match (result.status.as_str(), dry_run) {
                ("created", true) => "Would create",
                ("created", false) => "Created",
                (_, true) => "Would update",
                _ => "Updated",
            };
            let suffix = if parts.is_empty() {
                String::new()
            } else {
                format!(" {}", PC.dim(&format!("({})", parts.join(", "))))
            };
            clack_log_info(&format!("{} {}{}", verb, PC.cyan(".gitignore"), suffix));
        }
        Err(e) => {
            clack_log_warn(&format!("Could not update .gitignore: {}", e.message));
        }
    }
}

fn create_symlink_to(target: &Path, link: &Path) -> std::io::Result<()> {
    if let Some(parent) = link.parent() {
        std::fs::create_dir_all(parent)?;
    }
    #[cfg(unix)]
    {
        std::os::unix::fs::symlink(target, link)
    }
    #[cfg(windows)]
    {
        if target.is_dir() {
            std::os::windows::fs::symlink_dir(target, link)
        } else {
            std::os::windows::fs::symlink_file(target, link)
        }
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (target, link);
        Err(std::io::Error::new(
            std::io::ErrorKind::Unsupported,
            "symlink",
        ))
    }
}

/// upstream installer 'link' mode: canonical dir symlinks to the packaged source,
/// agent dirs symlink to the canonical dir.
fn install_linked_skill(skill: &Skill, agent: AgentType, cwd: &Path) -> Result<PathBuf> {
    let opts = InstallOptions {
        cwd: Some(cwd.to_path_buf()),
        ..Default::default()
    };
    let canonical = get_canonical_path(&skill.name, &opts);
    let source = PathBuf::from(&skill.path);
    let source_abs = if source.is_absolute() {
        source.clone()
    } else {
        cwd.join(&source)
    };
    let canonical_ok = match std::fs::symlink_metadata(&canonical) {
        Ok(md) if md.file_type().is_symlink() => match std::fs::read_link(&canonical) {
            Ok(target) => {
                let resolved =
                    resolve_lexical(canonical.parent().unwrap_or(Path::new("")), &target);
                resolved == source_abs
            }
            Err(_) => false,
        },
        Ok(_) => false,
        Err(_) => false,
    };
    if !canonical_ok {
        if std::fs::symlink_metadata(&canonical).is_ok() {
            remove_path(&canonical).map_err(|e| diag("SKILLS_INSTALL_FAILED", e.to_string()))?;
        }
        create_symlink_to(&source_abs, &canonical)
            .map_err(|e| diag("SKILLS_INSTALL_FAILED", e.to_string()))?;
    }
    let agent_dir = get_install_path(&skill.name, agent, &opts);
    // Universal agents install straight into the canonical dir: linking
    // canonical -> canonical would replace the source link with a loop.
    if agent_dir == canonical {
        return Ok(agent_dir);
    }
    if should_skip_project_agent_dir(agent, false, cwd, false) {
        return Ok(agent_dir);
    }
    if std::fs::symlink_metadata(&agent_dir).is_ok() {
        remove_path(&agent_dir).map_err(|e| diag("SKILLS_INSTALL_FAILED", e.to_string()))?;
    }
    create_symlink_to(&canonical, &agent_dir)
        .map_err(|e| diag("SKILLS_INSTALL_FAILED", e.to_string()))?;
    Ok(agent_dir)
}

fn pause_sync_seam() {
    let Ok(dir) = std::env::var("SKILLS_SYNC_PAUSE_DIR") else {
        return;
    };
    if dir.is_empty() {
        return;
    }
    let base = PathBuf::from(&dir);
    let _ = std::fs::create_dir_all(&base);
    let _ = std::fs::write(base.join("ready"), "");
    let start = std::time::Instant::now();
    while !base.join("go").exists() {
        if start.elapsed() > Duration::from_secs(120) {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
}

fn frozen_from_args(args: &[String], options: &SyncOptions) -> bool {
    let mut last: Option<bool> = None;
    for arg in args {
        if arg == "--frozen-lockfile" {
            last = Some(true);
        } else if arg == "--no-frozen-lockfile" {
            last = Some(false);
        }
    }
    match last {
        Some(v) => v,
        None => options.frozen_lockfile || crate::utils::ci::is_ci(),
    }
}

// ---------------------------------------------------------------------------
// runSync
// ---------------------------------------------------------------------------

pub fn run_sync(args: &[String], options: &SyncOptions) -> Result<i32> {
    let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."));
    let mut opts = options.clone();
    let mut yes = opts.yes;

    let detected_agent = detect_agent();
    if let Some(agent) = detected_agent {
        yes = true;
        if opts.agent.as_ref().map(|a| a.is_empty()).unwrap_or(true) {
            let mut list = vec![agent];
            for u in get_universal_agents() {
                if !list.contains(&u) {
                    list.push(u);
                }
            }
            opts.agent = Some(list.iter().map(|a| a.as_str().to_string()).collect());
        }
    }
    println!();
    match detected_agent {
        Some(agent) => clack_log_info(&agent_detected_note(agent.as_str(), "installing")),
        None => clack_intro(&PC.bg_cyan(&PC.black(" skills sync "))),
    }

    let config = load_config_silent(&cwd, opts.no_config);
    let agents_cfg = config.as_ref().map(agents_cfg);
    let frozen = frozen_from_args(args, options);

    let mut spinner = ClackSpinner::new();
    spinner.start_with("Scanning node_modules for skills…");
    let discovery = discover_node_modules_skills(&cwd, opts.recursive);
    if !discovery.errors.is_empty() {
        spinner.stop(&PC.red("Invalid skills field"));
        for error in &discovery.errors {
            clack_log_error(&format_error(error));
        }
        clack_outro(&PC.red("Fix the \"skills\" field in package.json and run sync again."));
        return Ok(1);
    }

    let discovered_skills: Vec<PackageSkill> = discovery
        .skills
        .iter()
        .filter(|s| allowed_by_filters(&s.skill.name, &s.package_name, &opts))
        .cloned()
        .collect();
    let filtered_remote = filter_remote_requests(&discovery.remote, &opts);

    if discovered_skills.is_empty() {
        spinner.stop(&PC.yellow("No skills found in node_modules"));
    } else {
        spinner.stop(&format!(
            "Found {} skill{} in node_modules",
            PC.green(&discovered_skills.len().to_string()),
            if discovered_skills.len() == 1 {
                ""
            } else {
                "s"
            }
        ));
    }
    for warning in &discovery.warnings {
        clack_log_warn(&format_error(warning));
    }

    let mut local_lock = read_local_lock(Some(&cwd), false)?;
    // Test seam: pause after the initial lock read, before any lock write.
    pause_sync_seam();

    let gitignore_mode: GitignoreMode = match opts.gitignore {
        Some(m) => m,
        None => match config
            .as_ref()
            .and_then(|c| get_raw_config_value(c, "gitignore"))
        {
            Some(Value::Bool(false)) => GitignoreMode::Off,
            Some(Value::String(s)) if s == "always" => GitignoreMode::All,
            _ => GitignoreMode::Managed,
        },
    };

    // Stale skills
    let mut stale_skills: Vec<StaleSkill> = Vec::new();
    if opts.cleanup {
        let active_discovered: HashSet<String> = discovered_skills
            .iter()
            .map(|s| sanitize_name(&s.skill.name))
            .collect();
        let canonical_base = get_canonical_skills_dir(false, Some(&cwd));
        let mut stale_keys: HashMap<String, String> = HashMap::new();
        let mut non_stale: HashSet<String> = HashSet::new();
        for (key, entry) in &local_lock.skills {
            let still_requested = filtered_remote.iter().any(|req| {
                requests_locked_skill(req, key, entry) && remote_allows_skill(req, key, &opts)
            });
            let keep_remote =
                entry.source_type != "node_modules" && (!opts.remote || still_requested);
            if is_owned_by_sync(entry) && !keep_remote {
                stale_keys.insert(sanitize_name(key), key.clone());
            } else {
                non_stale.insert(sanitize_name(key));
            }
        }
        let mut candidates: HashSet<String> = stale_keys.keys().cloned().collect();
        if let Ok(entries) = std::fs::read_dir(&canonical_base) {
            for entry in entries.flatten() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if links_into_node_modules(&canonical_base.join(&name)) {
                    candidates.insert(name);
                }
            }
        }
        let mut names: Vec<String> = candidates
            .into_iter()
            .filter(|n| !active_discovered.contains(n) && !non_stale.contains(n))
            .collect();
        names.sort();
        stale_skills = names
            .into_iter()
            .map(|name| StaleSkill {
                lock_key: stale_keys.get(&name).cloned(),
                name,
            })
            .collect();
        if frozen && !stale_skills.is_empty() {
            let reasons: Vec<String> = stale_skills
                .iter()
                .map(|s| format!("{} is no longer provided by a dependency", s.name))
                .collect();
            clack_log_error(&frozen_lockfile_error(&reasons).message);
            return Ok(1);
        }
    }

    let is_remote_already_installed = |request: &FieldReq, lock: &LocalSkillLockFile| -> bool {
        let mut installed_names: HashSet<String> = HashSet::new();
        for (name, entry) in &lock.skills {
            if is_from_request(entry, request) {
                let opts2 = InstallOptions {
                    cwd: Some(cwd.clone()),
                    ..Default::default()
                };
                if get_canonical_path(name, &opts2).exists() {
                    installed_names
                        .insert(sanitize_name(entry.skill_name.as_deref().unwrap_or(name)));
                }
            }
        }
        if request.skills.is_empty() {
            !installed_names.is_empty()
        } else {
            request
                .skills
                .iter()
                .all(|s| installed_names.contains(&sanitize_name(s)))
        }
    };

    let remote_with_idx: Vec<(usize, FieldReq)> = filtered_remote
        .iter()
        .enumerate()
        .filter(|(_, req)| opts.remote && !is_remote_already_installed(req, &local_lock))
        .map(|(i, r)| (i, r.clone()))
        .collect();
    let remote_requests: Vec<FieldReq> = remote_with_idx.iter().map(|(_, r)| r.clone()).collect();
    let already_idx: HashSet<usize> = remote_with_idx.iter().map(|(i, _)| *i).collect();

    let mut cached_remote: Vec<(Skill, String)> = Vec::new();
    if opts.remote {
        let shipped: HashSet<String> = discovered_skills
            .iter()
            .map(|s| sanitize_name(&s.skill.name))
            .collect();
        for (name, entry) in &local_lock.skills {
            let matches_cached = filtered_remote.iter().enumerate().any(|(i, req)| {
                !already_idx.contains(&i)
                    && requests_locked_skill(req, name, entry)
                    && remote_allows_skill(req, name, &opts)
            });
            if shipped.contains(&sanitize_name(name)) || !matches_cached {
                continue;
            }
            let opts2 = InstallOptions {
                cwd: Some(cwd.clone()),
                ..Default::default()
            };
            let md_path = get_canonical_path(name, &opts2).join("SKILL.md");
            if let Ok(Some(skill)) = parse_skill_md(&md_path, &ParseSkillMdOptions::default()) {
                cached_remote.push((skill, entry.source.clone()));
            }
        }
    }

    let has_candidates =
        !discovered_skills.is_empty() || !remote_requests.is_empty() || !cached_remote.is_empty();
    if !has_candidates && stale_skills.is_empty() {
        if !local_lock.skills.is_empty() {
            clack_log_message(&format!(
                "{} skill(s) in skills-lock.json are restored with `skills install`, not sync. Sync installs skills published by node_modules packages.",
                local_lock.skills.len()
            ));
        }
        sync_gitignore(
            &cwd,
            &local_lock,
            gitignore_mode,
            frozen,
            &opts,
            SyncGitignoreExtra::default(),
        );
        clack_outro(&PC.dim("Nothing to sync."));
        return Ok(0);
    }

    for skill in &discovered_skills {
        clack_log_info(&format!(
            "{} {}",
            PC.cyan(&skill.skill.name),
            PC.dim(&format!("from {}", skill.package_name))
        ));
        if !skill.skill.description.is_empty() {
            clack_log_message(&PC.dim(&format!("  {}", skill.skill.description)));
        }
    }

    // Agent selection
    let universal_agents = get_universal_agents();
    let filter_allowed = |list: &[AgentType]| -> Vec<AgentType> {
        match &agents_cfg {
            Some(cfg) => list
                .iter()
                .copied()
                .filter(|a| agent_allowed(a, cfg))
                .collect(),
            None => list.to_vec(),
        }
    };
    let requested_agents: Option<Vec<String>> = opts.agent.clone().or_else(|| {
        agents_cfg.as_ref().and_then(|c| {
            if c.default.is_empty() {
                None
            } else {
                Some(c.default.clone())
            }
        })
    });

    let target_agents: Vec<AgentType> = if !has_candidates {
        Vec::new()
    } else if requested_agents
        .as_ref()
        .map(|a| a.iter().any(|x| x == "*"))
        .unwrap_or(false)
    {
        let all = filter_allowed(&get_agent_ids());
        clack_log_info(&format!("Installing to all {} agents", all.len()));
        all
    } else if requested_agents
        .as_ref()
        .map(|a| !a.is_empty())
        .unwrap_or(false)
    {
        let requested = requested_agents
            .as_ref()
            .expect("requested agents checked above");
        let valid_ids: Vec<String> = get_agent_ids()
            .iter()
            .map(|a| a.as_str().to_string())
            .collect();
        let invalid: Vec<String> = requested
            .iter()
            .filter(|a| AgentType::from_str_id(a).is_none())
            .cloned()
            .collect();
        if !invalid.is_empty() {
            let mut message = format!("Invalid agents: {}", invalid.join(", "));
            message.push_str(&format!("\n╰▶ fix: Valid agents: {}", valid_ids.join(", ")));
            clack_log_error(&format_error(&diag("SKILLS_INVALID_AGENTS", message)));
            return Ok(1);
        }
        if let Some(cfg) = &agents_cfg {
            let disallowed: Vec<String> = requested
                .iter()
                .filter(|a| {
                    AgentType::from_str_id(a)
                        .map(|t| !agent_allowed(&t, cfg))
                        .unwrap_or(false)
                })
                .cloned()
                .collect();
            if !disallowed.is_empty() {
                clack_log_error(&format_error(&diag(
                    "SKILLS_AGENT_NOT_ALLOWED",
                    format!("Not allowed by config.agents: {}", disallowed.join(", ")),
                )));
                return Ok(1);
            }
        }
        requested
            .iter()
            .filter_map(|a| AgentType::from_str_id(a))
            .collect()
    } else {
        spinner.start_with("Loading agents…");
        let installed_agents =
            filter_allowed(&detect_installed_agents(Some(&cwd)).unwrap_or_default());
        spinner.stop(&format!("{} agents", get_agent_ids().len()));
        if installed_agents.is_empty() && yes {
            let targets = filter_allowed(&universal_agents);
            clack_log_info("Installing to universal agents");
            targets
        } else if installed_agents.len() == 1 || yes {
            let mut targets = installed_agents.clone();
            for u in filter_allowed(&universal_agents) {
                if !targets.contains(&u) {
                    targets.push(u);
                }
            }
            targets
        } else {
            let non_universal = filter_allowed(&get_non_universal_agents());
            let selectable: Vec<AgentType> = non_universal
                .iter()
                .copied()
                .filter(|a| installed_agents.is_empty() || installed_agents.contains(a))
                .collect();
            let fallback: Vec<AgentType> = installed_agents
                .iter()
                .copied()
                .filter(|a| !universal_agents.contains(a))
                .collect();
            match prompt_agents_sync(&selectable, &fallback) {
                Some(selected) => filter_allowed(&selected),
                None => {
                    clack_cancel("Sync cancelled");
                    return Ok(0);
                }
            }
        }
    };

    // Conflict resolution (shipped skills)
    let mut to_install: Vec<PackageSkill> = Vec::new();
    {
        let mut groups: Vec<(String, Vec<PackageSkill>)> = Vec::new();
        for skill in &discovered_skills {
            let key = sanitize_name(&skill.skill.name);
            match groups.iter_mut().find(|(k, _)| *k == key) {
                Some((_, list)) => list.push(skill.clone()),
                None => groups.push((key, vec![skill.clone()])),
            }
        }
        let lock_by_sanitized: HashMap<String, LocalSkillLockEntry> = local_lock
            .skills
            .iter()
            .map(|(k, v)| (sanitize_name(k), v.clone()))
            .collect();
        for (name, all_for_name) in &groups {
            let min_depth = all_for_name.iter().map(|s| s.depth).min().unwrap_or(0);
            let winners: Vec<&PackageSkill> = all_for_name
                .iter()
                .filter(|s| s.depth == min_depth)
                .collect();
            for shadowed in all_for_name.iter().filter(|s| s.depth != min_depth) {
                warn_skipped(
                    &shadowed.skill.name,
                    &format!(
                        "{} is closer to the project",
                        winners
                            .first()
                            .map(|w| w.package_name.as_str())
                            .unwrap_or("")
                    ),
                    Some(&shadowed.package_name),
                );
            }
            if winners.len() > 1 {
                let package_list = winners
                    .iter()
                    .map(|s| s.package_name.as_str())
                    .collect::<Vec<_>>()
                    .join(", ");
                for conflicted in &winners {
                    warn_skipped(
                        &conflicted.skill.name,
                        &format!(
                            "shipped by {}; drop this one with --exclude {}#{}",
                            package_list, conflicted.package_name, name
                        ),
                        Some(&conflicted.package_name),
                    );
                }
                continue;
            }
            let winner = winners[0].clone();
            match blocked_reason(name, &target_agents, lock_by_sanitized.get(name), &cwd) {
                Some(reason) => {
                    warn_skipped(&winner.skill.name, &reason, Some(&winner.package_name))
                }
                None => to_install.push(winner),
            }
        }
    }

    struct CachedInstall {
        skill: Skill,
        source: String,
        agents: Vec<AgentType>,
    }
    let mut cached_to_install: Vec<CachedInstall> = Vec::new();
    for (skill, source) in &cached_remote {
        let missing: Vec<AgentType> = target_agents
            .iter()
            .copied()
            .filter(|agent| {
                let opts2 = InstallOptions {
                    cwd: Some(cwd.clone()),
                    ..Default::default()
                };
                !get_install_path(&skill.name, *agent, &opts2).exists()
            })
            .collect();
        if missing.is_empty() {
            continue;
        }
        match blocked_reason(
            &skill.name,
            &missing,
            local_lock.skills.get(&skill.name),
            &cwd,
        ) {
            Some(reason) => warn_skipped(&skill.name, &reason, None),
            None => cached_to_install.push(CachedInstall {
                skill: skill.clone(),
                source: source.clone(),
                agents: missing,
            }),
        }
    }

    if frozen {
        let mut changes: Vec<String> = Vec::new();
        for skill in &to_install {
            let hash = compute_skill_folder_hash(Path::new(&skill.skill.path)).unwrap_or_default();
            let compare = LocalSkillLockEntry {
                computed_hash: hash,
                version: skill.package_version.clone(),
                ..Default::default()
            };
            if let Some(reason) = lock_change_reason(&local_lock, &skill.skill.name, &compare) {
                changes.push(reason);
            }
        }
        if !changes.is_empty() {
            clack_log_error(&frozen_lockfile_error(&changes).message);
            return Ok(1);
        }
    }

    let has_installs =
        !to_install.is_empty() || !remote_requests.is_empty() || !cached_to_install.is_empty();
    if !has_installs && stale_skills.is_empty() {
        sync_gitignore(
            &cwd,
            &local_lock,
            gitignore_mode,
            frozen,
            &opts,
            SyncGitignoreExtra::default(),
        );
        clack_blank_line();
        clack_outro(&PC.yellow("Nothing to sync."));
        return Ok(0);
    }

    let config_copy = config
        .as_ref()
        .and_then(|c| get_raw_config_value(c, "mode"))
        .and_then(|v| v.as_str().map(|s| s == "copy"))
        .unwrap_or(false);
    let use_copy = opts.copy || (!opts.symlink && config_copy);
    let mode: InstallMode = if use_copy {
        InstallMode::Copy
    } else {
        InstallMode::Symlink
    };

    // Summary
    let remove_verb = if opts.dry_run {
        "Would remove"
    } else {
        "Remove"
    };
    clack_blank_line();
    let mut summary_lines: Vec<String> = Vec::new();
    for stale in &stale_skills {
        summary_lines.push(format!(
            "{} {} {}",
            remove_verb,
            PC.cyan(&stale.name),
            PC.dim("(no longer provided by a dependency)")
        ));
    }
    let proj_opts = InstallOptions {
        cwd: Some(cwd.clone()),
        ..Default::default()
    };
    for skill in &to_install {
        summary_lines.push(format!(
            "{} {}",
            PC.cyan(&skill.skill.name),
            PC.dim(&format!("← {}", skill.package_name))
        ));
        let arrow = format!(
            "{} {} {}",
            shorten_path(&get_canonical_path(&skill.skill.name, &proj_opts), &cwd),
            if mode == InstallMode::Symlink {
                "→"
            } else {
                "copied from"
            },
            shorten_path(Path::new(&skill.skill.path), &cwd)
        );
        summary_lines.push(format!("  {}", PC.dim(&arrow)));
    }
    for request in &remote_requests {
        summary_lines.push(format!(
            "{} {}",
            PC.cyan(&get_project_lock_source(&request.parsed)),
            PC.dim(&format!("← {} (remote)", request.via))
        ));
    }
    for cached in &cached_to_install {
        summary_lines.push(format!(
            "{} {}",
            PC.cyan(&cached.skill.name),
            PC.dim(&format!(
                "← {} (cached), link to {}",
                cached.source,
                cached
                    .agents
                    .iter()
                    .map(|a| a.as_str())
                    .collect::<Vec<_>>()
                    .join(", ")
            ))
        ));
    }
    clack_note(&summary_lines.join("\n"), "Sync Summary");

    if opts.dry_run {
        let mut planned_flags: HashMap<String, bool> = HashMap::new();
        let mut planned_names: HashSet<String> = HashSet::new();
        let record_planned = |dest: &Path, is_dir: bool, flags: &mut HashMap<String, bool>| {
            if !has_symlink_parent_dir(dest, &cwd) {
                record_path_flag(flags, &relative_posix(&cwd, dest), is_dir);
            }
        };
        for skill in &to_install {
            planned_names.insert(sanitize_name(&skill.skill.name));
            for agent in &target_agents {
                let agent_mode = if *agent == AgentType::Eve {
                    InstallMode::Copy
                } else {
                    mode
                };
                if agent_mode != InstallMode::Copy {
                    record_planned(
                        &get_canonical_path(&skill.skill.name, &proj_opts),
                        false,
                        &mut planned_flags,
                    );
                }
                if !should_skip_project_agent_dir(
                    *agent,
                    false,
                    &cwd,
                    agent_mode == InstallMode::Copy,
                ) {
                    record_planned(
                        &get_install_path(&skill.skill.name, *agent, &proj_opts),
                        agent_mode == InstallMode::Copy,
                        &mut planned_flags,
                    );
                }
            }
        }
        for cached in &cached_to_install {
            planned_names.insert(sanitize_name(&cached.skill.name));
            for agent in &cached.agents {
                record_planned(
                    &get_install_path(&cached.skill.name, *agent, &proj_opts),
                    false,
                    &mut planned_flags,
                );
            }
        }
        let (pruned_paths, _) = process_stale_skills(&cwd, &stale_skills, &local_lock, false);
        let planned_paths: Vec<SyncedSkillPath> = planned_flags
            .into_iter()
            .map(|(rel_path, is_dir)| SyncedSkillPath { rel_path, is_dir })
            .collect();
        sync_gitignore(
            &cwd,
            &local_lock,
            gitignore_mode,
            frozen,
            &opts,
            SyncGitignoreExtra {
                dry_run: Some(true),
                extra_active: planned_names.into_iter().collect(),
                pruned_skills: stale_skills.iter().map(|s| s.name.clone()).collect(),
                pruned_paths,
                planned_paths,
            },
        );
        clack_outro(&PC.dim("Dry run — nothing changed."));
        return Ok(0);
    }

    if !yes {
        match prompt_confirm("Proceed with sync?", true) {
            Some(true) => {}
            _ => {
                clack_cancel("Sync cancelled");
                return Ok(0);
            }
        }
    }

    let (_, skipped_stale) = process_stale_skills(&cwd, &stale_skills, &local_lock, true);
    if !has_installs {
        sync_gitignore(
            &cwd,
            &local_lock,
            gitignore_mode,
            frozen,
            &opts,
            SyncGitignoreExtra::default(),
        );
        clack_outro(&PC.green("Done!"));
        return Ok(0);
    }

    local_lock = read_local_lock(Some(&cwd), false)?;

    let active_cached: Vec<CachedInstall> = cached_to_install
        .iter()
        .filter(|cached| {
            let entry = find_lock_entry(&local_lock, &sanitize_name(&cached.skill.name));
            match blocked_reason(
                &sanitize_name(&cached.skill.name),
                &cached.agents,
                entry,
                &cwd,
            ) {
                Some(reason) => {
                    warn_skipped(&cached.skill.name, &reason, None);
                    false
                }
                None => true,
            }
        })
        .map(|c| CachedInstall {
            skill: c.skill.clone(),
            source: c.source.clone(),
            agents: c.agents.clone(),
        })
        .collect();

    let active_to_install: Vec<PackageSkill> = to_install
        .iter()
        .filter(|skill| {
            let entry = find_lock_entry(&local_lock, &sanitize_name(&skill.skill.name));
            match blocked_reason(
                &sanitize_name(&skill.skill.name),
                &target_agents,
                entry,
                &cwd,
            ) {
                Some(reason) => {
                    warn_skipped(&skill.skill.name, &reason, Some(&skill.package_name));
                    false
                }
                None => true,
            }
        })
        .cloned()
        .collect();

    #[derive(Debug)]
    struct InstallRecord {
        skill: String,
        package_name: String,
        agent: String,
        success: bool,
        path: String,
        canonical_path: Option<String>,
        error: Option<String>,
    }
    let mut results: Vec<InstallRecord> = Vec::new();
    let record_install =
        |results: &mut Vec<InstallRecord>,
         skill_name: &str,
         package_name: &str,
         agent: AgentType,
         result: std::result::Result<PathBuf, Diagnostic>| {
            match result {
                Ok(path) => results.push(InstallRecord {
                    skill: skill_name.to_string(),
                    package_name: package_name.to_string(),
                    agent: display_name(agent),
                    success: true,
                    path: path.to_string_lossy().into_owned(),
                    canonical_path: Some(
                        get_canonical_path(
                            skill_name,
                            &InstallOptions {
                                cwd: std::env::current_dir().ok(),
                                ..Default::default()
                            },
                        )
                        .to_string_lossy()
                        .into_owned(),
                    ),
                    error: None,
                }),
                Err(e) => results.push(InstallRecord {
                    skill: skill_name.to_string(),
                    package_name: package_name.to_string(),
                    agent: display_name(agent),
                    success: false,
                    path: String::new(),
                    canonical_path: None,
                    error: Some(e.message),
                }),
            }
        };

    spinner.start_with("Syncing skills…");
    for cached in &active_cached {
        for agent in &cached.agents {
            let result = install_skill_for_agent(
                &cached.skill,
                *agent,
                &InstallOptions {
                    cwd: Some(cwd.clone()),
                    mode: Some(InstallMode::Symlink),
                    create_missing_agent_root: true,
                    ..Default::default()
                },
            );
            record_install(
                &mut results,
                &cached.skill.name,
                &cached.source,
                *agent,
                result,
            );
        }
    }

    for skill in &active_to_install {
        for agent in &target_agents {
            let result = if *agent == AgentType::Eve || mode == InstallMode::Copy {
                install_skill_for_agent(
                    &skill.skill,
                    *agent,
                    &InstallOptions {
                        cwd: Some(cwd.clone()),
                        mode: Some(InstallMode::Copy),
                        create_missing_agent_root: true,
                        ..Default::default()
                    },
                )
            } else {
                // upstream 'link' mode (Rust InstallMode has no link variant):
                // canonical dir is a symlink to the packaged source.
                install_linked_skill(&skill.skill, *agent, &cwd)
            };
            record_install(
                &mut results,
                &skill.skill.name,
                &skill.package_name,
                *agent,
                result,
            );
        }
    }

    spinner.stop("Sync complete");

    let successful: Vec<&InstallRecord> = results.iter().filter(|r| r.success).collect();
    let failed: Vec<&InstallRecord> = results.iter().filter(|r| !r.success).collect();
    let successful_names: HashSet<String> = successful.iter().map(|r| r.skill.clone()).collect();

    if !frozen {
        let skills_to_lock: Vec<&PackageSkill> = active_to_install
            .iter()
            .filter(|s| successful_names.contains(&s.skill.name))
            .collect();
        if !skills_to_lock.is_empty() {
            let mut entries: Vec<(String, LocalSkillLockEntry)> = Vec::new();
            for skill in skills_to_lock {
                let computed = match compute_skill_folder_hash(Path::new(&skill.skill.path)) {
                    Ok(h) => h,
                    Err(_) => continue,
                };
                let eve_hash = successful
                    .iter()
                    .find(|r| {
                        r.skill == skill.skill.name && r.agent == display_name(AgentType::Eve)
                    })
                    .and_then(|r| compute_skill_folder_hash(Path::new(&r.path)).ok())
                    .filter(|h| *h != computed);
                entries.push((
                    skill.skill.name.clone(),
                    LocalSkillLockEntry {
                        source: skill.package_name.clone(),
                        source_type: "node_modules".to_string(),
                        skill_path: Some(skill.skill_path.clone()),
                        version: skill.package_version.clone(),
                        via: skill.via.clone(),
                        computed_hash: computed,
                        eve_hash,
                        ..Default::default()
                    },
                ));
            }
            let _ = add_skills_to_local_lock(&entries, Some(&cwd));
        }
    }

    // Remote `skills` field installs
    let mut remote_installed_names: Vec<String> = Vec::new();
    let mut exit_code = 0;
    {
        let claimed: std::cell::RefCell<HashSet<String>> = std::cell::RefCell::new(
            discovered_skills
                .iter()
                .map(|s| sanitize_name(&s.skill.name))
                .collect(),
        );

        struct RemoteFetch {
            request: FieldReq,
            to_fetch: FieldReq,
        }
        let mut fetches: Vec<RemoteFetch> = Vec::new();
        for request in &remote_requests {
            let lock_entries: Vec<(String, LocalSkillLockEntry)> = if frozen {
                local_lock
                    .skills
                    .iter()
                    .filter(|(_, e)| is_from_request(e, request))
                    .map(|(k, v)| (k.clone(), v.clone()))
                    .collect()
            } else {
                Vec::new()
            };
            let all_locked = frozen
                && !lock_entries.is_empty()
                && request.skills.iter().all(|sel| {
                    lock_entries
                        .iter()
                        .any(|(name, e)| selects_locked_skill(sel, name, e))
                });
            if all_locked {
                // Group by commit preserving first-appearance order.
                type CommitGroup = (Option<String>, Vec<(String, LocalSkillLockEntry)>);
                let mut by_commit: Vec<CommitGroup> = Vec::new();
                for entry in lock_entries {
                    match by_commit.iter_mut().find(|(c, _)| *c == entry.1.commit) {
                        Some((_, list)) => list.push(entry),
                        None => {
                            let commit = entry.1.commit.clone();
                            by_commit.push((commit, vec![entry]));
                        }
                    }
                }
                for (commit, entries) in by_commit {
                    let mut to_fetch = request.clone();
                    if let Some(commit) = commit {
                        to_fetch.parsed.r#ref = Some(commit);
                    }
                    to_fetch.skills = entries
                        .iter()
                        .map(|(name, e)| e.skill_name.clone().unwrap_or_else(|| name.clone()))
                        .collect();
                    fetches.push(RemoteFetch {
                        request: request.clone(),
                        to_fetch,
                    });
                }
            } else {
                fetches.push(RemoteFetch {
                    request: request.clone(),
                    to_fetch: request.clone(),
                });
            }
        }

        let source_requests: Vec<SourceRequest> = fetches
            .iter()
            .map(|f| SourceRequest {
                parsed: f.to_fetch.parsed.clone(),
                skills: f.to_fetch.skills.clone(),
                full_depth: false,
                include_internal: false,
                include_duplicate_names: false,
                max_index_bytes: None,
            })
            .collect();
        let fetched_sources = fetch_sources(&source_requests);

        for (index, fetch) in fetches.iter().enumerate() {
            let request = &fetch.request;
            let label = get_project_lock_source(&request.parsed);
            let Some(fetched) = fetched_sources.get(index) else {
                clack_log_error(&format!(
                    "Failed to install from {}: source could not be fetched",
                    PC.cyan(&label)
                ));
                exit_code = 1;
                continue;
            };
            if let Some(error) = &fetched.error {
                clack_log_error(&format!(
                    "Failed to install from {}: {}",
                    PC.cyan(&label),
                    error
                ));
                exit_code = 1;
                continue;
            }
            let Some(resolved) = &fetched.resolved else {
                clack_log_error(&format!(
                    "Failed to install from {}: source could not be fetched",
                    PC.cyan(&label)
                ));
                exit_code = 1;
                continue;
            };

            // Select operates on the pipeline-filtered skills (by request
            // skill names), applying allowed/blocked/claimed/rename rules.
            let wellknown_names: HashSet<String> =
                resolved.well_known_skills.keys().cloned().collect();
            let frozen_error: std::cell::RefCell<Option<String>> = std::cell::RefCell::new(None);
            let request_ref = request;
            let lock_ref = &local_lock;
            let agents_ref = &target_agents;
            let cwd_ref = &cwd;
            let opts_ref = &opts;
            let skipped_ref = &skipped_stale;
            let label_ref = &label;
            let claimed_ref = &claimed;
            let wellknown_ref = &wellknown_names;
            let frozen_error_ref = &frozen_error;
            let select = move |found_skills: &[Skill]| -> Vec<Skill> {
                let mut selected: Vec<Skill> = Vec::new();
                for found in found_skills {
                    let base_name = sanitize_name(&found.name);
                    if !remote_allows_skill(request_ref, &base_name, opts_ref) {
                        continue;
                    }
                    let renamed_match = lock_ref.skills.iter().find(|(_, e)| {
                        e.skill_name
                            .as_deref()
                            .is_some_and(|skill_name| sanitize_name(skill_name) == base_name)
                            && is_from_request(e, request_ref)
                    });
                    let skill = match renamed_match {
                        Some((lock_key, _)) => rename_skill(found, lock_key),
                        None => found.clone(),
                    };
                    let sanitized_name = sanitize_name(&skill.name);
                    let blocked = blocked_reason(
                        &sanitized_name,
                        agents_ref,
                        find_lock_entry(lock_ref, &sanitized_name),
                        cwd_ref,
                    );
                    let stale_conflict = if skipped_ref.contains(&sanitized_name) {
                        Some("ownership changed while waiting for confirmation".to_string())
                    } else {
                        None
                    };
                    let skip_reason = if claimed_ref.borrow().contains(&sanitized_name) {
                        Some("another source in this sync provides it".to_string())
                    } else {
                        blocked.or(stale_conflict)
                    };
                    match skip_reason {
                        Some(reason) => {
                            clack_log_warn(&format!(
                                "Skipped {} from {}: {}",
                                PC.cyan(&sanitized_name),
                                label_ref,
                                reason
                            ));
                        }
                        None => {
                            claimed_ref.borrow_mut().insert(sanitized_name);
                            selected.push(skill);
                        }
                    }
                }
                if frozen {
                    let mut changes: Vec<String> = Vec::new();
                    for skill in &selected {
                        if wellknown_ref
                            .contains(&crate::skills::discovery::get_skill_display_name(skill))
                        {
                            continue;
                        }
                        let hash = source_skill_hash(skill, None);
                        let compare = LocalSkillLockEntry {
                            computed_hash: hash,
                            ..Default::default()
                        };
                        if let Some(reason) = lock_change_reason(lock_ref, &skill.name, &compare) {
                            changes.push(reason);
                        }
                    }
                    if !changes.is_empty() {
                        *frozen_error_ref.borrow_mut() =
                            Some(frozen_lockfile_error(&changes).message);
                        return Vec::new();
                    }
                }
                selected
            };

            let placement = project_placement(&target_agents, mode);
            let roots: HashSet<AgentType> = placement.targets.iter().map(|t| t.agent).collect();
            set_create_missing_roots(roots);
            let outcome =
                install_fetched_select(fetched, &fetch.to_fetch.skills, &placement, Some(&select));
            clear_placement_side_channels();
            if let Some(message) = frozen_error.borrow_mut().take() {
                clack_log_error(&format!(
                    "Failed to install from {}: {}",
                    PC.cyan(&label),
                    message
                ));
                exit_code = 1;
                release_source(fetched);
                continue;
            }
            let outcome = match outcome {
                Ok(o) => o,
                Err(e) => {
                    clack_log_error(&format!(
                        "Failed to install from {}: {}",
                        PC.cyan(&label),
                        e.message
                    ));
                    exit_code = 1;
                    release_source(fetched);
                    continue;
                }
            };
            if let Some(error) = &outcome.error {
                clack_log_error(&format!(
                    "Failed to install from {}: {}",
                    PC.cyan(&label),
                    error
                ));
                exit_code = 1;
                release_source(fetched);
                continue;
            }

            let installed_names: Vec<String> = outcome
                .installed
                .iter()
                .map(|i| i.skill.name.clone())
                .collect();
            if !frozen && !outcome.installed.is_empty() {
                if let Err(e) = record_project_lock_ex(
                    fetched,
                    &outcome.installed,
                    Some(&request.via),
                    Some(&cwd),
                    None,
                    None,
                ) {
                    clack_log_error(&format!(
                        "Failed to install from {}: {}",
                        PC.cyan(&label),
                        e.message
                    ));
                    exit_code = 1;
                    release_source(fetched);
                    continue;
                }
            }
            release_source(fetched);

            if !installed_names.is_empty() {
                remote_installed_names.extend(installed_names.iter().cloned());
                clack_log_success(&format!(
                    "Installed {} from {}",
                    installed_names
                        .iter()
                        .map(|n| PC.cyan(n))
                        .collect::<Vec<_>>()
                        .join(", "),
                    label
                ));
            }
            for failure in &outcome.failed {
                clack_log_error(failure);
            }
            if !outcome.failed.is_empty() {
                exit_code = 1;
            }
        }
    }

    let mut gitignore_extra_active: Vec<String> = successful_names.into_iter().collect();
    gitignore_extra_active.extend(remote_installed_names.iter().cloned());
    sync_gitignore(
        &cwd,
        &local_lock,
        gitignore_mode,
        frozen,
        &opts,
        SyncGitignoreExtra {
            extra_active: gitignore_extra_active,
            ..Default::default()
        },
    );

    clack_blank_line();
    if !successful.is_empty() {
        let mut groups: Vec<(String, Vec<&InstallRecord>)> = Vec::new();
        for record in &successful {
            match groups.iter_mut().find(|(name, _)| *name == record.skill) {
                Some((_, list)) => list.push(record),
                None => groups.push((record.skill.clone(), vec![record])),
            }
        }
        let mut result_lines: Vec<String> = Vec::new();
        for (skill_name, skill_results) in &groups {
            let first = skill_results[0];
            result_lines.push(format!(
                "{} {} {}",
                PC.green("✓"),
                skill_name,
                PC.dim(&format!("← {}", first.package_name))
            ));
            if let Some(canonical) = &first.canonical_path {
                result_lines.push(format!(
                    "  {}",
                    PC.dim(&shorten_path(Path::new(canonical), &cwd))
                ));
            }
        }
        clack_note(
            &result_lines.join("\n"),
            &PC.green(&format!(
                "Synced {} skill{}",
                groups.len(),
                if groups.len() == 1 { "" } else { "s" }
            )),
        );
    }

    if !failed.is_empty() {
        clack_blank_line();
        clack_log_error(&PC.red(&format!("Failed to install {}", failed.len())));
        for record in &failed {
            clack_log_message(&format!(
                "  {} {} → {}: {}",
                PC.red("✗"),
                record.skill,
                record.agent,
                PC.dim(record.error.as_deref().unwrap_or(""))
            ));
        }
        exit_code = 1;
    }

    clack_blank_line();
    clack_outro(&format!(
        "{}{}",
        PC.green("Done!"),
        PC.dim("  Review skills before use; they run with full agent permissions.")
    ));
    Ok(exit_code)
}

pub fn parse_sync_options(args: &[String]) -> Result<SyncOptions> {
    // Bare `--gitignore` means `--gitignore=always`; track last gitignore flag.
    let mut normalized: Vec<String> = Vec::with_capacity(args.len());
    let mut last_gitignore_no = false;
    let mut seen_gitignore_flag = false;
    let mut after_terminator = false;
    for (idx, arg) in args.iter().enumerate() {
        if after_terminator || arg == "--" {
            after_terminator = true;
            normalized.push(arg.clone());
        } else if arg == "--gitignore" {
            seen_gitignore_flag = true;
            last_gitignore_no = false;
            let next = args.get(idx + 1);
            normalized.push(match next {
                None => "--gitignore=always".to_string(),
                Some(n) if n.starts_with('-') => "--gitignore=always".to_string(),
                Some(_) => arg.clone(),
            });
        } else {
            if arg.starts_with("--gitignore=") {
                seen_gitignore_flag = true;
                last_gitignore_no = false;
            } else if arg == "--no-gitignore" || arg.starts_with("--no-gitignore=") {
                seen_gitignore_flag = true;
                last_gitignore_no = true;
            }
            normalized.push(arg.clone());
        }
    }

    let specs = vec![
        bool_spec("yes", Some("y")),
        bool_spec("copy", None),
        bool_spec("symlink", None),
        bool_spec("dry-run", None),
        bool_spec("no-cleanup", None),
        bool_spec("no-remote", None),
        bool_spec("frozen-lockfile", None),
        bool_spec("no-frozen-lockfile", None),
        spec(
            "gitignore",
            "string",
            None,
            Some("'auto', 'always', or 'never'"),
            false,
        ),
        bool_spec("no-gitignore", None),
        bool_spec("no-config", None),
        bool_spec("recursive", Some("r")),
        spec("agent", "list", Some("a"), Some("an agent name"), false),
        spec("include", "list", None, Some("a pattern"), false),
        spec("exclude", "list", None, Some("a pattern"), false),
    ];
    let parsed = verify_cli_args(&normalized, &specs, &ParseCliArgsOptions::default())?;
    let values = &parsed.values;

    let mut parsed_gitignore: Option<GitignoreMode> = None;
    if let Some(raw_values) = value_list(values, "gitignore") {
        for raw in &raw_values {
            let mode = match raw.as_str() {
                "auto" => Some(GitignoreMode::Managed),
                "always" | "true" | "on" => Some(GitignoreMode::All),
                "never" | "false" | "off" => Some(GitignoreMode::Off),
                _ => None,
            };
            match mode {
                Some(m) => parsed_gitignore = Some(m),
                None => {
                    return Err(Diagnostic::new(
                        "SKILLS_INVALID_OPTION_VALUE",
                        "--gitignore must be 'auto', 'always', or 'never'",
                    ))
                }
            }
        }
    }

    let gitignore = if seen_gitignore_flag && last_gitignore_no {
        Some(GitignoreMode::Off)
    } else {
        parsed_gitignore
    };

    let mut frozen_lockfile = false;
    if value_bool(values, "frozen-lockfile") {
        frozen_lockfile = true;
    }
    if value_bool(values, "no-frozen-lockfile") {
        frozen_lockfile = false;
    }

    Ok(SyncOptions {
        agent: value_list(values, "agent"),
        yes: value_bool(values, "yes"),
        copy: value_bool(values, "copy"),
        symlink: value_bool(values, "symlink"),
        dry_run: value_bool(values, "dry-run"),
        // upstream negation flags only: absent means enabled.
        cleanup: !value_bool(values, "no-cleanup"),
        include: value_list(values, "include").unwrap_or_default(),
        exclude: value_list(values, "exclude").unwrap_or_default(),
        remote: !value_bool(values, "no-remote"),
        recursive: value_bool(values, "recursive"),
        frozen_lockfile,
        gitignore,
        no_config: value_bool(values, "no-config"),
    })
}
