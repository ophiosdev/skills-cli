use crate::diagnostics::{Diagnostic, Result};
use crate::lock::file::{invalid_lock_diagnostic, read_lock_json, write_serializable_lock};
use crate::skills::sanitize::sanitize_name;
use crate::types::Skill;
use crate::utils::paths::{normalize_path, resolve_path};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LocalSkillLockEntry {
    pub source: String,
    #[serde(rename = "sourceUrl", default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(rename = "sourceType")]
    pub source_type: String,
    #[serde(rename = "skillPath", default, skip_serializing_if = "Option::is_none")]
    pub skill_path: Option<String>,
    #[serde(rename = "skillName", default, skip_serializing_if = "Option::is_none")]
    pub skill_name: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub version: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub via: Option<String>,
    #[serde(rename = "computedHash", default)]
    pub computed_hash: String,
    #[serde(
        rename = "computedHashScope",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub computed_hash_scope: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub subagents: Option<Vec<String>>,
    #[serde(rename = "eveHash", default, skip_serializing_if = "Option::is_none")]
    pub eve_hash: Option<String>,
    #[serde(
        rename = "wellKnownDigest",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub well_known_digest: Option<String>,
    #[serde(
        rename = "renamedFrom",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub renamed_from: Option<String>,
    #[serde(
        rename = "installMode",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub install_mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct LocalSkillLockFile {
    pub version: u64,
    #[serde(default)]
    pub skills: HashMap<String, LocalSkillLockEntry>,
}

const LOCAL_LOCK_FILE: &str = "skills-lock.json";
const CURRENT_VERSION: u64 = 2;
const INVALID_CODE: &str = "SKILLS_INVALID_LOCAL_LOCK";

fn base_dir(cwd: Option<&Path>) -> PathBuf {
    match cwd {
        Some(path) => path.to_path_buf(),
        None => std::env::current_dir().unwrap_or_default(),
    }
}

fn relative_path(base: &Path, target: &Path) -> Option<PathBuf> {
    let base_parts: Vec<String> = base
        .components()
        .filter_map(|c| match c {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            Component::RootDir => Some("/".to_string()),
            Component::Prefix(prefix) => Some(prefix.as_os_str().to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    let target_parts: Vec<String> = target
        .components()
        .filter_map(|c| match c {
            Component::Normal(part) => Some(part.to_string_lossy().into_owned()),
            Component::RootDir => Some("/".to_string()),
            Component::Prefix(prefix) => Some(prefix.as_os_str().to_string_lossy().into_owned()),
            _ => None,
        })
        .collect();
    if base_parts.first() != target_parts.first() {
        return None;
    }
    let mut common = 0;
    while common < base_parts.len()
        && common < target_parts.len()
        && base_parts[common] == target_parts[common]
    {
        common += 1;
    }
    let mut result = PathBuf::new();
    for _ in common..base_parts.len() {
        result.push("..");
    }
    for part in &target_parts[common..] {
        result.push(part);
    }
    Some(result)
}

pub fn get_local_lock_path(cwd: Option<&Path>) -> PathBuf {
    base_dir(cwd).join(LOCAL_LOCK_FILE)
}

pub fn get_installed_skill_dir(skill_name: &str, cwd: Option<&Path>) -> PathBuf {
    base_dir(cwd)
        .join(crate::utils::constants::AGENTS_DIR)
        .join(crate::utils::constants::SKILLS_SUBDIR)
        .join(sanitize_name(skill_name))
}

fn read_raw_local_lock(lock_path: &Path) -> Result<LocalSkillLockFile> {
    match read_lock_json(lock_path, INVALID_CODE)? {
        None => Ok(LocalSkillLockFile {
            version: CURRENT_VERSION,
            skills: HashMap::new(),
        }),
        Some(value) => serde_json::from_value(value)
            .map_err(|error| invalid_lock_diagnostic(INVALID_CODE, lock_path, &error.to_string())),
    }
}

fn with_local_lock<T>(cwd: Option<&Path>, f: impl FnOnce(&Path, &Path) -> Result<T>) -> Result<T> {
    let lock_dir = base_dir(cwd);
    let lock_path = get_local_lock_path(Some(&lock_dir));
    crate::lock::file::with_file_lock(&lock_path, || f(&lock_dir, &lock_path))
}

pub fn read_local_lock_for_pinning(cwd: Option<&Path>) -> Result<LocalSkillLockFile> {
    let lock_path = get_local_lock_path(cwd);
    let lock = read_raw_local_lock(&lock_path)?;
    if lock.version != CURRENT_VERSION {
        return Err(invalid_lock_diagnostic(
            INVALID_CODE,
            &lock_path,
            &format!(
                "expected version {} to record commits, found version {}",
                CURRENT_VERSION, lock.version
            ),
        ));
    }
    Ok(lock)
}

fn has_skill_md_entry(dir: &Path) -> bool {
    if dir.join("SKILL.md").exists() {
        return true;
    }
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.eq_ignore_ascii_case("skill.md") && dir.join(&name).exists() {
            return true;
        }
    }
    false
}

pub fn read_local_lock(cwd: Option<&Path>, persist_migration: bool) -> Result<LocalSkillLockFile> {
    let lock_dir = base_dir(cwd);
    let lock_path = get_local_lock_path(Some(&lock_dir));
    if persist_migration {
        let raw = read_raw_local_lock(&lock_path)?;
        if raw.version == 1 {
            return with_local_lock(cwd, |dir, path| {
                let (lock, migrated) = read_and_migrate_local_lock_unlocked(dir, path)?;
                if migrated {
                    write_local_lock_unlocked(&lock, dir, path)?;
                }
                Ok(lock)
            });
        }
    }
    let (lock, _migrated) = read_and_migrate_local_lock_unlocked(&lock_dir, &lock_path)?;
    Ok(lock)
}

fn read_and_migrate_local_lock_unlocked(
    lock_dir: &Path,
    lock_path: &Path,
) -> Result<(LocalSkillLockFile, bool)> {
    let mut parsed = read_raw_local_lock(lock_path)?;

    if parsed.version != CURRENT_VERSION && parsed.version != 1 {
        return Err(invalid_lock_diagnostic(
            INVALID_CODE,
            &lock_path,
            &format!(
                "unsupported lock version {} (expected {})",
                parsed.version, CURRENT_VERSION
            ),
        ));
    }

    for entry in parsed.skills.values_mut() {
        if entry.source_type == "local" && !Path::new(&entry.source).is_absolute() {
            let resolved = resolve_path(&lock_dir, Path::new(&entry.source));
            entry.source = resolved.to_string_lossy().into_owned();
        }
    }

    if parsed.version == 1 {
        let names: Vec<String> = parsed.skills.keys().cloned().collect();
        for name in names {
            let skill_dir = get_installed_skill_dir(&name, Some(&lock_dir));
            let old_hash = parsed
                .skills
                .get(&name)
                .map(|entry| entry.computed_hash.clone())
                .unwrap_or_default();
            let new_hash = if old_hash.is_empty() || !has_skill_md_entry(&skill_dir) {
                String::new()
            } else {
                match compute_legacy_skill_folder_hash(&skill_dir) {
                    Ok(legacy_hash) if legacy_hash == old_hash => {
                        compute_skill_folder_hash(&skill_dir).unwrap_or_default()
                    }
                    _ => String::new(),
                }
            };
            if let Some(entry) = parsed.skills.get_mut(&name) {
                entry.computed_hash = new_hash;
            }
        }
        parsed.version = CURRENT_VERSION;
        return Ok((parsed, true));
    }

    Ok((parsed, false))
}

pub fn compute_legacy_skill_folder_hash(skill_dir: &Path) -> Result<String> {
    let mut files: Vec<(String, Vec<u8>)> = Vec::new();
    fn collect(current: &Path, root: &Path, out: &mut Vec<(String, Vec<u8>)>) -> Result<()> {
        let entries = std::fs::read_dir(current)
            .map_err(|error| Diagnostic::new("SKILLS_IO_ERROR", error.to_string()))?;
        for entry in entries {
            let entry =
                entry.map_err(|error| Diagnostic::new("SKILLS_IO_ERROR", error.to_string()))?;
            let file_type = entry
                .file_type()
                .map_err(|error| Diagnostic::new("SKILLS_IO_ERROR", error.to_string()))?;
            let full_path = entry.path();
            if file_type.is_dir() {
                let name = entry.file_name().to_string_lossy().into_owned();
                if name == ".git" || name == "node_modules" {
                    continue;
                }
                collect(&full_path, root, out)?;
            } else if file_type.is_file() {
                let relative = full_path
                    .strip_prefix(root)
                    .unwrap_or(&full_path)
                    .to_string_lossy()
                    .replace('\\', "/");
                let content = std::fs::read(&full_path)
                    .map_err(|error| Diagnostic::new("SKILLS_IO_ERROR", error.to_string()))?;
                out.push((relative, content));
            }
        }
        Ok(())
    }
    collect(skill_dir, skill_dir, &mut files)?;
    // Approximation of upstream `localeCompare` for plain paths: case-insensitive
    // primary ordering, exact bytes as tie-break.
    files.sort_by(|a, b| {
        a.0.to_lowercase()
            .cmp(&b.0.to_lowercase())
            .then_with(|| a.0.cmp(&b.0))
    });
    let mut hasher = Sha256::new();
    for (path, content) in &files {
        hasher.update(path.as_bytes());
        hasher.update(content);
    }
    Ok(format!("{:x}", hasher.finalize()))
}

pub fn get_locked_skill_state(
    skill_name: &str,
    entry: &LocalSkillLockEntry,
    cwd: Option<&Path>,
) -> Result<String> {
    let dir = get_installed_skill_dir(skill_name, cwd);
    get_locked_skill_state_at(entry, &dir)
}

/// upstream `getLockedSkillState(name, entry, cwd, dir)`: verify the installed
/// copy at `dir` (copy-mode installs have no canonical dir to default to).
pub fn get_locked_skill_state_at(entry: &LocalSkillLockEntry, dir: &Path) -> Result<String> {
    if !has_skill_md_entry(dir) {
        return Ok("missing".to_string());
    }
    if entry.computed_hash.is_empty() {
        return Ok("modified".to_string());
    }
    // A failed rehash differs from the recorded hash, so it reads "modified".
    let hash = compute_skill_folder_hash(dir).ok();
    Ok(if hash.as_deref() == Some(entry.computed_hash.as_str()) {
        "tracked".to_string()
    } else {
        "modified".to_string()
    })
}

fn get_portable_local_source(source: &str, lock_dir: &Path) -> String {
    let absolute_source = if Path::new(source).is_absolute() {
        normalize_path(Path::new(source))
    } else {
        resolve_path(lock_dir, Path::new(source))
    };
    let absolute_base = normalize_path(lock_dir);
    let Some(relative_source) = relative_path(&absolute_base, &absolute_source) else {
        return absolute_source.to_string_lossy().replace('\\', "/");
    };
    let portable = relative_source.to_string_lossy().replace('\\', "/");
    if portable.is_empty() || portable == "." {
        return ".".to_string();
    }
    if portable == ".." || portable.starts_with("../") {
        return portable;
    }
    format!("./{}", portable)
}

fn normalize_lock_entry(entry: &LocalSkillLockEntry, lock_dir: &Path) -> LocalSkillLockEntry {
    if entry.source_type == "local" {
        let mut normalized = entry.clone();
        normalized.source = get_portable_local_source(&entry.source, lock_dir);
        normalized
    } else {
        entry.clone()
    }
}

fn write_local_lock_unlocked(
    lock: &LocalSkillLockFile,
    lock_dir: &Path,
    lock_path: &Path,
) -> Result<()> {
    let mut portable = HashMap::with_capacity(lock.skills.len());
    for (key, entry) in &lock.skills {
        portable.insert(key.clone(), normalize_lock_entry(entry, lock_dir));
    }
    let out = LocalSkillLockFile {
        version: lock.version,
        skills: portable,
    };
    write_serializable_lock(lock_path, &out)
}

pub fn write_local_lock(lock: &LocalSkillLockFile, cwd: Option<&Path>) -> Result<()> {
    with_local_lock(cwd, |lock_dir, lock_path| {
        write_local_lock_unlocked(lock, lock_dir, lock_path)
    })
}

pub fn add_skill_to_local_lock(
    skill_name: &str,
    entry: &LocalSkillLockEntry,
    cwd: Option<&Path>,
) -> Result<()> {
    add_skills_to_local_lock(&[(skill_name.to_string(), entry.clone())], cwd).map(|_| ())
}

/// Add or update several lock entries in one write; skips writing if all
/// entries already match. Returns whether the lock file was written.
pub fn add_skills_to_local_lock(
    entries: &[(String, LocalSkillLockEntry)],
    cwd: Option<&Path>,
) -> Result<bool> {
    if entries.is_empty() {
        return Ok(false);
    }
    // Dedupe by name, last wins (preserving first-insertion order).
    let mut merged: Vec<(String, LocalSkillLockEntry)> = Vec::new();
    for (name, entry) in entries {
        if let Some(slot) = merged.iter_mut().find(|(n, _)| n == name) {
            slot.1 = entry.clone();
        } else {
            merged.push((name.clone(), entry.clone()));
        }
    }

    with_local_lock(cwd, |lock_dir, lock_path| {
        let mut lock = read_local_lock(Some(lock_dir), false)?;
        let changed: Vec<(String, LocalSkillLockEntry)> = merged
            .iter()
            .filter(|(name, entry)| match lock.skills.get(name) {
                None => true,
                Some(existing) => {
                    normalize_lock_entry(existing, lock_dir)
                        != normalize_lock_entry(entry, lock_dir)
                }
            })
            .cloned()
            .collect();
        if changed.is_empty() {
            return Ok(false);
        }
        for (name, entry) in &changed {
            lock.skills.insert(name.clone(), entry.clone());
        }
        write_local_lock_unlocked(&lock, lock_dir, lock_path)?;
        Ok(true)
    })
}

pub fn remove_skill_from_local_lock(skill_name: &str, cwd: Option<&Path>) -> Result<bool> {
    with_local_lock(cwd, |lock_dir, lock_path| {
        let mut lock = read_local_lock(Some(lock_dir), false)?;
        if !lock.skills.contains_key(skill_name) {
            return Ok(false);
        }
        lock.skills.remove(skill_name);
        write_local_lock_unlocked(&lock, lock_dir, lock_path)?;
        Ok(true)
    })
}

pub fn pin_local_skill_commits(
    pins: &[(String, LocalSkillLockEntry, String)],
    cwd: Option<&Path>,
) -> Result<()> {
    if pins.is_empty() {
        return Ok(());
    }
    with_local_lock(cwd, |_lock_dir, lock_path| {
        let mut lock = read_local_lock_for_pinning(cwd)?;
        let mut pinned_count = 0usize;
        for (name, entry, commit) in pins {
            let Some(current) = lock.skills.get(name).cloned() else {
                continue;
            };
            let already_committed = current
                .commit
                .as_deref()
                .map(|value| !value.is_empty())
                .unwrap_or(false);
            if already_committed || current != *entry {
                continue;
            }
            let mut updated = current;
            updated.commit = Some(commit.clone());
            lock.skills.insert(name.clone(), updated);
            pinned_count += 1;
        }
        if pinned_count > 0 {
            write_serializable_lock(lock_path, &lock)?;
        }
        Ok(())
    })
}

pub fn lock_change_reason(
    lock: &LocalSkillLockFile,
    skill_name: &str,
    entry: &LocalSkillLockEntry,
) -> Option<String> {
    let Some(locked) = lock.skills.get(skill_name) else {
        return Some(format!("{} is not in skills-lock.json", skill_name));
    };
    if locked.computed_hash.is_empty() {
        return Some(format!(
            "{} has no content hash in skills-lock.json (migrated from version 1, and the installed skill was missing or did not match)",
            skill_name
        ));
    }
    if locked.computed_hash != entry.computed_hash {
        return Some(format!(
            "{} has changed since skills-lock.json was written",
            skill_name
        ));
    }
    if locked.version != entry.version {
        return Some(format!(
            "{} comes from version {}, skills-lock.json has {}",
            skill_name,
            entry.version.as_deref().unwrap_or("unknown"),
            locked.version.as_deref().unwrap_or("unknown")
        ));
    }
    None
}

pub(crate) fn frozen_lockfile_changes(
    selected: &[Skill],
    wellknown_names: &HashSet<String>,
    lock: &LocalSkillLockFile,
    hash_of: impl Fn(&Skill) -> String,
    display_name_of: impl Fn(&Skill) -> String,
) -> Vec<String> {
    let mut changes: Vec<String> = Vec::new();
    for skill in selected {
        if wellknown_names.contains(&display_name_of(skill)) {
            continue;
        }
        let compare = LocalSkillLockEntry {
            computed_hash: hash_of(skill),
            ..Default::default()
        };
        if let Some(reason) = lock_change_reason(lock, &skill.name, &compare) {
            changes.push(reason);
        }
    }
    changes
}

pub fn frozen_lockfile_error(changes: &[String]) -> Diagnostic {
    let mut lines = vec![
        "Cannot install with --frozen-lockfile because skills-lock.json is not up to date:"
            .to_string(),
    ];
    for change in changes {
        lines.push(format!("  {}", change));
    }
    lines.push("Run again with --no-frozen-lockfile to update it.".to_string());
    Diagnostic::new("SKILLS_FROZEN_LOCKFILE", lines.join("\n"))
}

pub fn compute_skill_file_hash(skill_dir: &Path, skill_file_name: &str) -> Result<String> {
    // shortcut: update's skill-file scope check hashes the clone file
    // directly, bypassing the renamed-name rewrite upstream applies via
    // sourceSkillHash(locked, file). Rewrite through the cwd lock's
    // skillName when it records this file as a renamed skill-file entry,
    // so the hash matches what add recorded. Remove when update routes
    // through sourceSkillHash(locked, file).
    if let Ok(content) = std::fs::read(skill_dir.join(skill_file_name)) {
        if let Ok(text) = String::from_utf8(content) {
            if let Ok(parsed) = crate::skills::frontmatter::parse_frontmatter(&text) {
                if let Some(frontmatter_name) =
                    parsed.data.get("name").and_then(|value| value.as_str())
                {
                    if let Ok(lock) = read_local_lock(None, false) {
                        for (key, entry) in &lock.skills {
                            let skill_file_matches =
                                entry.skill_path.as_deref().is_some_and(|path| {
                                    Path::new(path).file_name().is_some_and(|name| {
                                        name.to_string_lossy() == skill_file_name
                                    })
                                });
                            if entry.computed_hash_scope.as_deref() == Some("skill-file")
                                && entry.skill_name.as_deref() == Some(frontmatter_name)
                                && skill_file_matches
                            {
                                if let Ok(rewritten) =
                                    crate::skills::frontmatter::set_frontmatter_name(&text, key)
                                {
                                    return crate::skills::hash::hash_skill_files(&[
                                        crate::skills::hash::HashedFile {
                                            path: skill_file_name.to_string(),
                                            content: rewritten.into_bytes(),
                                        },
                                    ]);
                                }
                            }
                        }
                    }
                }
            }
        }
    }
    crate::skills::hash::compute_skill_file_hash(skill_dir, skill_file_name)
}

pub fn compute_skill_folder_hash(skill_dir: &Path) -> Result<String> {
    crate::skills::hash::compute_skill_folder_hash(skill_dir)
}
