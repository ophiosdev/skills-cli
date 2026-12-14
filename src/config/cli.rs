use crate::diagnostics::{Diagnostic, Result};
use crate::types::SkillsConfig;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LoadCliConfigOptions {
    pub cwd: Option<PathBuf>,
    pub no_config: bool,
    pub no_telemetry: bool,
    pub audit_override: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RuntimeConfigOverrides {
    pub no_telemetry: bool,
    pub audit_override: Option<bool>,
}
pub fn load_cli_config(_args: &[String], _options: &LoadCliConfigOptions) -> Result<SkillsConfig> {
    todo!("port: config::cli::load_cli_config")
}
pub fn apply_runtime_config(
    _config: SkillsConfig,
    _overrides: &RuntimeConfigOverrides,
) -> SkillsConfig {
    todo!("port: config::cli::apply_runtime_config")
}
