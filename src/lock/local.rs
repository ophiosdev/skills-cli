use crate::diagnostics::{Diagnostic, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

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
pub fn get_local_lock_path(_cwd: Option<&Path>) -> PathBuf {
    todo!("port: lock::local::get_local_lock_path")
}
pub fn get_installed_skill_dir(_skill_name: &str, _cwd: Option<&Path>) -> PathBuf {
    todo!("port: lock::local::get_installed_skill_dir")
}
pub fn read_local_lock_for_pinning(_cwd: Option<&Path>) -> Result<LocalSkillLockFile> {
    todo!("port: lock::local::read_local_lock_for_pinning")
}
pub fn read_local_lock(
    _cwd: Option<&Path>,
    _persist_migration: bool,
) -> Result<LocalSkillLockFile> {
    todo!("port: lock::local::read_local_lock")
}
pub fn compute_legacy_skill_folder_hash(_skill_dir: &Path) -> Result<String> {
    todo!("port: lock::local::compute_legacy_skill_folder_hash")
}
pub fn get_locked_skill_state(
    _skill_name: &str,
    _entry: &LocalSkillLockEntry,
    _cwd: Option<&Path>,
) -> Result<String> {
    todo!("port: lock::local::get_locked_skill_state")
}
pub fn write_local_lock(_lock: &LocalSkillLockFile, _cwd: Option<&Path>) -> Result<()> {
    todo!("port: lock::local::write_local_lock")
}
pub fn add_skill_to_local_lock(
    _skill_name: &str,
    _entry: &LocalSkillLockEntry,
    _cwd: Option<&Path>,
) -> Result<()> {
    todo!("port: lock::local::add_skill_to_local_lock")
}
pub fn add_skills_to_local_lock(
    _entries: &[(String, LocalSkillLockEntry)],
    _cwd: Option<&Path>,
) -> Result<()> {
    todo!("port: lock::local::add_skills_to_local_lock")
}
pub fn remove_skill_from_local_lock(_skill_name: &str, _cwd: Option<&Path>) -> Result<bool> {
    todo!("port: lock::local::remove_skill_from_local_lock")
}
pub fn pin_local_skill_commits(
    _pins: &[(String, LocalSkillLockEntry, String)],
    _cwd: Option<&Path>,
) -> Result<()> {
    todo!("port: lock::local::pin_local_skill_commits")
}
pub fn lock_change_reason(
    _lock: &LocalSkillLockFile,
    _skill_name: &str,
    _entry: &LocalSkillLockEntry,
) -> Option<String> {
    todo!("port: lock::local::lock_change_reason")
}
pub fn frozen_lockfile_error(_changes: &[String]) -> Diagnostic {
    todo!("port: lock::local::frozen_lockfile_error")
}
pub fn compute_skill_file_hash(_skill_dir: &Path, _skill_file_name: &str) -> Result<String> {
    todo!("port: lock::local::compute_skill_file_hash")
}
pub fn compute_skill_folder_hash(_skill_dir: &Path) -> Result<String> {
    todo!("port: lock::local::compute_skill_folder_hash")
}
