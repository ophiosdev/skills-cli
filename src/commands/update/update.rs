//! Entry points of `skills update` and `skills check`.

use super::install::Reporter;
use super::lock_entries::{local_entry_to_update_source, read_scope_lock, LockEntry};
use super::options::with_locked_skill_names;
pub use super::options::{
    has_project_skills, matches_skill_filter, parse_update_options, resolve_update_scope,
    UpdateCheckOptions, UpdateScope,
};
use super::placement::current_cwd;
pub use super::report::{
    get_install_source, get_skip_reason, print_skipped_skills, ReportCollector, ReportedSkill,
    SkippedSkill,
};
use super::report::{log_dim, log_text, println, sanitize_json_source, JsonOutputGuard};
use super::scope::{lock_key_order, select_scope_skills, update_scope_skills};
pub use super::well_known_check::{
    check_well_known_for_updates, ChangedWellKnownSkill, WellKnownCheckResult, WellKnownUpdateItem,
};
use crate::agents::installer::{list_installed_skills, ListInstalledOptions};
use crate::diagnostics::{format_error, Result};
use crate::lock::local::{get_installed_skill_dir, read_local_lock, LocalSkillLockEntry};
use crate::skills::pipeline::locked_skill_state_in_dir;
use crate::skills::sanitize::{sanitize_metadata, sanitize_name};
use crate::sources::update_source::matches_update_source;
use crate::ui::color::{BOLD, DIM, RESET, TEXT};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;

pub fn update_global_skills(options: &UpdateCheckOptions) -> Result<i32> {
    let mut reporter = Reporter::default();
    let result = update_scope_skills(true, options, &mut reporter)?;
    Ok(i32::try_from(result.count).unwrap_or(i32::MAX))
}

pub fn update_project_skills(options: &UpdateCheckOptions) -> Result<i32> {
    let mut reporter = Reporter::default();
    let result = update_scope_skills(false, options, &mut reporter)?;
    Ok(i32::try_from(result.count).unwrap_or(i32::MAX))
}

/// Selected project skills whose installed files no longer match their
/// computedHash, in lock order.
pub(super) fn find_modified_project_skills(
    lock_skills: &HashMap<String, LocalSkillLockEntry>,
    options: &UpdateCheckOptions,
) -> Vec<String> {
    let cwd = current_cwd();
    let options = &with_locked_skill_names(options, lock_skills.keys());
    let entries: Vec<(&String, &LocalSkillLockEntry)> = lock_skills
        .iter()
        .filter(|(name, entry)| {
            matches_skill_filter(name, Some(&options.skills))
                && matches_update_source(
                    &local_entry_to_update_source(entry),
                    options.source.as_deref(),
                )
        })
        .collect();
    if entries.is_empty() {
        return Vec::new();
    }
    let installed_at: HashMap<String, PathBuf> = list_installed_skills(&ListInstalledOptions {
        global: false,
        cwd: Some(cwd.clone()),
        ..Default::default()
    })
    .into_iter()
    .map(|skill| {
        (
            sanitize_name(&skill.name),
            PathBuf::from(skill.canonical_path),
        )
    })
    .collect();
    let mut modified = Vec::new();
    for (name, entry) in &entries {
        let dir = installed_at
            .get(&sanitize_name(name))
            .cloned()
            .unwrap_or_else(|| get_installed_skill_dir(name, Some(&cwd)));
        if locked_skill_state_in_dir(entry, &dir) == "modified" {
            modified.push((*name).clone());
        }
    }
    let order = lock_key_order(false);
    modified.sort_by_key(|name| order.iter().position(|key| key == name));
    modified
}

pub(super) fn print_modified_skills(names: &[String]) {
    for name in names {
        log_text(&format!("✎ {} has local changes", sanitize_metadata(name)));
    }
}

/// Print each locally modified project skill and return how many there are.
/// An unreadable lock reports none.
pub(super) fn report_modified_project_skills(options: &UpdateCheckOptions) -> usize {
    let Ok(lock) = read_local_lock(Some(&current_cwd()), false) else {
        return 0;
    };
    let modified = find_modified_project_skills(&lock.skills.into_iter().collect(), options);
    print_modified_skills(&modified);
    modified.len()
}

/// `update --json` / `check --json`: run without prompts and print one entry per
/// selected skill on stdout (all other output routed to stderr while running).
pub(super) fn run_update_json(options: &UpdateCheckOptions, check_mode: bool) -> Result<i32> {
    let mut entries: Vec<serde_json::Value> = Vec::new();
    let exit_code = {
        let _guard = JsonOutputGuard::new();
        run_update_json_inner(options, check_mode, &mut entries).unwrap_or_else(|error| {
            entries.push(serde_json::json!({
                "status": "failed",
                "error": error.message,
                "code": error.code,
            }));
            eprintln!("Error: {}", format_error(&error));
            1
        })
    };
    std::println!(
        "{}",
        serde_json::to_string_pretty(&entries).unwrap_or_default()
    );
    Ok(exit_code)
}

pub(super) fn run_update_json_inner(
    options: &UpdateCheckOptions,
    check_mode: bool,
    entries: &mut Vec<serde_json::Value>,
) -> Result<i32> {
    if !check_mode && !options.yes {
        eprintln!("The --json flag requires --yes to run non-interactively.");
        entries.push(serde_json::json!({
            "status": "failed",
            "error": "The --json flag requires --yes to run non-interactively.",
        }));
        return Ok(1);
    }

    let mut options = options.clone();
    if check_mode {
        options.discover = false;
        options.prune = false;
        options.yes = true;
    }
    let mut failed = false;
    let scopes: Vec<bool> = match resolve_update_scope(&options) {
        UpdateScope::All => vec![true, false],
        UpdateScope::Global => vec![true],
        UpdateScope::Project => vec![false],
    };
    for is_global in scopes {
        let initial_locks = read_scope_lock(is_global)?;
        let selected = select_scope_skills(
            is_global,
            &initial_locks,
            &with_locked_skill_names(&options, initial_locks.keys()),
        );
        let collector = Arc::new(ReportCollector::default());
        let mut scope_options = options.clone();
        scope_options.report_result = Some(collector.clone());
        let mut reporter = Reporter {
            active: check_mode,
            json: check_mode.then(|| collector.clone()),
            ..Default::default()
        };
        failed |= update_scope_skills(is_global, &scope_options, &mut reporter)?.fail > 0;

        let modified: Vec<String> = if check_mode && !is_global {
            let project_locks: HashMap<String, LocalSkillLockEntry> = initial_locks
                .iter()
                .filter_map(|(name, entry)| match entry {
                    LockEntry::Project(local) => Some((name.clone(), local.clone())),
                    LockEntry::Global(_) => None,
                })
                .collect();
            find_modified_project_skills(&project_locks, &options)
        } else {
            Vec::new()
        };
        print_modified_skills(&modified);

        let locks = if check_mode {
            initial_locks
        } else {
            read_scope_lock(is_global)?
        };
        let reported = collector.entries_in_order();
        let mut names: Vec<&String> = selected.iter().map(|(name, _)| name).collect();
        // Skills installed by --discover and locally modified skills from other
        // sources are not part of the selection.
        for item in &reported {
            if item.status != "skipped" && !names.contains(&&item.name) {
                names.push(&item.name);
            }
        }
        for name in &modified {
            if !names.contains(&name) && !reported.iter().any(|item| item.name == *name) {
                names.push(name);
            }
        }

        for name in names {
            let outcome = reported.iter().find(|item| item.name == *name);
            let is_modified = modified.contains(name);
            let status = match outcome {
                Some(item) => item.status.as_str(),
                None if is_modified => "modified",
                None => "up_to_date",
            };
            let detail = outcome.and_then(|item| item.detail.as_deref());
            if check_mode && (is_modified || !matches!(status, "up_to_date" | "skipped")) {
                failed = true;
            }
            let source = match selected.iter().find(|(key, _)| key == name) {
                Some((_, entry)) => sanitize_json_source(entry.source()),
                None => outcome
                    .and_then(|item| item.source.as_deref())
                    .or_else(|| locks.get(name).map(|entry| entry.source()))
                    .filter(|source| !source.is_empty())
                    .and_then(sanitize_json_source),
            };
            let hash = locks
                .get(name)
                .filter(|_| !matches!(status, "failed" | "skipped"))
                .map(|entry| entry.scope_hash())
                .filter(|hash| !hash.is_empty());
            let mut obj = serde_json::json!({
                "name": name,
                "scope": if is_global { "global" } else { "project" },
                "source": source,
                "status": status,
                "hash": hash,
            });
            if let Some(latest) = outcome.and_then(|item| item.latest_hash.as_deref()) {
                obj["latestHash"] = latest.into();
            }
            if let Some(url) = outcome.and_then(|item| item.compare_url.as_deref()) {
                obj["compareUrl"] = url.into();
            }
            if is_modified {
                obj["modified"] = true.into();
            }
            if status == "failed" {
                obj["error"] = detail
                    .unwrap_or(if check_mode {
                        "Check failed"
                    } else {
                        "Update failed"
                    })
                    .into();
            }
            if status == "skipped" {
                let pruned =
                    !check_mode && detail == Some("Deleted upstream") && !locks.contains_key(name);
                obj["reason"] = if pruned {
                    "Deleted upstream; removed by --prune"
                } else {
                    detail.unwrap_or_default()
                }
                .into();
            }
            entries.push(obj);
        }
    }

    Ok(i32::from(failed))
}

pub fn run_update(args: &[String], mode: &str) -> Result<i32> {
    if !crate::ui::prompts::is_in_clack_flow() {
        return crate::ui::prompts::with_clack_warnings(|| run_update(args, mode));
    }
    let mut options = parse_update_options(args)?;
    let check_mode = mode == "check";
    if options.json {
        return run_update_json(&options, check_mode);
    }
    let mut reporter = Reporter::default();
    if check_mode {
        // Check is read-only, including when an update-only option was supplied.
        options.discover = false;
        options.prune = false;
        // Never prompt: pick the scope automatically and only report upstream deletions.
        options.yes = true;
        reporter.active = true;
    }

    let scope = resolve_update_scope(&options);
    if !options.skills.is_empty() && mode == "update" {
        log_text(&format!("Updating {}…", options.skills.join(", ")));
    } else {
        log_text("Checking for skill updates…");
    }
    println!();

    let mut total_success = 0usize;
    let mut total_fail = 0usize;
    let mut total_found = 0usize;
    let mut modified_count = 0usize;
    let show_scope_headers = scope == UpdateScope::All && options.skills.is_empty();

    if scope == UpdateScope::Global || scope == UpdateScope::All {
        if show_scope_headers {
            println!("{BOLD}Global Skills{RESET}");
        }
        let result = update_scope_skills(true, &options, &mut reporter)?;
        total_success += result.success;
        total_fail += result.fail;
        total_found += result.count;
        if show_scope_headers {
            println!();
        }
    }

    if scope == UpdateScope::Project || scope == UpdateScope::All {
        if show_scope_headers {
            println!("{BOLD}Project Skills{RESET}");
        }
        let result = update_scope_skills(false, &options, &mut reporter)?;
        total_success += result.success;
        total_fail += result.fail;
        total_found += result.count;
        if check_mode {
            modified_count = report_modified_project_skills(&options);
        }
    }

    if options.source.is_some() && total_found == 0 && modified_count == 0 {
        log_dim("No installed skills found for the requested source.");
    } else if options.source.is_none() && !options.skills.is_empty() && total_found == 0 {
        log_dim(&format!(
            "No installed skills found matching: {}",
            options.skills.join(", ")
        ));
        // Skill names never contain a slash, so this looks like a source.
        if let Some(source) = options.skills.iter().find(|name| name.contains('/')) {
            println!(
                "{DIM}To filter by source, run{RESET} {TEXT}skills {mode} --source {source}{RESET}"
            );
        }
    }

    let mut exit_code = 0;
    println!();
    if total_success > 0 {
        log_text(&format!("✓ Updated {total_success} skill(s)"));
    }
    if total_fail > 0 {
        // Live upstream 1.11: `Failed to ${mode} …` ("check" in check mode).
        log_dim(&format!(
            "Failed to {} {total_fail} skill(s)",
            if check_mode { "check" } else { "update" }
        ));
        exit_code = 1;
    }
    if reporter.count > 0 {
        let command = if options.source.is_some() {
            format!("{BOLD}skills update{RESET}{TEXT} with the same filters")
        } else {
            format!("{BOLD}skills update{RESET}{TEXT}")
        };
        println!(
            "{TEXT}{} skill(s) can be updated; run {command} to install{RESET}",
            reporter.count
        );
        exit_code = 1;
    }
    if modified_count > 0 {
        let hint = if options.source.is_some() {
            ""
        } else {
            &format!("; run {BOLD}skills install --force{RESET}{TEXT} to restore them")
        };
        println!("{TEXT}{modified_count} skill(s) differ from skills-lock.json{hint}{RESET}");
        exit_code = 1;
    }

    println!();
    Ok(exit_code)
}
