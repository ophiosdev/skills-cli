use crate::diagnostics::{Diagnostic, Result};
use crate::types::SkillsConfig;
use serde_json::{Map, Value};

pub const GLOBAL_ONLY_KEYS: &[&str] = &["scope", "audit", "git"];
pub const TOP_LEVEL_CONFIG_KEYS: &[&str] = &[
    "scope",
    "mode",
    "lockfile",
    "gitignore",
    "audit",
    "fullDepth",
    "includeInternal",
    "exclude",
    "duplicates",
    "symlinks",
    "agents",
    "wellKnown",
    "git",
];
pub const AUDIT_SUBKEYS: &[&str] = &["enabled", "exclude"];
pub const AGENTS_SUBKEYS: &[&str] = &["include", "exclude", "default"];
pub const WELL_KNOWN_SUBKEYS: &[&str] = &["maxIndexSize"];
pub const GIT_SUBKEYS: &[&str] = &["submodules", "minimumAge", "verifiedOnly"];
pub const CONFIG_KEY_PATHS: &[&str] = &[
    "scope",
    "mode",
    "lockfile",
    "gitignore",
    "audit",
    "audit.enabled",
    "audit.exclude",
    "fullDepth",
    "includeInternal",
    "exclude",
    "duplicates",
    "symlinks",
    "agents.include",
    "agents.exclude",
    "agents.default",
    "wellKnown.maxIndexSize",
    "git.submodules",
    "git.minimumAge",
    "git.verifiedOnly",
];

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

pub const WELLKNOWN_MAX_INDEX_EXPECTED: &str =
    "a positive byte size up to 64MiB (e.g. 8MiB, 512KiB, or 2097152)";
pub const MAX_WELLKNOWN_INDEX_BYTES: u64 = 64 * 1024 * 1024;

pub fn is_global_only_key_path(key: &str) -> bool {
    let top_level = key.split('.').next().unwrap_or(key);
    GLOBAL_ONLY_KEYS.contains(&top_level)
}

fn invalid_value(path: &str, key: &str, expected: &str) -> Diagnostic {
    Diagnostic::new(
        "SKILLS_CONFIG_INVALID_VALUE",
        format!(
            "Invalid value for \"{}\" in {}: expected {} (ignored)",
            key, path, expected
        ),
    )
}

fn unknown_key(path: &str, key: &str, _valid: &[String]) -> Diagnostic {
    Diagnostic::new(
        "SKILLS_CONFIG_UNKNOWN_KEY",
        format!("Unknown config key \"{}\" in {} (ignored)", key, path),
    )
}

fn is_known_agent(id: &str) -> bool {
    crate::agents::definitions::is_valid_agent_id(id)
}

fn dedupe(items: Vec<String>) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for item in items {
        if !out.contains(&item) {
            out.push(item);
        }
    }
    out
}

fn validate_string_array(
    value: &Value,
    path: &str,
    key: &str,
    warnings: &mut Vec<Diagnostic>,
) -> Option<Vec<String>> {
    let Some(items) = value.as_array() else {
        warnings.push(invalid_value(path, key, "an array of non-empty strings"));
        return None;
    };
    let mut out = Vec::new();
    for item in items {
        match item.as_str() {
            Some(text) if !text.trim().is_empty() => out.push(text.trim().to_string()),
            _ => {
                warnings.push(invalid_value(path, key, "an array of non-empty strings"));
                return None;
            }
        }
    }
    Some(out)
}

fn validate_agent_array(
    value: &Value,
    path: &str,
    key: &str,
    warnings: &mut Vec<Diagnostic>,
) -> Option<Vec<String>> {
    let list = validate_string_array(value, path, key, warnings)?;
    let invalid: Vec<String> = list
        .iter()
        .filter(|id| !is_known_agent(id))
        .map(|id| crate::skills::sanitize::sanitize_metadata(id))
        .collect();
    if !invalid.is_empty() {
        warnings.push(Diagnostic::new(
            "SKILLS_CONFIG_INVALID_AGENTS",
            format!(
                "Unknown agent(s) in \"{}\" ({}): {} (ignored)",
                key,
                path,
                invalid.join(", ")
            ),
        ));
        return None;
    }
    Some(dedupe(list))
}

pub(crate) const MINIMUM_AGE_EXPECTED: &str = "a non-negative integer in minutes";
/// JavaScript `Number.MAX_SAFE_INTEGER`.
pub(crate) const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;

/// Whole minutes within JavaScript's safe integer range (`60.0` counts as 60).
fn parse_minimum_age_value(value: &Value) -> Option<u64> {
    let minutes = match value.as_u64() {
        Some(minutes) => minutes,
        None => {
            let float = value.as_f64()?;
            if float < 0.0 || float.fract() != 0.0 || float > MAX_SAFE_INTEGER as f64 {
                return None;
            }
            float as u64
        }
    };
    (minutes <= MAX_SAFE_INTEGER).then_some(minutes)
}

/// Parse a well-known index size exactly like `parseWellKnownMaxIndexBytes`.
pub(crate) fn parse_well_known_max_index_bytes_value(value: &Value) -> Option<u64> {
    match value {
        Value::Number(number) => {
            if let Some(unsigned) = number.as_u64() {
                if unsigned > 0 && unsigned <= MAX_WELLKNOWN_INDEX_BYTES {
                    return Some(unsigned);
                }
                return None;
            }
            let float = number.as_f64()?;
            if float.is_finite()
                && float > 0.0
                && float.fract() == 0.0
                && float <= MAX_WELLKNOWN_INDEX_BYTES as f64
            {
                return Some(float as u64);
            }
            None
        }
        Value::String(text) => parse_well_known_size_str(text),
        _ => None,
    }
}

fn parse_well_known_size_str(text: &str) -> Option<u64> {
    let trimmed = text.trim();
    let bytes = trimmed.as_bytes();
    let mut index = 0;
    while index < bytes.len() && bytes[index].is_ascii_digit() {
        index += 1;
    }
    if index == 0 {
        return None;
    }
    // Optional fraction.
    if index < bytes.len() && bytes[index] == b'.' {
        let fraction_start = index + 1;
        let mut end = fraction_start;
        while end < bytes.len() && bytes[end].is_ascii_digit() {
            end += 1;
        }
        if end == fraction_start {
            return None;
        }
        index = end;
    }
    let amount_text = &trimmed[..index];
    while index < bytes.len() && (bytes[index] == b' ' || bytes[index] == b'\t') {
        index += 1;
    }
    let unit = &trimmed[index..];
    if !unit.chars().all(|c| c.is_ascii_alphabetic()) {
        return None;
    }
    let amount: f64 = amount_text.parse().ok()?;
    let multiplier: f64 = if unit.is_empty() {
        1.0
    } else {
        match unit.to_lowercase().as_str() {
            "b" => 1.0,
            "kb" => 1_000.0,
            "kib" => 1024.0,
            "mb" => 1_000_000.0,
            "mib" => 1024.0 * 1024.0,
            "gb" => 1_000_000_000.0,
            "gib" => 1024.0 * 1024.0 * 1024.0,
            _ => return None,
        }
    };
    if multiplier == 1.0 && amount.fract() != 0.0 {
        return None;
    }
    let raw_bytes = amount * multiplier;
    if !raw_bytes.is_finite() || raw_bytes <= 0.0 || raw_bytes > MAX_WELLKNOWN_INDEX_BYTES as f64 {
        return None;
    }
    let whole = raw_bytes.floor();
    if whole > 0.0 {
        Some(whole as u64)
    } else {
        None
    }
}

pub fn validate_raw_config(
    raw: &Value,
    options: &ValidateRawConfigOptions,
) -> Result<ValidatedConfig> {
    let path = &options.path;
    let layer = &options.layer;
    let mut warnings: Vec<Diagnostic> = Vec::new();

    if raw.is_null() {
        return Ok(ValidatedConfig {
            config: SkillsConfig::default(),
            warnings,
        });
    }

    let Some(raw_obj) = raw.as_object() else {
        return Err(Diagnostic::new(
            "SKILLS_CONFIG_PARSE_ERROR",
            "Invalid YAML in ".to_string() + path + ": config root must be a YAML mapping (object)",
        ));
    };

    let mut config = SkillsConfig::default();
    let valid_top_level: Vec<String> = TOP_LEVEL_CONFIG_KEYS
        .iter()
        .map(|key| key.to_string())
        .collect();

    for (key, value) in raw_obj {
        if !TOP_LEVEL_CONFIG_KEYS.contains(&key.as_str()) {
            warnings.push(unknown_key(
                path,
                &crate::skills::sanitize::sanitize_metadata(key),
                &valid_top_level,
            ));
            continue;
        }

        if layer == "local" && is_global_only_key_path(key) {
            warnings.push(Diagnostic::new(
                "SKILLS_CONFIG_LOCAL_KEY_IGNORED",
                format!(
                    "Config key \"{}\" in {} is global-only and was ignored",
                    key, path
                ),
            ));
            continue;
        }

        if value.is_null() {
            warnings.push(invalid_value(
                path,
                key,
                "a non-null value (omit the key to use the default)",
            ));
            continue;
        }

        match key.as_str() {
            "scope" => {
                if value == &Value::String("project".to_string())
                    || value == &Value::String("global".to_string())
                {
                    config.extra.insert(key.clone(), value.clone());
                } else {
                    warnings.push(invalid_value(path, key, "'project' or 'global'"));
                }
            }
            "lockfile" | "fullDepth" | "includeInternal" => {
                if value.is_boolean() {
                    config.extra.insert(key.clone(), value.clone());
                } else {
                    warnings.push(invalid_value(path, key, "a boolean (true or false)"));
                }
            }
            "mode" => {
                if matches!(
                    value.as_str(),
                    Some("auto") | Some("symlink") | Some("copy")
                ) {
                    config.extra.insert(key.clone(), value.clone());
                } else {
                    warnings.push(invalid_value(path, key, "'auto', 'symlink', or 'copy'"));
                }
            }
            "gitignore" => {
                if value == &Value::Bool(true) || value.as_str() == Some("auto") {
                    config
                        .extra
                        .insert(key.clone(), Value::String("auto".to_string()));
                } else if value.as_str() == Some("always") || value == &Value::Bool(false) {
                    config.extra.insert(key.clone(), value.clone());
                } else {
                    warnings.push(invalid_value(path, key, "'auto', 'always', true, or false"));
                }
            }
            "audit" => {
                if value.is_boolean() {
                    config.extra.insert(key.clone(), value.clone());
                } else if let Some(audit_obj) = value.as_object() {
                    let valid_audit: Vec<String> = AUDIT_SUBKEYS
                        .iter()
                        .map(|k| format!("audit.{}", k))
                        .collect();
                    let mut out = Map::new();
                    for (sub_key, sub_value) in audit_obj {
                        if !AUDIT_SUBKEYS.contains(&sub_key.as_str()) {
                            warnings.push(unknown_key(
                                path,
                                &format!(
                                    "audit.{}",
                                    crate::skills::sanitize::sanitize_metadata(sub_key)
                                ),
                                &valid_audit,
                            ));
                            continue;
                        }
                        if sub_key == "enabled" {
                            if sub_value.is_boolean() {
                                out.insert("enabled".to_string(), sub_value.clone());
                            } else {
                                warnings.push(invalid_value(
                                    path,
                                    "audit.enabled",
                                    "a boolean (true or false)",
                                ));
                            }
                        } else if sub_key == "exclude" {
                            if let Some(list) = validate_string_array(
                                sub_value,
                                path,
                                "audit.exclude",
                                &mut warnings,
                            ) {
                                out.insert(
                                    "exclude".to_string(),
                                    Value::Array(list.into_iter().map(Value::String).collect()),
                                );
                            }
                        }
                    }
                    if !out.is_empty() {
                        config.extra.insert(key.clone(), Value::Object(out));
                    }
                } else {
                    warnings.push(invalid_value(
                        path,
                        key,
                        "a boolean or { enabled?: boolean, exclude?: string[] }",
                    ));
                }
            }
            "exclude" => {
                if let Some(list) = validate_string_array(value, path, key, &mut warnings) {
                    config.extra.insert(
                        key.clone(),
                        Value::Array(list.into_iter().map(Value::String).collect()),
                    );
                }
            }
            "duplicates" => {
                if matches!(value.as_str(), Some("first") | Some("error")) {
                    config.extra.insert(key.clone(), value.clone());
                } else {
                    warnings.push(invalid_value(path, key, "'first' or 'error'"));
                }
            }
            "symlinks" => {
                if matches!(value.as_str(), Some("follow") | Some("reject")) {
                    config.extra.insert(key.clone(), value.clone());
                } else {
                    warnings.push(invalid_value(path, key, "'follow' or 'reject'"));
                }
            }
            "agents" => {
                if let Some(agents_obj) = value.as_object() {
                    let valid_agents: Vec<String> = AGENTS_SUBKEYS
                        .iter()
                        .map(|k| format!("agents.{}", k))
                        .collect();
                    let mut out = Map::new();
                    for (sub_key, sub_value) in agents_obj {
                        if !AGENTS_SUBKEYS.contains(&sub_key.as_str()) {
                            warnings.push(unknown_key(
                                path,
                                &format!(
                                    "agents.{}",
                                    crate::skills::sanitize::sanitize_metadata(sub_key)
                                ),
                                &valid_agents,
                            ));
                            continue;
                        }
                        let full_key = format!("agents.{}", sub_key);
                        if let Some(list) =
                            validate_agent_array(sub_value, path, &full_key, &mut warnings)
                        {
                            out.insert(
                                sub_key.clone(),
                                Value::Array(list.into_iter().map(Value::String).collect()),
                            );
                        }
                    }
                    if !out.is_empty() {
                        config.extra.insert(key.clone(), Value::Object(out));
                    }
                } else {
                    warnings.push(invalid_value(
                        path,
                        key,
                        "a mapping with include, exclude, and/or default agent lists",
                    ));
                }
            }
            "wellKnown" => {
                if let Some(well_known_obj) = value.as_object() {
                    let valid_wk: Vec<String> = WELL_KNOWN_SUBKEYS
                        .iter()
                        .map(|k| format!("wellKnown.{}", k))
                        .collect();
                    let mut out = Map::new();
                    for (sub_key, sub_value) in well_known_obj {
                        if !WELL_KNOWN_SUBKEYS.contains(&sub_key.as_str()) {
                            warnings.push(unknown_key(
                                path,
                                &format!(
                                    "wellKnown.{}",
                                    crate::skills::sanitize::sanitize_metadata(sub_key)
                                ),
                                &valid_wk,
                            ));
                            continue;
                        }
                        if parse_well_known_max_index_bytes_value(sub_value).is_some() {
                            let stored = match sub_value {
                                Value::String(text) => Value::String(text.trim().to_string()),
                                other => other.clone(),
                            };
                            out.insert("maxIndexSize".to_string(), stored);
                        } else {
                            warnings.push(invalid_value(
                                path,
                                "wellKnown.maxIndexSize",
                                WELLKNOWN_MAX_INDEX_EXPECTED,
                            ));
                        }
                    }
                    if !out.is_empty() {
                        config.extra.insert(key.clone(), Value::Object(out));
                    }
                } else {
                    warnings.push(invalid_value(
                        path,
                        key,
                        "a mapping with wellKnown settings (e.g. { maxIndexSize: \"8MiB\" })",
                    ));
                }
            }
            "git" => {
                if let Some(git_obj) = value.as_object() {
                    let valid_git: Vec<String> =
                        GIT_SUBKEYS.iter().map(|k| format!("git.{}", k)).collect();
                    let mut out = Map::new();
                    for (sub_key, sub_value) in git_obj {
                        if !GIT_SUBKEYS.contains(&sub_key.as_str()) {
                            warnings.push(unknown_key(
                                path,
                                &format!(
                                    "git.{}",
                                    crate::skills::sanitize::sanitize_metadata(sub_key)
                                ),
                                &valid_git,
                            ));
                            continue;
                        }
                        if sub_key == "minimumAge" {
                            if let Some(minutes) = parse_minimum_age_value(sub_value) {
                                out.insert(sub_key.clone(), minutes.into());
                            } else {
                                warnings.push(invalid_value(
                                    path,
                                    "git.minimumAge",
                                    MINIMUM_AGE_EXPECTED,
                                ));
                            }
                        } else if sub_key == "verifiedOnly" {
                            if sub_value.is_boolean() {
                                out.insert(sub_key.clone(), sub_value.clone());
                            } else {
                                warnings.push(invalid_value(
                                    path,
                                    "git.verifiedOnly",
                                    "true or false",
                                ));
                            }
                        } else if matches!(sub_value.as_str(), Some("same-host") | Some("all")) {
                            out.insert(sub_key.clone(), sub_value.clone());
                        } else {
                            warnings.push(invalid_value(
                                path,
                                "git.submodules",
                                "'same-host' or 'all'",
                            ));
                        }
                    }
                    if !out.is_empty() {
                        config.extra.insert(key.clone(), Value::Object(out));
                    }
                } else {
                    warnings.push(invalid_value(path, key, "a mapping with git settings"));
                }
            }
            _ => {}
        }
    }

    Ok(ValidatedConfig { config, warnings })
}

pub(crate) fn normalize_audit_opt(value: Option<&Value>) -> (Option<bool>, Option<Vec<String>>) {
    match value {
        None => (None, None),
        Some(Value::Bool(enabled)) => (Some(*enabled), None),
        Some(Value::Object(obj)) => {
            let enabled = obj.get("enabled").and_then(|v| v.as_bool());
            let exclude = obj.get("exclude").and_then(|v| v.as_array()).map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(|s| s.to_string()))
                    .collect()
            });
            (enabled, exclude)
        }
        Some(_) => (None, None),
    }
}

pub fn normalize_audit_fields(value: Option<&Value>) -> NormalizedAuditConfig {
    let (enabled, exclude) = normalize_audit_opt(value);
    NormalizedAuditConfig {
        enabled: enabled.unwrap_or(false),
        exclude: exclude.unwrap_or_default(),
    }
}

pub fn is_audit_excluded(
    exclude: Option<&[String]>,
    owner_repo: &str,
    skill_slug: Option<&str>,
) -> bool {
    let Some(exclude) = exclude else {
        return false;
    };
    if exclude.is_empty() {
        return false;
    }
    let repo_lower = owner_repo.to_lowercase();
    let skill_lower = skill_slug.map(|slug| slug.to_lowercase());
    for raw_entry in exclude {
        let entry = raw_entry.trim().to_lowercase();
        if entry.is_empty() {
            continue;
        }
        match entry.find('@') {
            None => {
                if entry == repo_lower {
                    return true;
                }
            }
            Some(at_index) => {
                if let Some(skill) = skill_lower.as_ref() {
                    let entry_repo = &entry[..at_index];
                    let entry_skill = &entry[at_index + 1..];
                    if entry_repo == repo_lower && (entry_skill == "*" || entry_skill == skill) {
                        return true;
                    }
                }
            }
        }
    }
    false
}

pub fn default_config_values() -> Vec<(&'static str, Value)> {
    vec![
        ("scope", Value::String("project".to_string())),
        ("mode", Value::String("auto".to_string())),
        ("lockfile", Value::Bool(true)),
        ("gitignore", Value::String("auto".to_string())),
        ("audit", serde_json::json!({"enabled": true, "exclude": []})),
        ("fullDepth", Value::Bool(false)),
        ("includeInternal", Value::Bool(false)),
        ("exclude", Value::Array(vec![])),
        ("duplicates", Value::String("first".to_string())),
        ("symlinks", Value::String("follow".to_string())),
        ("agents", Value::Object(Map::new())),
        ("wellKnown", serde_json::json!({"maxIndexSize": "1MiB"})),
        ("git", serde_json::json!({"submodules": "same-host"})),
    ]
}
