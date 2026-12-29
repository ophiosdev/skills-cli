//! Port of `src/skills/plugin-manifest`.
use crate::skills::lexical_join;
use crate::skills::sanitize::sanitize_metadata;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Upstream `path.resolve` (lexical absolutization).
fn resolve_path(path: &Path) -> PathBuf {
    crate::utils::paths::normalize_path(path)
}

/// Whether `target` is contained in `base` (both resolved lexically).
fn is_contained_in(target: &Path, base: &Path) -> bool {
    let norm_base = resolve_path(base);
    let norm_target = resolve_path(target);
    norm_target == norm_base || norm_target.starts_with(&norm_base)
}

/// Plugin manifests at the root of a source.
pub(crate) const PLUGIN_MANIFEST_PATHS: [&str; 2] = [
    ".claude-plugin/marketplace.json",
    ".claude-plugin/plugin.json",
];

/// Reads a manifest by its path relative to the source root.
type ManifestReader<'a> = &'a dyn Fn(&str) -> Option<String>;

/// Read a file under `base_path`; `None` for one that resolves outside it.
pub(crate) fn read_contained_file(base_path: &Path, relative_path: &str) -> Option<String> {
    let real_base = std::fs::canonicalize(base_path).ok()?;
    let real_target = std::fs::canonicalize(base_path.join(relative_path)).ok()?;
    if !is_contained_in(&real_target, &real_base) {
        return None;
    }
    std::fs::read_to_string(&real_target).ok()
}

/// Whether a manifest is invalid JSON or declares plugins or skills that
/// discovery would have to skip, so its groups cannot be trusted.
pub(crate) fn is_malformed_manifest(content: &str) -> bool {
    let Ok(manifest) = serde_json::from_str::<Value>(content) else {
        return true;
    };
    let has_bad_skills = |plugin: &Value| plugin_skills(plugin).iter().any(|s| !s.is_string());
    has_bad_skills(&manifest)
        || match manifest.get("plugins") {
            None | Some(Value::Null) => false,
            Some(Value::Array(plugins)) => plugins
                .iter()
                .any(|plugin| !plugin.is_object() || has_bad_skills(plugin)),
            Some(_) => true,
        }
}

/// Per the Claude Code plugin manifest spec, local relative paths must start with `./`.
fn is_valid_relative_path(path: &str) -> bool {
    path.starts_with("./")
}

/// With a `pluginRoot`, the spec also accepts a bare folder name as a source.
fn is_bare_plugin_name(source: &str) -> bool {
    !source.is_empty() && !source.starts_with('.') && !source.contains(['/', '\\', ':'])
}

/// The manifest spec accepts one path or an array of paths.
fn plugin_skills(plugin: &Value) -> &[Value] {
    match plugin.get("skills") {
        Some(Value::Array(items)) => items,
        Some(path @ Value::String(text)) if !text.is_empty() => std::slice::from_ref(path),
        _ => &[],
    }
}

fn for_each_local_plugin(
    base_path: &Path,
    read: ManifestReader,
    mut visit: impl FnMut(&Path, &Value),
) {
    let [marketplace_path, plugin_path] = PLUGIN_MANIFEST_PATHS;
    let read_manifest =
        |path: &str| read(path).and_then(|content| serde_json::from_str::<Value>(&content).ok());
    if let Some(marketplace) = read_manifest(marketplace_path) {
        let plugin_root = marketplace
            .get("metadata")
            .and_then(|m| m.get("pluginRoot"));
        let root_ok = match plugin_root {
            None | Some(Value::Null) => true,
            Some(Value::String(s)) => is_valid_relative_path(s),
            Some(_) => false,
        };
        if root_ok {
            let root_str = match plugin_root {
                Some(Value::String(s)) => s.as_str(),
                _ => "",
            };
            let plugins: &[Value] = match marketplace.get("plugins") {
                Some(Value::Array(items)) => items,
                _ => &[],
            };
            for plugin in plugins {
                if let Some(source) = plugin.get("source") {
                    if !source.is_null() {
                        match source {
                            Value::String(s)
                                if is_valid_relative_path(s)
                                    || (!root_str.is_empty() && is_bare_plugin_name(s)) => {}
                            _ => continue,
                        }
                    }
                }
                let source_str = match plugin.get("source") {
                    Some(Value::String(s)) => s.as_str(),
                    _ => "",
                };
                let plugin_base = lexical_join(base_path, &[root_str, source_str]);
                if is_contained_in(&plugin_base, base_path) {
                    visit(&plugin_base, plugin);
                }
            }
        }
    }

    if let Some(single) = read_manifest(plugin_path) {
        if !single.is_null() {
            visit(base_path, &single);
        }
    }
}

/// Extract skill search directories from plugin manifests (local paths only).
pub fn get_plugin_skill_paths(base_path: &Path) -> Vec<PathBuf> {
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    let read = |path: &str| read_contained_file(base_path, path);
    for_each_local_plugin(base_path, &read, |plugin_base, plugin| {
        for skill_path in plugin_skills(plugin) {
            let Some(skill_path) = skill_path.as_str() else {
                continue;
            };
            if !is_valid_relative_path(skill_path) {
                continue;
            }
            let skill_dir = lexical_join(plugin_base, &[skill_path]);
            if is_contained_in(&skill_dir, base_path) {
                search_dirs.push(skill_dir);
            }
        }
        search_dirs.push(lexical_join(plugin_base, &["skills"]));
    });
    search_dirs
}

/// Add a plugin name to a skill's group list unless it is already there.
pub fn append_plugin_name(names: &mut Vec<String>, plugin_name: &str) {
    if !names.iter().any(|n| n == plugin_name) {
        names.push(plugin_name.to_string());
    }
}

/// Map absolute skill directory paths declared in plugin manifests to the
/// names of every plugin listing them, in manifest order.
pub fn get_plugin_groupings(base_path: &Path) -> HashMap<PathBuf, Vec<String>> {
    get_plugin_groupings_with(base_path, &|path| read_contained_file(base_path, path))
        .into_iter()
        .collect()
}

/// `get_plugin_groupings` in manifest order, for manifests that need not be on
/// disk under `base_path`.
pub(crate) fn get_plugin_groupings_with(
    base_path: &Path,
    read: ManifestReader,
) -> Vec<(PathBuf, Vec<String>)> {
    let mut groupings: Vec<(PathBuf, Vec<String>)> = Vec::new();
    for_each_local_plugin(base_path, read, |plugin_base, plugin| {
        let Some(name_raw) = plugin.get("name").and_then(|v| v.as_str()) else {
            return;
        };
        if name_raw.is_empty() || plugin_skills(plugin).is_empty() {
            return;
        }
        let mut name: Option<String> = None;
        for skill_path in plugin_skills(plugin) {
            let Some(skill_path) = skill_path.as_str() else {
                continue;
            };
            if !is_valid_relative_path(skill_path) {
                continue;
            }
            let skill_dir = lexical_join(plugin_base, &[skill_path]);
            if is_contained_in(&skill_dir, base_path) {
                if name.is_none() {
                    let sanitized = sanitize_metadata(name_raw);
                    if sanitized.is_empty() {
                        return;
                    }
                    name = Some(sanitized);
                }
                let key = resolve_path(&skill_dir);
                let index = groupings
                    .iter()
                    .position(|(dir, _)| *dir == key)
                    .unwrap_or_else(|| {
                        groupings.push((key, Vec::new()));
                        groupings.len() - 1
                    });
                append_plugin_name(&mut groupings[index].1, name.as_deref().unwrap_or_default());
            }
        }
    });
    groupings
}
