use crate::agents::definitions::{
    get_agent_ids, get_agent_skills_dir_map, get_all_subagent_skills_dirs,
};
use crate::agents::installer::{get_canonical_path, get_install_path, InstallOptions};
use crate::lock::local::{
    compute_skill_file_hash, compute_skill_folder_hash, read_local_lock, LocalSkillLockEntry,
};
use crate::skills::hash::is_excluded;
use crate::skills::sanitize::sanitize_name;
use crate::sources::git::{
    cleanup_temp_dir, clone_repo, fetch_submodules, get_head_commit, is_commit_sha,
    is_git_path_missing, CloneOptions,
};
use serde::{Deserialize, Serialize};
use std::collections::{HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PruneLockEntry {
    #[serde(rename = "skillPath", default, skip_serializing_if = "Option::is_none")]
    pub skill_path: Option<String>,
    #[serde(
        rename = "sourceType",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub source_type: Option<String>,
    #[serde(rename = "source", default)]
    pub source: String,
}

/// Literal checks reachable through the public stub entry shape. The stub
/// `PruneLockEntry` carries no `computedHash`/`commit`/`skillName` fields, so
/// every project entry stops at the trusted-hash literal here; the full
/// verification below (`prune_skip_reason_full`) runs on the real
/// `LocalSkillLockEntry` from `update.rs`.
pub fn prune_skip_reason(
    name: &str,
    is_global: bool,
    _lock_skills: Option<&HashMap<String, PruneLockEntry>>,
    current_checkout: Option<&str>,
) -> Option<String> {
    if is_global {
        return Some(
            "the global lock does not contain a portable installed-content hash".to_string(),
        );
    }
    if current_checkout.is_none() {
        return Some("this source has no Git checkout to verify".to_string());
    }
    if name == "*" {
        return Some("the installed name is reserved by the remove command".to_string());
    }
    Some("no trusted installed-content hash is available".to_string())
}

fn is_within(root: &Path, target: &Path) -> bool {
    target == root || target.starts_with(root)
}

#[cfg(unix)]
fn file_mode(metadata: &fs::Metadata) -> u32 {
    use std::os::unix::fs::MetadataExt;
    metadata.mode() & 0o7777
}

#[cfg(not(unix))]
fn file_mode(_metadata: &fs::Metadata) -> u32 {
    0
}

/// Returns Ok(Some(metadata)), Ok(None) on ENOENT, Err when uninspectable.
fn try_lstat(target: &Path) -> Result<Option<fs::Metadata>, ()> {
    match fs::symlink_metadata(target) {
        Ok(metadata) => Ok(Some(metadata)),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(_) => Err(()),
    }
}

fn try_realpath(target: &Path) -> Option<PathBuf> {
    fs::canonicalize(target).ok()
}

/// Compare exact bytes and modes; lock hashes normalize or omit some content.
/// With `skill_file_name`, the installed copy must hold only that file.
/// Err mirrors a throwing lstat/readdir in upstream (caught by the caller).
fn matches_installed_copy(
    reference_dir: &Path,
    installed_dir: &Path,
    skill_file_name: Option<&str>,
) -> Result<bool, ()> {
    let mode = |path: &Path| -> Result<u32, ()> {
        fs::symlink_metadata(path)
            .map(|m| file_mode(&m))
            .map_err(|_| ())
    };
    if mode(reference_dir)? != mode(installed_dir)? {
        return Ok(false);
    }
    let read_entries = |dir: &Path| -> Result<Vec<(String, bool, bool)>, ()> {
        // (name, is_directory, is_file) — symlinks report neither.
        let entries = fs::read_dir(dir).map_err(|_| ())?;
        let mut out = Vec::new();
        for entry in entries {
            let entry = entry.map_err(|_| ())?;
            let ft = entry.file_type().map_err(|_| ())?;
            out.push((
                entry.file_name().to_string_lossy().into_owned(),
                ft.is_dir(),
                ft.is_file(),
            ));
        }
        Ok(out)
    };
    let source_entries: Vec<(String, bool, bool)> = read_entries(reference_dir)?
        .into_iter()
        .filter(|(name, is_dir, _)| match skill_file_name {
            Some(file) => name == file,
            None => !is_excluded(name, *is_dir),
        })
        .collect();
    let installed_entries = read_entries(installed_dir)?;
    if source_entries.len() != installed_entries.len() {
        return Ok(false);
    }
    let installed_names: HashSet<&str> = installed_entries
        .iter()
        .map(|(n, _, _)| n.as_str())
        .collect();

    for (entry_name, _is_dir, _is_file) in &source_entries {
        if !installed_names.contains(entry_name.as_str()) {
            return Ok(false);
        }
        let source_path = reference_dir.join(entry_name);
        let installed_path = installed_dir.join(entry_name);
        let source_stats = fs::symlink_metadata(&source_path).map_err(|_| ())?;
        let installed_stats = fs::symlink_metadata(&installed_path).map_err(|_| ())?;
        if skill_file_name.is_none() && source_stats.is_dir() && installed_stats.is_dir() {
            if !matches_installed_copy(&source_path, &installed_path, None)? {
                return Ok(false);
            }
        } else if source_stats.is_file() && installed_stats.is_file() {
            if file_mode(&source_stats) != file_mode(&installed_stats) {
                return Ok(false);
            }
            let source_bytes = fs::read(&source_path).map_err(|_| ())?;
            let installed_bytes = fs::read(&installed_path).map_err(|_| ())?;
            if source_bytes != installed_bytes {
                return Ok(false);
            }
        } else {
            // Symlinks, special files, and type changes require manual review.
            return Ok(false);
        }
    }
    Ok(true)
}

/// Refuse to follow source symlinks or mistake an invalid SKILL.md for a deletion.
fn upstream_path_is_missing(checkout: &Path, skill_path: &str) -> bool {
    let parts: Vec<&str> = skill_path
        .split(['/', '\\'])
        .filter(|part| !part.is_empty())
        .collect();
    if Path::new(skill_path).is_absolute() || parts.iter().any(|p| *p == "." || *p == "..") {
        return false;
    }
    let mut current = checkout.to_path_buf();
    for part in &parts {
        current.push(part);
        match try_lstat(&current) {
            Err(()) => return false,
            Ok(Some(metadata)) => {
                if metadata.file_type().is_symlink() {
                    return false;
                }
            }
            Ok(None) => return is_git_path_missing(checkout, &parts.join("/")),
        }
    }
    false
}

enum Inspected {
    Missing,
    Uninspectable,
    Present {
        is_symlink: bool,
        is_directory: bool,
        resolved_path: PathBuf,
        target: Option<PathBuf>,
    },
}

fn inspect_install_path(target: &Path, folder_name: &str) -> Result<Inspected, ()> {
    let metadata = match try_lstat(target) {
        Err(()) => return Ok(Inspected::Uninspectable),
        Ok(None) => return Ok(Inspected::Missing),
        Ok(Some(metadata)) => metadata,
    };
    let parent = target.parent().unwrap_or(Path::new("."));
    let real_parent = fs::canonicalize(parent).map_err(|_| ())?;
    Ok(Inspected::Present {
        is_symlink: metadata.file_type().is_symlink(),
        is_directory: metadata.is_dir(),
        resolved_path: real_parent.join(folder_name),
        target: try_realpath(target),
    })
}

fn lock_fields_match(a: &LocalSkillLockEntry, b: &LocalSkillLockEntry) -> bool {
    a.source == b.source
        && a.source_url == b.source_url
        && a.source_type == b.source_type
        && a.r#ref == b.r#ref
        && a.skill_path == b.skill_path
        && a.skill_name == b.skill_name
        && a.computed_hash == b.computed_hash
        && a.computed_hash_scope == b.computed_hash_scope
        && a.commit == b.commit
}

/// Verify every path removeCommand could delete against the original Git checkout.
pub(crate) fn prune_skip_reason_full(
    name: &str,
    is_global: bool,
    entry: Option<&LocalSkillLockEntry>,
    current_checkout: Option<&Path>,
) -> Option<String> {
    if is_global {
        return Some(
            "the global lock does not contain a portable installed-content hash".to_string(),
        );
    }
    let Some(current_checkout) = current_checkout else {
        return Some("this source has no Git checkout to verify".to_string());
    };
    if name == "*" {
        return Some("the installed name is reserved by the remove command".to_string());
    }
    let Some(entry) = entry.filter(|e| !e.computed_hash.is_empty()) else {
        return Some("no trusted installed-content hash is available".to_string());
    };
    if entry.source_type == "local" || entry.source_type == "node_modules" {
        return Some("the skill comes from a local source".to_string());
    }
    let skill_path = entry.skill_path.as_deref().unwrap_or("");
    let commit = entry.commit.as_deref().unwrap_or("");
    if entry.source.is_empty()
        || skill_path.is_empty()
        || commit.is_empty()
        || !is_commit_sha(commit)
    {
        return Some("the original source, path, or commit is unavailable".to_string());
    }
    if entry
        .skill_name
        .as_deref()
        .is_some_and(|skill_name| skill_name != name)
    {
        return Some("the installed skill was renamed".to_string());
    }

    let local_entry = crate::sources::update_source::LocalUpdateSourceEntry {
        source: entry.source.clone(),
        source_url: entry.source_url.clone(),
        source_type: Some(entry.source_type.clone()),
        r#ref: entry.r#ref.clone(),
        skill_path: entry.skill_path.clone(),
        skill_name: entry.skill_name.clone(),
    };
    let clone_source = crate::sources::update_source::build_local_clone_source(&local_entry);
    let clone_source = match clone_source {
        Some(source) if upstream_path_is_missing(current_checkout, skill_path) => source,
        _ => {
            return Some("the current source path cannot be verified as deleted".to_string());
        }
    };

    let original_checkout = match clone_repo(&clone_source, Some(commit), &CloneOptions::default())
    {
        Ok(dir) => dir,
        Err(_) => return Some("the original installed commit cannot be retrieved".to_string()),
    };

    fetch_submodules(&original_checkout, None, true);
    let result = prune_verify(name, entry, &original_checkout, skill_path, commit);
    let _ = cleanup_temp_dir(&original_checkout);
    result
}

fn prune_verify(
    name: &str,
    entry: &LocalSkillLockEntry,
    original_checkout: &Path,
    skill_path: &str,
    commit: &str,
) -> Option<String> {
    // Mirrors the upstream try/catch: inspection failures abort with one literal.
    match prune_verify_inner(name, entry, original_checkout, skill_path, commit) {
        Ok(reason) => reason,
        Err(()) => Some("the installed or original contents cannot be inspected".to_string()),
    }
}

fn prune_verify_inner(
    name: &str,
    entry: &LocalSkillLockEntry,
    original_checkout: &Path,
    skill_path: &str,
    commit: &str,
) -> Result<Option<String>, ()> {
    let head_commit = get_head_commit(original_checkout)
        .ok()
        .flatten()
        .map(|h| h.to_lowercase());
    if head_commit.as_deref() != Some(commit.to_lowercase().as_str()) {
        return Ok(Some(
            "the original installed commit cannot be verified".to_string(),
        ));
    }
    let reference_dir = original_checkout.join(
        Path::new(skill_path)
            .parent()
            .map(|p| p.to_path_buf())
            .unwrap_or_default(),
    );
    let real_checkout = fs::canonicalize(original_checkout).map_err(|_| ())?;
    let real_reference = fs::canonicalize(&reference_dir).map_err(|_| ())?;
    let reference_is_dir = fs::symlink_metadata(&reference_dir)
        .map(|m| m.is_dir())
        .map_err(|_| ())?;
    let skill_file_name = Path::new(skill_path)
        .file_name()
        .and_then(|name| name.to_str())
        .filter(|_| entry.computed_hash_scope.as_deref() == Some("skill-file"));
    let is_reference_valid = is_within(&real_checkout, &real_reference)
        && reference_is_dir
        && match skill_file_name {
            Some(file) => {
                let reference_file = reference_dir.join(file);
                fs::symlink_metadata(&reference_file)
                    .map_err(|_| ())?
                    .is_file()
                    && is_within(
                        &real_checkout,
                        &fs::canonicalize(&reference_file).map_err(|_| ())?,
                    )
                    && compute_skill_file_hash(&reference_dir, file).map_err(|_| ())?
                        == entry.computed_hash
            }
            None => {
                compute_skill_folder_hash(&reference_dir).map_err(|_| ())? == entry.computed_hash
            }
        };
    if !is_reference_valid {
        return Ok(Some(
            "the original installed contents cannot be verified".to_string(),
        ));
    }

    let cwd = std::env::current_dir().map_err(|_| ())?;
    let cwd = fs::canonicalize(&cwd).map_err(|_| ())?;
    let lock = read_local_lock(Some(&cwd), false).map_err(|_| ())?;
    let current_entries = &lock.skills;
    let folder_name = sanitize_name(name);
    match current_entries.get(name) {
        Some(current_entry) if lock_fields_match(current_entry, entry) => {}
        _ => return Ok(Some("the lock entry changed during update".to_string())),
    }
    if current_entries
        .keys()
        .any(|key| key != name && sanitize_name(key) == folder_name)
    {
        return Ok(Some(
            "another lock entry uses the same install name".to_string(),
        ));
    }

    let project_options = InstallOptions {
        global: false,
        cwd: Some(cwd.clone()),
        ..Default::default()
    };
    let global_options = InstallOptions {
        global: true,
        cwd: Some(cwd.clone()),
        ..Default::default()
    };
    let canonical_path = get_canonical_path(name, &project_options);
    let mut project_paths: HashSet<PathBuf> = HashSet::new();
    project_paths.insert(canonical_path.clone());
    let mut global_paths: HashSet<PathBuf> = HashSet::new();
    global_paths.insert(get_canonical_path(name, &global_options));

    let project_skills_dirs = get_agent_skills_dir_map(false, Some(&cwd));
    let global_skills_dirs = get_agent_skills_dir_map(true, Some(&cwd));
    for id in get_agent_ids() {
        project_paths.insert(get_install_path(name, id, &project_options));
        if let Some(dir) = project_skills_dirs.get(&id) {
            project_paths.insert(Path::new(dir).join(&folder_name));
        }
        if let Some(global_dir) = global_skills_dirs.get(&id) {
            global_paths.insert(get_install_path(name, id, &global_options));
            global_paths.insert(Path::new(global_dir).join(&folder_name));
        }
    }
    for (_agent, dir) in get_all_subagent_skills_dirs(Some(&cwd)) {
        project_paths.insert(dir.join(&folder_name));
    }

    let mut resolved_global_paths: HashSet<PathBuf> = HashSet::new();
    let mut global_targets: HashSet<PathBuf> = HashSet::new();
    for global_path in &global_paths {
        match inspect_install_path(global_path, &folder_name)? {
            Inspected::Uninspectable => {
                return Ok(Some(
                    "a global install path cannot be inspected".to_string(),
                ))
            }
            Inspected::Missing => continue,
            Inspected::Present {
                resolved_path,
                target,
                ..
            } => {
                let Some(target) = target else {
                    return Ok(Some("a global install path cannot be resolved".to_string()));
                };
                resolved_global_paths.insert(resolved_path);
                global_targets.insert(target);
            }
        }
    }

    let canonical_target = try_realpath(&canonical_path);
    for install_path in &project_paths {
        let inspected = match inspect_install_path(install_path, &folder_name)? {
            Inspected::Uninspectable => {
                return Ok(Some("an install path cannot be inspected".to_string()))
            }
            Inspected::Missing => continue,
            Inspected::Present {
                is_symlink,
                is_directory,
                resolved_path,
                target,
            } => (is_symlink, is_directory, resolved_path, target),
        };
        let (is_symlink, is_directory, resolved_path, target) = inspected;
        let is_shared_with_global = resolved_global_paths.contains(&resolved_path)
            || target.as_ref().is_some_and(|t| global_targets.contains(t));
        if is_shared_with_global {
            return Ok(Some(
                "an install path is shared with global skills".to_string(),
            ));
        }
        if !is_within(&cwd, &resolved_path) {
            return Ok(Some(
                "an install path resolves outside the project".to_string(),
            ));
        }
        if is_symlink {
            if install_path == &canonical_path {
                return Ok(Some("the canonical skill is a symlink".to_string()));
            }
            if target.is_none() || target != canonical_target {
                return Ok(Some(
                    "an agent link does not point to the canonical skill".to_string(),
                ));
            }
            continue;
        }
        if !is_directory {
            return Ok(Some("an install path is not a directory".to_string()));
        }
        if !matches_installed_copy(&reference_dir, install_path, skill_file_name)? {
            return Ok(Some(
                "it has local changes or cannot be verified".to_string(),
            ));
        }
    }
    Ok(None)
}
