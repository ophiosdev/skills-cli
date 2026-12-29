//! Global and project lock entries behind one type.

use super::options::{matches_skill_filter, UpdateCheckOptions};
use super::placement::{current_cwd, find_skill_md_file_sync, install_mode_of_str};
use crate::agents::installer::{list_installed_skills, ListInstalledOptions};
use crate::diagnostics::{Diagnostic, Result};
use crate::lock::global::{get_skill_lock_path, read_skill_lock, SkillLockEntry};
use crate::lock::local::{read_local_lock, LocalSkillLockEntry};
use crate::skills::pipeline::{self};
use crate::skills::relocation::LockSkillLocation;
use crate::sources::update_source::{
    matches_update_source, LocalUpdateSourceEntry, UpdateSourceEntry,
};
use crate::types::InstallMode;
use std::collections::{HashMap, HashSet};

// ---------------------------------------------------------------------------
// Unified lock entries
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq)]
pub(super) enum LockEntry {
    Global(SkillLockEntry),
    Project(LocalSkillLockEntry),
}

impl LockEntry {
    pub(super) fn source(&self) -> &str {
        match self {
            LockEntry::Global(e) => &e.source,
            LockEntry::Project(e) => &e.source,
        }
    }
    /// upstream `sourceUrl || source` (empty string counts as absent).
    pub(super) fn source_url_or_source(&self) -> String {
        let url = self.source_url_str();
        if url.is_empty() {
            self.source().to_string()
        } else {
            url
        }
    }
    pub(super) fn source_url_str(&self) -> String {
        match self {
            LockEntry::Global(e) => e.source_url.clone(),
            LockEntry::Project(e) => e.source_url.clone().unwrap_or_default(),
        }
    }
    pub(super) fn source_type(&self) -> &str {
        match self {
            LockEntry::Global(e) => &e.source_type,
            LockEntry::Project(e) => &e.source_type,
        }
    }
    pub(super) fn r#ref(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.r#ref.as_deref(),
            LockEntry::Project(e) => e.r#ref.as_deref(),
        }
    }
    pub(super) fn skill_path(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.skill_path.as_deref(),
            LockEntry::Project(e) => e.skill_path.as_deref(),
        }
    }
    pub(super) fn skill_name(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.skill_name.as_deref(),
            LockEntry::Project(e) => e.skill_name.as_deref(),
        }
    }
    pub(super) fn install_mode_str(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.install_mode.as_deref(),
            LockEntry::Project(e) => e.install_mode.as_deref(),
        }
    }
    pub(super) fn install_mode(&self) -> Option<InstallMode> {
        install_mode_of_str(self.install_mode_str())
    }
    pub(super) fn commit(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.commit.as_deref(),
            LockEntry::Project(e) => e.commit.as_deref(),
        }
    }
    pub(super) fn well_known_digest(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.well_known_digest.as_deref(),
            LockEntry::Project(e) => e.well_known_digest.as_deref(),
        }
    }
    pub(super) fn source_base_url(&self) -> Option<&str> {
        match self {
            LockEntry::Global(e) => e.source_base_url.as_deref(),
            LockEntry::Project(_) => None,
        }
    }
    pub(super) fn scope_hash(&self) -> String {
        match self {
            LockEntry::Global(e) => e.skill_folder_hash.clone(),
            LockEntry::Project(e) => e.computed_hash.clone(),
        }
    }
    pub(super) fn to_update_source_entry(&self) -> UpdateSourceEntry {
        UpdateSourceEntry {
            source: self.source().to_string(),
            source_url: Some(self.source_url_str()),
            source_type: Some(self.source_type().to_string()),
            r#ref: self.r#ref().map(str::to_string),
            skill_path: self.skill_path().map(str::to_string),
            source_base_url: self.source_base_url().map(str::to_string),
        }
    }
    pub(super) fn to_local_source_entry(&self) -> LocalUpdateSourceEntry {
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
    pub(super) fn to_lock_location(&self) -> LockSkillLocation {
        LockSkillLocation {
            skill_path: self.skill_path().map(str::to_string),
            skill_name: self.skill_name().map(str::to_string),
        }
    }
}

pub(super) fn local_entry_to_update_source(entry: &LocalSkillLockEntry) -> UpdateSourceEntry {
    UpdateSourceEntry {
        source: entry.source.clone(),
        source_url: entry.source_url.clone(),
        source_type: Some(entry.source_type.clone()),
        r#ref: entry.r#ref.clone(),
        skill_path: entry.skill_path.clone(),
        source_base_url: None,
    }
}

pub(super) fn subagents_of(entry: &LockEntry, is_global: bool) -> Option<Vec<String>> {
    if is_global {
        return None;
    }
    match entry {
        LockEntry::Project(e) => e.subagents.clone(),
        LockEntry::Global(_) => None,
    }
}

pub(super) fn tracked_git_source_key(entry: &LockEntry) -> String {
    format!(
        "{}\n{}\n{}",
        entry.source_type(),
        entry.source_url_or_source(),
        entry.r#ref().unwrap_or("")
    )
}

pub(super) fn read_scope_lock(is_global: bool) -> Result<HashMap<String, LockEntry>> {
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
pub(super) fn read_global_lock_tolerant(
    original: Diagnostic,
) -> Result<HashMap<String, LockEntry>> {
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

pub(super) fn installed_skill_names(is_global: bool) -> HashSet<String> {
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
pub(super) fn installed_directory_names(is_global: bool) -> HashSet<String> {
    pipeline::scan_skill_directories(is_global, &current_cwd())
        .into_iter()
        .filter(|(dir, name)| name.is_some() || find_skill_md_file_sync(dir).is_some())
        .filter_map(|(dir, _)| dir.file_name().map(|n| n.to_string_lossy().into_owned()))
        .collect()
}

pub(super) fn get_project_skills_for_update(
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
