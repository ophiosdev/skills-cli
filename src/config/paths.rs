use std::collections::HashMap;
use std::path::{Path, PathBuf};

pub const LOCAL_CONFIG_FILE: &str = "skills.config.yaml";
pub const GLOBAL_CONFIG_FILE: &str = "config.yaml";
pub const CONFIG_SCHEMA_URL: &str = "https://skills.sh/schemas/config.json";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiscoveredConfigFile {
    pub path: PathBuf,
    pub warning: Option<crate::diagnostics::Diagnostic>,
}
pub fn get_global_config_dir(_env: Option<&HashMap<String, String>>) -> PathBuf {
    todo!("port: config::paths::get_global_config_dir")
}
pub fn get_global_config_path(_env: Option<&HashMap<String, String>>) -> PathBuf {
    todo!("port: config::paths::get_global_config_path")
}
pub fn get_local_config_path(_cwd: Option<&Path>) -> PathBuf {
    todo!("port: config::paths::get_local_config_path")
}
pub fn get_yml_alias_path(_canonical_yaml_path: &Path) -> Option<PathBuf> {
    todo!("port: config::paths::get_yml_alias_path")
}
pub fn discover_config_file(_canonical_path: &Path) -> Option<DiscoveredConfigFile> {
    todo!("port: config::paths::discover_config_file")
}
