use crate::diagnostics::{Diagnostic, Result};
use crate::types::SkillsConfig;
use serde_json::Value;

pub const GLOBAL_ONLY_KEYS: &[&str] = &[];
pub const TOP_LEVEL_CONFIG_KEYS: &[&str] = &[];
pub const AUDIT_SUBKEYS: &[&str] = &[];
pub const AGENTS_SUBKEYS: &[&str] = &[];
pub const WELL_KNOWN_SUBKEYS: &[&str] = &[];
pub const CONFIG_KEY_PATHS: &[&str] = &[];

pub type ConfigKeyPath = String;
pub type ConfigLayer = String;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct NormalizedAuditConfig {
    pub enabled: bool,
    pub exclude: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ValidatedConfig {
    pub config: SkillsConfig,
    pub warnings: Vec<Diagnostic>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ValidateRawConfigOptions {
    pub path: String,
    pub layer: ConfigLayer,
}
pub fn is_global_only_key_path(_key: &str) -> bool {
    todo!("port: config::schema::is_global_only_key_path")
}
pub fn validate_raw_config(
    _raw: &Value,
    _options: &ValidateRawConfigOptions,
) -> Result<ValidatedConfig> {
    todo!("port: config::schema::validate_raw_config")
}
pub fn normalize_audit_fields(_value: Option<&Value>) -> NormalizedAuditConfig {
    todo!("port: config::schema::normalize_audit_fields")
}
pub fn is_audit_excluded(
    _exclude: Option<&[String]>,
    _owner_repo: &str,
    _skill_slug: Option<&str>,
) -> bool {
    todo!("port: config::schema::is_audit_excluded")
}

pub fn default_config_values() -> Vec<(&'static str, serde_json::Value)> {
    todo!("port: config::schema::DEFAULT_CONFIG_VALUES")
}
