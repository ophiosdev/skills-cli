//! Updates skills installed from well-known sources.

use super::deletions::prompt_deletions;
use super::install::{install_fetched_skill, report_install, Counts, InstallOutcome, Reporter};
use super::lock_entries::{installed_directory_names, LockEntry};
use super::options::UpdateCheckOptions;
use super::placement::{
    current_cwd, has_own_canonical_skill, has_restore_conflict, install_mode_of_str,
    PlacementResolver,
};
use super::report::{
    print_checking_source, print_fetching, println, report_from_options, sanitize_json_source,
    source_failure_detail, warn_skill_skipped, OutdatedInfo,
};
use super::well_known_check::{
    check_well_known_inner, split_url_parts, ChangedWellKnownSkill, WellKnownCheckResult,
    WellKnownUpdateItem, WELLKNOWN_INDEX_NOT_FOUND_CODE,
};
use crate::agents::definitions::get_subagent_agents;
use crate::diagnostics::{format_error, Diagnostic, Result};
use crate::skills::pipeline::{self, source_name_of, SourceRequest};
use crate::skills::sanitize::sanitize_metadata;
use crate::sources::parser::{parse_source, ParseSourceOptions};
use crate::ui::color::{DIM, RESET, TEXT};
use crate::utils::concurrency::{http_concurrency, map_concurrent};
use crate::utils::paths::try_realpath_sync;
use std::collections::{HashMap, HashSet};

pub(super) fn collection_key(url: &str) -> String {
    match split_url_parts(url) {
        Some(parts) => {
            let path = parts.path.strip_suffix('/').unwrap_or(&parts.path);
            format!("{}{path}", parts.origin)
        }
        None => url.to_string(),
    }
}

pub(super) fn print_new_well_known_skills(base_url: &str, new_skills: &[String], is_global: bool) {
    if new_skills.is_empty() {
        return;
    }
    let names: Vec<String> = new_skills.iter().map(|n| sanitize_metadata(n)).collect();
    println!(
        "  {DIM}{} new skill(s) available from this source:{RESET} {}",
        new_skills.len(),
        names.join(", ")
    );
    println!(
        "    {DIM}To install: {TEXT}skills add {base_url} --skill {}{global_flag}{RESET}",
        names.join(" "),
        global_flag = if is_global { " -g" } else { "" }
    );
}

#[derive(Debug, Default)]
pub(super) struct WellKnownProcessOutcome {
    pub(super) changed: bool,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn process_well_known_updates(
    groups: &[(String, Vec<WellKnownUpdateItem>)],
    is_global: bool,
    options: &UpdateCheckOptions,
    locked_skills: &HashMap<String, LockEntry>,
    reporter: &mut Reporter,
    resolver: &mut PlacementResolver,
    counts: &mut Counts,
) -> Result<WellKnownProcessOutcome> {
    let mut outcome = WellKnownProcessOutcome::default();
    if groups.is_empty() {
        return Ok(outcome);
    }

    let mut locked_names: HashMap<String, HashSet<String>> = HashMap::new();
    let mut names_by_artifact_url: HashMap<String, HashSet<String>> = HashMap::new();
    for (name, entry) in locked_skills {
        if entry.source_type() != "well-known" {
            continue;
        }
        let source_name = source_name_of(name, entry.skill_name()).to_string();
        let collection_url: Option<String> = if is_global {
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
        if let Some(url) = collection_url {
            locked_names
                .entry(collection_key(&url))
                .or_default()
                .insert(source_name.clone());
        }
        if is_global && !entry.source_url_str().is_empty() {
            names_by_artifact_url
                .entry(entry.source_url_str())
                .or_default()
                .insert(source_name);
        }
    }

    let on_disk = installed_directory_names(is_global);
    let project_root = if is_global {
        None
    } else {
        try_realpath_sync(&current_cwd())
    };
    let is_installed = |item: &WellKnownUpdateItem| {
        if on_disk.contains(&item.name) {
            return true;
        }
        // Explicit subagent installs can outlive detection of the parent agent.
        let Some(root) = project_root.as_deref() else {
            return false;
        };
        get_subagent_agents().into_iter().any(|agent| {
            item.subagents.iter().any(|subagent| {
                let subagent = Some(subagent.as_str()).filter(|s| !s.is_empty());
                has_own_canonical_skill(&item.name, agent, subagent, root)
            })
        })
    };
    print_fetching(groups.len());
    let group_indexes: Vec<usize> = (0..groups.len()).collect();
    let results: Vec<Result<WellKnownCheckResult>> =
        map_concurrent(&group_indexes, http_concurrency(), |index| {
            let (base_url, items) = &groups[*index];
            let default_locked: HashSet<String> = items
                .iter()
                .map(|item| source_name_of(&item.name, item.skill_name.as_deref()).to_string())
                .collect();
            let locked = locked_names
                .get(&collection_key(base_url))
                .unwrap_or(&default_locked);
            check_well_known_inner(
                base_url,
                items,
                locked,
                &names_by_artifact_url,
                &is_installed,
            )
        });

    struct PendingWellKnown {
        base_url: String,
        changed_skills: Vec<ChangedWellKnownSkill>,
    }
    let mut pending: Vec<PendingWellKnown> = Vec::new();

    for (index, (base_url, items)) in groups.iter().enumerate() {
        // JSON progress on stderr must not show credentials in the source URL.
        let display_url = if options.json && sanitize_json_source(base_url).is_none() {
            collection_key(base_url)
        } else {
            base_url.clone()
        };
        print_checking_source(&display_url);
        let result = match &results[index] {
            Ok(result) => result,
            Err(error) => {
                counts.fail += items.len();
                let detail = source_failure_detail(options, base_url, &error.message);
                for item in items {
                    report_from_options(options, &item.name, "failed", Some(detail));
                }
                println!("  {DIM}✗ Failed to check skills from {display_url}{RESET}");
                if error.code != WELLKNOWN_INDEX_NOT_FOUND_CODE {
                    println!("    {}", format_error(error).replace('\n', "\n    "));
                }
                continue;
            }
        };
        if result.status == "current" {
            print_new_well_known_skills(&display_url, &result.new_skills, is_global);
            continue;
        }

        outcome.changed = true;
        prompt_deletions(
            &display_url,
            result.removed_skills.clone(),
            is_global,
            options,
            None,
            None,
        )?;
        print_new_well_known_skills(&display_url, &result.new_skills, is_global);
        if result.changed_skills.is_empty() {
            continue;
        }

        if reporter.active {
            for changed in &result.changed_skills {
                reporter.report(
                    &changed.item.name,
                    OutdatedInfo {
                        missing: changed.missing,
                        ..Default::default()
                    },
                );
            }
        } else {
            pending.push(PendingWellKnown {
                base_url: base_url.clone(),
                changed_skills: result.changed_skills.clone(),
            });
        }
    }

    let mut requests: Vec<SourceRequest> = Vec::with_capacity(pending.len());
    for pending_group in &pending {
        let parsed = parse_source(&pending_group.base_url, &ParseSourceOptions::default())?;
        requests.push(SourceRequest {
            skills: pending_group
                .changed_skills
                .iter()
                .map(|ChangedWellKnownSkill { item, .. }| {
                    source_name_of(&item.name, item.skill_name.as_deref()).to_string()
                })
                .collect(),
            parsed,
            ..Default::default()
        });
    }
    let fetched = pipeline::fetch_sources(&requests);

    for (index, pending_group) in pending.iter().enumerate() {
        let source = &fetched[index];
        // The pipeline's well-known lock recorders read the payload registry
        // the add flow populates; mirror that registration from the fetched
        // source's resolved skills.
        if let Some(resolved) = &source.resolved {
            pipeline::register_well_known_skills(&resolved.well_known_skills);
        }
        let mut pending_error: Option<Diagnostic> = None;
        // One install per skill: each may record different Eve subagents.
        for ChangedWellKnownSkill { item, missing } in &pending_group.changed_skills {
            let subagents: Option<&[String]> = if is_global || item.subagents.is_empty() {
                None
            } else {
                Some(&item.subagents)
            };
            let placement = resolver.resolve(
                Some(&item.name),
                subagents,
                install_mode_of_str(item.install_mode.as_deref()),
            );
            if *missing && has_restore_conflict(&item.name, &placement) {
                let detail = "Install directory is not empty or cannot be inspected";
                warn_skill_skipped(&item.name, detail);
                report_from_options(options, &item.name, "skipped", Some(detail));
                continue;
            }
            let install_result =
                install_fetched_skill(source, &item.name, item.skill_name.as_deref(), &placement);
            let outcome_fetched = match install_result {
                Ok(outcome) => outcome,
                Err(error) => {
                    pending_error = Some(error);
                    break;
                }
            };
            // A restricted update can refresh only a subset of the locked subagents.
            let mut outcome_fetched = outcome_fetched;
            if !is_global && !item.subagents.is_empty() {
                for installed in &mut outcome_fetched.installed {
                    installed.subagents = item.subagents.clone();
                }
            }
            let record_result = if is_global {
                pipeline::record_global_well_known_lock_ex(
                    &pending_group.base_url,
                    &outcome_fetched.installed,
                    item.install_mode.as_deref(),
                    None,
                )
            } else {
                pipeline::record_project_lock_ex(
                    source,
                    &outcome_fetched.installed,
                    None,
                    None,
                    item.install_mode.as_deref(),
                    None,
                )
            };
            if let Err(error) = record_result {
                pending_error = Some(error);
                break;
            }
            report_install(
                counts,
                &item.name,
                &InstallOutcome {
                    ok: !outcome_fetched.installed.is_empty(),
                    failed: outcome_fetched.failed.clone(),
                    error: outcome_fetched.error.clone(),
                },
            );
        }
        pipeline::release_source(source);
        if let Some(error) = pending_error {
            return Err(error);
        }
    }

    Ok(outcome)
}
