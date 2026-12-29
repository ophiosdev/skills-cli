use crate::agents::definitions;
use crate::diagnostics::{warn, Diagnostic, Result};
use crate::skills::discovery::{find_skill_md_file, parse_skill_md, ParseSkillMdOptions};
use crate::skills::frontmatter::{parse_frontmatter, set_frontmatter_name};
use crate::skills::hash::{is_allowed_link_target, is_excluded, is_excluded_path, link_root};
use crate::skills::sanitize::{sanitize_metadata, sanitize_name as sanitize_name_impl};
use crate::sources::blob::BlobSkill;
use crate::sources::wellknown::WellKnownSkill;
use crate::types::{AgentType, InstallMode, Skill};
use crate::utils::constants::{AGENTS_DIR, SKILLS_SUBDIR};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

pub use crate::skills::sanitize::sanitize_name;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstallOptions {
    pub global: bool,
    pub cwd: Option<PathBuf>,
    pub subagent: Option<String>,
    pub mode: Option<InstallMode>,
    pub create_missing_agent_root: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstalledTarget {
    pub agent: AgentType,
    pub path: String,
    pub mode: String,
    pub canonical_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstalledSkill {
    pub name: String,
    pub description: String,
    pub path: String,
    pub canonical_path: String,
    pub scope: String,
    pub agents: Vec<AgentType>,
    pub targets: Vec<InstalledTarget>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstallResult {
    pub success: bool,
    pub path: String,
    pub canonical_path: Option<String>,
    pub mode: String,
    pub skipped: bool,
    pub skip_reason: Option<String>,
    pub symlink_failed: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ListInstalledOptions {
    pub global: bool,
    pub cwd: Option<PathBuf>,
    pub agent_filter: Vec<AgentType>,
}

// ---------- small path / diagnostic helpers ----------

fn diag(code: &str, message: String) -> Diagnostic {
    Diagnostic::new(code, message)
}

fn io_diag(context: &str, e: &std::io::Error) -> Diagnostic {
    if context.is_empty() {
        diag("SKILLS_INSTALL_FAILED", format!("{e}"))
    } else {
        diag("SKILLS_INSTALL_FAILED", format!("{context}: {e}"))
    }
}

fn home_dir() -> PathBuf {
    if let Some(v) = std::env::var_os("HOME").filter(|v| !v.is_empty()) {
        return PathBuf::from(v);
    }
    #[cfg(windows)]
    if let Some(v) = std::env::var_os("USERPROFILE").filter(|v| !v.is_empty()) {
        return PathBuf::from(v);
    }
    #[allow(deprecated)]
    std::env::home_dir().unwrap_or_default()
}

fn current_cwd() -> PathBuf {
    std::env::current_dir().unwrap_or_default()
}

/// Upstream `resolve()`: lexical absolutization + normalization (no symlink chasing).
fn resolve_path(path: &Path) -> PathBuf {
    let joined = if path.is_absolute() {
        path.to_path_buf()
    } else {
        current_cwd().join(path)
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
    if out.as_os_str().is_empty() {
        PathBuf::from("/")
    } else {
        out
    }
}

pub(crate) fn is_path_safe(base: &Path, target: &Path) -> bool {
    let nb = resolve_path(base);
    let nt = resolve_path(target);
    nt == nb || nt.starts_with(&nb)
}

pub fn paths_overlap(path_a: &Path, path_b: &Path) -> bool {
    is_path_safe(path_a, path_b) || is_path_safe(path_b, path_a)
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

#[cfg(unix)]
fn relative_path(from_dir: &Path, to: &Path) -> PathBuf {
    let from = resolve_path(from_dir);
    let to = resolve_path(to);
    let from_parts: Vec<String> = from
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let to_parts: Vec<String> = to
        .components()
        .filter_map(|c| match c {
            Component::Normal(s) => Some(s.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let mut common = 0;
    while common < from_parts.len()
        && common < to_parts.len()
        && from_parts[common] == to_parts[common]
    {
        common += 1;
    }
    let mut out = PathBuf::new();
    for _ in common..from_parts.len() {
        out.push("..");
    }
    for part in &to_parts[common..] {
        out.push(part);
    }
    out
}

pub(crate) fn remove_path(path: &Path) -> std::io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
        Ok(md) => {
            if md.file_type().is_symlink() || !md.is_dir() {
                // Windows DeleteFile fails on directory symlinks (including
                // broken ones); remove_dir unlinks the link itself there.
                // Unix remove_file unlinks a symlink without following it.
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

// ---------- exported path helpers ----------

pub fn should_skip_project_agent_dir(
    agent_type: AgentType,
    is_global: bool,
    cwd: &Path,
    create_missing_agent_root: bool,
) -> bool {
    if is_global
        || definitions::is_universal_agent(agent_type)
        || create_missing_agent_root
        || definitions::get_agent(agent_type)
            .and_then(|a| a.create_project_skills_dir_by_default)
            .unwrap_or(false)
    {
        return false;
    }
    // AgentConfig has no detectProject field in the Rust definitions; the
    // upstream ones are handled locally via the definitions helpers.
    match agent_type {
        AgentType::Astrbot => return !definitions::is_astrbot_project_installed(Some(cwd)),
        AgentType::Eve => return !definitions::is_eve_project_installed(Some(cwd)),
        _ => {}
    }
    let skills_dir = definitions::get_agent(agent_type)
        .map(|a| a.skills_dir)
        .unwrap_or_default();
    let agent_root = skills_dir.split('/').next().unwrap_or("");
    !cwd.join(agent_root).exists()
}

pub fn is_dir_entry_or_symlink_to_dir(entry: &Path) -> bool {
    match std::fs::symlink_metadata(entry) {
        Ok(md) => {
            if md.is_dir() {
                return true;
            }
            if md.file_type().is_symlink() {
                return std::fs::metadata(entry)
                    .map(|m| m.is_dir())
                    .unwrap_or(false);
            }
            false
        }
        Err(_) => false,
    }
}

pub fn get_canonical_skills_dir(global: bool, cwd: Option<&Path>) -> PathBuf {
    let base = if global {
        home_dir()
    } else {
        cwd.map(|p| p.to_path_buf()).unwrap_or_else(current_cwd)
    };
    base.join(AGENTS_DIR).join(SKILLS_SUBDIR)
}

pub fn get_agent_base_dir(
    agent_type: AgentType,
    global: bool,
    cwd: Option<&Path>,
    subagent: Option<&str>,
) -> PathBuf {
    if if global {
        definitions::reads_canonical_globally(agent_type)
    } else {
        definitions::is_universal_agent(agent_type)
    } {
        return get_canonical_skills_dir(global, cwd);
    }
    // Subagents are project-scoped; Eve is the only subagent-capable agent the
    // Rust definitions expose.
    if let Some(sub) = subagent {
        if definitions::get_subagent_agents().contains(&agent_type) {
            return definitions::get_eve_subagent_skills_dir(sub, cwd);
        }
    }
    let base = if global {
        home_dir()
    } else {
        cwd.map(|p| p.to_path_buf()).unwrap_or_else(current_cwd)
    };
    if global {
        if let Some(agent) = definitions::get_agent(agent_type) {
            if let Some(global_dir) = agent.global_skills_dir {
                return PathBuf::from(global_dir);
            }
            return base.join(&agent.skills_dir);
        }
    }
    let skills_dir = definitions::get_agent(agent_type)
        .map(|a| a.skills_dir)
        .unwrap_or_default();
    base.join(skills_dir)
}

pub fn find_category_dir_skills(path: &Path) -> Vec<String> {
    let md = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(_) => return Vec::new(),
    };
    if !md.is_dir() || path.join("SKILL.md").exists() {
        return Vec::new();
    }
    let entries = match std::fs::read_dir(path) {
        Ok(r) => r,
        Err(_) => return Vec::new(),
    };
    let mut out = Vec::new();
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if path.join(&name).join("SKILL.md").exists() {
            out.push(name);
        }
    }
    out
}

fn category_conflict_diag(path: &Path, skills: &[String]) -> Diagnostic {
    let shown = skills
        .iter()
        .take(8)
        .cloned()
        .collect::<Vec<_>>()
        .join(", ");
    let suffix = if skills.len() > 8 { ", ..." } else { "" };
    diag(
        "SKILLS_CATEGORY_DIR_CONFLICT",
        format!(
            "Refusing to replace {}: it is a category directory with nested skills ({}{}). Installing would delete them.",
            path_str(path),
            shown,
            suffix
        ),
    )
}

fn assert_not_category_dir(path: &Path) -> Result<()> {
    let skills = find_category_dir_skills(path);
    if skills.is_empty() {
        Ok(())
    } else {
        Err(category_conflict_diag(path, &skills))
    }
}

pub fn resolve_parent_symlinks(path: &Path) -> PathBuf {
    let resolved = resolve_path(path);
    let Some(base) = resolved.file_name().map(|s| s.to_os_string()) else {
        return resolved;
    };
    let dir = resolved
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| PathBuf::from("/"));
    match std::fs::canonicalize(&dir) {
        Ok(real) => real.join(base),
        Err(_) => resolved,
    }
}

// ---------- Eve transformSkillMd (local; AgentConfig lacks the hook) ----------

fn strip_one_leading_newline(s: &str) -> &str {
    if let Some(rest) = s.strip_prefix("\r\n") {
        rest
    } else if let Some(rest) = s.strip_prefix('\n') {
        rest
    } else {
        s
    }
}

fn transform_eve_skill_md(raw: &str) -> String {
    let parsed = match parse_frontmatter(raw) {
        Ok(p) => p,
        Err(_) => return raw.to_string(),
    };
    let data = &parsed.data;
    // Vec, not serde_json::Map: without preserve_order the Map sorts keys
    // alphabetically (description before name); upstream keeps insertion order.
    let mut eve: Vec<(String, serde_json::Value)> = Vec::new();
    for key in ["name", "description", "license"] {
        if let Some(v) = data.get(key).and_then(|v| v.as_str()) {
            eve.push((key.to_string(), serde_json::Value::String(v.to_string())));
        }
    }
    if let Some(v) = data.get("compatibility") {
        eve.push(("compatibility".to_string(), v.clone()));
    }
    if let Some(v) = data.get("version") {
        if v.is_string() || v.is_number() {
            eve.push(("version".to_string(), v.clone()));
        }
    }
    if let Some(v) = data.get("metadata") {
        if v.is_object() {
            eve.push(("metadata".to_string(), v.clone()));
        }
    }
    let content = strip_one_leading_newline(&parsed.content);
    if eve.is_empty() {
        return content.to_string();
    }
    let mut yaml = String::new();
    for (key, value) in &eve {
        let mut single = serde_json::Map::new();
        single.insert(key.clone(), value.clone());
        yaml.push_str(
            &serde_yaml::to_string(&serde_json::Value::Object(single)).unwrap_or_default(),
        );
    }
    let yaml = yaml.trim_end().to_string();
    format!("---\n{yaml}\n---\n{content}")
}

fn transform_skill_md_for(agent_type: Option<AgentType>, content: &str) -> String {
    if agent_type == Some(AgentType::Eve) {
        transform_eve_skill_md(content)
    } else {
        content.to_string()
    }
}

// ---------- copyDirectory ----------

#[derive(Clone, Copy, PartialEq)]
enum SymlinkVerdict {
    Copy,
    Broken,
    Outside,
}

fn symlink_verdict(root: &Path, link_path: &Path) -> SymlinkVerdict {
    match std::fs::canonicalize(link_path) {
        Ok(real) => {
            if is_allowed_link_target(root, &real) {
                SymlinkVerdict::Copy
            } else {
                SymlinkVerdict::Outside
            }
        }
        Err(_) => SymlinkVerdict::Broken,
    }
}

fn warn_skipped_symlink(verdict: SymlinkVerdict, path: &Path) {
    let (code, msg) = match verdict {
        SymlinkVerdict::Broken => (
            "SKILLS_BROKEN_SYMLINK",
            format!(
                "Skipping broken symlink: {}",
                sanitize_metadata(&path_str(path))
            ),
        ),
        SymlinkVerdict::Outside => (
            "SKILLS_SYMLINK_OUTSIDE_SKILL",
            format!(
                "Skipping symlink that points outside the skill directory: {}",
                sanitize_metadata(&path_str(path))
            ),
        ),
        SymlinkVerdict::Copy => return,
    };
    warn(&diag(code, msg));
}

fn copy_directory_inner(
    src: &Path,
    dest: &Path,
    agent_type: Option<AgentType>,
    root: &Path,
    real_src: &Path,
    ancestors: &HashSet<PathBuf>,
) -> Result<()> {
    if ancestors.contains(real_src) {
        warn(&diag(
            "SKILLS_SYMLINK_CYCLE",
            format!(
                "Skipping symlink that creates a directory cycle: {}",
                sanitize_metadata(&path_str(src))
            ),
        ));
        return Ok(());
    }
    let mut branch = ancestors.clone();
    branch.insert(real_src.to_path_buf());

    std::fs::create_dir_all(dest).map_err(|e| io_diag("", &e))?;
    let read = std::fs::read_dir(src).map_err(|e| io_diag("", &e))?;
    let mut entries: Vec<(String, bool, bool, PathBuf)> = Vec::new();
    for entry in read {
        let entry = entry.map_err(|e| io_diag("", &e))?;
        let ft = entry.file_type().map_err(|e| io_diag("", &e))?;
        entries.push((
            entry.file_name().to_string_lossy().into_owned(),
            ft.is_dir(),
            ft.is_symlink(),
            entry.path(),
        ));
    }

    for (name, is_dir_entry, is_symlink, src_path) in entries {
        if is_excluded(&name, is_dir_entry) {
            continue;
        }
        let dest_path = dest.join(&name);
        let mut is_directory = is_dir_entry;
        let mut child_real_src: Option<PathBuf> = None;

        if is_symlink {
            let verdict = symlink_verdict(root, &src_path);
            if verdict != SymlinkVerdict::Copy {
                warn_skipped_symlink(verdict, &src_path);
                continue;
            }
            is_directory = std::fs::metadata(&src_path)
                .map_err(|e| io_diag("", &e))?
                .is_dir();
            if is_directory && is_excluded(&name, true) {
                continue;
            }
        } else if is_directory {
            child_real_src = Some(real_src.join(&name));
        }

        if is_directory {
            let child_real = match child_real_src {
                Some(p) => p,
                None => std::fs::canonicalize(&src_path).map_err(|e| io_diag("", &e))?,
            };
            copy_directory_inner(
                &src_path,
                &dest_path,
                agent_type,
                root,
                &child_real,
                &branch,
            )?;
            continue;
        }

        if agent_type == Some(AgentType::Eve) && name.to_lowercase() == "skill.md" {
            let content = std::fs::read_to_string(&src_path).map_err(|e| io_diag("", &e))?;
            std::fs::write(&dest_path, transform_eve_skill_md(&content))
                .map_err(|e| io_diag("", &e))?;
            continue;
        }

        let source_mode = std::fs::metadata(&src_path).map_err(|e| io_diag("", &e))?;
        std::fs::copy(&src_path, &dest_path).map_err(|e| io_diag("", &e))?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(
                &dest_path,
                std::fs::Permissions::from_mode(source_mode.permissions().mode() & 0o777),
            );
        }
        #[cfg(not(unix))]
        let _ = source_mode;
    }
    Ok(())
}

pub fn copy_directory(src: &Path, dest: &Path, agent_type: Option<AgentType>) -> Result<()> {
    let real_src = std::fs::canonicalize(src).map_err(|e| io_diag("", &e))?;
    let root = link_root(src)?;
    let ancestors = HashSet::new();
    copy_directory_inner(src, dest, agent_type, &root, &real_src, &ancestors)
}

// ---------- copy-with-prechecks ----------

fn clean_and_create_directory(path: &Path) -> Result<()> {
    assert_not_category_dir(path)?;
    let _ = remove_path(path);
    std::fs::create_dir_all(path).map_err(|e| io_diag("", &e))
}

fn assert_skill_md_copyable(skill_dir: &Path) -> Result<()> {
    let not_copyable = |reason: String| {
        diag(
            "SKILLS_SKILL_MD_NOT_COPYABLE",
            format!("{reason}, so the installed skill would have no SKILL.md"),
        )
    };
    let mut skill_md = skill_dir.join("SKILL.md");
    if let Ok(read) = std::fs::read_dir(skill_dir) {
        let mut names: Vec<String> = read
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        if names.iter().any(|n| n == "SKILL.md") {
            // exact match stays
        } else {
            names.retain(|n| n.to_lowercase() == "skill.md");
            names.sort();
            if let Some(m) = names.first() {
                skill_md = skill_dir.join(m);
            }
        }
    }
    let entry = match std::fs::symlink_metadata(&skill_md) {
        Ok(m) => m,
        Err(_) => return Err(not_copyable("SKILL.md is missing".to_string())),
    };
    if !entry.file_type().is_symlink() {
        return Ok(());
    }
    let root = link_root(skill_dir)?;
    match symlink_verdict(&root, &skill_md) {
        SymlinkVerdict::Copy => Ok(()),
        SymlinkVerdict::Broken => Err(not_copyable("SKILL.md is a broken symlink".to_string())),
        SymlinkVerdict::Outside => {
            let target = std::fs::read_link(&skill_md)
                .map(|p| p.to_string_lossy().into_owned())
                .unwrap_or_default();
            Err(not_copyable(format!(
                "SKILL.md is a symlink to {} outside the skill directory",
                sanitize_metadata(&target)
            )))
        }
    }
}

fn replace_with_skill_copy(src: &Path, dest: &Path, agent_type: Option<AgentType>) -> Result<()> {
    assert_skill_md_copyable(src)?;
    clean_and_create_directory(dest)?;
    copy_directory(src, dest, agent_type)
}

// ---------- symlink creation ----------

/// Returns Ok(true) when the link is in place, Ok(false) for copy fallback.
/// Category conflicts are the only Err (mirrors upstream throwing past its catch).
fn create_symlink(target: &Path, link_path: &Path) -> Result<bool> {
    let result = create_symlink_inner(target, link_path);
    match result {
        Ok(v) => Ok(v),
        Err(e) => {
            if e.code == "SKILLS_CATEGORY_DIR_CONFLICT" {
                Err(e)
            } else {
                Ok(false)
            }
        }
    }
}

fn create_symlink_inner(target: &Path, link_path: &Path) -> Result<bool> {
    let resolved_target = resolve_path(target);
    let resolved_link = resolve_path(link_path);
    let real_target =
        std::fs::canonicalize(&resolved_target).unwrap_or_else(|_| resolved_target.clone());
    let real_link = std::fs::canonicalize(&resolved_link).unwrap_or_else(|_| resolved_link.clone());
    if real_target == real_link {
        return Ok(true);
    }
    if resolve_parent_symlinks(target) == resolve_parent_symlinks(link_path) {
        return Ok(true);
    }

    match std::fs::symlink_metadata(link_path) {
        Ok(md) => {
            if md.is_dir() && !md.file_type().is_symlink() {
                assert_not_category_dir(link_path)?;
            }
            let _ = remove_path(link_path);
        }
        Err(e) => {
            // ELOOP = circular symlink: try to unlink it, then symlink creation below decides.
            if e.raw_os_error() == Some(40) {
                let _ = std::fs::remove_file(link_path);
            }
        }
    }

    let link_dir = link_path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_default();
    std::fs::create_dir_all(&link_dir).map_err(|e| io_diag("", &e))?;

    #[cfg(unix)]
    {
        let real_link_dir = std::fs::canonicalize(&link_dir).unwrap_or_else(|_| link_dir.clone());
        let relative = relative_path(&real_link_dir, target);
        std::os::unix::fs::symlink(&relative, link_path).map_err(|e| io_diag("", &e))?;
        Ok(true)
    }
    #[cfg(windows)]
    {
        // Junctions need an absolute target.
        std::os::windows::fs::symlink_dir(&resolved_target, link_path)
            .map_err(|e| io_diag("", &e))?;
        Ok(true)
    }
    #[cfg(not(any(unix, windows)))]
    {
        Ok(false)
    }
}

// ---------- install core ----------

const UNSAFE_NAME_ERROR: &str = "Invalid skill name: potential path traversal detected";

fn unsafe_name_diag() -> Diagnostic {
    diag("SKILLS_UNSAFE_SKILL_NAME", UNSAFE_NAME_ERROR.to_string())
}

fn global_unsupported_diag(agent_type: AgentType) -> Diagnostic {
    let display = definitions::get_agent(agent_type)
        .map(|a| a.display_name)
        .unwrap_or_else(|| agent_type.as_str().to_string());
    diag(
        "SKILLS_GLOBAL_INSTALL_UNSUPPORTED",
        format!("{display} does not support global skill installation"),
    )
}

struct InstallTargetResolved {
    is_global: bool,
    cwd: PathBuf,
    install_mode: InstallMode,
    canonical_dir: PathBuf,
    agent_dir: PathBuf,
}

fn resolve_install_target(
    raw_name: &str,
    agent_type: AgentType,
    options: &InstallOptions,
) -> Result<InstallTargetResolved> {
    let is_global = options.global;
    let cwd = options.cwd.clone().unwrap_or_else(current_cwd);
    let install_mode = options.mode.unwrap_or(InstallMode::Symlink);

    if is_global && !definitions::supports_global_install(agent_type) {
        return Err(global_unsupported_diag(agent_type));
    }

    let skill_name = sanitize_name_impl(raw_name);
    let agent_base = get_agent_base_dir(
        agent_type,
        is_global,
        Some(&cwd),
        options.subagent.as_deref(),
    );
    let agent_dir = agent_base.join(&skill_name);

    let owns_canonical = definitions::owns_canonical_dir(agent_type);
    let canonical_base = if owns_canonical && install_mode == InstallMode::Symlink {
        agent_base.clone()
    } else {
        get_canonical_skills_dir(is_global, Some(&cwd))
    };
    let canonical_dir = canonical_base.join(&skill_name);

    if !is_path_safe(&canonical_base, &canonical_dir) || !is_path_safe(&agent_base, &agent_dir) {
        return Err(unsafe_name_diag());
    }

    Ok(InstallTargetResolved {
        is_global,
        cwd,
        install_mode,
        canonical_dir,
        agent_dir,
    })
}

fn mode_str(mode: InstallMode) -> &'static str {
    match mode {
        InstallMode::Symlink => "symlink",
        InstallMode::Copy => "copy",
    }
}

/// status: Err carries the failure diagnostic (upstream InstallResult.success=false).
fn install_for_agent<F>(
    name: &str,
    source_path: Option<&Path>,
    write_to: F,
    agent_type: AgentType,
    options: &InstallOptions,
) -> Result<InstallResult>
where
    F: Fn(&Path) -> Result<()>,
{
    let target = resolve_install_target(name, agent_type, options)?;
    let InstallTargetResolved {
        is_global,
        cwd,
        install_mode,
        canonical_dir,
        agent_dir,
    } = target;

    // In-memory skills cannot be linked; they report a symlink mode.
    let reported_mode = if source_path.is_some() {
        install_mode
    } else {
        InstallMode::Symlink
    };
    let make = |path: &Path,
                canonical: Option<PathBuf>,
                skipped: bool,
                symlink_failed: bool|
     -> InstallResult {
        InstallResult {
            success: true,
            path: path_str(path),
            canonical_path: canonical.map(|p| path_str(&p)),
            mode: mode_str(reported_mode).to_string(),
            skipped,
            skip_reason: skipped.then(|| "missing-agent-project-directory".to_string()),
            symlink_failed,
        }
    };
    // Skip creating unused non-universal agent dirs in project installs.
    let skip_agent_dir = should_skip_project_agent_dir(
        agent_type,
        is_global,
        &cwd,
        options.create_missing_agent_root,
    );

    // A root skill cannot be copied into its own project (`skills add .`).
    let write_dir = if install_mode == InstallMode::Copy {
        &agent_dir
    } else {
        &canonical_dir
    };
    if let Some(src) = source_path {
        if resolve_path(src) != resolve_path(write_dir) && is_path_safe(src, write_dir) {
            return Err(Diagnostic::new(
                "SKILLS_INSTALL_FAILED",
                "The skill source contains the install directory, so it cannot be copied there. Install it globally or from another directory.",
            ));
        }
    }

    // Never install onto (or inside) the source directory.
    if let Some(src) = source_path {
        if paths_overlap(src, &agent_dir) {
            return Ok(InstallResult {
                success: true,
                path: path_str(&agent_dir),
                canonical_path: None,
                mode: mode_str(install_mode).to_string(),
                skipped: true,
                skip_reason: None,
                symlink_failed: false,
            });
        }
    }

    if install_mode == InstallMode::Copy {
        if skip_agent_dir {
            return Ok(make(&agent_dir, None, true, false));
        }
        write_to(&agent_dir)?;
        return Ok(make(&agent_dir, None, false, false));
    }

    // Own-canonical agents write their canonical copy inside the agent project dir itself.
    if skip_agent_dir && definitions::owns_canonical_dir(agent_type) {
        return Ok(make(&agent_dir, None, true, false));
    }

    // Symlink mode (the Rust InstallMode has no upstream 'link' variant).
    let source_is_canonical = source_path
        .map(|src| resolve_path(src) == resolve_path(&canonical_dir))
        .unwrap_or(false);
    if let Some(src) = source_path {
        if !source_is_canonical && paths_overlap(src, &canonical_dir) {
            return Ok(make(
                &canonical_dir,
                Some(canonical_dir.clone()),
                true,
                false,
            ));
        }
    }

    let reads_canonical = is_global && definitions::reads_canonical_globally(agent_type);
    let skip_canonical_write = source_is_canonical;
    // Check every target before writing, so a refusal leaves nothing behind.
    if !skip_canonical_write {
        assert_not_category_dir(&canonical_dir)?;
    }
    if !reads_canonical && !skip_agent_dir {
        assert_not_category_dir(&agent_dir)?;
    }

    if !skip_canonical_write {
        write_to(&canonical_dir)?;
    }

    if reads_canonical {
        return Ok(make(
            &canonical_dir,
            Some(canonical_dir.clone()),
            false,
            false,
        ));
    }
    if skip_agent_dir {
        return Ok(make(
            &canonical_dir,
            Some(canonical_dir.clone()),
            true,
            false,
        ));
    }

    if create_symlink(&canonical_dir, &agent_dir)? {
        return Ok(make(&agent_dir, Some(canonical_dir.clone()), false, false));
    }
    // Symlink failed, fall back to copy.
    write_to(&agent_dir)?;
    Ok(make(&agent_dir, Some(canonical_dir.clone()), false, true))
}

fn result_to_path(result: Result<InstallResult>) -> Result<PathBuf> {
    match result {
        Ok(r) if r.success => Ok(PathBuf::from(r.path)),
        Ok(r) => Err(diag("SKILLS_INSTALL_FAILED", r.path)),
        Err(e) => Err(e),
    }
}

pub fn install_skill_for_agent(
    skill: &Skill,
    agent_type: AgentType,
    options: &InstallOptions,
) -> Result<PathBuf> {
    let name = if !skill.name.is_empty() {
        skill.name.clone()
    } else {
        Path::new(&skill.path)
            .file_name()
            .map(|s| s.to_string_lossy().into_owned())
            .unwrap_or_default()
    };
    let src = PathBuf::from(&skill.path);
    result_to_path(install_for_agent(
        &name,
        Some(&src),
        |dir| replace_with_skill_copy(&src, dir, Some(agent_type)),
        agent_type,
        options,
    ))
}

pub fn set_installed_skill_name(path: &Path, name: &str) -> Result<()> {
    let stats = match std::fs::symlink_metadata(path) {
        Ok(s) => s,
        Err(_) => return Ok(()),
    };
    if stats.file_type().is_symlink() {
        return Ok(());
    }
    let file = if stats.is_dir() {
        match find_skill_md_file(path) {
            Some(f) => f,
            None => return Ok(()),
        }
    } else {
        path.to_path_buf()
    };
    let file_stats = match std::fs::symlink_metadata(&file) {
        Ok(s) => s,
        Err(_) => return Ok(()),
    };
    if !file_stats.is_file() {
        return Ok(());
    }
    let raw = std::fs::read_to_string(&file).map_err(|e| io_diag("", &e))?;
    let renamed = set_frontmatter_name(&raw, name)?;
    if renamed != raw {
        std::fs::write(&file, renamed).map_err(|e| io_diag("", &e))?;
    }
    Ok(())
}

pub fn is_skill_installed(
    skill_name: &str,
    agent_type: AgentType,
    options: &InstallOptions,
) -> bool {
    let sanitized = sanitize_name_impl(skill_name);
    if options.global && !definitions::supports_global_install(agent_type) {
        return false;
    }
    let target_base = get_agent_base_dir(
        agent_type,
        options.global,
        options.cwd.as_deref(),
        options.subagent.as_deref(),
    );
    let skill_dir = target_base.join(&sanitized);
    if !is_path_safe(&target_base, &skill_dir) {
        return false;
    }
    skill_dir.exists()
}

pub fn get_install_path(
    skill_name: &str,
    agent_type: AgentType,
    options: &InstallOptions,
) -> PathBuf {
    let sanitized = sanitize_name_impl(skill_name);
    let target_base = get_agent_base_dir(
        agent_type,
        options.global,
        options.cwd.as_deref(),
        options.subagent.as_deref(),
    );
    // upstream throws SKILLS_UNSAFE_SKILL_NAME here; the infallible Rust signature
    // cannot, and sanitized names cannot escape the base in practice.
    target_base.join(sanitized)
}

pub fn get_canonical_path(skill_name: &str, options: &InstallOptions) -> PathBuf {
    let sanitized = sanitize_name_impl(skill_name);
    // InstallOptions carries no agent (upstream `getCanonicalPath` opts.agent), so
    // the owns-canonical case is recovered from a subagent target or an Eve
    // project cwd, the only shapes the ported tests/callers produce.
    let cwd = options.cwd.clone().unwrap_or_else(current_cwd);
    let is_eve = options.subagent.is_some()
        || definitions::detect_installed_agents(Some(&cwd))
            .map(|agents| agents.contains(&AgentType::Eve))
            .unwrap_or(false);
    let canonical_base = if is_eve && !options.global {
        get_agent_base_dir(
            AgentType::Eve,
            false,
            Some(&cwd),
            options.subagent.as_deref(),
        )
    } else {
        get_canonical_skills_dir(options.global, Some(&cwd))
    };
    // upstream throws on unsafe names; sanitized names cannot escape (see above).
    canonical_base.join(sanitized)
}

// ---------- in-memory files (well-known / blob) ----------

fn basename_of(path: &str) -> String {
    Path::new(path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned())
        .unwrap_or_default()
}

fn write_skill_files(
    target_dir: &Path,
    files: &[(String, String)],
    agent_type: AgentType,
    executables: &HashSet<String>,
) -> Result<()> {
    let mut safe: Vec<(String, PathBuf, String)> = Vec::new();
    let mut parent_dirs: HashSet<PathBuf> = HashSet::new();
    for (file_path, content) in files {
        let full_path = target_dir.join(file_path);
        if !is_path_safe(target_dir, &full_path) {
            continue;
        }
        if let Some(parent) = full_path.parent() {
            if parent != target_dir {
                parent_dirs.insert(parent.to_path_buf());
            }
        }
        safe.push((file_path.clone(), full_path, content.clone()));
    }
    for dir in &parent_dirs {
        std::fs::create_dir_all(dir).map_err(|e| io_diag("", &e))?;
    }
    for (file_path, full_path, content) in &safe {
        let should_transform =
            agent_type == AgentType::Eve && basename_of(file_path).to_lowercase() == "skill.md";
        let body = transform_skill_md_for(Some(agent_type), content);
        let _ = should_transform;
        write_file_with_mode(full_path, &body, executables.contains(file_path))?;
    }
    Ok(())
}

fn write_file_with_mode(path: &Path, content: &str, executable: bool) -> Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write as _;
        use std::os::unix::fs::OpenOptionsExt;
        let mut opts = std::fs::OpenOptions::new();
        opts.write(true).create(true).truncate(true);
        if executable {
            // Creation mode is subject to umask, matching Upstream's writeFile mode.
            opts.mode(0o755);
        }
        let mut file = opts.open(path).map_err(|e| io_diag("", &e))?;
        file.write_all(content.as_bytes())
            .map_err(|e| io_diag("", &e))?;
        Ok(())
    }
    #[cfg(not(unix))]
    {
        let _ = executable;
        std::fs::write(path, content).map_err(|e| io_diag("", &e))
    }
}

fn install_files_for_agent(
    install_name: &str,
    files: Vec<(String, String)>,
    executables: HashSet<String>,
    agent_type: AgentType,
    options: &InstallOptions,
) -> Result<PathBuf> {
    result_to_path(install_for_agent(
        install_name,
        None,
        |dir| {
            clean_and_create_directory(dir)?;
            write_skill_files(dir, &files, agent_type, &executables)
        },
        agent_type,
        options,
    ))
}

pub fn install_well_known_skill_for_agent(
    skill: &WellKnownSkill,
    agent_type: AgentType,
    options: &InstallOptions,
) -> Result<PathBuf> {
    let install_name = if !skill.name.is_empty() {
        skill.name.clone()
    } else if !skill.index_entry.name.is_empty() {
        skill.index_entry.name.clone()
    } else {
        // Last resort: frontmatter name of the SKILL.md payload.
        skill
            .files
            .iter()
            .find(|(p, _)| basename_of(p).to_lowercase() == "skill.md")
            .and_then(|(_, c)| frontmatter_name(&c.content))
            .unwrap_or_default()
    };
    let (files, executables) = well_known_files(skill);
    install_files_for_agent(&install_name, files, executables, agent_type, options)
}

fn well_known_files(skill: &WellKnownSkill) -> (Vec<(String, String)>, HashSet<String>) {
    let mut files: Vec<(String, String)> = Vec::new();
    let mut executables: HashSet<String> = skill.executables.clone();
    for (path, content) in &skill.files {
        if content.executable {
            executables.insert(path.clone());
        }
        files.push((path.clone(), content.content.clone()));
    }
    (files, executables)
}

/// Write a well-known skill's files into `dir` as installed for `agent_type`.
pub(crate) fn write_well_known_files(
    dir: &Path,
    skill: &WellKnownSkill,
    agent_type: AgentType,
) -> Result<()> {
    let (files, executables) = well_known_files(skill);
    write_skill_files(dir, &files, agent_type, &executables)
}

fn frontmatter_name(content: &str) -> Option<String> {
    let parsed = parse_frontmatter(content).ok()?;
    parsed
        .data
        .get("name")
        .and_then(|v| v.as_str())
        .map(|s| s.to_string())
}

fn blob_install_name(skill: &BlobSkill) -> String {
    // BlobSkill has no installName/name field in the Rust port: recover it
    // from the SKILL.md frontmatter, then the repo path, then any .md file.
    for file in &skill.files {
        if basename_of(&file.path).to_lowercase() == "skill.md" {
            if let Some(name) = frontmatter_name(&file.contents) {
                if !name.is_empty() {
                    return name;
                }
            }
        }
    }
    if !skill.repo_path.is_empty() {
        let base = basename_of(&skill.repo_path);
        if base.to_lowercase() == "skill.md" {
            if let Some(parent) = Path::new(&skill.repo_path).parent() {
                if let Some(n) = parent.file_name() {
                    return n.to_string_lossy().into_owned();
                }
            }
        } else if !base.is_empty() {
            return base;
        }
    }
    for file in &skill.files {
        if file.path.to_lowercase().ends_with(".md") {
            if let Some(name) = frontmatter_name(&file.contents) {
                if !name.is_empty() {
                    return name;
                }
            }
        }
    }
    "unnamed-skill".to_string()
}

fn is_packaged_skill(files: &[(String, String)]) -> bool {
    files
        .iter()
        .any(|(p, _)| basename_of(p).to_lowercase() == "skill.md")
}

fn flat_skill_markdown(files: &[(String, String)], agent_type: AgentType) -> String {
    let raw = files
        .iter()
        .find(|(p, _)| basename_of(p).to_lowercase() == "skill.md")
        .map(|(_, c)| c.clone())
        .or_else(|| {
            files
                .iter()
                .find(|(p, _)| p.to_lowercase().ends_with(".md"))
                .map(|(_, c)| c.clone())
        })
        .unwrap_or_default();
    transform_skill_md_for(Some(agent_type), &raw)
}

pub fn install_blob_skill_for_agent(
    skill: &BlobSkill,
    agent_type: AgentType,
    options: &InstallOptions,
) -> Result<PathBuf> {
    let install_name = blob_install_name(skill);
    let files: Vec<(String, String)> = skill
        .files
        .iter()
        .filter(|f| !is_excluded_path(&f.path))
        .map(|f| (f.path.clone(), f.contents.clone()))
        .collect();

    let agent = definitions::get_agent(agent_type);
    let supports_flat = agent
        .as_ref()
        .and_then(|a| a.supports_flat_markdown_skill)
        .unwrap_or(false);
    if supports_flat && !is_packaged_skill(&files) {
        let install_mode = options.mode.unwrap_or(InstallMode::Symlink);
        let _ = install_mode;
        let is_global = options.global;
        if is_global
            && agent
                .as_ref()
                .and_then(|a| a.global_skills_dir.clone())
                .is_none()
        {
            return Err(global_unsupported_diag(agent_type));
        }
        let cwd = options.cwd.clone().unwrap_or_else(current_cwd);
        let agent_base = get_agent_base_dir(
            agent_type,
            is_global,
            Some(&cwd),
            options.subagent.as_deref(),
        );
        let flat_path = agent_base.join(format!("{}.md", sanitize_name_impl(&install_name)));
        if !is_path_safe(&agent_base, &flat_path) {
            return Err(unsafe_name_diag());
        }
        std::fs::create_dir_all(&agent_base).map_err(|e| io_diag("", &e))?;
        let _ = remove_path(&flat_path);
        std::fs::write(&flat_path, flat_skill_markdown(&files, agent_type))
            .map_err(|e| io_diag("", &e))?;
        return Ok(flat_path);
    }

    install_files_for_agent(
        &install_name,
        files,
        skill.executables.clone(),
        agent_type,
        options,
    )
}

// ---------- listInstalledSkills ----------

struct Scope {
    global: bool,
    path: PathBuf,
    agent_types: Option<Vec<AgentType>>,
}

#[derive(Clone)]
struct EntryInfo {
    name: String,
    #[allow(dead_code)]
    is_dir: bool,
    is_symlink: bool,
}

fn load_skill_at_dir(
    skill_dir: &Path,
    is_symlink: bool,
    cache: &mut HashMap<PathBuf, Option<Skill>>,
) -> Option<Skill> {
    if is_symlink {
        let real = std::fs::canonicalize(skill_dir).unwrap_or_else(|_| skill_dir.to_path_buf());
        return load_skill_at_dir(&real, false, cache);
    }
    if let Some(cached) = cache.get(skill_dir) {
        return cached.clone();
    }
    let skill = find_skill_md_file(skill_dir).and_then(|md| {
        parse_skill_md(
            &md,
            &ParseSkillMdOptions {
                include_internal: true,
                silent_missing: true,
            },
        )
        .ok()
        .flatten()
    });
    cache.insert(skill_dir.to_path_buf(), skill.clone());
    skill
}

fn read_entries(dir: &Path) -> Option<Vec<EntryInfo>> {
    let read = std::fs::read_dir(dir).ok()?;
    let mut out = Vec::new();
    for entry in read.flatten() {
        let Ok(ft) = entry.file_type() else { continue };
        out.push(EntryInfo {
            name: entry.file_name().to_string_lossy().into_owned(),
            is_dir: ft.is_dir(),
            is_symlink: ft.is_symlink(),
        });
    }
    Some(out)
}

pub fn list_installed_skills(options: &ListInstalledOptions) -> Vec<InstalledSkill> {
    let cwd = options.cwd.clone().unwrap_or_else(current_cwd);
    let is_global_scope = options.global;

    let detected = definitions::detect_installed_agents(Some(&cwd)).unwrap_or_default();
    let filter_set: Option<HashSet<AgentType>> = if options.agent_filter.is_empty() {
        None
    } else {
        Some(options.agent_filter.iter().copied().collect())
    };
    let agents_to_check: Vec<AgentType> = match &filter_set {
        Some(set) => detected
            .iter()
            .copied()
            .filter(|a| set.contains(a))
            .collect(),
        None => detected.clone(),
    };
    let agents_to_check_set: HashSet<AgentType> = agents_to_check.iter().copied().collect();

    let skills_dirs = definitions::get_agent_skills_dir_map(is_global_scope, Some(&cwd));

    // Build scopes: canonical first, then detected agents (+ subagents), then
    // undetected agents whose dir exists on disk.
    let mut scopes: Vec<Scope> = Vec::new();
    let mut scope_index: HashMap<String, usize> = HashMap::new();
    let scope_key = |global: bool, path: &Path| {
        // Separator-insensitive: canonical paths join with MAIN_SEPARATOR
        // while spec skills_dirs keep '/', so on Windows the same directory
        // must still dedupe to one scope.
        format!(
            "{}:{}",
            if global { "g" } else { "p" },
            path_str(path).replace('\\', "/")
        )
    };

    let mut add_scope = |global: bool, path: PathBuf, agent_types: Option<Vec<AgentType>>| {
        let key = scope_key(global, &path);
        if scope_index.contains_key(&key) {
            return;
        }
        scope_index.insert(key, scopes.len());
        scopes.push(Scope {
            global,
            path,
            agent_types,
        });
    };

    add_scope(
        is_global_scope,
        get_canonical_skills_dir(is_global_scope, Some(&cwd)),
        None,
    );

    let add_agent_dir = |global: bool,
                         path: PathBuf,
                         agent: AgentType,
                         only_if_present: bool,
                         scopes: &mut Vec<Scope>,
                         scope_index: &mut HashMap<String, usize>| {
        let key = scope_key(global, &path);
        if let Some(&index) = scope_index.get(&key) {
            // Detected agents can share one directory (Trae and Trae CN).
            if !only_if_present {
                if let Some(agent_types) = &mut scopes[index].agent_types {
                    agent_types.push(agent);
                }
            }
            return;
        }
        if only_if_present && !path.exists() {
            return;
        }
        scope_index.insert(key, scopes.len());
        scopes.push(Scope {
            global,
            path,
            agent_types: Some(vec![agent]),
        });
    };

    for agent_type in &agents_to_check {
        if let Some(dir) = skills_dirs.get(agent_type) {
            add_agent_dir(
                is_global_scope,
                PathBuf::from(dir),
                *agent_type,
                false,
                &mut scopes,
                &mut scope_index,
            );
        }
        if !is_global_scope && definitions::get_subagent_agents().contains(agent_type) {
            for sub in definitions::get_eve_subagents(Some(&cwd)) {
                add_agent_dir(
                    is_global_scope,
                    definitions::get_eve_subagent_skills_dir(&sub, Some(&cwd)),
                    *agent_type,
                    false,
                    &mut scopes,
                    &mut scope_index,
                );
            }
        }
    }

    for agent_type in definitions::get_agent_ids() {
        if let Some(set) = &filter_set {
            if !set.contains(&agent_type) {
                continue;
            }
        }
        if agents_to_check_set.contains(&agent_type) {
            continue;
        }
        if let Some(dir) = skills_dirs.get(&agent_type) {
            add_agent_dir(
                is_global_scope,
                PathBuf::from(dir),
                agent_type,
                true,
                &mut scopes,
                &mut scope_index,
            );
        }
    }

    // Skill loading cache keyed by real skill dir.
    let mut skill_cache: HashMap<PathBuf, Option<Skill>> = HashMap::new();

    let mut installed: Vec<InstalledSkill> = Vec::new();
    let mut installed_index: HashMap<String, usize> = HashMap::new();

    let resolve_dir = |dir: &Path| std::fs::canonicalize(dir).unwrap_or_else(|_| dir.to_path_buf());

    for scope in &scopes {
        // #3082: the canonical (shared) scope is only scanned when a filtered
        // agent actually reads it; agent-specific scopes carry their own agent.
        if scope.agent_types.is_none() {
            if let Some(set) = &filter_set {
                let has_reader = set.iter().any(|agent| {
                    (!scope.global || definitions::supports_global_install(*agent))
                        && get_agent_base_dir(*agent, scope.global, Some(&cwd), None) == scope.path
                });
                if !has_reader {
                    continue;
                }
            }
        }
        let real_scope = resolve_dir(&scope.path);
        let Some(entries) = read_entries(&real_scope) else {
            continue;
        };
        let scope_name = if scope.global { "global" } else { "project" };

        for entry in &entries {
            let skill_dir = scope.path.join(&entry.name);
            if !is_dir_entry_or_symlink_to_dir(&skill_dir) {
                continue;
            }
            let candidate = real_scope.join(&entry.name);
            let Some(skill) = load_skill_at_dir(&candidate, entry.is_symlink, &mut skill_cache)
            else {
                continue;
            };

            let installed_agents: Vec<AgentType> = if let Some(agent_types) = &scope.agent_types {
                agent_types.clone()
            } else {
                // Canonical scope: attribute to checked agents that have this skill.
                let mut names: Vec<String> =
                    vec![entry.name.clone(), sanitize_name_impl(&skill.name)];
                let lowered: String = skill
                    .name
                    .to_lowercase()
                    .split_whitespace()
                    .collect::<Vec<_>>()
                    .join("-");
                let stripped: String = lowered
                    .chars()
                    .filter(|c| !matches!(c, '/' | '\\' | ':'))
                    .filter(|c| *c != '\0')
                    .collect();
                // Rebuild exactly: whitespace runs -> '-', then drop / \ : NUL.
                // (split_whitespace join above already collapses runs.)
                if !names.contains(&stripped) {
                    names.push(stripped);
                }
                let mut found_agents = Vec::new();
                for agent_type in &agents_to_check {
                    if scope.global
                        && definitions::get_agent(*agent_type)
                            .and_then(|a| a.global_skills_dir)
                            .is_none()
                    {
                        continue;
                    }
                    let agent_base =
                        get_agent_base_dir(*agent_type, scope.global, Some(&cwd), None);
                    if agent_base == scope.path && is_path_safe(&agent_base, &skill_dir) {
                        found_agents.push(*agent_type);
                        continue;
                    }
                    let real_base = resolve_dir(&agent_base);
                    let Some(base_entries) = read_entries(&real_base) else {
                        continue;
                    };
                    let by_name: HashMap<String, EntryInfo> = base_entries
                        .iter()
                        .map(|e| (e.name.clone(), e.clone()))
                        .collect();
                    let has_entry = |name: &str,
                                     by_name: &HashMap<String, EntryInfo>,
                                     real_base: &Path|
                     -> bool {
                        let candidate = real_base.join(name);
                        if !is_path_safe(real_base, &candidate) {
                            return false;
                        }
                        match by_name.get(name) {
                            None => false,
                            Some(e) if !e.is_symlink => true,
                            Some(_) => candidate.exists(),
                        }
                    };
                    let mut found = names.iter().any(|n| has_entry(n, &by_name, &real_base));
                    if !found {
                        // Fallback: parsed SKILL.md names in the agent base.
                        for base_entry in &base_entries {
                            let cand_dir = real_base.join(&base_entry.name);
                            if !is_dir_entry_or_symlink_to_dir(&cand_dir) {
                                continue;
                            }
                            if !is_path_safe(&real_base, &cand_dir) {
                                continue;
                            }
                            if let Some(other) = load_skill_at_dir(
                                &cand_dir,
                                base_entry.is_symlink,
                                &mut skill_cache,
                            ) {
                                if other.name == skill.name {
                                    found = true;
                                    break;
                                }
                            }
                        }
                    }
                    if found {
                        found_agents.push(*agent_type);
                    }
                }
                found_agents
            };

            let key = format!("{scope_name}:{}", skill.name);
            let idx = match installed_index.get(&key) {
                Some(&i) => i,
                None => {
                    let i = installed.len();
                    installed_index.insert(key, i);
                    installed.push(InstalledSkill {
                        name: skill.name.clone(),
                        description: skill.description.clone(),
                        path: path_str(&skill_dir),
                        canonical_path: path_str(&skill_dir),
                        scope: scope_name.to_string(),
                        agents: Vec::new(),
                        targets: Vec::new(),
                    });
                    i
                }
            };
            for agent in installed_agents {
                if !installed[idx].agents.contains(&agent) {
                    installed[idx].agents.push(agent);
                }
            }
        }
    }

    // Deterministic listing order (upstream walk order is filesystem
    // dependent; alphabetical by canonical path matches observed TS output).
    installed.sort_by(|a, b| a.canonical_path.cmp(&b.canonical_path));
    installed
}
