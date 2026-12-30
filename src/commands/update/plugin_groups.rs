//! Port of `src/commands/update/plugin-groups`: the plugin group a global lock
//! entry should record, read from the manifests of the checked source.
use crate::lock::global::SkillLockEntry;
use crate::skills::plugin_manifest::{
    get_plugin_groupings_with, is_malformed_manifest, read_contained_file, PLUGIN_MANIFEST_PATHS,
};
use crate::skills::relocation::{normalize_skill_path, resolve_tree_skill_path};
use crate::sources::blob::{
    fetch_tree_file, fetch_tree_skill_frontmatters, RepoTree, TreeSkillCandidate,
};
use crate::types::Skill;
use crate::utils::concurrency::{http_concurrency, map_concurrent};
use crate::utils::paths::normalize_path;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

/// Declared names of the grouped skills by directory; `None` for one that cannot be read.
type SkillNames = HashMap<PathBuf, Option<String>>;

enum Origin {
    Tree {
        source: String,
        branch: String,
        paths: HashSet<String>,
        /// Grouped skills that exist in the tree, by directory.
        grouped: Vec<(PathBuf, TreeSkillCandidate)>,
        names: OnceLock<SkillNames>,
    },
    Clone {
        names: SkillNames,
    },
}

/// Plugin groups declared by the root manifests of a source.
pub(crate) struct PluginGroups {
    root: PathBuf,
    /// Plugin names by absolute skill directory, in manifest order.
    groupings: Vec<(PathBuf, Vec<String>)>,
    origin: Origin,
}

impl PluginGroups {
    fn has_path(&self, repo_path: &str) -> bool {
        match &self.origin {
            Origin::Tree { paths, .. } => paths.contains(repo_path),
            Origin::Clone { .. } => std::fs::symlink_metadata(self.root.join(repo_path)).is_ok(),
        }
    }

    fn grouped_skill_names(&self) -> &SkillNames {
        match &self.origin {
            Origin::Clone { names } => names,
            Origin::Tree {
                source,
                branch,
                grouped,
                names,
                ..
            } => names.get_or_init(|| {
                let candidates: Vec<TreeSkillCandidate> =
                    grouped.iter().map(|(_, c)| c.clone()).collect();
                let frontmatters = fetch_tree_skill_frontmatters(source, branch, &candidates);
                grouped
                    .iter()
                    .zip(frontmatters)
                    .map(|((dir, _), frontmatter)| (dir.clone(), frontmatter.map(|f| f.name)))
                    .collect()
            }),
        }
    }
}

/// Unlike discovery, fail on malformed manifests so they never look like missing ones.
fn read_groupings(
    root: &Path,
    manifests: &HashMap<String, String>,
) -> Option<Vec<(PathBuf, Vec<String>)>> {
    if manifests
        .values()
        .any(|content| is_malformed_manifest(content))
    {
        return None;
    }
    Some(get_plugin_groupings_with(root, &|path| {
        manifests.get(path).cloned()
    }))
}

/// Read plugin groups through the GitHub API. `None` when a manifest exists but cannot be read.
pub(crate) fn fetch_tree_plugin_groups(
    source: &str,
    tree: &RepoTree,
    tree_paths: &HashSet<String>,
) -> Option<PluginGroups> {
    let mut files: Vec<(&str, &str)> = Vec::new();
    for entry in &tree.tree {
        let lower = entry.path.to_lowercase();
        let is_dir = lower == ".claude-plugin";
        if !is_dir && !PLUGIN_MANIFEST_PATHS.contains(&lower.as_str()) {
            continue;
        }
        if entry.path != lower
            || entry.mode.as_deref() == Some("120000")
            || entry.ty != if is_dir { "tree" } else { "blob" }
        {
            return None;
        }
        if !is_dir {
            files.push((&entry.path, &entry.sha));
        }
    }
    let manifests: HashMap<String, String> =
        map_concurrent(&files, http_concurrency(), |(path, sha)| {
            fetch_tree_file(source, &tree.branch, path, sha)
                .map(|content| ((*path).to_string(), content))
        })
        .into_iter()
        .collect::<Option<_>>()?;

    // Any directory works, but the filesystem root would hide `..` segments that leave the repo.
    let root = normalize_path(Path::new("/repo"));
    let groupings = read_groupings(&root, &manifests)?;
    let shas: HashMap<&str, &str> = tree
        .tree
        .iter()
        .map(|entry| (entry.path.as_str(), entry.sha.as_str()))
        .collect();
    let grouped = groupings
        .iter()
        .filter_map(|(dir, _)| {
            let skill_md = dir.strip_prefix(&root).ok()?.join("SKILL.md");
            let path = resolve_tree_skill_path(tree_paths, &skill_md.to_string_lossy())?;
            let blob_sha = shas.get(path.as_str())?.to_string();
            Some((dir.clone(), TreeSkillCandidate { path, blob_sha }))
        })
        .collect();
    Some(PluginGroups {
        root,
        groupings,
        origin: Origin::Tree {
            source: source.to_string(),
            branch: tree.branch.clone(),
            paths: tree.tree.iter().map(|entry| entry.path.clone()).collect(),
            grouped,
            names: OnceLock::new(),
        },
    })
}

/// Read plugin groups from a clone. `None` when a manifest exists but cannot be read.
pub(crate) fn read_clone_plugin_groups(root: &Path, discovered: &[Skill]) -> Option<PluginGroups> {
    let mut manifests = HashMap::new();
    for path in PLUGIN_MANIFEST_PATHS {
        if std::fs::symlink_metadata(root.join(path)).is_ok() {
            manifests.insert(path.to_string(), read_contained_file(root, path)?);
        }
    }
    Some(PluginGroups {
        root: root.to_path_buf(),
        groupings: read_groupings(root, &manifests)?,
        origin: Origin::Clone {
            names: discovered
                .iter()
                .map(|skill| {
                    (
                        normalize_path(Path::new(&skill.path)),
                        Some(skill.name.clone()),
                    )
                })
                .collect(),
        },
    })
}

/// The plugin group `add` would record for a locked skill now, or the recorded one when unsure.
pub(crate) fn current_plugin_name(
    groups: Option<&PluginGroups>,
    name: &str,
    entry: &SkillLockEntry,
    skill_path: &str,
) -> Option<String> {
    let recorded = || entry.plugin_name.clone();
    let Some(groups) = groups else {
        return recorded();
    };
    let normalized = normalize_skill_path(skill_path);
    let skill_dir = normalized.rsplit_once('/').map_or("", |(dir, _)| dir);
    let own_dir = normalize_path(&groups.root.join(skill_dir));
    if let Some((_, own)) = groups.groupings.iter().find(|(dir, _)| *dir == own_dir) {
        return own.first().cloned();
    }
    let plugin_name = entry.plugin_name.as_ref().filter(|p| !p.is_empty())?;

    // `add` also takes the groups of same-named skills elsewhere in the source.
    let skill_names = groups.grouped_skill_names();
    let locked_name = entry.skill_name.as_deref().unwrap_or(name);
    let mut copy_groups: Vec<&String> = Vec::new();
    for (dir, plugin_names) in &groups.groupings {
        match skill_names.get(dir) {
            Some(None) => return recorded(),
            Some(Some(skill_name)) if skill_name == locked_name => copy_groups.extend(plugin_names),
            _ => {}
        }
    }
    if let Some(first) = copy_groups.first() {
        return if copy_groups.contains(&plugin_name) {
            recorded()
        } else {
            Some((*first).clone())
        };
    }

    // Installs from a tree URL are grouped by the manifest in that folder, but the lock does
    // not record the folder. Keep the group while a parent folder still has a manifest.
    let mut folder = skill_dir;
    while !folder.is_empty() {
        if groups.has_path(&format!("{folder}/.claude-plugin")) {
            return recorded();
        }
        folder = folder.rsplit_once('/').map_or("", |(parent, _)| parent);
    }
    None
}
