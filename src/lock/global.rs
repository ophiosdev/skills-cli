use crate::diagnostics::{Diagnostic, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SkillLockEntry {
    pub source: String,
    #[serde(rename = "sourceType")]
    pub source_type: String,
    #[serde(rename = "sourceUrl", default)]
    pub source_url: String,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(rename = "skillPath", default, skip_serializing_if = "Option::is_none")]
    pub skill_path: Option<String>,
    #[serde(rename = "skillName", default, skip_serializing_if = "Option::is_none")]
    pub skill_name: Option<String>,
    #[serde(rename = "skillFolderHash", default)]
    pub skill_folder_hash: String,
    #[serde(rename = "installedAt", default)]
    pub installed_at: String,
    #[serde(rename = "updatedAt", default)]
    pub updated_at: String,
    #[serde(
        rename = "pluginName",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub plugin_name: Option<String>,
    #[serde(
        rename = "sourceBaseUrl",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub source_base_url: Option<String>,
    #[serde(
        rename = "wellKnownDigest",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub well_known_digest: Option<String>,
    #[serde(
        rename = "installMode",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub install_mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct DismissedPrompts {
    #[serde(
        rename = "findSkillsPrompt",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub find_skills_prompt: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SkillLockFile {
    pub version: u64,
    #[serde(default)]
    pub skills: HashMap<String, SkillLockEntry>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub dismissed: Option<DismissedPrompts>,
    #[serde(
        rename = "lastSelectedAgents",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub last_selected_agents: Option<Vec<String>>,
}
pub fn get_skill_lock_path() -> PathBuf {
    todo!("port: lock::global::get_skill_lock_path")
}
pub fn read_skill_lock() -> Result<SkillLockFile> {
    todo!("port: lock::global::read_skill_lock")
}
pub fn get_github_token() -> Option<String> {
    todo!("port: lock::global::get_github_token")
}
pub fn get_gitea_token() -> Option<String> {
    todo!("port: lock::global::get_gitea_token")
}
pub fn gitea_authorization_header(_token: Option<&str>) -> Option<String> {
    todo!("port: lock::global::gitea_authorization_header")
}
pub fn fetch_skill_folder_hash(_owner_repo: &str, _skill_path: &str) -> Result<Option<String>> {
    todo!("port: lock::global::fetch_skill_folder_hash")
}
pub fn add_skill_to_lock(_skill_name: &str, _entry: &SkillLockEntry) -> Result<()> {
    todo!("port: lock::global::add_skill_to_lock")
}
pub fn add_skills_to_lock(_entries: &[(String, SkillLockEntry)]) -> Result<()> {
    todo!("port: lock::global::add_skills_to_lock")
}
pub fn remove_skill_from_lock(_skill_name: &str) -> Result<()> {
    todo!("port: lock::global::remove_skill_from_lock")
}
pub fn get_skill_from_lock(_skill_name: &str) -> Result<Option<SkillLockEntry>> {
    todo!("port: lock::global::get_skill_from_lock")
}
pub fn is_prompt_dismissed(_prompt_key: &str) -> Result<bool> {
    todo!("port: lock::global::is_prompt_dismissed")
}
pub fn dismiss_prompt(_prompt_key: &str) -> Result<()> {
    todo!("port: lock::global::dismiss_prompt")
}
pub fn get_last_selected_agents() -> Result<Option<Vec<String>>> {
    todo!("port: lock::global::get_last_selected_agents")
}
pub fn save_selected_agents(_agents: &[String]) -> Result<()> {
    todo!("port: lock::global::save_selected_agents")
}
