use crate::config::schema::ConfigKeyPath;
use crate::diagnostics::{Diagnostic, Result};
use std::path::Path;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigScope {
    Local,
    Global,
}
pub fn assert_valid_config_key(_key: &str) -> Result<()> {
    todo!("port: config::editor::assert_valid_config_key")
}
pub fn parse_config_set_value(
    _key: &ConfigKeyPath,
    _raw_values: &[String],
) -> Result<serde_json::Value> {
    todo!("port: config::editor::parse_config_set_value")
}
pub fn set_config_value(
    _file_path: &Path,
    _key: &str,
    _raw_values: &[String],
    _scope: ConfigScope,
) -> Result<()> {
    todo!("port: config::editor::set_config_value")
}
pub fn unset_config_value(_file_path: &Path, _key: &str, _scope: ConfigScope) -> Result<()> {
    todo!("port: config::editor::unset_config_value")
}
pub fn build_starter_config_template(_scope: ConfigScope) -> String {
    todo!("port: config::editor::build_starter_config_template")
}
pub fn init_config_file(_file_path: &Path, _scope: ConfigScope, _force: bool) -> Result<()> {
    todo!("port: config::editor::init_config_file")
}
