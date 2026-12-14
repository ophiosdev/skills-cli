use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiscoveredSkillLocation {
    pub name: String,
    pub skill_path: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SkillLocationResolution {
    pub deleted_skills: Vec<String>,
    pub ambiguous_skills: Vec<String>,
    pub resolved_paths: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LockSkillLocation {
    pub skill_path: Option<String>,
    pub skill_name: Option<String>,
}
pub fn resolve_tree_skill_path(_tree_paths: &HashSet<String>, _skill_path: &str) -> Option<String> {
    todo!("port: commands::update::relocation::resolve_tree_skill_path")
}
pub fn resolve_skill_locations(
    _locked_skill_names: &[String],
    _lock_skills: &HashMap<String, LockSkillLocation>,
    _discovered: &[DiscoveredSkillLocation],
) -> SkillLocationResolution {
    todo!("port: commands::update::relocation::resolve_skill_locations")
}
