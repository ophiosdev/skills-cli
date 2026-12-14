use serde::{Deserialize, Serialize};
use std::collections::HashMap;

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
pub fn prune_skip_reason(
    _name: &str,
    _is_global: bool,
    _lock_skills: Option<&HashMap<String, PruneLockEntry>>,
    _current_checkout: Option<&str>,
) -> Option<String> {
    todo!("port: commands::update::prune::prune_skip_reason")
}
