//! Port of `src/skills/list-state` (adapted `Vec<SkillListState>` shape).
use crate::agents::installer::InstalledSkill;
use crate::skills::sanitize::sanitize_name;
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
    installed: &[InstalledSkill],
    locked: &HashMap<String, ListLockEntry>,
    _cwd: &Path,
    _filter_by_agent: bool,
) -> Vec<SkillListState> {
    // upstream keeps only entries whose `source`/`sourceType` are strings; the Rust
    // entry type already guarantees strings.
    let mut by_sanitized: HashMap<String, ListLockEntry> = HashMap::new();
    for (name, entry) in locked {
        by_sanitized.insert(sanitize_name(name), entry.clone());
    }
    let get_lock_entry = |name: &str| -> Option<&ListLockEntry> {
        locked
            .get(name)
            .or_else(|| by_sanitized.get(&sanitize_name(name)))
    };
    installed
        .iter()
        .map(|skill| SkillListState {
            name: skill.name.clone(),
            locked: get_lock_entry(&skill.name).is_some(),
        })
        .collect()
}
