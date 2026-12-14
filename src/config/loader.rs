use crate::config::schema::ConfigLayer;
use crate::diagnostics::Diagnostic as Diag;
use crate::diagnostics::{Diagnostic, Result};
use crate::types::SkillsConfig;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedConfigFile {
    pub path: PathBuf,
    pub config: SkillsConfig,
    pub warnings: Vec<Diag>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InternalLoadConfigOptions {
    pub cwd: Option<PathBuf>,
    pub process_env: Option<HashMap<String, String>>,
    pub layer: Option<ConfigLayer>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LoadedConfigInternal {
    pub config: SkillsConfig,
    pub warnings: Vec<Diag>,
}
pub fn read_config_file(
    _file_path: &Path,
    _layer: &ConfigLayer,
    _cwd: Option<&Path>,
) -> Result<ParsedConfigFile> {
    todo!("port: config::loader::read_config_file")
}
pub fn load_config_layers(_options: &InternalLoadConfigOptions) -> Result<LoadedConfigInternal> {
    todo!("port: config::loader::load_config_layers")
}
pub fn get_effective_config_value(_config: &SkillsConfig, _key: &str) -> Option<serde_json::Value> {
    todo!("port: config::loader::get_effective_config_value")
}
pub fn get_raw_config_value(_config: &SkillsConfig, _key: &str) -> Option<serde_json::Value> {
    todo!("port: config::loader::get_raw_config_value")
}
