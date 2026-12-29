//! Runs one scope (global or project) of `update` or `check`.

use super::apply::{
    apply_global_updates, apply_project_clone, find_unchanged_project_groups, GlobalUpdate,
};
use super::checkout::{
    discover_clone_skills, fetch_global_source, has_content_hash, is_root_tree_lock,
    read_locked_skills, SourceCheckout,
};
use super::deletions::{check_and_prompt_for_deletions, print_legacy_project_skills};
use super::downloads::{process_download_updates, DownloadUpdateItem};
use super::install::{Counts, Reporter};
use super::lock_entries::{
    get_project_skills_for_update, installed_skill_names, read_scope_lock, subagents_of,
    tracked_git_source_key, LockEntry,
};
use super::new_skills::{
    clone_skill_locations, dirname_str, find_new_github_tree_skills, handle_new_git_skills,
    print_new_git_skills_tip, CloneContext,
};
use super::options::{matches_skill_filter, with_locked_skill_names, UpdateCheckOptions};
use super::placement::{current_cwd, install_mode_of_str, is_commit_sha_str, PlacementResolver};
use super::report::{
    get_skip_reason, log_dim, log_text, print_checking_source, print_fetching,
    print_skipped_skills, println, report_from_options, sanitize_json_source,
    source_failure_detail, OutdatedInfo, SkippedSkill,
};
use super::well_known::process_well_known_updates;
use super::well_known_check::WellKnownUpdateItem;
use crate::agents::definitions::{get_agent, get_agent_ids, is_universal_agent};
use crate::agents::installer::should_skip_project_agent_dir;
use crate::commands::update::plugin_groups::{
    current_plugin_name, read_clone_plugin_groups, PluginGroups,
};
use crate::diagnostics::{format_error, with_warnings, Result};
use crate::lock::global::{add_skill_to_lock, get_skill_lock_path, SkillLockEntry};
use crate::lock::local::{compute_skill_folder_hash, get_local_lock_path, LocalSkillLockEntry};
use crate::security::commit_policy::{check_commit_policy, commit_policy, is_commit_policy_error};
use crate::skills::pipeline::is_git_source_type;
use crate::skills::relocation::{normalize_skill_path, resolve_tree_skill_path};
use crate::sources::blob::get_skill_folder_hash_from_tree;
use crate::sources::git::{
    cleanup_temp_dir, clone_repo, fetch_submodules, get_git_tree_hash, get_head_commit,
    CloneOptions,
};
use crate::sources::update_source::{build_local_clone_source, matches_update_source};
use crate::types::{agents_cfg, AgentsCfg};
use crate::ui::color::{CLEAR_LINE, DIM, RESET, TEXT};
use crate::utils::concurrency::{
    fetch_concurrency, group_values_preserving, http_concurrency, map_concurrent,
};
use std::collections::{HashMap, HashSet};
use std::io::Write;
use std::path::Path;

pub(super) struct GitGroup {
    pub(super) items: Vec<(String, LockEntry)>,
    pub(super) all_locked_for_source: Vec<String>,
    pub(super) clone_source: Option<String>,
    pub(super) use_tree_api: bool,
    pub(super) has_content_locks: bool,
}

pub(super) struct ScopeResult {
    pub(super) success: usize,
    pub(super) fail: usize,
    pub(super) count: usize,
}

/// Lock-file key order (upstream `Object.entries` order); the HashMap lock
/// readers lose it, and group/report order follows it in upstream.
pub(super) fn lock_key_order(is_global: bool) -> Vec<String> {
    let path = if is_global {
        get_skill_lock_path()
    } else {
        get_local_lock_path(None)
    };
    let Ok(content) = std::fs::read_to_string(&path) else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_str::<serde_json::Value>(&content) else {
        return Vec::new();
    };
    value
        .get("skills")
        .and_then(|v| v.as_object())
        .map(|obj| obj.keys().cloned().collect())
        .unwrap_or_default()
}

pub(super) fn load_update_agents_config(cwd: &Path, no_config: bool) -> Option<AgentsCfg> {
    if no_config {
        return None;
    }
    let loaded = with_warnings(|| {
        crate::config::loader::load_config_layers(
            &crate::config::loader::InternalLoadConfigOptions {
                cwd: Some(cwd.to_path_buf()),
                ..Default::default()
            },
        )
    });
    loaded.ok().map(|l| agents_cfg(&l.config))
}

#[allow(clippy::too_many_arguments)]
pub(super) fn compare_global_skill(
    global_updates: &mut Vec<GlobalUpdate>,
    name: &str,
    entry: &SkillLockEntry,
    skill_path: &str,
    latest_hash: Option<&str>,
    plugin_groups: Option<&PluginGroups>,
    on_disk: &HashSet<String>,
    report_outdated: bool,
) -> Result<()> {
    let path_changed = entry.skill_path.as_deref() != Some(skill_path);
    let relocated = path_changed
        && (entry.source_type != "github"
            || skill_path.to_lowercase()
                != normalize_skill_path(entry.skill_path.as_deref().unwrap_or("")).to_lowercase());
    let mut resolved = entry.clone();
    if path_changed {
        resolved.skill_path = Some(skill_path.to_string());
    }
    resolved.plugin_name = current_plugin_name(plugin_groups, name, entry, skill_path);
    let plugin_changed = resolved.plugin_name != entry.plugin_name;
    if !relocated && latest_hash.is_none() {
        return Ok(());
    }
    let changed = relocated || latest_hash != Some(entry.skill_folder_hash.as_str());
    if changed || !on_disk.contains(name) {
        global_updates.push(GlobalUpdate {
            name: name.to_string(),
            entry: resolved,
            skill_folder_hash: latest_hash.unwrap_or_default().to_string(),
            missing: !changed,
        });
    } else if (path_changed || plugin_changed) && !report_outdated {
        add_skill_to_lock(name, &resolved)?;
    }
    Ok(())
}

pub(super) fn select_scope_skills(
    is_global: bool,
    all_locked: &HashMap<String, LockEntry>,
    options: &UpdateCheckOptions,
) -> Vec<(String, LockEntry)> {
    let selected: Vec<(String, LockEntry)> = if is_global {
        all_locked
            .iter()
            .filter(|(name, entry)| {
                matches_skill_filter(name, Some(&options.skills))
                    && matches_update_source(
                        &entry.to_update_source_entry(),
                        options.source.as_deref(),
                    )
            })
            .map(|(name, entry)| (name.clone(), entry.clone()))
            .collect()
    } else {
        let project_locks: HashMap<String, LocalSkillLockEntry> = all_locked
            .iter()
            .filter_map(|(name, entry)| match entry {
                LockEntry::Project(local) => Some((name.clone(), local.clone())),
                LockEntry::Global(_) => None,
            })
            .collect();
        get_project_skills_for_update(&project_locks, options)
            .into_iter()
            .map(|(name, _, entry)| (name, LockEntry::Project(entry)))
            .collect()
    };
    let mut selected = selected;
    {
        let order = lock_key_order(is_global);
        if !order.is_empty() {
            let rank = |name: &str| order.iter().position(|k| k == name).unwrap_or(usize::MAX);
            selected.sort_by_key(|(name, _)| rank(name));
        }
    }
    selected
}

pub(super) fn update_scope_skills(
    is_global: bool,
    options: &UpdateCheckOptions,
    reporter: &mut Reporter,
) -> Result<ScopeResult> {
    if !crate::ui::prompts::is_in_clack_flow() {
        return crate::ui::prompts::with_clack_warnings(|| {
            update_scope_skills(is_global, options, reporter)
        });
    }
    let all_locked = read_scope_lock(is_global)?;
    let options = &with_locked_skill_names(options, all_locked.keys());
    let mut counts = Counts {
        json_reporter: options.report_result.clone(),
        ..Default::default()
    };
    let agents_config = load_update_agents_config(&current_cwd(), options.no_config);
    let mut resolver = PlacementResolver::new(is_global, agents_config);

    let selected = select_scope_skills(is_global, &all_locked, options);

    if if is_global {
        all_locked.is_empty()
    } else {
        selected.is_empty()
    } {
        if options.skills.is_empty() && options.source.is_none() {
            log_dim(if is_global {
                "No global skills tracked in lock file."
            } else {
                "No project skills to update."
            });
            let prefix = if is_global { "" } else { "project " };
            let flag = if is_global { " -g" } else { "" };
            println!(
                "{DIM}Install {prefix}skills with{RESET} {TEXT}skills add <package>{flag}{RESET}"
            );
        }
        return Ok(ScopeResult {
            success: 0,
            fail: 0,
            count: 0,
        });
    }

    let mut well_known_groups: Vec<(String, Vec<WellKnownUpdateItem>)> = Vec::new();
    let mut download_items: Vec<DownloadUpdateItem> = Vec::new();
    let mut git_items: Vec<(String, LockEntry)> = Vec::new();
    let mut skipped: Vec<SkippedSkill> = Vec::new();
    let mut legacy: Vec<(String, LocalSkillLockEntry)> = Vec::new();

    for (name, entry) in &selected {
        let well_known_url: Option<String> = if is_global {
            entry
                .source_base_url()
                .filter(|s| !s.is_empty())
                .map(str::to_string)
        } else {
            let url = entry.source_url_str();
            if url.is_empty() {
                None
            } else {
                Some(url)
            }
        };
        let hash = entry.scope_hash();
        if entry.source_type() == "well-known"
            && well_known_url.is_some()
            && entry.well_known_digest().is_some()
        {
            let url = well_known_url
                .clone()
                .expect("well-known URL checked above");
            let item = WellKnownUpdateItem {
                name: name.clone(),
                skill_name: entry.skill_name().map(str::to_string),
                digest: entry.well_known_digest().unwrap_or_default().to_string(),
                subagents: subagents_of(entry, is_global).unwrap_or_default(),
                install_mode: install_mode_of_str(entry.install_mode_str())
                    .map(|_| "copy".to_string()),
            };
            match well_known_groups.iter_mut().find(|(u, _)| *u == url) {
                Some((_, members)) => members.push(item),
                None => well_known_groups.push((url, vec![item])),
            }
        } else if entry.source_type() == "download" && !entry.source_url_str().is_empty() {
            download_items.push(DownloadUpdateItem {
                name: name.clone(),
                entry: entry.clone(),
                hash,
            });
        } else if is_global
            && (entry.skill_path().is_none_or(|s| s.is_empty())
                || (hash.is_empty() && !is_git_source_type(entry.source_type())))
        {
            // A missing hash marks an entry migrated from an older lock. Git sources
            // can still be checked from their skill path, and the reinstall fills the
            // hash in. Other source types have no way to recover it.
            if let LockEntry::Global(global_entry) = entry {
                let reason = get_skip_reason(global_entry).unwrap_or_default();
                report_from_options(options, name, "skipped", Some(&reason));
                skipped.push(SkippedSkill {
                    name: name.clone(),
                    reason,
                    source_url: global_entry.source_url.clone(),
                    source_type: global_entry.source_type.clone(),
                    r#ref: global_entry.r#ref.clone(),
                    skill_name: global_entry.skill_name.clone(),
                    install_mode: global_entry.install_mode.clone(),
                });
            }
        } else if !is_global && entry.source_type() == "local" {
            // A local path has no upstream to check.
            if let LockEntry::Project(local) = entry {
                let reason = "Local path".to_string();
                report_from_options(options, name, "skipped", Some(&reason));
                skipped.push(SkippedSkill {
                    name: name.clone(),
                    reason,
                    source_url: local
                        .source_url
                        .clone()
                        .unwrap_or_else(|| local.source.clone()),
                    source_type: local.source_type.clone(),
                    r#ref: local.r#ref.clone(),
                    skill_name: local.skill_name.clone(),
                    install_mode: local.install_mode.clone(),
                });
            }
        } else if !is_global && entry.skill_path().is_none_or(|s| s.is_empty()) {
            if let LockEntry::Project(local) = entry {
                report_from_options(
                    options,
                    name,
                    "skipped",
                    Some("Installed before skillPath tracking"),
                );
                legacy.push((name.clone(), local.clone()));
            }
        } else {
            git_items.push((name.clone(), entry.clone()));
        }
    }

    let well_known_count: usize = well_known_groups.iter().map(|(_, items)| items.len()).sum();
    let cwd = current_cwd();

    if !is_global {
        if git_items.is_empty() && well_known_count == 0 && download_items.is_empty() {
            log_dim("No project skills can be updated in place.");
            print_legacy_project_skills(&legacy);
            print_skipped_skills(&skipped, is_global);
            return Ok(ScopeResult {
                success: counts.success,
                fail: counts.fail,
                count: selected.len(),
            });
        }
        let mut target_parts: Vec<String> = get_agent_ids()
            .into_iter()
            .filter(|agent| {
                !is_universal_agent(*agent)
                    && !should_skip_project_agent_dir(*agent, false, &cwd, false)
            })
            .filter_map(|agent| get_agent(agent).map(|c| c.display_name))
            .collect();
        if cwd.join(".agents").exists() {
            target_parts.insert(0, "Universal".to_string());
        }
        if !target_parts.is_empty() {
            log_text(&format!("Updating for: {}", target_parts.join(", ")));
        }
        log_text(&format!(
            "Checking {} skill(s)…",
            git_items.len() + well_known_count + download_items.len()
        ));
        println!();
    }

    let fail_before = counts.fail;
    let well_known_result = process_well_known_updates(
        &well_known_groups,
        is_global,
        options,
        &all_locked,
        reporter,
        &mut resolver,
        &mut counts,
    )?;
    let wk_fail_delta = counts.fail - fail_before;
    let download_result = process_download_updates(
        download_items.clone(),
        is_global,
        options,
        reporter,
        &mut resolver,
        &mut counts,
    )?;
    // Well-known and download installs report into `counts` directly; only
    // pre-install download failures (no resolved source / skill gone) remain.
    counts.fail += download_result.fail;

    let current_locks = if is_global {
        all_locked.clone()
    } else {
        read_scope_lock(false)?
    };
    let on_disk = if git_items.is_empty() {
        HashSet::new()
    } else {
        installed_skill_names(is_global)
    };

    // Key by source AND ref: two skills from the same repo pinned to different
    // refs must each be checked against their own ref's tree.
    let source_key_of = |entry: &LockEntry| -> String {
        if options.discover {
            tracked_git_source_key(entry)
        } else if is_global {
            format!("{}\n{}", entry.source(), entry.r#ref().unwrap_or(""))
        } else {
            format!(
                "{}\n{}",
                entry.source_url_or_source(),
                entry.r#ref().unwrap_or("")
            )
        }
    };

    // Read-only checks still report updates.
    let policy = commit_policy().filter(|_| !reporter.active);
    let git_groups = group_values_preserving(git_items.clone(), &|item| source_key_of(&item.1));
    let groups: Vec<GitGroup> = git_groups
        .into_iter()
        .map(|items| {
            let first_key = source_key_of(&items[0].1);
            let source_locks: Vec<(&String, &LockEntry)> = current_locks
                .iter()
                .filter(|(_, entry)| source_key_of(entry) == first_key)
                .collect();
            let all_locked_for_source: Vec<String> = source_locks
                .iter()
                .map(|(name, _)| name.to_string())
                .collect();
            let clone_source = if is_global {
                None
            } else {
                build_local_clone_source(&items[0].1.to_local_source_entry())
            };
            let check_github =
                is_global && !options.discover && items[0].1.source_type() == "github";
            // GitHub adds without a tree store SHA-256 content hashes, which
            // need the shared clone.
            let use_tree_api = check_github
                && policy.is_none()
                && !items.iter().any(|(_, entry)| has_content_hash(entry));
            // Content-hashed locks can point at internal or symlinked skills
            // skipped by default discovery.
            let has_content_locks = check_github
                && source_locks
                    .iter()
                    .any(|(_, entry)| has_content_hash(entry));
            GitGroup {
                items,
                all_locked_for_source,
                clone_source,
                use_tree_api,
                has_content_locks,
            }
        })
        .collect();

    let unchanged_project_groups: HashSet<usize> = if !is_global && !options.discover {
        find_unchanged_project_groups(&groups, &current_locks, &on_disk, &cwd)
    } else {
        HashSet::new()
    };

    let fetch_count = if is_global {
        groups.len()
    } else {
        groups
            .iter()
            .enumerate()
            .filter(|(index, group)| {
                group.clone_source.is_some() && !unchanged_project_groups.contains(index)
            })
            .count()
    };
    print_fetching(fetch_count);

    let group_indexes: Vec<usize> = (0..groups.len()).collect();
    let checkout_limit = if groups.iter().all(|group| group.use_tree_api) {
        http_concurrency()
    } else {
        fetch_concurrency()
    };
    let checkouts: Vec<SourceCheckout> = map_concurrent(&group_indexes, checkout_limit, |index| {
        let group = &groups[*index];
        let first_entry = &group.items[0].1;
        if is_global {
            let selected: Vec<SkillLockEntry> = group
                .items
                .iter()
                .filter_map(|(_, entry)| match entry {
                    LockEntry::Global(global) => Some(global.clone()),
                    LockEntry::Project(_) => None,
                })
                .collect();
            let locked_paths: Vec<Option<String>> = group
                .all_locked_for_source
                .iter()
                .map(|name| {
                    current_locks
                        .get(name)
                        .and_then(|e| e.skill_path().map(str::to_string))
                })
                .collect();
            return fetch_global_source(
                &selected,
                &locked_paths,
                group.use_tree_api,
                !reporter.active,
            );
        }
        if unchanged_project_groups.contains(index) {
            return SourceCheckout::Unchanged;
        }
        let Some(clone_source) = group.clone_source.clone() else {
            return SourceCheckout::Error {
                reason: "missing-source-url",
            };
        };
        match clone_repo(&clone_source, first_entry.r#ref(), &CloneOptions::default()) {
            Ok(temp_dir) => {
                fetch_submodules(&temp_dir, None, true);
                SourceCheckout::Clone {
                    temp_dir,
                    note: None,
                    clone_source: Some(clone_source),
                }
            }
            Err(_) => SourceCheckout::Error {
                reason: "fetch-failed",
            },
        }
    });

    let mut global_updates: Vec<GlobalUpdate> = Vec::new();
    let mut up_to_date_count = download_result.up_to_date;
    let mut printed_source_notice = false;

    for (index, group) in groups.iter().enumerate() {
        let checkout = &checkouts[index];
        if matches!(checkout, SourceCheckout::Unchanged) {
            up_to_date_count += group.items.len();
            continue;
        }

        let first_entry = &group.items[0].1;
        let label = if is_global {
            first_entry.source().to_string()
        } else {
            first_entry.source_url_or_source()
        };
        let source = if options.json && sanitize_json_source(&label).is_none() {
            "[redacted]".to_string()
        } else {
            label.clone()
        };
        let fail_reason = source_failure_detail(
            options,
            &label,
            &format!("Failed to check skills from {source}"),
        )
        .to_string();
        if is_global {
            print_checking_source(&source);
        }

        if let SourceCheckout::Error { reason } = checkout {
            let report_reason = if *reason == "missing-source-url" {
                "Lock file is missing sourceUrl for this generic Git source".to_string()
            } else {
                fail_reason.clone()
            };
            for (item_name, _) in &group.items {
                report_from_options(options, item_name, "failed", Some(&report_reason));
            }
            if is_global {
                counts.fail += group.items.len();
                println!("  {DIM}✗ Failed to check skills from {source}{RESET}");
            } else {
                counts.fail += group.items.len();
                let message = if *reason == "missing-source-url" {
                    format!("✗ Cannot update {source}: skills-lock.json is missing sourceUrl for this generic Git source")
                } else {
                    format!("✗ Failed to check for deleted skills from {source}")
                };
                log_dim(&message);
            }
            continue;
        }

        if let SourceCheckout::Tree {
            tree,
            tree_paths,
            root_tree_hash,
            plugin_groups,
        } = checkout
        {
            for (name, entry) in &group.items {
                let LockEntry::Global(global_entry) = entry else {
                    continue;
                };
                let entry_path = global_entry.skill_path.clone().unwrap_or_default();
                let resolved_path = resolve_tree_skill_path(tree_paths, &entry_path)
                    .unwrap_or_else(|| entry_path.clone());
                let latest_hash = if is_root_tree_lock(global_entry)
                    && (global_entry.commit.as_deref() == Some(tree.sha.as_str())
                        || root_tree_hash
                            .as_ref()
                            .and_then(|h| h.as_deref())
                            .is_some_and(|h| h == global_entry.skill_folder_hash.as_str()))
                {
                    Some(global_entry.skill_folder_hash.clone())
                } else {
                    get_skill_folder_hash_from_tree(tree, &resolved_path)
                };
                compare_global_skill(
                    &mut global_updates,
                    name,
                    global_entry,
                    &resolved_path,
                    latest_hash.as_deref(),
                    plugin_groups.as_deref(),
                    &on_disk,
                    reporter.active,
                )?;
            }
            if !options.discover {
                if let LockEntry::Global(global_entry) = first_entry {
                    let new_skills =
                        find_new_github_tree_skills(tree, global_entry, &current_locks, &on_disk);
                    print_new_git_skills_tip(&source, &new_skills, true);
                }
            }
            continue;
        }

        let SourceCheckout::Clone {
            temp_dir,
            note,
            clone_source,
        } = checkout
        else {
            continue;
        };
        if let Some(note) = note {
            println!("  {DIM}{note}{RESET}");
        }

        let mut checked = false;
        let clone_result: Result<()> = {
            let mut run = |counts: &mut Counts,
                           up_to_date_count: &mut usize,
                           printed_source_notice: &mut bool,
                           global_updates: &mut Vec<GlobalUpdate>|
             -> Result<()> {
                if let Some(policy) = &policy {
                    let url = clone_source.clone().unwrap_or_else(|| match first_entry {
                        LockEntry::Global(entry) if entry.source_url.is_empty() => {
                            entry.source.clone()
                        }
                        LockEntry::Global(entry) => entry.source_url.clone(),
                        LockEntry::Project(_) => first_entry.source_url_or_source(),
                    });
                    check_commit_policy(temp_dir, &url, policy)?;
                }
                // Every lock entry for the source must be readable at its locked path.
                let locked = if !is_global && !options.discover {
                    read_locked_skills(temp_dir, &current_locks, &group.all_locked_for_source)?
                } else {
                    None
                };
                let (discovered, discovered_locations) = match locked {
                    Some(skills) => {
                        let locations = clone_skill_locations(temp_dir, &skills);
                        (skills, locations)
                    }
                    None => {
                        let locked_paths: Vec<Option<String>> = group
                            .all_locked_for_source
                            .iter()
                            .map(|name| {
                                current_locks
                                    .get(name)
                                    .and_then(|e| e.skill_path().map(str::to_string))
                            })
                            .collect();
                        discover_clone_skills(temp_dir, &locked_paths, group.has_content_locks)?
                    }
                };

                let resolution = check_and_prompt_for_deletions(
                    &source,
                    &group.all_locked_for_source,
                    &current_locks,
                    is_global,
                    options,
                    &discovered_locations,
                    if is_global {
                        None
                    } else {
                        Some(temp_dir.as_path())
                    },
                )?;
                // SAFETY of checked flag: set after the deletion check succeeds.
                checked = true;
                if !is_global
                    && (!resolution.deleted_skills.is_empty()
                        || !resolution.ambiguous_skills.is_empty())
                {
                    *printed_source_notice = true;
                }

                let commit = if !is_global || options.discover {
                    get_head_commit(temp_dir)?.filter(|c| !c.is_empty())
                } else {
                    None
                };
                let clone_context = CloneContext {
                    temp_dir: temp_dir.clone(),
                    first_entry: first_entry.clone(),
                    source: source.clone(),
                    discovered: discovered.clone(),
                    locations: discovered_locations.clone(),
                    resolution: resolution.clone(),
                    clone_source: clone_source.clone(),
                    commit: commit.clone(),
                };
                if handle_new_git_skills(
                    is_global,
                    options,
                    counts,
                    &on_disk,
                    &current_locks,
                    &mut resolver,
                    &clone_context,
                )? {
                    *printed_source_notice = true;
                }

                if !is_global {
                    let project_items: Vec<(String, LocalSkillLockEntry)> = group
                        .items
                        .iter()
                        .filter_map(|(name, entry)| match entry {
                            LockEntry::Project(local) => Some((name.clone(), local.clone())),
                            LockEntry::Global(_) => None,
                        })
                        .collect();
                    *up_to_date_count += apply_project_clone(
                        options,
                        counts,
                        &on_disk,
                        reporter,
                        &mut resolver,
                        &clone_context,
                        &project_items,
                    )?;
                    return Ok(());
                }

                let deleted_set: HashSet<&str> = resolution
                    .deleted_skills
                    .iter()
                    .map(|s| s.as_str())
                    .collect();
                let is_github_source = first_entry.source_type() == "github";
                let plugin_groups = if reporter.active {
                    None
                } else {
                    read_clone_plugin_groups(temp_dir, &discovered)
                };
                for (name, entry) in &group.items {
                    if deleted_set.contains(name.as_str()) {
                        continue;
                    }
                    let LockEntry::Global(global_entry) = entry else {
                        continue;
                    };
                    let Some(skill_path) = resolution.resolved_paths.get(name) else {
                        continue;
                    };
                    let uses_git_tree_hash = is_github_source
                        && (global_entry.skill_folder_hash.is_empty()
                            || is_commit_sha_str(&global_entry.skill_folder_hash));
                    let mut latest_hash: Option<String> = if uses_git_tree_hash {
                        get_git_tree_hash(temp_dir, skill_path)?
                    } else {
                        let folder = temp_dir.join(dirname_str(skill_path));
                        Some(compute_skill_folder_hash(&folder)?)
                    };
                    // Preserve a matching root tree lock, otherwise use the
                    // same commit SHA as Trees.
                    if uses_git_tree_hash
                        && skill_path.to_lowercase() == "skill.md"
                        && latest_hash.as_deref() != Some(global_entry.skill_folder_hash.as_str())
                    {
                        latest_hash = get_head_commit(temp_dir).ok().flatten().or(latest_hash);
                    }
                    compare_global_skill(
                        global_updates,
                        name,
                        global_entry,
                        skill_path,
                        latest_hash.as_deref(),
                        plugin_groups.as_ref(),
                        &on_disk,
                        reporter.active,
                    )?;
                }
                Ok(())
            };
            run(
                &mut counts,
                &mut up_to_date_count,
                &mut printed_source_notice,
                &mut global_updates,
            )
        };
        let _ = cleanup_temp_dir(temp_dir);
        if let Err(error) = &clone_result {
            if is_commit_policy_error(error) {
                let reason = format_error(error);
                for (item_name, _) in &group.items {
                    report_from_options(options, item_name, "failed", Some(&reason));
                }
                log_dim(&format!("✗ {source}: {reason}"));
                counts.fail += group.items.len();
                continue;
            }
            if error.code == "SKILLS_AUDIT_BLOCKED" {
                return Err(error.clone());
            }
        }
        if clone_result.is_err() {
            if is_global || !checked {
                for (item_name, _) in &group.items {
                    report_from_options(options, item_name, "failed", Some(&fail_reason));
                }
            }
            if is_global {
                counts.fail += group.items.len();
                println!("  {DIM}✗ Failed to check skills from {source}{RESET}");
            } else {
                log_dim(&format!(
                    "✗ Failed to check for deleted skills from {source}"
                ));
                if !checked {
                    counts.fail += group.items.len();
                }
            }
        }
    }

    if !is_global {
        if !reporter.active && !counts.updated_names.is_empty() {
            let names: Vec<String> = counts.updated_names.iter().cloned().collect();
            crate::agents::migration::cleanup_legacy_skill_dirs(
                &names,
                false,
                Some(&current_cwd()),
            )?;
        }
        if up_to_date_count > 0 {
            if printed_source_notice {
                println!();
            }
            let all_up_to_date = up_to_date_count == git_items.len() + download_items.len()
                && skipped.is_empty()
                && !well_known_result.changed
                && wk_fail_delta == 0;
            if all_up_to_date {
                log_text("✓ All project skills are up to date");
            } else {
                log_dim(&format!(
                    "{up_to_date_count} project skill(s) already up to date"
                ));
            }
        }
        print_legacy_project_skills(&legacy);
        print_skipped_skills(&skipped, is_global);
        return Ok(ScopeResult {
            success: counts.success,
            fail: counts.fail,
            count: selected.len(),
        });
    }

    if !git_items.is_empty() {
        print!("{CLEAR_LINE}");
        let _ = std::io::stdout().flush();
    }

    // Remote sources other than git: well-known indexes and direct downloads.
    let other_count = well_known_count + download_items.len();
    let other_changed =
        well_known_result.changed || download_result.up_to_date < download_items.len();
    let checked_count = git_items.len() + skipped.len() + other_count;

    if checked_count == 0 {
        if options.skills.is_empty() && options.source.is_none() {
            log_dim("No global skills to check.");
        }
        return Ok(ScopeResult {
            success: counts.success,
            fail: counts.fail,
            count: 0,
        });
    }

    if global_updates.is_empty() {
        if !other_changed && skipped.is_empty() && counts.fail == 0 {
            log_text("✓ All global skills are up to date");
        }
    } else if reporter.active {
        for update in &global_updates {
            let latest = Some(update.skill_folder_hash.clone())
                .filter(|hash| !update.missing && !hash.is_empty());
            reporter.report(
                &update.name,
                OutdatedInfo {
                    missing: update.missing,
                    latest_hash: latest,
                    ..Default::default()
                },
            );
        }
    } else {
        apply_global_updates(options, &mut counts, &mut resolver, global_updates)?;
    }

    if !reporter.active && !counts.updated_names.is_empty() {
        let names: Vec<String> = counts.updated_names.iter().cloned().collect();
        crate::agents::migration::cleanup_legacy_skill_dirs(&names, true, Some(&current_cwd()))?;
    }

    print_skipped_skills(&skipped, is_global);
    Ok(ScopeResult {
        success: counts.success,
        fail: counts.fail,
        count: checked_count,
    })
}
