//! Legacy entries and skills deleted upstream.

use super::lock_entries::LockEntry;
use super::options::{matches_skill_filter, UpdateCheckOptions};
use super::report::{log_dim, println, report_from_options, warn_skill_skipped};
use crate::commands::remove::{remove_command, RemoveOptions};
use crate::commands::update::prune::prune_skip_reason_full;
use crate::diagnostics::Result;
use crate::lock::local::LocalSkillLockEntry;
use crate::skills::pipeline::local_entry_to_local_source;
use crate::skills::relocation::{
    resolve_skill_locations, DiscoveredSkillLocation, LockSkillLocation, SkillLocationResolution,
};
use crate::skills::sanitize::sanitize_metadata;
use crate::sources::update_source::{
    build_local_update_source, build_reinstall_commands, matches_update_source, ReinstallSkill,
};
use crate::ui::color::{DIM, RESET, TEXT};
use std::collections::HashMap;
use std::io::IsTerminal;
use std::path::Path;

pub(super) fn print_legacy_project_skills(legacy: &[(String, LocalSkillLockEntry)]) {
    if legacy.is_empty() {
        return;
    }
    println!();
    log_dim(&format!(
        "{} project skill(s) cannot be updated automatically (installed before skillPath tracking):",
        legacy.len()
    ));
    for (name, entry) in legacy {
        let reinstall = build_local_update_source(&local_entry_to_local_source(entry));
        println!("  {TEXT}•{RESET} {}", sanitize_metadata(name));
        match reinstall {
            Some(source) => {
                let skill = ReinstallSkill {
                    name: name.clone(),
                    skill_name: entry.skill_name.clone(),
                    install_mode: entry.install_mode.clone(),
                };
                match build_reinstall_commands(&source, &[skill], false, cfg!(windows))
                    .commands
                    .first()
                {
                    Some(command) => println!("    {DIM}To refresh: {TEXT}{command}{RESET}"),
                    None => println!("    {DIM}To refresh: reinstall manually; the source or skill name cannot be safely represented as a command.{RESET}"),
                }
            }
            None => println!(
                "    {DIM}To refresh: reinstall using the original full Git URL; this lock entry only has an ambiguous shorthand.{RESET}"
            ),
        }
    }
}

pub(super) fn print_prune_tip() {
    println!(
        "  {DIM}Tip: To remove verified deleted skills, run{RESET} {TEXT}skills update -p --prune{RESET}"
    );
}

#[allow(clippy::too_many_arguments)]
pub(super) fn prompt_deletions(
    source: &str,
    mut deleted_skills: Vec<String>,
    is_global: bool,
    options: &UpdateCheckOptions,
    lock_skills: Option<&HashMap<String, LockEntry>>,
    current_checkout: Option<&Path>,
) -> Result<()> {
    // Without a lock map the caller already selected the well-known group.
    let by_source = options.source.is_some() && lock_skills.is_some();
    if by_source {
        if let Some(lock_skills) = lock_skills {
            deleted_skills.retain(|name| {
                let Some(entry) = lock_skills.get(name) else {
                    return false;
                };
                matches_update_source(&entry.to_update_source_entry(), options.source.as_deref())
                    && matches_skill_filter(name, Some(&options.skills))
            });
        }
    } else if options.prune && !options.skills.is_empty() {
        deleted_skills.retain(|name| matches_skill_filter(name, Some(&options.skills)));
    }
    if deleted_skills.is_empty() {
        return Ok(());
    }
    for name in &deleted_skills {
        report_from_options(options, name, "skipped", Some("Deleted upstream"));
    }

    println!();
    println!(
        "{DIM}Warning:{RESET} The following skills from {DIM}{}{RESET} appear to have been deleted upstream:",
        sanitize_metadata(source)
    );
    for skill_name in &deleted_skills {
        println!("  {DIM}•{RESET} {}", sanitize_metadata(skill_name));
    }

    let remove_skill = |name: &str, strict: bool| -> Result<()> {
        println!("{DIM}Removing{RESET} {}…", sanitize_metadata(name));
        match remove_command(
            &[name.to_string()],
            &RemoveOptions {
                yes: true,
                global: is_global,
                fail_on_agent_error: strict,
                ..Default::default()
            },
        ) {
            Ok(_) => Ok(()),
            Err(error) => {
                // upstream removeCommand records the failure, prints the summary,
                // and sets exit code 1 under failOnAgentError; surface the
                // same lines when the Rust remove aborts with Err instead.
                if strict {
                    eprintln!("Failed to remove 1 skill(s)");
                    eprintln!("  ✗ {}: {}", sanitize_metadata(name), error.message);
                }
                Err(error)
            }
        }
    };

    if options.prune {
        for name in &deleted_skills {
            let reason = if is_global {
                prune_skip_reason_full(name, true, None, None)
            } else {
                let entry = lock_skills
                    .and_then(|skills| skills.get(name))
                    .and_then(|entry| match entry {
                        LockEntry::Project(local) => Some(local),
                        LockEntry::Global(_) => None,
                    });
                prune_skip_reason_full(name, false, entry, current_checkout)
            };
            match reason {
                Some(reason) => warn_skill_skipped(name, &format!("cannot prune: {reason}")),
                None => remove_skill(name, true)?,
            }
        }
        return Ok(());
    }

    if options.yes || !std::io::stdin().is_terminal() {
        log_dim("Skipping deletion in non-interactive mode.");
        if !is_global && current_checkout.is_some() {
            print_prune_tip();
        }
        return Ok(());
    }

    // Interactive TTY confirm has no Rust seam in this port; treat as declined.
    if !is_global && current_checkout.is_some() {
        print_prune_tip();
    }
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(super) fn check_and_prompt_for_deletions(
    source: &str,
    all_locked_for_source: &[String],
    lock_skills: &HashMap<String, LockEntry>,
    is_global: bool,
    options: &UpdateCheckOptions,
    discovered: &[DiscoveredSkillLocation],
    current_checkout: Option<&Path>,
) -> Result<SkillLocationResolution> {
    let lock_locations: HashMap<String, LockSkillLocation> = lock_skills
        .iter()
        .map(|(name, entry)| (name.clone(), entry.to_lock_location()))
        .collect();
    let resolution = resolve_skill_locations(all_locked_for_source, &lock_locations, discovered);

    if !resolution.ambiguous_skills.is_empty() {
        println!();
        println!(
            "{DIM}Warning:{RESET} Multiple current paths match these skills from {DIM}{}{RESET}; skipping them rather than deleting or migrating the wrong skill:",
            sanitize_metadata(source)
        );
        for name in &resolution.ambiguous_skills {
            println!("  {DIM}•{RESET} {}", sanitize_metadata(name));
            report_from_options(
                options,
                name,
                "skipped",
                Some("Multiple current paths match this skill"),
            );
        }
    }

    prompt_deletions(
        source,
        resolution.deleted_skills.clone(),
        is_global,
        options,
        Some(lock_skills),
        current_checkout,
    )?;
    Ok(resolution)
}
