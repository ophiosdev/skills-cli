//! Fetches Git sources and locates their locked skills.

use super::lock_entries::LockEntry;
use super::new_skills::{clone_skill_locations, dirname_str};
use super::placement::is_commit_sha_str;
use crate::commands::update::plugin_groups::{fetch_tree_plugin_groups, PluginGroups};
use crate::diagnostics::{Diagnostic, Result};
use crate::lock::global::SkillLockEntry;
use crate::skills::discovery::{
    discover_skills, is_subpath_safe, parse_skill_md, DiscoverSkillsOptions, ParseSkillMdOptions,
};
use crate::skills::relocation::{
    normalize_skill_path, resolve_tree_skill_path, DiscoveredSkillLocation,
};
use crate::sources::blob::{fetch_gitea_repo_tree, fetch_repo_tree, RepoTree};
use crate::sources::git::{
    cleanup_temp_dir, clone_repo, fetch_submodules, get_git_tree_hash, CloneOptions,
};
use crate::sources::gitea_host::is_gitea_host;
use crate::sources::parser::{get_owner_repo, parse_source, ParseSourceOptions};
use crate::types::{Skill, SourceKind};
use crate::utils::paths::is_skill_within;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

/// The clone's skills with their repo-relative SKILL.md paths, for resolving
/// locked paths against (full-depth discovery plus locked folders).
pub(super) fn is_root_tree_lock(entry: &SkillLockEntry) -> bool {
    entry
        .skill_path
        .as_deref()
        .is_some_and(|p| p.to_lowercase() == "skill.md")
        && is_commit_sha_str(&entry.skill_folder_hash)
        && entry.skill_folder_hash != entry.commit.as_deref().unwrap_or("")
}

pub(super) fn has_content_hash(entry: &LockEntry) -> bool {
    match entry {
        LockEntry::Global(e) => {
            e.skill_folder_hash.len() == 64
                && e.skill_folder_hash.chars().all(|c| c.is_ascii_hexdigit())
        }
        LockEntry::Project(_) => false,
    }
}

pub(super) fn is_same_disk_file(a: &Path, b: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        match (std::fs::metadata(a), std::fs::metadata(b)) {
            (Ok(x), Ok(y)) => x.dev() == y.dev() && x.ino() == y.ino(),
            _ => false,
        }
    }
    #[cfg(not(unix))]
    {
        // No stable dev/ino on non-unix; canonical path equality is the
        // portable same-file check (resolves case-insensitive aliases).
        match (std::fs::canonicalize(a), std::fs::canonicalize(b)) {
            (Ok(x), Ok(y)) => x == y,
            _ => false,
        }
    }
}

pub(super) fn discover_clone_skills(
    temp_dir: &Path,
    locked_paths: &[Option<String>],
    check_locked_paths: bool,
) -> Result<(Vec<Skill>, Vec<DiscoveredSkillLocation>)> {
    let known_skill_dirs: Vec<String> = locked_paths
        .iter()
        .filter_map(|p| p.as_deref())
        .map(dirname_str)
        .collect();
    let skills = discover_skills(
        temp_dir,
        None,
        &DiscoverSkillsOptions {
            full_depth: true,
            include_duplicate_names: true,
            known_skill_dirs,
            ..Default::default()
        },
    )?;
    // A SKILL.md linked to a host file would lend its local name and metadata to
    // the update and to the audit request that follows it.
    let real_root = std::fs::canonicalize(temp_dir)
        .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
    let mut contained: Vec<Skill> = skills
        .into_iter()
        .filter(|skill| {
            is_skill_within(
                &real_root,
                Path::new(&skill.path),
                skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
            )
        })
        .collect();
    let mut locations = clone_skill_locations(temp_dir, &contained);
    if check_locked_paths {
        // Discovery hides internal skills and deduplicates symlinks. An
        // explicit lock can name either; recheck those locked paths.
        let mut found: HashSet<String> =
            locations.iter().map(|loc| loc.skill_path.clone()).collect();
        for path in locked_paths {
            let Some(path) = path.as_deref() else {
                continue;
            };
            let skill_path = normalize_skill_path(path);
            if found.contains(&skill_path) {
                continue;
            }
            if Path::new(&skill_path)
                .file_name()
                .map(|n| n.to_string_lossy().to_lowercase())
                != Some("skill.md".to_string())
            {
                continue;
            }
            let file = temp_dir.join(&skill_path);
            if !is_subpath_safe(temp_dir, &skill_path) {
                continue;
            }
            let (Some(parent), Some(base)) = (file.parent(), file.file_name()) else {
                continue;
            };
            if !is_skill_within(&real_root, parent, &base.to_string_lossy()) {
                continue;
            }
            // On case-insensitive filesystems, skip wrong-cased locked paths
            // that resolve to an already-discovered skill.
            if locations.iter().any(|loc| {
                loc.skill_path.to_lowercase() == skill_path.to_lowercase()
                    && is_same_disk_file(&file, &temp_dir.join(&loc.skill_path))
            }) {
                continue;
            }
            if let Ok(Some(skill)) = parse_skill_md(
                &file,
                &ParseSkillMdOptions {
                    include_internal: true,
                    silent_missing: false,
                },
            ) {
                let name = skill.name.clone();
                contained.push(skill);
                locations.push(DiscoveredSkillLocation {
                    name,
                    skill_path: skill_path.clone(),
                });
                found.insert(skill_path);
            }
        }
    }
    Ok((contained, locations))
}

pub(super) fn read_locked_skills(
    temp_dir: &Path,
    lock_skills: &HashMap<String, LockEntry>,
    names: &[String],
) -> Result<Option<Vec<Skill>>> {
    let real_root = std::fs::canonicalize(temp_dir)
        .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
    let mut validated_paths: Vec<PathBuf> = Vec::new();
    for name in names {
        let Some(skill_path) = lock_skills
            .get(name)
            .and_then(|entry| entry.skill_path())
            .filter(|s| !s.is_empty())
        else {
            return Ok(None);
        };
        if !is_subpath_safe(temp_dir, skill_path) {
            return Ok(None);
        }
        let mut skill_md_path = temp_dir.join(skill_path);
        if !skill_md_path.exists() {
            return Ok(None);
        }
        // On case-insensitive filesystems, exists() matches `skill.md` via
        // `SKILL.md`. Resolve the actual filename casing so the lock heals.
        if let (Some(dir), Some(expected)) = (
            skill_md_path.parent().map(|p| p.to_path_buf()),
            skill_md_path
                .file_name()
                .map(|n| n.to_string_lossy().into_owned()),
        ) {
            if let Ok(entries) = std::fs::read_dir(&dir) {
                let names_in_dir: Vec<String> = entries
                    .flatten()
                    .map(|e| e.file_name().to_string_lossy().into_owned())
                    .collect();
                if !names_in_dir.contains(&expected) {
                    let lower = expected.to_lowercase();
                    let matches: Vec<&String> = names_in_dir
                        .iter()
                        .filter(|n| n.to_lowercase() == lower)
                        .collect();
                    if matches.len() != 1 {
                        return Ok(None);
                    }
                    skill_md_path = dir.join(matches[0].as_str());
                }
            }
        }
        let skill_dir = skill_md_path.parent().unwrap_or(temp_dir).to_path_buf();
        let basename = skill_md_path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_else(|| "SKILL.md".to_string());
        if !is_skill_within(&real_root, &skill_dir, &basename) {
            return Ok(None);
        }
        validated_paths.push(skill_md_path);
    }
    // An unparsable locked skill may have moved; let full discovery decide.
    let mut parsed_skills = Vec::with_capacity(validated_paths.len());
    for path in &validated_paths {
        // Internal skills in the lock were installed on purpose.
        let options = ParseSkillMdOptions {
            include_internal: true,
            ..Default::default()
        };
        match parse_skill_md(path, &options)? {
            Some(skill) => parsed_skills.push(skill),
            None => return Ok(None),
        }
    }
    Ok(Some(parsed_skills))
}

/// API origin and repo path for a locked Gitea/Forgejo git entry, or null.
pub(super) fn gitea_entry_source(entry: &SkillLockEntry) -> Option<(String, String)> {
    let source_url = if entry.source_url.is_empty() {
        entry.source.clone()
    } else {
        entry.source_url.clone()
    };
    if source_url.is_empty() {
        return None;
    }
    let parsed = parse_source(&source_url, &ParseSourceOptions::default()).ok()?;
    if parsed.kind != SourceKind::Git {
        return None;
    }
    let parsed_url = ParsedUrlParts::parse(&parsed.url)?;
    if !is_gitea_host(&parsed_url.hostname) {
        return None;
    }
    let owner_repo = get_owner_repo(&parsed)?;
    Some((parsed_url.origin, owner_repo))
}

pub(super) struct ParsedUrlParts {
    pub(super) origin: String,
    pub(super) hostname: String,
}

impl ParsedUrlParts {
    pub(super) fn parse(url: &str) -> Option<Self> {
        let (scheme, rest) = url.split_once("://")?;
        let authority_end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        let authority_raw = &rest[..authority_end];
        let authority = match authority_raw.rfind('@') {
            Some(at) => &authority_raw[at + 1..],
            None => authority_raw,
        };
        let hostname = if let Some(stripped) = authority.strip_prefix('[') {
            stripped[..stripped.find(']')?].to_string()
        } else {
            authority
                .split(':')
                .next()
                .unwrap_or("")
                .to_ascii_lowercase()
        };
        if hostname.is_empty() {
            return None;
        }
        Some(ParsedUrlParts {
            origin: format!("{scheme}://{authority}"),
            hostname,
        })
    }
}

pub(super) enum SourceCheckout {
    Tree {
        tree: RepoTree,
        tree_paths: HashSet<String>,
        root_tree_hash: Option<Option<String>>,
        plugin_groups: Option<Box<PluginGroups>>,
    },
    Clone {
        temp_dir: PathBuf,
        note: Option<String>,
        clone_source: Option<String>,
    },
    Unchanged,
    Error {
        reason: &'static str,
    },
}

/// GitHub and Gitea sources are checked through their Trees APIs unless a
/// locked skill path no longer exists there (a rename), in which case the
/// repo is cloned to relocate it. Other sources are always cloned.
pub(super) fn fetch_global_source(
    selected: &[SkillLockEntry],
    locked_skill_paths: &[Option<String>],
    use_tree_api: bool,
    read_plugin_groups: bool,
) -> SourceCheckout {
    let entry = &selected[0];
    let mut note: Option<String> = None;
    let gitea_source = if entry.source_type == "git" {
        gitea_entry_source(entry)
    } else {
        None
    };
    let clone_source = if entry.source_url.is_empty() {
        entry.source.clone()
    } else {
        entry.source_url.clone()
    };
    let tree = if !use_tree_api {
        None
    } else if entry.source_type == "github" {
        fetch_repo_tree(&entry.source, entry.r#ref.as_deref()).ok()
    } else if let Some((origin, owner_repo)) = &gitea_source {
        fetch_gitea_repo_tree(origin, owner_repo, entry.r#ref.as_deref()).ok()
    } else {
        None
    };
    if let Some(tree) = tree {
        let tree_paths: HashSet<String> = tree
            .tree
            .iter()
            .filter(|item| item.ty == "blob")
            .map(|item| item.path.clone())
            .collect();
        let all_resolve = locked_skill_paths.iter().all(|skill_path| {
            skill_path
                .as_deref()
                .is_none_or(|path| resolve_tree_skill_path(&tree_paths, path).is_some())
        });
        if all_resolve {
            // Trees can return the commit SHA for a root skill locked to
            // HEAD^{tree}. Only verify ambiguous root hashes via a clone.
            let mut root_tree_hash: Option<Option<String>> = None;
            if entry.source_type == "github" {
                let needs_root_tree = selected.iter().any(|e| {
                    is_root_tree_lock(e)
                        && e.commit.as_deref() != Some(tree.sha.as_str())
                        && e.skill_folder_hash != tree.sha
                });
                if needs_root_tree {
                    match clone_repo(
                        &clone_source,
                        entry.r#ref.as_deref(),
                        &CloneOptions::default(),
                    ) {
                        Ok(dir) => {
                            let hash = get_git_tree_hash(&dir, "SKILL.md").ok().flatten();
                            let _ = cleanup_temp_dir(&dir);
                            root_tree_hash = Some(hash);
                        }
                        Err(_) => {
                            return SourceCheckout::Error {
                                reason: "fetch-failed",
                            }
                        }
                    }
                }
            }
            // Manifests of a Gitea source are not read, so its groups stay as recorded.
            let plugin_groups = if read_plugin_groups && entry.source_type == "github" {
                fetch_tree_plugin_groups(&entry.source, &tree, &tree_paths).map(Box::new)
            } else {
                None
            };
            return SourceCheckout::Tree {
                tree,
                tree_paths,
                root_tree_hash,
                plugin_groups,
            };
        }
        note = Some("Skill paths changed; resolving via Git clone".to_string());
    } else if use_tree_api && entry.source_type == "github" {
        note = Some("GitHub API unavailable; checking via Git clone".to_string());
    } else if use_tree_api && gitea_source.is_some() {
        note = Some("Gitea API unavailable; checking via Git clone".to_string());
    }
    match clone_repo(
        &clone_source,
        entry.r#ref.as_deref(),
        &CloneOptions::default(),
    ) {
        Ok(temp_dir) => {
            fetch_submodules(&temp_dir, None, true);
            SourceCheckout::Clone {
                temp_dir,
                note,
                clone_source: None,
            }
        }
        Err(_) => SourceCheckout::Error {
            reason: "fetch-failed",
        },
    }
}
