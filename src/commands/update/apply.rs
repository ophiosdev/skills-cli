//! Applies updates from fetched Git sources.

use super::install::{
    approve_flagged, audit_skills, install_fetched_skill, parse_update_source, report_install,
    target_outcome, Counts, InstallOutcome, Reporter,
};
use super::lock_entries::LockEntry;
use super::new_skills::{basename_str, CloneContext};
use super::options::UpdateCheckOptions;
use super::placement::{install_mode_of_str, is_commit_sha_str, PlacementResolver};
use super::report::{log_text, println, report_from_options, OutdatedInfo};
use super::scope::GitGroup;
use crate::diagnostics::Result;
use crate::lock::global::{add_skill_to_lock, SkillLockEntry};
use crate::lock::local::{
    add_skill_to_local_lock, add_skills_to_local_lock, compute_skill_file_hash,
    get_locked_skill_state, LocalSkillLockEntry,
};
use crate::skills::discovery::filter_skills;
use crate::skills::pipeline::{
    self, as_locked_skill, find_restorable_project_skill, source_name_of, ResolvedSkills,
    SourceRequest,
};
use crate::skills::sanitize::sanitize_metadata;
use crate::sources::git::get_remote_head_commit;
use crate::sources::parser::{parse_source, ParseSourceOptions};
use crate::sources::update_source::{
    build_github_compare_url, build_update_install_source, locked_subpath_for_update,
    should_use_full_depth_for_update, UpdateSourceEntry,
};
use crate::types::{ParsedSource, Skill};
use crate::ui::color::{DIM, RESET};
use crate::utils::concurrency::{http_concurrency, map_concurrent};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[allow(clippy::too_many_arguments)]
pub(super) fn apply_project_clone(
    options: &UpdateCheckOptions,
    counts: &mut Counts,
    on_disk: &HashSet<String>,
    reporter: &mut Reporter,
    resolver: &mut PlacementResolver,
    clone: &CloneContext,
    items: &[(String, LocalSkillLockEntry)],
) -> Result<usize> {
    let deleted: HashSet<&str> = clone
        .resolution
        .deleted_skills
        .iter()
        .map(|s| s.as_str())
        .collect();
    let skill_at: HashMap<&str, &Skill> = clone
        .discovered
        .iter()
        .zip(clone.locations.iter())
        .map(|(skill, location)| (location.skill_path.as_str(), skill))
        .collect();
    let resolved = ResolvedSkills {
        skills: clone.discovered.clone(),
        temp_dir: Some(clone.temp_dir.clone()),
        ..Default::default()
    };

    struct Pending {
        name: String,
        entry: LocalSkillLockEntry,
        skill_path: String,
        locked: Skill,
        initial_hash: Option<String>,
    }

    let mut pending: Vec<Pending> = Vec::new();
    let mut pins_to_write: Vec<(String, LocalSkillLockEntry)> = Vec::new();
    let mut up_to_date_count = 0usize;

    for (name, entry) in items {
        if deleted.contains(name.as_str()) {
            continue;
        }
        let Some(skill_path) = clone.resolution.resolved_paths.get(name) else {
            continue;
        };
        let Some(current) = skill_at.get(skill_path.as_str()) else {
            continue;
        };
        // Hash the clone the same way `add` records computedHash, so an
        // unchanged skill is not reinstalled. Root blob installs only record
        // SKILL.md, so compare just that file for them.
        let locked = as_locked_skill(current, name, entry.skill_name.as_deref());
        let skill_file_scope = entry.computed_hash_scope.as_deref() == Some("skill-file");
        let locked_hash: Option<String> = if skill_file_scope {
            compute_skill_file_hash(Path::new(&current.path), &basename_str(skill_path))
                .ok()
                .filter(|h| !h.is_empty())
        } else {
            let hash = pipeline::source_skill_hash(&locked, None);
            if hash.is_empty() {
                None
            } else {
                Some(hash)
            }
        };
        let changed = entry.skill_path.as_deref() != Some(skill_path.as_str())
            || locked_hash.as_deref() != Some(entry.computed_hash.as_str());

        if !changed && on_disk.contains(name) {
            up_to_date_count += 1;
            // Pin a lock written before commits were recorded.
            if clone.commit.is_some() && entry.commit.is_none() && !reporter.active {
                let commit = clone.commit.as_deref().expect("commit checked above");
                if find_restorable_project_skill(&clone.temp_dir, name, entry, commit)?.is_some() {
                    let mut pinned = entry.clone();
                    pinned.commit = Some(commit.to_string());
                    pins_to_write.push((name.clone(), pinned));
                }
            }
            continue;
        }

        if reporter.active {
            let compare_url = if changed {
                build_github_compare_url(
                    clone.clone_source.as_deref().unwrap_or_default(),
                    entry.commit.as_deref(),
                    clone.commit.as_deref(),
                )
            } else {
                None
            };
            reporter.report(
                name,
                OutdatedInfo {
                    missing: !changed,
                    latest_hash: locked_hash.filter(|_| changed),
                    compare_url,
                },
            );
            continue;
        }

        pending.push(Pending {
            name: name.clone(),
            entry: entry.clone(),
            skill_path: skill_path.clone(),
            locked,
            initial_hash: if skill_file_scope { None } else { locked_hash },
        });
    }

    if !pins_to_write.is_empty() {
        add_skills_to_local_lock(&pins_to_write, None)?;
    }

    // Check every update against the security audits before installing any.
    let flagged = if pending.is_empty() {
        Vec::new()
    } else {
        let parsed = parse_source(
            clone.clone_source.as_deref().unwrap_or_default(),
            &ParseSourceOptions::default(),
        )?;
        let skills: Vec<Skill> = pending.iter().map(|p| p.locked.clone()).collect();
        audit_skills(&[(parsed, skills)], options)?
    };

    for pending_item in &pending {
        if !approve_flagged(
            std::slice::from_ref(&pending_item.locked),
            &flagged,
            options,
        )? {
            continue;
        }
        log_text(&format!(
            "Updating {}…",
            sanitize_metadata(&pending_item.name)
        ));
        let placement = resolver.resolve(
            Some(&pending_item.name),
            pending_item.entry.subagents.as_deref(),
            install_mode_of_str(pending_item.entry.install_mode.as_deref()),
        );
        let outcome = target_outcome(&pipeline::install_to_targets(
            &resolved,
            std::slice::from_ref(&pending_item.locked),
            &placement,
        )?);
        if outcome.ok {
            // The reinstall copies the whole cloned folder, so record its folder
            // hash and drop any narrower scope from a previous blob install.
            let computed_hash =
                if pending_item.entry.computed_hash_scope.as_deref() == Some("skill-file") {
                    let hash = pipeline::source_skill_hash(&pending_item.locked, None);
                    if hash.is_empty() {
                        None
                    } else {
                        Some(hash)
                    }
                } else {
                    pending_item.initial_hash.clone()
                };
            if let Some(hash) = computed_hash {
                let mut updated = pending_item.entry.clone();
                updated.computed_hash_scope = None;
                updated.skill_path = Some(pending_item.skill_path.clone());
                updated.computed_hash = hash;
                updated.commit = clone.commit.clone();
                add_skill_to_local_lock(&pending_item.name, &updated, None)?;
            }
        }
        report_install(counts, &pending_item.name, &outcome);
    }

    Ok(up_to_date_count)
}

pub(super) struct GlobalUpdate {
    pub(super) name: String,
    pub(super) entry: SkillLockEntry,
    pub(super) skill_folder_hash: String,
    /// The content is unchanged but the skill is not installed.
    pub(super) missing: bool,
}

pub(super) fn apply_global_updates(
    options: &UpdateCheckOptions,
    counts: &mut Counts,
    resolver: &mut PlacementResolver,
    updates: Vec<GlobalUpdate>,
) -> Result<()> {
    log_text(&format!("Found {} global update(s)", updates.len()));
    println!();

    // Each update is fetched on its own (its skill folder as the subpath), as
    // `add` would, so eligible GitHub repos take the blob fast path.
    let mut installable: Vec<(GlobalUpdate, String)> = Vec::new();
    for update in updates {
        let source_entry = UpdateSourceEntry {
            source: update.entry.source.clone(),
            source_url: Some(update.entry.source_url.clone()),
            source_type: Some(update.entry.source_type.clone()),
            r#ref: update.entry.r#ref.clone(),
            skill_path: update.entry.skill_path.clone(),
            source_base_url: update.entry.source_base_url.clone(),
        };
        match build_update_install_source(&source_entry) {
            Some(install_url) => installable.push((update, install_url)),
            None => {
                counts.fail += 1;
                report_from_options(
                    options,
                    &update.name,
                    "failed",
                    Some("Lock file is missing sourceUrl for this generic Git source"),
                );
                println!(
                    "  {DIM}✗ Cannot update {}: lock file is missing sourceUrl for this generic Git source{RESET}",
                    sanitize_metadata(&update.name)
                );
            }
        }
    }

    let mut requests: Vec<SourceRequest> = Vec::with_capacity(installable.len());
    for (update, install_url) in &installable {
        let parsed = parse_update_source(install_url, &update.entry.source_type)?;
        let local_entry = LockEntry::Global(update.entry.clone()).to_local_source_entry();
        let locked_subpath = locked_subpath_for_update(&local_entry);
        let parsed = if let Some(subpath) = locked_subpath {
            ParsedSource {
                subpath: Some(subpath),
                ..parsed
            }
        } else {
            parsed
        };
        requests.push(SourceRequest {
            skills: vec![
                source_name_of(&update.name, update.entry.skill_name.as_deref()).to_string(),
            ],
            full_depth: should_use_full_depth_for_update(&local_entry),
            parsed,
            ..Default::default()
        });
    }
    let fetched = pipeline::fetch_sources(&requests);

    // Check every update against the security audits before installing any.
    let mut audit_sources: Vec<(ParsedSource, Vec<Skill>)> = Vec::new();
    let mut to_install: Vec<Vec<Skill>> = Vec::new();
    for (index, (update, _)) in installable.iter().enumerate() {
        let skills = match &fetched[index].resolved {
            Some(resolved) => filter_skills(
                &resolved.skills,
                &[source_name_of(&update.name, update.entry.skill_name.as_deref()).to_string()],
            )
            .iter()
            .map(|skill| as_locked_skill(skill, &update.name, update.entry.skill_name.as_deref()))
            .collect::<Vec<Skill>>(),
            None => Vec::new(),
        };
        audit_sources.push((fetched[index].parsed.clone(), skills.clone()));
        to_install.push(skills);
    }
    let flagged = audit_skills(&audit_sources, options)?;

    let mut index = 0;
    let loop_result: Result<()> = (|| {
        while index < installable.len() {
            let (update, _) = &installable[index];
            let source = &fetched[index];
            if approve_flagged(&to_install[index], &flagged, options)? {
                let placement = resolver.resolve(
                    Some(&update.name),
                    None,
                    install_mode_of_str(update.entry.install_mode.as_deref()),
                );
                let outcome = install_fetched_skill(
                    source,
                    &update.name,
                    update.entry.skill_name.as_deref(),
                    &placement,
                )?;
                if !outcome.installed.is_empty() {
                    let mut updated = update.entry.clone();
                    updated.skill_folder_hash = update.skill_folder_hash.clone();
                    updated.commit = source
                        .resolved
                        .as_ref()
                        .and_then(|resolved| resolved.commit.clone());
                    add_skill_to_lock(&update.name, &updated)?;
                }
                report_install(
                    counts,
                    &update.name,
                    &InstallOutcome {
                        ok: !outcome.installed.is_empty(),
                        failed: outcome.failed.clone(),
                        error: outcome.error.clone(),
                    },
                );
            }
            pipeline::release_source(source);
            index += 1;
        }
        Ok(())
    })();
    if loop_result.is_err() {
        for source in &fetched[index..] {
            pipeline::release_source(source);
        }
    }
    loop_result
}

/**
 * Fast path: when not discovering new skills, check remote HEAD via `git ls-remote`
 * for project groups whose locked skills all share a pinned 40-char commit and exist
 * on disk. If the remote tip still matches that commit, skip cloning completely.
 */
pub(super) fn find_unchanged_project_groups(
    groups: &[GitGroup],
    current_locks: &HashMap<String, LockEntry>,
    on_disk: &HashSet<String>,
    cwd: &Path,
) -> HashSet<usize> {
    let indexed: Vec<usize> = (0..groups.len()).collect();
    let results = map_concurrent(&indexed, http_concurrency(), |index| {
        let group = &groups[*index];
        let clone_source = group.clone_source.as_ref()?;
        let pinned_commit = group.items.first()?.1.commit()?;
        if !is_commit_sha_str(pinned_commit) {
            return None;
        }
        let normalized_pin = pinned_commit.to_lowercase();
        let all_locked_match_pin = group.all_locked_for_source.iter().all(|name| {
            current_locks
                .get(name)
                .and_then(|entry| entry.commit())
                .is_some_and(|c| c.to_lowercase() == normalized_pin)
        });
        if !all_locked_match_pin {
            return None;
        }
        let all_ready_on_disk = group.items.iter().all(|(name, entry)| {
            let ready = match entry {
                LockEntry::Project(local) => !local.computed_hash.is_empty(),
                LockEntry::Global(_) => false,
            };
            ready && on_disk.contains(name)
        });
        if !all_ready_on_disk {
            return None;
        }
        // Also verify installed copies still match their locked computedHash.
        let all_tracked = group.items.iter().all(|(name, entry)| match entry {
            LockEntry::Project(local) => get_locked_skill_state(name, local, Some(cwd))
                .map(|state| state == "tracked")
                .unwrap_or(false),
            LockEntry::Global(_) => false,
        });
        if !all_tracked {
            return None;
        }
        let remote_commit = get_remote_head_commit(clone_source, group.items[0].1.r#ref())
            .ok()
            .flatten()?;
        if remote_commit.to_lowercase() == normalized_pin {
            Some(*index)
        } else {
            None
        }
    });
    results.into_iter().flatten().collect()
}
