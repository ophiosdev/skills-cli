use crate::commands::add::add::AddOptions;
use crate::diagnostics::{Diagnostic, Result};
use crate::sources::wellknown::WellKnownSkill;
use crate::types::{AgentType, Spinner};
use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PackSkillPointer {
    pub repo: String,
    pub skill: String,
    pub tree_hash: String,
}
pub fn get_pack_skill_pointer(_skill: &WellKnownSkill) -> Option<PackSkillPointer> {
    todo!("port: commands::add::well_known::get_pack_skill_pointer")
}
pub fn handle_well_known_skills(
    _source: &str,
    _url: &str,
    _options: &AddOptions,
    _explicitly_selected: &HashSet<AgentType>,
) -> Result<i32> {
    todo!("port: commands::add::well_known::handle_well_known_skills")
}
