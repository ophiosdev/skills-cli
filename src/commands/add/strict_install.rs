//! `duplicates: error` and `symlinks: reject` checks, run before anything is
//! written (upstream `src/commands/add/strict-install.ts`).

use crate::diagnostics::{Diagnostic, Result};
use crate::skills::discovery::get_skill_display_name;
use crate::skills::pipeline::ResolvedSkills;
use crate::skills::sanitize::sanitize_metadata;
use crate::types::{Skill, SkillsConfig};
use std::path::Path;

/// Whether config sets `key` to `value`.
pub fn config_is(config: Option<&SkillsConfig>, key: &str, value: &str) -> bool {
    config
        .and_then(|config| crate::config::loader::get_raw_config_value(config, key))
        .is_some_and(|found| found.as_str() == Some(value))
}

/// Fail when several of the `available` `(name, location)` pairs share the
/// name of a selected skill.
pub fn reject_duplicate_names(
    selected: &[String],
    available: &[(String, Option<String>)],
) -> Result<()> {
    let mut groups: Vec<(&str, Vec<String>)> = Vec::new();
    for (name, location) in available {
        if !selected.contains(name) {
            continue;
        }
        let location = sanitize_metadata(location.as_deref().unwrap_or("?"));
        match groups.iter_mut().find(|(known, _)| known == name) {
            Some((_, locations)) => locations.push(location),
            None => groups.push((name, vec![location])),
        }
    }
    let duplicates: Vec<String> = groups
        .iter()
        .filter(|(_, locations)| locations.len() > 1)
        .map(|(name, locations)| format!("{name}: {}", locations.join(", ")))
        .collect();
    if duplicates.is_empty() {
        return Ok(());
    }
    Err(Diagnostic::new(
        "SKILLS_DUPLICATE_SKILL_NAME",
        format!(
            "Several folders declare the same skill name:\n  - {}",
            duplicates.join("\n  - ")
        ),
    ))
}

pub fn reject_skill_symlinks(resolved: &ResolvedSkills, skills: &[Skill]) -> Result<()> {
    let mut found: Vec<String> = Vec::new();
    for skill in skills {
        for link in find_symlinks_in_skill(resolved, skill)? {
            found.push(format!(
                "{}: {}",
                get_skill_display_name(skill),
                sanitize_metadata(&link)
            ));
        }
    }
    if found.is_empty() {
        return Ok(());
    }
    Err(Diagnostic::new(
        "SKILLS_SKILL_CONTAINS_SYMLINKS",
        format!("Skills contain symlinks:\n  - {}", found.join("\n  - ")),
    ))
}

pub fn find_symlinks_in_skill(resolved: &ResolvedSkills, skill: &Skill) -> Result<Vec<String>> {
    if let Some(blob) = resolved.blob_skills.get(&skill.name) {
        let prefix = match blob.repo_path.rsplit_once('/') {
            Some((dir, _)) => format!("{dir}/"),
            None => String::new(),
        };
        return Ok(resolved
            .blob_result
            .iter()
            .flat_map(|result| &result.tree.tree)
            .filter(|entry| entry.mode.as_deref() == Some("120000"))
            .filter_map(|entry| entry.path.strip_prefix(&prefix).map(str::to_string))
            .collect());
    }
    if skill.path.is_empty() {
        return Ok(Vec::new());
    }
    let root = Path::new(&skill.path);
    let unreadable = |error: std::io::Error| {
        Diagnostic::new(
            "SKILLS_INSTALL_FAILED",
            format!(
                "Could not check {} for symlinks: {error}",
                get_skill_display_name(skill)
            ),
        )
    };
    if std::fs::symlink_metadata(root)
        .map_err(unreadable)?
        .is_symlink()
    {
        return Ok(vec![".".to_string()]);
    }
    let mut links = Vec::new();
    walk(root, "", &mut links).map_err(unreadable)?;
    Ok(links)
}

fn walk(dir: &Path, prefix: &str, links: &mut Vec<String>) -> std::io::Result<()> {
    let mut entries = std::fs::read_dir(dir)?.collect::<std::io::Result<Vec<_>>>()?;
    entries.sort_by_key(std::fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name();
        let rel = format!("{prefix}{}", name.to_string_lossy());
        let kind = entry.file_type()?;
        if kind.is_symlink() {
            links.push(rel);
        } else if kind.is_dir() && name != ".git" {
            walk(&entry.path(), &format!("{rel}/"), links)?;
        }
    }
    Ok(())
}
