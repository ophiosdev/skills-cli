use crate::diagnostics::{Diagnostic, Result};
use crate::types::{AgentType, SkillsConfig};
use std::collections::HashMap;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoveOptions {
    pub global: bool,
    pub agent: Option<Vec<String>>,
    pub yes: bool,
    pub all: bool,
    pub fail_on_agent_error: bool,
    pub quiet: bool,
    pub lockfile: bool,
    pub no_telemetry: bool,
    pub no_config: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoveSkillResult {
    pub skill: String,
    pub success: bool,
    pub source: Option<String>,
    pub source_type: Option<String>,
    pub skill_name: Option<String>,
    pub kept_by_agents: Vec<AgentType>,
    pub error: Option<String>,
}
pub fn resolve_skills_to_remove(
    _requested: &[String],
    _folder_names: &[String],
    _lock_keys: &[String],
    _source_by_key: &HashMap<String, Option<String>>,
) -> Vec<String> {
    todo!("port: commands::remove::resolve_skills_to_remove")
}
pub fn find_untracked_skills(_folder_names: &[String], _lock_keys: &[String]) -> Vec<String> {
    todo!("port: commands::remove::find_untracked_skills")
}
pub fn remove_command(
    _skill_names: &[String],
    _options: &RemoveOptions,
) -> Result<Vec<RemoveSkillResult>> {
    todo!("port: commands::remove::remove_command")
}
pub fn scan_installed_skill_names(_is_global: bool, _cwd: &Path) -> Result<Vec<String>> {
    todo!("port: commands::remove::scan_installed_skill_names")
}
pub fn find_globally_tracked_skills(_selected: &[String], _cwd: &Path) -> Result<Vec<String>> {
    todo!("port: commands::remove::find_globally_tracked_skills")
}
pub fn remove_installed_skills(
    _skills: &[String],
    _options: &RemoveOptions,
) -> Result<Vec<RemoveSkillResult>> {
    todo!("port: commands::remove::remove_installed_skills")
}
pub fn track_removals(
    _results: &[RemoveSkillResult],
    _target_agents: &[AgentType],
    _is_global: bool,
) {
    todo!("port: commands::remove::track_removals")
}
pub fn parse_remove_options(_args: &[String]) -> Result<(Vec<String>, RemoveOptions)> {
    todo!("port: commands::remove::parse_remove_options")
}
