use crate::agents::installer::InstalledSkill;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct ListLockEntry {
    pub source: String,
    #[serde(rename = "sourceType")]
    pub source_type: String,
    #[serde(rename = "sourceUrl", default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub commit: Option<String>,
    #[serde(
        rename = "pluginName",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub plugin_name: Option<String>,
    #[serde(
        rename = "computedHash",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub computed_hash: Option<String>,
    #[serde(rename = "skillName", default, skip_serializing_if = "Option::is_none")]
    pub skill_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SkillListState {
    pub name: String,
    pub locked: bool,
}
pub fn get_skill_list_state(
    _installed: &[InstalledSkill],
    _locked: &HashMap<String, ListLockEntry>,
    _cwd: &Path,
    _filter_by_agent: bool,
) -> Vec<SkillListState> {
    todo!("port: skills::list_state::get_skill_list_state")
}
