//! Port of `src/skills/plugin-manifest`.
use crate::skills::sanitize::sanitize_metadata;
use serde_json::Value;
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Lexically normalize a `/`-joined path, keeping leading `..` when relative.
fn normalize_joined(path: &str) -> String {
    let absolute = path.starts_with('/');
    let mut out: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "" | "." => {}
            ".." => {
                if matches!(out.last(), Some(&last) if last != "..") {
                    out.pop();
                } else if !absolute {
                    out.push("..");
                }
            }
            s => out.push(s),
        }
    }
    let joined = out.join("/");
    if absolute {
        format!("/{joined}")
    } else if joined.is_empty() {
        ".".to_string()
    } else {
        joined
    }
}

/// Upstream `path.join` for the parts used here.
fn lexical_join(base: &Path, parts: &[&str]) -> PathBuf {
    let mut s = base.to_string_lossy().into_owned();
    for part in parts {
        if part.is_empty() {
            continue;
        }
        if !s.is_empty() && !s.ends_with('/') {
            s.push('/');
        }
        s.push_str(part);
    }
    if s.is_empty() {
        PathBuf::from(".")
    } else {
        PathBuf::from(normalize_joined(&s))
    }
}

/// Upstream `path.resolve` (lexical absolutization).
fn resolve_path(path: &Path) -> PathBuf {
    let s = path.to_string_lossy();
    if s.starts_with('/') {
        PathBuf::from(normalize_joined(&s))
    } else {
        let cwd = std::env::current_dir().unwrap_or_else(|_| PathBuf::from("/"));
        let joined = format!("{}/{}", cwd.to_string_lossy(), s);
        PathBuf::from(normalize_joined(&joined))
    }
}

/// Whether `target` is contained in `base` (both resolved lexically).
fn is_contained_in(target: &Path, base: &Path) -> bool {
    let norm_base = resolve_path(base);
    let norm_target = resolve_path(target);
    norm_target == norm_base || norm_target.starts_with(&norm_base)
}

fn read_contained_json(base_path: &Path, relative_path: &str) -> Option<Value> {
    let real_base = std::fs::canonicalize(base_path).ok()?;
    let real_target = std::fs::canonicalize(base_path.join(relative_path)).ok()?;
    if !is_contained_in(&real_target, &real_base) {
        return None;
    }
    let content = std::fs::read_to_string(&real_target).ok()?;
    serde_json::from_str(&content).ok()
}

/// Per the Claude Code plugin manifest spec, local relative paths must start with `./`.
fn is_valid_relative_path(path: &str) -> bool {
    path.starts_with("./")
}

fn plugin_skills(plugin: &Value) -> &[Value] {
    match plugin.get("skills") {
        Some(Value::Array(items)) => items,
        _ => &[],
    }
}

fn for_each_local_plugin(base_path: &Path, mut visit: impl FnMut(&Path, &Value)) {
    if let Some(marketplace) = read_contained_json(base_path, ".claude-plugin/marketplace.json") {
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
                            Value::String(s) if is_valid_relative_path(s) => {}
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

    if let Some(single) = read_contained_json(base_path, ".claude-plugin/plugin.json") {
        if !single.is_null() {
            visit(base_path, &single);
        }
    }
}

/// Extract skill search directories from plugin manifests (local paths only).
pub fn get_plugin_skill_paths(base_path: &Path) -> Vec<PathBuf> {
    let mut search_dirs: Vec<PathBuf> = Vec::new();
    for_each_local_plugin(base_path, |plugin_base, plugin| {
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

/// Map absolute skill directory paths declared in plugin manifests to plugin names.
pub fn get_plugin_groupings(base_path: &Path) -> HashMap<PathBuf, String> {
    let mut groupings: HashMap<PathBuf, String> = HashMap::new();
    for_each_local_plugin(base_path, |plugin_base, plugin| {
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
                groupings.insert(resolve_path(&skill_dir), name.clone().unwrap_or_default());
            }
        }
    });
    groupings
}
