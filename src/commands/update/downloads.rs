//! Updates skills installed from direct downloads.

use super::install::{report_install, target_outcome, Counts, Reporter};
use super::lock_entries::{installed_skill_names, subagents_of, LockEntry};
use super::options::UpdateCheckOptions;
use super::placement::PlacementResolver;
use super::report::{
    log_text, print_checking_source, println, report_from_options, source_failure_detail,
    OutdatedInfo,
};
use crate::diagnostics::{Diagnostic, Result};
use crate::lock::global::add_skill_to_lock;
use crate::lock::local::add_skill_to_local_lock;
use crate::skills::pipeline::{self, as_locked_skill, source_name_of, SourceRequest};
use crate::skills::sanitize::sanitize_metadata;
use crate::types::{ParsedSource, Skill, SourceKind};
use crate::ui::color::{DIM, RESET};
use std::path::Path;

// ---------------------------------------------------------------------------
// Download updates
// ---------------------------------------------------------------------------

#[derive(Debug, Clone)]
pub(super) struct DownloadUpdateItem {
    pub(super) name: String,
    pub(super) entry: LockEntry,
    pub(super) hash: String,
}

#[derive(Debug, Default)]
pub(super) struct DownloadOutcomeCounts {
    pub(super) fail: usize,
    pub(super) up_to_date: usize,
}

pub(super) fn process_download_updates(
    items: Vec<DownloadUpdateItem>,
    is_global: bool,
    options: &UpdateCheckOptions,
    reporter: &mut Reporter,
    resolver: &mut PlacementResolver,
    counts: &mut Counts,
) -> Result<DownloadOutcomeCounts> {
    let mut outcome = DownloadOutcomeCounts::default();
    if items.is_empty() {
        return Ok(outcome);
    }

    let mut groups: Vec<(String, Vec<DownloadUpdateItem>)> = Vec::new();
    for item in items {
        let url = item.entry.source_url_str();
        match groups.iter_mut().find(|(u, _)| *u == url) {
            Some((_, members)) => members.push(item),
            None => groups.push((url, vec![item])),
        }
    }
    let requests: Vec<SourceRequest> = groups
        .iter()
        .map(|(url, group)| SourceRequest {
            parsed: ParsedSource {
                kind: SourceKind::Download,
                url: url.clone(),
                ..Default::default()
            },
            skills: group
                .iter()
                .map(|item| source_name_of(&item.name, item.entry.skill_name()).to_string())
                .collect(),
            full_depth: true,
            ..Default::default()
        })
        .collect();
    let fetched = pipeline::fetch_sources(&requests);
    let on_disk = installed_skill_names(is_global);

    for (index, (url, group)) in groups.into_iter().enumerate() {
        let source = &fetched[index];
        print_checking_source(&url);
        let Some(resolved) = source.resolved.clone() else {
            outcome.fail += group.len();
            let detail = source
                .error
                .as_deref()
                .map(|error| source_failure_detail(options, &url, error));
            for item in &group {
                report_from_options(options, &item.name, "failed", detail);
            }
            println!(
                "  {DIM}✗ Failed to check skills from {url}: {}{RESET}",
                source.error.as_deref().unwrap_or_default()
            );
            continue;
        };
        let root_dir = resolved.root_dir.clone().unwrap_or_default();
        let mut group_error: Option<Diagnostic> = None;
        'items: for item in &group {
            let wanted = source_name_of(&item.name, item.entry.skill_name());
            let named: Vec<&Skill> = resolved
                .skills
                .iter()
                .filter(|skill| skill.name == wanted)
                .collect();
            let entry_skill_path = item.entry.skill_path().unwrap_or_default();
            let skill = named
                .iter()
                .find(|candidate| {
                    pipeline::download_skill_path(
                        &root_dir,
                        Path::new(&candidate.path),
                        candidate.skill_md_file.as_deref().unwrap_or("SKILL.md"),
                    ) == entry_skill_path
                })
                .copied()
                .or_else(|| named.first().copied());
            let Some(skill) = skill else {
                outcome.fail += 1;
                report_from_options(
                    options,
                    &item.name,
                    "failed",
                    Some("No longer in this download"),
                );
                println!(
                    "  {DIM}✗ {} is no longer in this download{RESET}",
                    sanitize_metadata(&item.name)
                );
                continue;
            };
            let locked = as_locked_skill(skill, &item.name, item.entry.skill_name());
            let hash = pipeline::source_skill_hash(&locked, None);
            let changed = hash != item.hash;
            if !changed && on_disk.contains(&item.name) {
                outcome.up_to_date += 1;
                continue;
            }
            if reporter.active {
                reporter.report(
                    &item.name,
                    OutdatedInfo {
                        missing: !changed,
                        latest_hash: changed.then_some(hash),
                        ..Default::default()
                    },
                );
                continue;
            }
            log_text(&format!("Updating {}…", sanitize_metadata(&item.name)));
            let placement = resolver.resolve(
                Some(&item.name),
                subagents_of(&item.entry, is_global).as_deref(),
                item.entry.install_mode(),
            );
            let install_outcome = match pipeline::install_to_targets(
                &resolved,
                std::slice::from_ref(&locked),
                &placement,
            ) {
                Ok(results) => target_outcome(&results),
                Err(error) => {
                    group_error = Some(error);
                    break 'items;
                }
            };
            if install_outcome.ok {
                let skill_path = pipeline::download_skill_path(
                    &root_dir,
                    Path::new(&skill.path),
                    skill.skill_md_file.as_deref().unwrap_or("SKILL.md"),
                );
                let record_result = match &item.entry {
                    LockEntry::Global(entry) => {
                        let mut updated = entry.clone();
                        updated.skill_path = Some(skill_path);
                        updated.skill_folder_hash = hash.clone();
                        add_skill_to_lock(&item.name, &updated)
                    }
                    LockEntry::Project(entry) => {
                        let mut updated = entry.clone();
                        updated.skill_path = Some(skill_path);
                        updated.computed_hash = hash.clone();
                        add_skill_to_local_lock(&item.name, &updated, None)
                    }
                };
                if let Err(error) = record_result {
                    group_error = Some(error);
                    break 'items;
                }
            }
            report_install(counts, &item.name, &install_outcome);
        }
        pipeline::release_source(source);
        if let Some(error) = group_error {
            return Err(error);
        }
    }
    Ok(outcome)
}
