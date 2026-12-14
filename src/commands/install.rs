use crate::diagnostics::{Diagnostic, Result};
use crate::types::{AgentType, SkillsConfig};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstallFromLockOptions {
    pub agent: Option<Vec<String>>,
    pub dry_run: bool,
    pub frozen_lockfile: bool,
    pub force: bool,
    pub no_config: bool,
    pub no_telemetry: bool,
}
pub fn resolve_restore_agents(
    _requested: Option<&[String]>,
    _cwd: &Path,
    _agents_config: Option<&SkillsConfig>,
) -> Result<Vec<AgentType>> {
    todo!("port: commands::install::resolve_restore_agents")
}
pub fn parse_install_options(_args: &[String]) -> Result<InstallFromLockOptions> {
    todo!("port: commands::install::parse_install_options")
}
pub fn run_install_from_lock(_args: &[String]) -> Result<i32> {
    todo!("port: commands::install::run_install_from_lock")
}
