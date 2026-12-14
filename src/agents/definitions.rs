use crate::diagnostics::{Diagnostic, Result};
use crate::types::{AgentConfig, AgentType};
use std::path::PathBuf;

pub const UNIVERSAL_AGENT_ID: &str = "universal";
pub const DEFAULT_SELECTED_AGENTS: &[AgentType] = &[];
pub const AGENT_PROJECT_SKILL_DIRS: &[&str] = &[];
pub const EVE_SUBAGENTS_DIR: &str = "";
pub fn get_openclaw_global_skills_dir(_home_dir: Option<&std::path::Path>) -> PathBuf {
    todo!("port: agents::definitions::get_openclaw_global_skills_dir")
}
pub fn is_zcode_installed(_home_dir: Option<&std::path::Path>) -> bool {
    todo!("port: agents::definitions::is_zcode_installed")
}
pub fn is_kimchi_installed(_home_dir: Option<&std::path::Path>) -> bool {
    todo!("port: agents::definitions::is_kimchi_installed")
}
pub fn is_minimax_code_installed(_home_dir: Option<&std::path::Path>) -> bool {
    todo!("port: agents::definitions::is_minimax_code_installed")
}
pub fn is_posit_assistant_installed(_home_dir: Option<&std::path::Path>) -> bool {
    todo!("port: agents::definitions::is_posit_assistant_installed")
}
pub fn is_astrbot_project_installed(_cwd: Option<&std::path::Path>) -> bool {
    todo!("port: agents::definitions::is_astrbot_project_installed")
}
pub fn is_astrbot_installed(_cwd: Option<&std::path::Path>) -> bool {
    todo!("port: agents::definitions::is_astrbot_installed")
}
pub fn get_eve_subagents(_cwd: Option<&std::path::Path>) -> Vec<String> {
    todo!("port: agents::definitions::get_eve_subagents")
}
pub fn get_eve_subagent_skills_dir(_subagent: &str, _cwd: Option<&std::path::Path>) -> PathBuf {
    todo!("port: agents::definitions::get_eve_subagent_skills_dir")
}
pub fn is_valid_agent_id(_id: &str) -> bool {
    todo!("port: agents::definitions::is_valid_agent_id")
}
pub fn get_agent_ids() -> Vec<AgentType> {
    todo!("port: agents::definitions::get_agent_ids")
}
pub fn get_agent(_ty: AgentType) -> Option<AgentConfig> {
    todo!("port: agents::definitions::get_agent")
}
pub fn agents() -> Vec<AgentConfig> {
    todo!("port: agents::definitions::agents")
}
pub fn detect_installed_agents(_cwd: Option<&std::path::Path>) -> Result<Vec<AgentType>> {
    todo!("port: agents::definitions::detect_installed_agents")
}
pub fn get_universal_agents() -> Vec<AgentType> {
    todo!("port: agents::definitions::get_universal_agents")
}
pub fn get_visible_universal_agents() -> Vec<AgentType> {
    todo!("port: agents::definitions::get_visible_universal_agents")
}
pub fn get_non_universal_agents() -> Vec<AgentType> {
    todo!("port: agents::definitions::get_non_universal_agents")
}
pub fn is_universal_agent(_ty: AgentType) -> bool {
    todo!("port: agents::definitions::is_universal_agent")
}
pub fn reads_canonical_globally(_ty: AgentType) -> bool {
    todo!("port: agents::definitions::reads_canonical_globally")
}
pub fn supports_global_install(_ty: AgentType) -> bool {
    todo!("port: agents::definitions::supports_global_install")
}
pub fn get_agent_skills_dir_map(
    _is_global: bool,
    _cwd: Option<&std::path::Path>,
) -> std::collections::HashMap<AgentType, String> {
    todo!("port: agents::definitions::get_agent_skills_dir_map")
}
pub fn get_subagent_agents() -> Vec<AgentType> {
    todo!("port: agents::definitions::get_subagent_agents")
}
pub fn get_own_canonical_agents() -> Vec<AgentType> {
    todo!("port: agents::definitions::get_own_canonical_agents")
}
pub fn get_use_supported_agents() -> Vec<AgentType> {
    todo!("port: agents::definitions::get_use_supported_agents")
}
pub fn get_all_subagent_skills_dirs(_cwd: Option<&std::path::Path>) -> Vec<(AgentType, PathBuf)> {
    todo!("port: agents::definitions::get_all_subagent_skills_dirs")
}
