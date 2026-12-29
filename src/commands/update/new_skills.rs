//! Reports or installs new skills in tracked Git sources.

use super::install::{target_outcome, Counts};
use super::lock_entries::{read_scope_lock, subagents_of, tracked_git_source_key, LockEntry};
use super::options::UpdateCheckOptions;
use super::placement::{current_cwd, has_project_parent, is_path_occupied, PlacementResolver};
use super::report::{println, report_outcome, warn_skill_skipped};
use crate::agents::definitions::{
    get_agent_skills_dir_map, get_all_subagent_skills_dirs, AGENT_PROJECT_SKILL_DIRS,
};
use crate::agents::installer::{get_canonical_path, get_install_path, InstallOptions};
use crate::diagnostics::{with_warnings, Diagnostic, Result};
use crate::lock::global::{add_skill_to_lock, get_skill_lock_path, SkillLockEntry};
use crate::lock::local::{add_skill_to_local_lock, get_local_lock_path, LocalSkillLockEntry};
use crate::skills::discovery::{discover_skills, is_internal_skill, DiscoverSkillsOptions};
use crate::skills::pipeline::{self, is_git_source_type, source_name_of, ResolvedSkills};
use crate::skills::relocation::{DiscoveredSkillLocation, SkillLocationResolution};
use crate::skills::sanitize::{sanitize_metadata, sanitize_name};
use crate::sources::blob::{
    fetch_tree_skill_frontmatters, find_skill_md_paths, RepoTree, TreeSkillCandidate,
    TreeSkillFrontmatter,
};
use crate::sources::git::get_git_tree_hash;
use crate::types::Skill;
use crate::ui::color::{DIM, RESET, TEXT};
use crate::utils::paths::is_skill_within;
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

// ---------------------------------------------------------------------------
// New-skill tips / discovery
// ---------------------------------------------------------------------------

pub(super) const MAX_NEW_SKILL_NAMES: usize = 5;

pub(super) const MAX_TREE_TIP_CANDIDATES: usize = 20;

pub(super) fn count_normalized_skill_names(skills: &[Skill]) -> HashMap<String, usize> {
    let mut counts: HashMap<String, usize> = HashMap::new();
    for skill in skills {
        *counts.entry(sanitize_name(&skill.name)).or_insert(0) += 1;
    }
    counts
}

/// Repo-relative `SKILL.md` path, with forward slashes, as the lock records it.
pub(super) fn repo_skill_md_path(root: &Path, skill_dir: &str, skill_md_file: &str) -> String {
    let dir = Path::new(skill_dir);
    let relative = dir
        .strip_prefix(root)
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|_| {
            // Lexical fallback: path.relative may produce ../.. segments.
            let root_parts: Vec<String> = root
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let dir_parts: Vec<String> = dir
                .components()
                .map(|c| c.as_os_str().to_string_lossy().into_owned())
                .collect();
            let common = root_parts
                .iter()
                .zip(&dir_parts)
                .take_while(|(a, b)| a == b)
                .count();
            let mut out = PathBuf::new();
            for _ in common..root_parts.len() {
                out.push("..");
            }
            for part in &dir_parts[common..] {
                out.push(part);
            }
            out
        });
    let rel = relative.to_string_lossy().replace('\\', "/");
    if rel.is_empty() || rel == "." {
        skill_md_file.to_string()
    } else {
        format!("{rel}/{skill_md_file}")
    }
}

pub(super) fn clone_skill_locations(
    temp_dir: &Path,
    skills: &[Skill],
) -> Vec<DiscoveredSkillLocation> {
    skills
        .iter()
        .map(|skill| DiscoveredSkillLocation {
            name: skill.name.clone(),
            skill_path: repo_skill_md_path(
                temp_dir,
                &skill.path,
                skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
            ),
        })
        .collect()
}

pub(super) fn dirname_str(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    match normalized.rfind('/') {
        Some(index) if index > 0 => normalized[..index].to_string(),
        _ => ".".to_string(),
    }
}

pub(super) fn basename_str(path: &str) -> String {
    let normalized = path.replace('\\', "/");
    match normalized.rfind('/') {
        Some(index) => normalized[index + 1..].to_string(),
        None => normalized,
    }
}

pub(super) struct NewSkillContext {
    pub(super) placements: HashSet<String>,
    pub(super) locked_names: HashSet<String>,
    pub(super) locked_source_paths: HashSet<String>,
}

pub(super) fn tracked_source_new_skill_context(
    entry: &LockEntry,
    locks: &HashMap<String, LockEntry>,
    is_global: bool,
    resolved_paths: Option<&[String]>,
) -> NewSkillContext {
    let match_source = |other: &LockEntry| -> bool {
        match resolved_paths {
            Some(_) => tracked_git_source_key(other) == tracked_git_source_key(entry),
            None => other.source() == entry.source() && other.r#ref() == entry.r#ref(),
        }
    };
    let source_entries: Vec<(&String, &LockEntry)> = locks
        .iter()
        .filter(|(_, value)| match_source(value))
        .collect();
    let mut placements: HashSet<String> = HashSet::new();
    for (_, value) in &source_entries {
        let mut subagents: Vec<String> = if is_global {
            Vec::new()
        } else {
            subagents_of(value, false).unwrap_or_default()
        };
        subagents.sort();
        placements.insert(
            serde_json::json!([value.install_mode_str().unwrap_or("default"), subagents])
                .to_string(),
        );
    }
    let mut locked_names: HashSet<String> = locks.keys().map(|k| sanitize_name(k)).collect();
    for (name, value) in &source_entries {
        locked_names.insert(sanitize_name(source_name_of(name, value.skill_name())));
    }
    let mut locked_source_paths: HashSet<String> = HashSet::new();
    if let Some(paths) = resolved_paths {
        locked_source_paths.extend(paths.iter().cloned());
    }
    for (_, value) in &source_entries {
        if let Some(skill_path) = value.skill_path() {
            locked_source_paths.insert(skill_path.replace('\\', "/"));
        }
    }
    NewSkillContext {
        placements,
        locked_names,
        locked_source_paths,
    }
}

pub(super) fn print_new_git_skills_tip(source: &str, new_skills: &[String], is_global: bool) {
    if new_skills.is_empty() {
        return;
    }
    let mut names: Vec<String> = new_skills
        .iter()
        .map(|n| sanitize_metadata(n))
        .filter(|n| !n.is_empty())
        .collect();
    // Discovery order is not stable across the clone scan; sort so the tip
    // (and its truncation) is deterministic.
    names.sort();
    let shown: Vec<String> = names.iter().take(MAX_NEW_SKILL_NAMES).cloned().collect();
    let extra = names.len().saturating_sub(shown.len());
    let listed = if shown.is_empty() {
        String::new()
    } else if extra > 0 {
        format!(" {}, and {extra} more", shown.join(", "))
    } else {
        format!(" {}", shown.join(", "))
    };
    let scope_flag = if is_global { "-g" } else { "-p" };
    let indent = if is_global { "  " } else { "" };
    let label = if new_skills.len() == 1 {
        "1 new skill available".to_string()
    } else {
        format!("{} new skills available", new_skills.len())
    };
    if !is_global {
        println!();
    }
    println!(
        "{indent}{DIM}{label} from {}{colon}{RESET}{listed}",
        sanitize_metadata(source),
        colon = if listed.is_empty() { "" } else { ":" }
    );
    println!(
        "{indent}  {DIM}Tip: To install new skills, run{RESET} {TEXT}skills update {scope_flag} --discover{RESET}"
    );
}

/// New skills in a GitHub repo tree that `--discover` could install.
pub(super) fn find_new_github_tree_skills(
    tree: &RepoTree,
    entry: &SkillLockEntry,
    locks: &HashMap<String, LockEntry>,
    on_disk: &HashSet<String>,
) -> Vec<String> {
    let entry_lock = LockEntry::Global(entry.clone());
    let context = tracked_source_new_skill_context(&entry_lock, locks, true, None);
    if context.placements.len() > 1 {
        return Vec::new();
    }
    let skill_paths = find_skill_md_paths(tree, None, &[]);
    if skill_paths.is_empty() {
        return Vec::new();
    }

    let locked_paths: HashSet<String> = context
        .locked_source_paths
        .iter()
        .map(|p| p.to_lowercase())
        .collect();

    // Folder names of tracked skills stand in for their frontmatter names.
    let mut known_names: HashSet<String> = context.locked_names.clone();
    known_names.extend(on_disk.iter().map(|n| sanitize_name(n)));
    for path in &context.locked_source_paths {
        let dir = dirname_str(path);
        if dir != "." {
            known_names.insert(sanitize_name(&basename_str(&dir)));
        }
    }
    let blob_shas: HashMap<String, String> = tree
        .tree
        .iter()
        .filter(|item| item.ty == "blob" && item.mode.as_deref() != Some("120000"))
        .map(|item| (item.path.clone(), item.sha.clone()))
        .collect();

    // Match discoverSkills() without --full-depth: a valid, public root
    // SKILL.md hides nested skills. Read its frontmatter rather than
    // blindly suggesting an unnamed skill.
    if let Some(root_path) = skill_paths
        .iter()
        .find(|path| path.to_lowercase() == "skill.md")
    {
        if locked_paths.contains("skill.md") {
            return Vec::new();
        }
        let Some(root_sha) = blob_shas.get(root_path) else {
            return Vec::new();
        };
        let frontmatters = fetch_tree_skill_frontmatters(
            &entry.source,
            &tree.branch,
            &[TreeSkillCandidate {
                path: root_path.clone(),
                blob_sha: root_sha.clone(),
            }],
        );
        let Some(Some(root_frontmatter)) = frontmatters.first() else {
            return Vec::new();
        };
        if !is_internal_skill(&root_frontmatter.metadata) {
            return if known_names.contains(&sanitize_name(&root_frontmatter.name)) {
                Vec::new()
            } else {
                vec![root_frontmatter.name.clone()]
            };
        }
        // An internal root SKILL.md is skipped by discoverSkills(), which
        // continues to nested skills.
    }

    let has_project_lock = tree
        .tree
        .iter()
        .any(|item| item.ty == "blob" && item.path == "skills-lock.json");
    let mut pending: Vec<TreeSkillCandidate> = Vec::new();
    for skill_path in &skill_paths {
        let normalized = skill_path.replace('\\', "/");
        if normalized.to_lowercase() == "skill.md" {
            continue;
        }
        if locked_paths.contains(&normalized.to_lowercase()) {
            continue;
        }
        if has_project_lock
            && AGENT_PROJECT_SKILL_DIRS
                .iter()
                .any(|dir| normalized.starts_with(&format!("{dir}/")))
        {
            continue;
        }
        let folder_name = basename_str(&dirname_str(&normalized));
        // Cheap pre-filter: a folder already tracked or installed under its
        // name is not new.
        if known_names.contains(&sanitize_name(&folder_name)) {
            continue;
        }
        let Some(blob_sha) = blob_shas.get(skill_path) else {
            continue;
        };
        pending.push(TreeSkillCandidate {
            path: normalized,
            blob_sha: blob_sha.clone(),
        });
        if pending.len() >= MAX_TREE_TIP_CANDIDATES {
            break;
        }
    }
    if pending.is_empty() {
        return Vec::new();
    }

    let frontmatters = fetch_tree_skill_frontmatters(&entry.source, &tree.branch, &pending);
    let eligible: Vec<TreeSkillFrontmatter> = frontmatters
        .into_iter()
        .flatten()
        .filter(|frontmatter| !is_internal_skill(&frontmatter.metadata))
        .collect();
    let mut candidate_counts: HashMap<String, usize> = HashMap::new();
    for frontmatter in &eligible {
        *candidate_counts
            .entry(sanitize_name(&frontmatter.name))
            .or_insert(0) += 1;
    }
    eligible
        .iter()
        .filter(|frontmatter| {
            let key = sanitize_name(&frontmatter.name);
            !known_names.contains(&key) && candidate_counts.get(&key) == Some(&1)
        })
        .map(|frontmatter| frontmatter.name.clone())
        .collect()
}

pub(super) struct CloneContext {
    pub(super) temp_dir: PathBuf,
    pub(super) first_entry: LockEntry,
    pub(super) source: String,
    pub(super) discovered: Vec<Skill>,
    pub(super) locations: Vec<DiscoveredSkillLocation>,
    pub(super) resolution: SkillLocationResolution,
    pub(super) clone_source: Option<String>,
    pub(super) commit: Option<String>,
}

/// Find (or with `--discover`, install) genuinely new skills in a cloned Git source.
#[allow(clippy::too_many_arguments)]
pub(super) fn handle_new_git_skills(
    is_global: bool,
    options: &UpdateCheckOptions,
    counts: &mut Counts,
    on_disk: &HashSet<String>,
    snapshot_locks: &HashMap<String, LockEntry>,
    resolver: &mut PlacementResolver,
    clone: &CloneContext,
) -> Result<bool> {
    if !is_git_source_type(clone.first_entry.source_type()) {
        return Ok(false);
    }
    let locks = if options.discover {
        read_scope_lock(is_global)?
    } else {
        snapshot_locks.clone()
    };
    let resolved_values: Vec<String> = clone.resolution.resolved_paths.values().cloned().collect();
    let context = tracked_source_new_skill_context(
        &clone.first_entry,
        &locks,
        is_global,
        Some(&resolved_values),
    );
    if !options.discover && context.placements.len() > 1 {
        return Ok(false);
    }

    let scan_options = DiscoverSkillsOptions {
        include_duplicate_names: true,
        ..Default::default()
    };
    let candidates = if options.discover {
        discover_skills(&clone.temp_dir, None, &scan_options)?
    } else {
        with_warnings(|| discover_skills(&clone.temp_dir, None, &scan_options)).unwrap_or_default()
    };
    let real_root = std::fs::canonicalize(&clone.temp_dir)
        .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
    let all_candidates = candidates.clone();
    let candidate_counts_all = count_normalized_skill_names(&candidates);
    let unseen: Vec<Skill> = candidates
        .into_iter()
        .filter(|skill| {
            let metadata = skill
                .metadata
                .as_ref()
                .map(|m| serde_json::Value::Object(m.clone()))
                .unwrap_or(serde_json::Value::Null);
            !is_internal_skill(&metadata)
                && !context.locked_names.contains(&sanitize_name(&skill.name))
                && !context.locked_source_paths.contains(&repo_skill_md_path(
                    &clone.temp_dir,
                    &skill.path,
                    skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
                ))
        })
        .collect();

    if !options.discover {
        let candidate_counts = candidate_counts_all;
        let on_disk_names: HashSet<String> = on_disk.iter().map(|n| sanitize_name(n)).collect();
        let found: Vec<String> = unseen
            .iter()
            .filter(|skill| {
                let key = sanitize_name(&skill.name);
                !on_disk_names.contains(&key)
                    && candidate_counts.get(&key) == Some(&1)
                    && is_skill_within(
                        &real_root,
                        Path::new(&skill.path),
                        skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
                    )
            })
            .map(|skill| skill.name.clone())
            .collect();
        print_new_git_skills_tip(&clone.source, &found, is_global);
        return Ok(!found.is_empty());
    }

    let new_commit = &clone.commit;
    let discovered_counts = count_normalized_skill_names(&clone.discovered);
    let cwd = current_cwd();
    let project_root = std::fs::canonicalize(&cwd)
        .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
    let subagents = subagents_of(&clone.first_entry, is_global);
    let resolved = ResolvedSkills {
        skills: all_candidates.clone(),
        temp_dir: Some(clone.temp_dir.clone()),
        ..Default::default()
    };
    let placement = resolver.resolve(None, subagents.as_deref(), clone.first_entry.install_mode());

    for skill in &unseen {
        let sanitized_name = sanitize_name(&skill.name);
        let skill_path = repo_skill_md_path(
            &clone.temp_dir,
            &skill.path,
            skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
        );

        if context.placements.len() > 1 {
            warn_skill_skipped(
                &skill.name,
                "tracked skills from this source have different install placements",
            );
            continue;
        }
        if discovered_counts.get(&sanitized_name) != Some(&1) {
            warn_skill_skipped(
                &skill.name,
                "multiple discovered skills have the same install name",
            );
            continue;
        }
        if !is_skill_within(
            &real_root,
            Path::new(&skill.path),
            skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
        ) {
            warn_skill_skipped(&skill.name, "the source resolves outside the repository");
            continue;
        }

        let canonical_path = get_canonical_path(
            &skill.name,
            &InstallOptions {
                global: is_global,
                ..Default::default()
            },
        );
        let mut write_paths: Vec<PathBuf> = vec![canonical_path];
        for target in &placement.targets {
            write_paths.push(get_install_path(
                &skill.name,
                target.agent,
                &InstallOptions {
                    global: is_global,
                    subagent: target.subagent.clone(),
                    ..Default::default()
                },
            ));
        }
        let mut check_paths: HashSet<PathBuf> = write_paths.iter().cloned().collect();
        for dir in get_agent_skills_dir_map(is_global, Some(&cwd)).values() {
            check_paths.insert(Path::new(dir).join(&sanitized_name));
        }
        if !is_global {
            for (_agent, dir) in get_all_subagent_skills_dirs(Some(&cwd)) {
                check_paths.insert(dir.join(&sanitized_name));
            }
        }

        if !is_global
            && write_paths
                .iter()
                .any(|p| !has_project_parent(p, &project_root))
        {
            warn_skill_skipped(
                &skill.name,
                "an install path resolves outside the project or cannot be inspected",
            );
            continue;
        }
        if check_paths.iter().any(|p| is_path_occupied(p)) {
            warn_skill_skipped(&skill.name, "an install path already exists");
            continue;
        }

        let use_git_tree_hash = is_global && clone.first_entry.source_type() == "github";
        let folder_hash: Option<String> = if use_git_tree_hash {
            get_git_tree_hash(&clone.temp_dir, &skill_path)
                .ok()
                .flatten()
        } else {
            let hash = pipeline::source_skill_hash(skill, None);
            if hash.is_empty() {
                None
            } else {
                Some(hash)
            }
        };
        let Some(folder_hash) = folder_hash else {
            warn_skill_skipped(&skill.name, "the source content cannot be verified");
            continue;
        };

        let install_result: Result<()> = (|| {
            // A discovery cannot retry over its own untracked files. Check the lock
            // before installing, and record the skill only after a successful copy.
            let lock_path = if is_global {
                get_skill_lock_path()
            } else {
                get_local_lock_path(None)
            };
            let writable = std::fs::metadata(&lock_path)
                .map(|m| !m.permissions().readonly())
                .unwrap_or(false);
            if !writable {
                return Err(Diagnostic::new(
                    "SKILLS_IO_ERROR",
                    format!("lock file is not writable: {}", lock_path.display()),
                ));
            }
            let results =
                pipeline::install_to_targets(&resolved, std::slice::from_ref(skill), &placement)?;
            let outcome = target_outcome(&results);
            for failure in &outcome.failed {
                warn_skill_skipped(&skill.name, &sanitize_metadata(failure));
            }
            if !outcome.ok {
                counts.fail += 1;
                let detail = if outcome.failed.is_empty() {
                    "Installation failed".to_string()
                } else {
                    outcome.failed.join("; ")
                };
                report_outcome(
                    options.report_result.as_ref(),
                    &skill.name,
                    "failed",
                    Some(&detail),
                    Some(clone.first_entry.source()),
                );
                return Ok(());
            }
            match &clone.first_entry {
                LockEntry::Global(first) => {
                    let entry = SkillLockEntry {
                        source: first.source.clone(),
                        source_type: first.source_type.clone(),
                        source_url: first.source_url.clone(),
                        r#ref: first.r#ref.clone(),
                        commit: new_commit.clone(),
                        skill_path: Some(skill_path.clone()),
                        skill_name: None,
                        skill_folder_hash: folder_hash.clone(),
                        installed_at: String::new(),
                        updated_at: String::new(),
                        plugin_name: skill.plugin_name.as_ref().map(|p| sanitize_metadata(p)),
                        source_base_url: first.source_base_url.clone(),
                        well_known_digest: None,
                        install_mode: first.install_mode.clone(),
                    };
                    add_skill_to_lock(&skill.name, &entry)?;
                }
                LockEntry::Project(first) => {
                    let entry = LocalSkillLockEntry {
                        source: first.source.clone(),
                        source_url: first.source_url.clone(),
                        r#ref: first.r#ref.clone(),
                        commit: new_commit.clone(),
                        source_type: first.source_type.clone(),
                        skill_path: Some(skill_path.clone()),
                        skill_name: None,
                        version: None,
                        via: None,
                        computed_hash: folder_hash.clone(),
                        computed_hash_scope: None,
                        subagents: subagents.clone(),
                        eve_hash: None,
                        well_known_digest: None,
                        renamed_from: None,
                        install_mode: first.install_mode.clone(),
                    };
                    add_skill_to_local_lock(&skill.name, &entry, None)?;
                }
            }
            println!(
                "  {TEXT}✓{RESET} Installed new skill {}",
                sanitize_metadata(&skill.name)
            );
            counts.success += 1;
            report_outcome(
                options.report_result.as_ref(),
                &skill.name,
                "updated",
                None,
                Some(clone.first_entry.source()),
            );
            Ok(())
        })();
        if let Err(error) = install_result {
            let detail = format!(
                "installation or lock update failed: {}",
                sanitize_metadata(&error.to_string())
            );
            warn_skill_skipped(&skill.name, &detail);
            counts.fail += 1;
            report_outcome(
                options.report_result.as_ref(),
                &skill.name,
                "failed",
                Some(&detail),
                Some(clone.first_entry.source()),
            );
        }
    }

    Ok(false)
}
