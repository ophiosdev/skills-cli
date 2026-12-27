use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiscoveredSkillLocation {
    pub name: String,
    pub skill_path: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SkillLocationResolution {
    pub deleted_skills: Vec<String>,
    pub ambiguous_skills: Vec<String>,
    pub resolved_paths: HashMap<String, String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LockSkillLocation {
    pub skill_path: Option<String>,
    pub skill_name: Option<String>,
}

fn normalize_skill_name(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut in_run = false;
    for c in name.to_lowercase().chars() {
        if c.is_whitespace() || c == '_' {
            if !in_run {
                out.push('-');
                in_run = true;
            }
        } else {
            in_run = false;
            out.push(c);
        }
    }
    out
}

pub(crate) fn normalize_skill_path(path: &str) -> String {
    let slashed = path.replace('\\', "/");
    let mut out = String::with_capacity(slashed.len());
    let mut prev_slash = false;
    for c in slashed.chars() {
        if c == '/' {
            if prev_slash {
                continue;
            }
            prev_slash = true;
        } else {
            prev_slash = false;
        }
        out.push(c);
    }
    out
}

/// Match a locked `skillPath` against the blob paths in a GitHub repository tree.
/// Prefers an exact match; if none exists, falls back to a unique case-insensitive
/// match. Returns null when no match exists or multiple case-variants are ambiguous.
pub fn resolve_tree_skill_path(tree_paths: &HashSet<String>, skill_path: &str) -> Option<String> {
    let normalized = normalize_skill_path(skill_path);
    if tree_paths.contains(&normalized) {
        return Some(normalized);
    }

    let target_lower = normalized.to_lowercase();
    let mut matched: Option<String> = None;
    for candidate in tree_paths {
        if candidate.to_lowercase() == target_lower {
            if matched.is_some() {
                return None;
            }
            matched = Some(candidate.clone());
        }
    }
    matched
}

/// Resolve locked skills against their currently discovered locations.
///
/// An exact locked path wins. A missing path is treated as a relocation only
/// when exactly one discovered skill has the same normalized name. Other
/// ambiguous matches fail closed.
pub fn resolve_skill_locations(
    locked_skill_names: &[String],
    lock_skills: &HashMap<String, LockSkillLocation>,
    discovered: &[DiscoveredSkillLocation],
) -> SkillLocationResolution {
    let mut discovered_paths: HashSet<String> = HashSet::with_capacity(discovered.len());
    let mut paths_by_lower_path: HashMap<String, HashSet<String>> =
        HashMap::with_capacity(discovered.len());
    let mut paths_by_name: HashMap<String, HashSet<String>> =
        HashMap::with_capacity(discovered.len());

    for skill in discovered {
        let normalized_path = normalize_skill_path(&skill.skill_path);
        let name_key = normalize_skill_name(&skill.name);
        discovered_paths.insert(normalized_path.clone());

        paths_by_lower_path
            .entry(normalized_path.to_lowercase())
            .or_default()
            .insert(normalized_path.clone());
        paths_by_name
            .entry(name_key)
            .or_default()
            .insert(normalized_path);
    }

    let mut deleted_skills = Vec::with_capacity(locked_skill_names.len());
    let mut ambiguous_skills = Vec::with_capacity(locked_skill_names.len());
    let mut resolved_paths = HashMap::with_capacity(locked_skill_names.len());

    for name in locked_skill_names {
        let Some(entry) = lock_skills.get(name) else {
            continue;
        };
        let Some(locked_path) = entry.skill_path.as_deref().filter(|s| !s.is_empty()) else {
            continue;
        };

        // A renamed skill is found by the name its source uses.
        let source_name = entry.skill_name.as_deref().unwrap_or(name.as_str());
        let normalized_locked_path = normalize_skill_path(locked_path);
        if discovered_paths.contains(&normalized_locked_path) {
            resolved_paths.insert(name.clone(), normalized_locked_path);
            continue;
        }

        let candidates = paths_by_lower_path
            .get(&normalized_locked_path.to_lowercase())
            .or_else(|| paths_by_name.get(&normalize_skill_name(source_name)));
        match candidates {
            None => deleted_skills.push(name.clone()),
            Some(set) if set.is_empty() => deleted_skills.push(name.clone()),
            Some(set) if set.len() > 1 => ambiguous_skills.push(name.clone()),
            Some(set) => {
                resolved_paths.insert(
                    name.clone(),
                    set.iter()
                        .next()
                        .expect("candidate set has one path")
                        .clone(),
                );
            }
        }
    }

    SkillLocationResolution {
        deleted_skills,
        ambiguous_skills,
        resolved_paths,
    }
}
