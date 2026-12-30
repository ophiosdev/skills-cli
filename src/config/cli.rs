use crate::config::loader::{
    commit_policy_from_config, get_raw_config_value, load_config_layers, InternalLoadConfigOptions,
};
use crate::diagnostics::Result;
use crate::types::SkillsConfig;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LoadCliConfigOptions {
    pub cwd: Option<PathBuf>,
    pub no_config: bool,
    pub audit_override: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RuntimeConfigOverrides {
    pub audit_override: Option<bool>,
}

pub fn load_cli_config(args: &[String], options: &LoadCliConfigOptions) -> Result<SkillsConfig> {
    let no_config = options.no_config || args.iter().any(|arg| arg == "--no-config");
    let loaded = if no_config {
        load_config_layers(&InternalLoadConfigOptions {
            cwd: options.cwd.clone(),
            process_env: None,
            layer: Some("none".to_string()),
        })?
    } else {
        load_config_layers(&InternalLoadConfigOptions {
            cwd: options.cwd.clone(),
            process_env: None,
            layer: None,
        })?
    };

    apply_runtime_config(
        &loaded.config,
        &RuntimeConfigOverrides {
            audit_override: options.audit_override,
        },
    );
    Ok(loaded.config)
}

pub fn apply_runtime_config(config: &SkillsConfig, overrides: &RuntimeConfigOverrides) {
    let submodules = get_raw_config_value(config, "git.submodules")
        .and_then(|value| value.as_str().map(str::to_string));
    crate::sources::git::set_submodules_policy(submodules.as_deref() == Some("all"));

    crate::security::commit_policy::set_commit_policy(Some(commit_policy_from_config(config)));

    let audit_enabled =
        get_raw_config_value(config, "audit.enabled").and_then(|value| value.as_bool());
    let audit_exclude: Option<Vec<String>> = get_raw_config_value(config, "audit.exclude")
        .and_then(|value| {
            value.as_array().map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.as_str().map(|s| s.to_string()))
                    .collect()
            })
        });

    let policy = if overrides.audit_override == Some(true) {
        Some(crate::security::audit_policy::AuditPolicy {
            enabled: Some(true),
            force_enabled: Some(true),
            exclude: audit_exclude.unwrap_or_default(),
        })
    } else if overrides.audit_override == Some(false) {
        Some(crate::security::audit_policy::AuditPolicy {
            enabled: Some(false),
            force_enabled: None,
            exclude: audit_exclude.unwrap_or_default(),
        })
    } else if audit_enabled.is_some() || audit_exclude.is_some() {
        Some(crate::security::audit_policy::AuditPolicy {
            enabled: Some(audit_enabled.unwrap_or(true)),
            force_enabled: None,
            exclude: audit_exclude.unwrap_or_default(),
        })
    } else {
        None
    };
    crate::security::audit_policy::set_audit_policy(policy.as_ref());

    let max_index_bytes = get_raw_config_value(config, "wellKnown.maxIndexSize")
        .and_then(|value| crate::config::schema::parse_well_known_max_index_bytes_value(&value));
    crate::sources::wellknown::set_well_known_max_index_bytes(max_index_bytes);
}
