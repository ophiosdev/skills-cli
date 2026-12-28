//! Port of `src/commands/migrate`: copy legacy agent skills into
//! `.agents/skills` and unlink redundant canonical symlinks in legacy dirs.
//! Legacy directories are never deleted; copies are non-destructive.

use crate::agents::migration::{
    cyan, dim, execute_migration_plan, plan_legacy_migration, read_locked_skill_names, yellow,
    MigrateAction, MigrateActionKind, MigrateSkipReason, MigrateSkipped, MigrationResult,
    PlanLegacyMigrationOptions,
};
use crate::diagnostics::Result;
use crate::skills::sanitize::sanitize_metadata;
use crate::types::SkillsConfig;
use crate::ui::color::{color_enabled, BOLD, CYAN, RESET};
use crate::ui::format::{pluralize, pluralize_as, shorten_path};
use crate::ui::prompts::{clack_cancel, prompt_confirm};
use crate::utils::args::{value_bool, verify_cli_args, ParseCliArgsOptions};
use crate::utils::ci::is_ci;
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MigrateOptions {
    pub global: bool,
    pub dry_run: bool,
    pub yes: bool,
    pub all: bool,
    pub json: bool,
}

pub fn parse_migrate_options(args: &[String]) -> Result<MigrateOptions> {
    let specs = crate::commands::specs::migrate_specs();
    let parsed = verify_cli_args(args, &specs, &ParseCliArgsOptions::default())?;
    let values = &parsed.values;
    Ok(MigrateOptions {
        global: value_bool(values, "global"),
        dry_run: value_bool(values, "dry-run"),
        yes: value_bool(values, "yes"),
        all: value_bool(values, "all"),
        json: value_bool(values, "json"),
    })
}

fn format_action_line(action: &MigrateAction, cwd: &Path) -> String {
    let from = sanitize_metadata(&shorten_path(&action.from, cwd));
    let to = sanitize_metadata(&shorten_path(&action.to, cwd));
    match action.kind {
        MigrateActionKind::Copy => {
            format!("  {}   {} {} {}", cyan("copy"), from, dim("→"), to)
        }
        MigrateActionKind::UnlinkSymlink => {
            format!(
                "  {} {} {}",
                dim("unlink"),
                from,
                dim("(redundant canonical symlink)")
            )
        }
    }
}

fn json_action(action: &MigrateAction) -> serde_json::Value {
    serde_json::json!({
        "kind": action.kind.as_str(),
        "skill": action.skill,
        "from": action.from.to_string_lossy(),
        "to": action.to.to_string_lossy(),
    })
}

fn json_skipped(skipped: &MigrateSkipped) -> serde_json::Value {
    let mut object = serde_json::json!({
        "reason": skipped.reason.as_str(),
        "skill": skipped.skill,
        "from": skipped.from.to_string_lossy(),
    });
    if let Some(to) = &skipped.to {
        object["to"] = serde_json::Value::String(to.to_string_lossy().into_owned());
    }
    object
}

pub fn run_migrate(args: &[String], config: Option<&SkillsConfig>) -> Result<i32> {
    let options = parse_migrate_options(args)?;
    let cwd = std::env::current_dir().unwrap_or_default();
    let config_global = config
        .and_then(|c| c.extra.get("scope"))
        .and_then(|v| v.as_str())
        .map(|s| s == "global")
        .unwrap_or(false);
    let is_global = options.global || config_global;

    let locked_names = read_locked_skill_names(is_global, &cwd, !options.json)?;
    let plan = plan_legacy_migration(&PlanLegacyMigrationOptions {
        global: is_global,
        cwd: Some(cwd.clone()),
        all: options.all,
        locked_names: Some(locked_names),
        ..Default::default()
    })?;

    if options.json {
        let result = if options.dry_run {
            MigrationResult {
                applied: Vec::new(),
                skipped: plan.skipped.clone(),
                failed: Vec::new(),
            }
        } else {
            execute_migration_plan(&plan)
        };
        let payload = serde_json::json!({
            "scope": plan.scope,
            "dryRun": options.dry_run,
            "canonicalDir": plan.canonical_dir.to_string_lossy(),
            "actions": plan.actions.iter().map(json_action).collect::<Vec<_>>(),
            "applied": result.applied.iter().map(json_action).collect::<Vec<_>>(),
            "skipped": result.skipped.iter().map(json_skipped).collect::<Vec<_>>(),
            "failed": result.failed.iter().map(|f| serde_json::json!({
                "action": json_action(&f.action),
                "error": f.error,
            })).collect::<Vec<_>>(),
        });
        println!(
            "{}",
            serde_json::to_string_pretty(&payload).unwrap_or_default()
        );
        return Ok(if result.failed.is_empty() { 0 } else { 1 });
    }

    let by_reason = |reason: MigrateSkipReason| -> Vec<&MigrateSkipped> {
        plan.skipped.iter().filter(|s| s.reason == reason).collect()
    };
    let unsafe_dest = by_reason(MigrateSkipReason::UnsafeDestination);
    let duplicates = by_reason(MigrateSkipReason::Duplicate);
    let conflicts = by_reason(MigrateSkipReason::Conflict);
    let untracked = by_reason(MigrateSkipReason::Untracked);
    let external_symlinks = by_reason(MigrateSkipReason::ExternalSymlink);
    let category_dirs = by_reason(MigrateSkipReason::CategoryDir);

    let scope_label = if is_global { "global" } else { "project" };
    let target_label = shorten_path(&plan.canonical_dir, &cwd);

    if !unsafe_dest.is_empty() {
        eprintln!(
            "{}",
            yellow(&format!(
                "Skipped migration: {} contains a symlink or resolves outside the {} directory.",
                sanitize_metadata(&target_label),
                scope_label
            ))
        );
        return Ok(1);
    }

    let print_duplicates = |duplicates: &[&MigrateSkipped]| {
        if !duplicates.is_empty() {
            println!();
            println!(
                "{}",
                dim(&format!(
                    "{} already match {} (left in place; safe to remove manually):",
                    pluralize_as(duplicates.len(), "legacy copy", "legacy copies"),
                    target_label
                ))
            );
            for item in duplicates {
                println!(
                    "  {} {}",
                    dim("•"),
                    sanitize_metadata(&shorten_path(&item.from, &cwd))
                );
            }
        }
    };
    let print_conflicts = |conflicts: &[&MigrateSkipped], detail: String| {
        if !conflicts.is_empty() {
            println!();
            println!(
                "{}",
                yellow(&format!(
                    "Skipped {} ({}):",
                    pluralize(conflicts.len(), "conflict"),
                    detail
                ))
            );
            for item in conflicts {
                println!(
                    "  {} {}",
                    dim("•"),
                    sanitize_metadata(&shorten_path(&item.from, &cwd))
                );
            }
        }
    };

    if plan.actions.is_empty() {
        println!(
            "{}",
            dim(&format!(
                "No {scope_label} legacy skills to migrate into {target_label}."
            ))
        );
        print_duplicates(&duplicates);
        print_conflicts(
            &conflicts,
            format!("different content already exists in {target_label}"),
        );
        if !untracked.is_empty() {
            println!();
            println!(
                "{}",
                dim(&format!(
                    "{} left untouched. Pass --all to include them.",
                    pluralize(untracked.len(), "untracked legacy skill")
                ))
            );
        }
        return Ok(0);
    }

    println!();
    if color_enabled() {
        println!(
            "{BOLD}Planned {scope_label} migration to {CYAN}{target_label}{RESET}{BOLD}:{RESET}"
        );
    } else {
        println!("Planned {scope_label} migration to {target_label}:");
    }
    println!();
    for action in &plan.actions {
        println!("{}", format_action_line(action, &cwd));
    }
    print_duplicates(&duplicates);
    print_conflicts(&conflicts, "canonical differs".to_string());
    if !external_symlinks.is_empty() {
        println!(
            "{}",
            dim(&format!(
                "Skipped {} not pointing to {}.",
                pluralize(external_symlinks.len(), "symlink"),
                target_label
            ))
        );
    }
    if !category_dirs.is_empty() {
        println!(
            "{}",
            dim(&format!(
                "Skipped {} containing nested skills.",
                pluralize_as(
                    category_dirs.len(),
                    "category directory",
                    "category directories"
                )
            ))
        );
    }
    if !untracked.is_empty() {
        println!(
            "{}",
            dim(&format!(
                "Skipped {} (pass --all to include them).",
                pluralize(untracked.len(), "untracked skill")
            ))
        );
    }

    println!();
    if options.dry_run {
        println!("{}", dim("Dry run complete. No files were changed."));
        return Ok(0);
    }

    if !options.yes && !is_ci() {
        let confirmed = prompt_confirm(
            &format!(
                "Apply {}?",
                pluralize(plan.actions.len(), "migration action")
            ),
            true,
        );
        if confirmed != Some(true) {
            clack_cancel("Migration cancelled");
            return Ok(0);
        }
    }

    let result = execute_migration_plan(&plan);
    if !result.applied.is_empty() {
        println!(
            "{} Migrated {} into {}",
            crate::ui::color::PC.green("✓"),
            pluralize_as(
                result.applied.len(),
                "legacy skill entry",
                "legacy skill entries"
            ),
            target_label
        );
        if result
            .applied
            .iter()
            .any(|a| a.kind == MigrateActionKind::Copy)
        {
            println!(
                "{}",
                dim("Original legacy folders were kept in place and can be removed manually once verified.")
            );
        }
    }
    if !result.failed.is_empty() {
        for failure in &result.failed {
            eprintln!(
                "  {} Failed {}: {}",
                yellow("✗"),
                sanitize_metadata(&shorten_path(&failure.action.from, &cwd)),
                sanitize_metadata(&failure.error)
            );
        }
        return Ok(1);
    }
    Ok(0)
}
