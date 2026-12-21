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

fn env_value(env: Option<&HashMap<String, String>>, key: &str) -> Option<String> {
    match env {
        Some(map) => map.get(key).cloned(),
        None => std::env::var(key).ok(),
    }
}

#[allow(deprecated)]
fn home_fallback(env: Option<&HashMap<String, String>>) -> PathBuf {
    for key in ["HOME", "USERPROFILE"] {
        if let Some(value) = env_value(env, key) {
            let trimmed = value.trim();
            if !trimmed.is_empty() {
                return PathBuf::from(trimmed);
            }
        }
    }
    std::env::home_dir().unwrap_or_default()
}

pub fn get_global_config_dir(env: Option<&HashMap<String, String>>) -> PathBuf {
    if let Some(xdg) = env_value(env, "XDG_CONFIG_HOME") {
        let trimmed = xdg.trim();
        if !trimmed.is_empty() {
            return PathBuf::from(trimmed).join("skills");
        }
    }
    home_fallback(env).join(".config").join("skills")
}

pub fn get_global_config_path(env: Option<&HashMap<String, String>>) -> PathBuf {
    get_global_config_dir(env).join(GLOBAL_CONFIG_FILE)
}

pub fn get_local_config_path(cwd: Option<&Path>) -> PathBuf {
    let base = match cwd {
        Some(path) => path.to_path_buf(),
        None => std::env::current_dir().unwrap_or_default(),
    };
    base.join(LOCAL_CONFIG_FILE)
}

pub fn get_yml_alias_path(canonical_yaml_path: &Path) -> Option<PathBuf> {
    let file_name = canonical_yaml_path.file_name()?.to_str()?;
    let stem = file_name.strip_suffix(".yaml")?;
    Some(
        canonical_yaml_path
            .parent()
            .unwrap_or_else(|| Path::new(""))
            .join(format!("{}.yml", stem)),
    )
}

pub fn discover_config_file(canonical_path: &Path) -> Option<DiscoveredConfigFile> {
    let yaml_exists = canonical_path.exists();
    let yml_path = get_yml_alias_path(canonical_path);
    let yml_exists = yml_path.as_ref().map(|path| path.exists()).unwrap_or(false);

    if yaml_exists && yml_exists {
        let yml_path = yml_path.expect("yml path present when yml exists");
        let path_display = canonical_path.display().to_string();
        let ignored_display = yml_path.display().to_string();
        let message = format!(
            "Found both {} and {}; using {}",
            path_display, ignored_display, path_display
        );
        return Some(DiscoveredConfigFile {
            path: canonical_path.to_path_buf(),
            warning: Some(crate::diagnostics::Diagnostic::new(
                "SKILLS_CONFIG_DUPLICATE_FILE",
                message,
            )),
        });
    }
    if yaml_exists {
        return Some(DiscoveredConfigFile {
            path: canonical_path.to_path_buf(),
            warning: None,
        });
    }
    if yml_exists {
        return yml_path.map(|path| DiscoveredConfigFile {
            path,
            warning: None,
        });
    }
    None
}
