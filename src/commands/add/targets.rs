use crate::diagnostics::{Diagnostic, Result};
use crate::types::{AgentType, InstallMode, SkillsConfig, Spinner};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstallTarget {
    pub agent: AgentType,
    pub subagent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TargetAgentSelection {
    pub agents: Vec<AgentType>,
    pub scope: Option<bool>,
    pub explicit: bool,
    pub automatic: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AgentChoice {
    pub value: AgentType,
    pub label: String,
    pub hint: Option<String>,
}
pub fn is_cancelled(_value: &serde_json::Value) -> bool {
    todo!("port: commands::add::targets::is_cancelled")
}
pub fn target_display_name(_target: &InstallTarget) -> String {
    todo!("port: commands::add::targets::target_display_name")
}
pub fn target_key(_target: &InstallTarget) -> String {
    todo!("port: commands::add::targets::target_key")
}
pub fn build_install_targets(
    _agent_list: &[AgentType],
    _subagents: &[Option<String>],
) -> Vec<InstallTarget> {
    todo!("port: commands::add::targets::build_install_targets")
}
pub fn ensure_universal_agents(_agent_list: &[AgentType]) -> Vec<AgentType> {
    todo!("port: commands::add::targets::ensure_universal_agents")
}
pub fn default_install_mode(_targets: &[InstallTarget], _global: bool) -> InstallMode {
    todo!("port: commands::add::targets::default_install_mode")
}
pub fn non_interactive_target_agents(_cwd: &Path) -> Vec<AgentType> {
    todo!("port: commands::add::targets::non_interactive_target_agents")
}
pub fn exit_installation_cancelled() -> ! {
    todo!("port: commands::add::targets::exit_installation_cancelled")
}
pub fn prompt_for_agents(_message: &str, _items: &[AgentChoice]) -> Result<Vec<AgentType>> {
    todo!("port: commands::add::targets::prompt_for_agents")
}
pub fn skip_agents_without_global_dir(
    _agent_list: &[AgentType],
    _global: bool,
    _explicitly_selected: bool,
) -> Vec<AgentType> {
    todo!("port: commands::add::targets::skip_agents_without_global_dir")
}
pub fn validate_requested_agents(
    _requested: &[String],
    _agents_config: Option<&SkillsConfig>,
) -> Result<Vec<AgentType>> {
    todo!("port: commands::add::targets::validate_requested_agents")
}
pub fn finalize_target_agents(
    _chosen: &TargetAgentSelection,
    _yes: bool,
    _subagent: &[String],
    _explicitly_selected: bool,
) -> Vec<AgentType> {
    todo!("port: commands::add::targets::finalize_target_agents")
}
pub fn prompt_for_install_scope() -> Result<bool> {
    todo!("port: commands::add::targets::prompt_for_install_scope")
}
pub fn prompt_for_install_mode() -> Result<InstallMode> {
    todo!("port: commands::add::targets::prompt_for_install_mode")
}
pub fn resolve_install_mode(
    _targets: &[InstallTarget],
    _global: bool,
    _copy: bool,
    _symlink: bool,
    _yes: bool,
) -> Result<InstallMode> {
    todo!("port: commands::add::targets::resolve_install_mode")
}
pub fn confirm_proceed(_yes: Option<bool>) -> Result<bool> {
    todo!("port: commands::add::targets::confirm_proceed")
}
pub fn prompt_with_universal_locked(
    _selectable_agents: &[AgentType],
    _global: bool,
    _universal_agents: &[AgentType],
) -> Result<Vec<AgentType>> {
    todo!("port: commands::add::targets::prompt_with_universal_locked")
}
pub fn select_agents_interactive(_global: bool) -> Result<Vec<AgentType>> {
    todo!("port: commands::add::targets::select_agents_interactive")
}
pub fn detect_agents_with_spinner(_spinner: &mut Spinner) -> Result<Vec<AgentType>> {
    todo!("port: commands::add::targets::detect_agents_with_spinner")
}
pub fn choose_target_agents(
    _agent: Option<&[String]>,
    _yes: bool,
    _global: bool,
) -> Result<TargetAgentSelection> {
    todo!("port: commands::add::targets::choose_target_agents")
}
