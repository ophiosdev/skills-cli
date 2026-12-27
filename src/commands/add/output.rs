//! Summary/result rendering and .gitignore application, port of
//! `commands/add/output`.

use crate::agents::definitions::{agents, is_universal_agent, reads_canonical_globally};
use crate::agents::installer::{
    find_category_dir_skills, get_canonical_path, get_install_path, is_skill_installed,
    InstallOptions,
};
use crate::commands::add::pipeline::{note_exit_code, TargetInstallResult};
use crate::commands::add::targets::{
    clack_outro, diagnostic_detail, log_error, log_info, log_message, log_step, log_warn, out_line,
    print_clack_note, target_display_name, target_key, InstallTarget,
};
use crate::diagnostics::{warn, Diagnostic, Result};
use crate::skills::discovery::get_skill_display_name;
use crate::skills::sanitize::strip_terminal_escapes;
use crate::types::{AgentType, InstallMode, Skill};
use crate::ui::color::PC;
use crate::ui::format::{format_list, kebab_to_title, shorten_path};
use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

pub const DONE_OUTRO: &str =
    "Done!  Review skills before use; they run with full agent permissions.";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CategoryConflict {
    pub path: String,
    pub skills: Vec<String>,
}
pub type CategoryConflictMap = HashMap<String, HashMap<String, CategoryConflict>>;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstallPlan {
    pub overwrite_status: HashMap<String, HashMap<String, bool>>,
    pub category_conflicts: CategoryConflictMap,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SummaryItem {
    pub name: String,
    pub plugin_name: Option<String>,
    pub extra: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SkillListEntry {
    pub label: String,
    pub description: String,
    pub extra: Option<String>,
    pub plugin_name: Option<String>,
    pub plugin_names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstallResultRow {
    pub skill: String,
    pub plugin_name: Option<String>,
    pub agent: String,
    pub path: String,
    pub success: bool,
    pub error: Option<String>,
    pub mode: String,
    pub skipped: bool,
    pub skip_reason: Option<String>,
    pub symlink_failed: bool,
    pub canonical_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CopyResultRow {
    pub agent: String,
    pub path: String,
    pub skip_reason: Option<String>,
}

pub fn result_rows(results: &[TargetInstallResult]) -> Vec<InstallResultRow> {
    results
        .iter()
        .map(|r| InstallResultRow {
            skill: r.skill.clone(),
            plugin_name: r.plugin_name.clone(),
            agent: target_display_name(&InstallTarget {
                agent: r.agent,
                subagent: r.subagent.clone(),
            }),
            path: r.path.clone(),
            success: r.success,
            error: r.error.clone(),
            mode: r.mode.clone(),
            skipped: r.skipped,
            skip_reason: r.skip_reason.clone(),
            symlink_failed: r.symlink_failed,
            canonical_path: r.canonical_path.clone(),
        })
        .collect()
}

const MISSING_AGENT_PROJECT_DIR: &str = "missing-agent-project-directory";

fn skipped_dir_suffix() -> String {
    format!(" {}", PC.dim("(project directory not found)"))
}

type LabeledLine<'a> = (&'a str, &'a [String], &'a str);

fn format_labeled_lines(rows: &[LabeledLine]) -> Vec<String> {
    let mut out = Vec::new();
    for (label, items, suffix) in rows {
        if !items.is_empty() {
            out.push(format!("  {label} {}{suffix}", format_list(items, 5)));
        }
    }
    out
}

fn agent_display_name(agent: AgentType) -> String {
    agents()
        .into_iter()
        .find(|a| a.name == agent.as_str())
        .map(|a| a.display_name)
        .unwrap_or_else(|| agent.as_str().to_string())
}

fn split_agents_by_canonical(
    agent_list: &[AgentType],
    is_global: bool,
) -> (Vec<String>, Vec<String>) {
    let mut universal = Vec::new();
    let mut symlinked = Vec::new();
    for agent in agent_list {
        let bucket = if is_global {
            reads_canonical_globally(*agent)
        } else {
            is_universal_agent(*agent)
        };
        if bucket {
            universal.push(agent_display_name(*agent));
        } else {
            symlinked.push(agent_display_name(*agent));
        }
    }
    (universal, symlinked)
}

pub fn format_project_exclusive_prompt_message(agent: AgentType, skills: &[Skill]) -> String {
    let names: Vec<String> = skills
        .iter()
        .map(|s| PC.cyan(&get_skill_display_name(s)))
        .collect();
    let formatted = format_list(&names, 3);
    let subject = if strip_terminal_escapes(&formatted).chars().count() <= 80 {
        formatted
    } else {
        format!("{} selected skills", skills.len())
    };
    let display = agent_display_name(agent);
    if agent == AgentType::Eve {
        format!("Detected an eve project. Install {subject} for your eve agent to use?")
    } else {
        format!("Detected a {display} project. Install {subject} for {display}?")
    }
}

pub fn check_install_plan(
    skill_names: &[&str],
    targets: &[InstallTarget],
    is_global: bool,
) -> InstallPlan {
    let mut overwrite_status: HashMap<String, HashMap<String, bool>> = HashMap::new();
    let mut category_conflicts: CategoryConflictMap = HashMap::new();
    for skill_name in skill_names {
        let mut overwrites_for_skill: HashMap<String, bool> = HashMap::new();
        let mut conflicts_for_skill: HashMap<String, CategoryConflict> = HashMap::new();
        for target in targets {
            let opts = InstallOptions {
                global: is_global,
                cwd: None,
                subagent: target.subagent.clone(),
                ..Default::default()
            };
            let key = target_key(target);
            overwrites_for_skill.insert(
                key.clone(),
                is_skill_installed(skill_name, target.agent, &opts),
            );
            let install_path = get_install_path(skill_name, target.agent, &opts);
            let nested = find_category_dir_skills(&install_path);
            if !nested.is_empty() {
                conflicts_for_skill.insert(
                    key,
                    CategoryConflict {
                        path: install_path.to_string_lossy().into_owned(),
                        skills: nested,
                    },
                );
            }
        }
        overwrite_status.insert(skill_name.to_string(), overwrites_for_skill);
        category_conflicts.insert(skill_name.to_string(), conflicts_for_skill);
    }
    InstallPlan {
        overwrite_status,
        category_conflicts,
    }
}

pub fn category_conflict_line(target_name: &str, conflict: &CategoryConflict) -> String {
    let mut sorted: Vec<&str> = conflict.skills.iter().map(|s| s.as_str()).collect();
    sorted.sort();
    let listed = format!(
        "{}{}",
        sorted
            .iter()
            .take(3)
            .copied()
            .collect::<Vec<_>>()
            .join(", "),
        if sorted.len() > 3 { ", …" } else { "" }
    );
    let base_owned = Path::new(&conflict.path)
        .file_name()
        .map(|s| s.to_string_lossy().into_owned());
    let base = base_owned.as_deref().unwrap_or(&conflict.path);
    format!(
        "  {} {} {}",
        PC.red("conflicts with category:"),
        target_name,
        PC.dim(&format!("({base}/ contains {listed})"))
    )
}

pub fn warn_category_conflicts(conflicts_by_skill: &CategoryConflictMap) {
    let mut unique: Vec<&CategoryConflict> = Vec::new();
    let mut seen_paths: HashSet<&str> = HashSet::new();
    for per_skill in conflicts_by_skill.values() {
        for conflict in per_skill.values() {
            if seen_paths.insert(conflict.path.as_str()) {
                unique.push(conflict);
            }
        }
    }
    if unique.is_empty() {
        return;
    }
    if !crate::ui::prompts::is_in_clack_flow() {
        out_line("");
    }
    for conflict in unique {
        let shown = conflict
            .skills
            .iter()
            .take(8)
            .cloned()
            .collect::<Vec<_>>()
            .join(", ");
        let suffix = if conflict.skills.len() > 8 {
            ", ..."
        } else {
            ""
        };
        warn(&Diagnostic::new(
            "SKILLS_CATEGORY_DIR_CONFLICT",
            format!(
                "Refusing to replace {}: it is a category directory with nested skills ({shown}{suffix}). Installing would delete them.",
                conflict.path
            ),
        ));
    }
}

pub fn build_target_summary_lines(
    targets: &[&InstallTarget],
    install_mode: InstallMode,
    is_global: bool,
) -> Vec<String> {
    let root_agents: Vec<AgentType> = targets
        .iter()
        .filter(|t| t.subagent.is_none())
        .map(|t| t.agent)
        .collect();
    let (universal, symlinked) = split_agents_by_canonical(&root_agents, is_global);
    let mode_label = PC.dim(if install_mode == InstallMode::Symlink {
        "symlink →"
    } else {
        "copy →"
    });
    let subagent_names: Vec<String> = targets
        .iter()
        .filter(|t| t.subagent.is_some())
        .map(|t| target_display_name(t))
        .collect();
    let copy_label = PC.dim("copy →");
    format_labeled_lines(&[
        (&PC.green("universal:"), &universal, ""),
        (&mode_label, &symlinked, ""),
        (&copy_label, &subagent_names, ""),
    ])
}

pub fn build_summary_path_lines(
    skill_name: &str,
    targets: &[InstallTarget],
    install_mode: InstallMode,
    is_global: bool,
    cwd: &Path,
) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for target in targets {
        let opts = InstallOptions {
            global: is_global,
            cwd: Some(cwd.to_path_buf()),
            subagent: target.subagent.clone(),
            ..Default::default()
        };
        let dest = if install_mode == InstallMode::Copy {
            get_install_path(skill_name, target.agent, &opts)
        } else if crate::agents::definitions::get_agent(target.agent)
            .and_then(|a| a.owns_canonical_dir)
            .unwrap_or(false)
        {
            // Owns-canonical agents (e.g. Eve) get their own summary path
            // line, mirroring upstream getCanonicalPath(..., { agent }).
            get_install_path(skill_name, target.agent, &opts)
        } else {
            get_canonical_path(skill_name, &opts)
        };
        let line = PC.cyan(&shorten_path(&dest, cwd));
        if !out.contains(&line) {
            out.push(line);
        }
    }
    out
}

fn group_items<'a, T>(
    items: &'a [T],
    plugin_of: impl Fn(&'a T) -> Option<&'a str>,
) -> (Vec<(String, Vec<&'a T>)>, Vec<&'a T>) {
    group_items_multi(items, |item| match plugin_of(item) {
        Some(plugin) => vec![plugin],
        None => Vec::new(),
    })
}

fn group_items_multi<'a, T>(
    items: &'a [T],
    names_of: impl Fn(&'a T) -> Vec<&'a str>,
) -> (Vec<(String, Vec<&'a T>)>, Vec<&'a T>) {
    let mut grouped: HashMap<String, Vec<&T>> = HashMap::new();
    let mut ungrouped: Vec<&T> = Vec::new();
    for item in items {
        let names = names_of(item);
        if names.is_empty() {
            ungrouped.push(item);
        } else {
            for plugin in names {
                grouped.entry(plugin.to_string()).or_default().push(item);
            }
        }
    }
    let mut names: Vec<String> = grouped.keys().cloned().collect();
    names.sort();
    let groups = names
        .into_iter()
        .map(|name| {
            (
                kebab_to_title(&name),
                grouped.remove(&name).unwrap_or_default(),
            )
        })
        .collect();
    (groups, ungrouped)
}

fn push_by_plugin_lines<T>(
    lines: &mut Vec<String>,
    items: &[T],
    plugin_of: impl Fn(&T) -> Option<&str>,
    render_group: &mut dyn FnMut(&mut Vec<String>, &[&T]),
) {
    let (groups, ungrouped) = group_items(items, plugin_of);
    for (title, group) in &groups {
        lines.push(String::new());
        lines.push(PC.bold(title));
        render_group(lines, group);
    }
    if !ungrouped.is_empty() {
        if !groups.is_empty() {
            lines.push(String::new());
            lines.push(PC.bold("General"));
        }
        render_group(lines, &ungrouped);
    }
}

pub fn render_install_summary(
    items: &[SummaryItem],
    targets: &[InstallTarget],
    install_mode: InstallMode,
    is_global: bool,
    cwd: &Path,
    interactive: bool,
    by_plugin: bool,
) -> InstallPlan {
    let skill_names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
    let plan = check_install_plan(&skill_names, targets, is_global);
    let mut summary_lines: Vec<String> = Vec::new();

    let render_items = |lines: &mut Vec<String>, group: &[&SummaryItem]| {
        for item in group {
            if !lines.is_empty() {
                lines.push(String::new());
            }
            lines.extend(build_summary_path_lines(
                &item.name,
                targets,
                install_mode,
                is_global,
                cwd,
            ));
            let conflicts_for_skill = plan.category_conflicts.get(&item.name);
            let overwrites_for_skill = plan.overwrite_status.get(&item.name);
            let planned_targets: Vec<&InstallTarget> = targets
                .iter()
                .filter(|t| !conflicts_for_skill.is_some_and(|m| m.contains_key(&target_key(t))))
                .collect();
            let agent_lines = build_target_summary_lines(&planned_targets, install_mode, is_global);
            let overwriting: Vec<String> = planned_targets
                .iter()
                .filter(|t| {
                    overwrites_for_skill
                        .is_some_and(|m| m.get(&target_key(t)).copied().unwrap_or(false))
                })
                .map(|t| target_display_name(t))
                .collect();
            lines.extend(agent_lines);
            lines.extend(item.extra.iter().cloned());
            lines.extend(format_labeled_lines(&[(
                &PC.yellow("overwrites:"),
                &overwriting,
                "",
            )]));
            for target in targets {
                if let Some(conflict) = conflicts_for_skill.and_then(|m| m.get(&target_key(target)))
                {
                    lines.push(category_conflict_line(
                        &target_display_name(target),
                        conflict,
                    ));
                }
            }
        }
    };

    if by_plugin {
        let mut render = |lines: &mut Vec<String>, group: &[&SummaryItem]| {
            render_items(lines, group);
        };
        push_by_plugin_lines(
            &mut summary_lines,
            items,
            |item: &SummaryItem| item.plugin_name.as_deref(),
            &mut render,
        );
    } else {
        let refs: Vec<&SummaryItem> = items.iter().collect();
        render_items(&mut summary_lines, &refs);
    }

    out_line("");
    print_note(
        &summary_lines.join("\n"),
        "Installation Summary",
        interactive,
    );
    plan
}

fn print_note(message: &str, title: &str, required: bool) {
    print_clack_note(message, title, required);
    let _ = std::io::stdout().flush();
}

pub fn build_copy_result_lines(
    skill_name: &str,
    results: &[CopyResultRow],
    cwd: &Path,
) -> Vec<String> {
    let mut lines = vec![format!(
        "{} {} {}",
        PC.green("✓"),
        skill_name,
        PC.dim("(copied)")
    )];
    let mut seen_paths: Vec<String> = Vec::new();
    let mut skipped_agents: Vec<String> = Vec::new();
    for result in results {
        if result.skip_reason.as_deref() == Some(MISSING_AGENT_PROJECT_DIR) {
            skipped_agents.push(result.agent.clone());
            continue;
        }
        let short_path = shorten_path(Path::new(&result.path), cwd);
        if !seen_paths.contains(&short_path) {
            seen_paths.push(short_path.clone());
            lines.push(format!("  {} {short_path}", PC.dim("→")));
        }
    }
    let suffix = skipped_dir_suffix();
    lines.extend(format_labeled_lines(&[(
        &PC.yellow("skipped:"),
        &skipped_agents,
        &suffix,
    )]));
    lines
}

pub fn build_result_lines(
    results: &[&InstallResultRow],
    target_agents: &[AgentType],
    is_global: bool,
) -> Vec<String> {
    let (universal, symlinked) = split_agents_by_canonical(target_agents, is_global);
    let symlinked_agents: Vec<String> = results
        .iter()
        .filter(|r| !r.symlink_failed && !r.skipped && !universal.contains(&r.agent))
        .map(|r| r.agent.clone())
        .collect();
    let copied_agents: Vec<String> = results
        .iter()
        .filter(|r| r.symlink_failed && !r.skipped)
        .map(|r| r.agent.clone())
        .collect();
    let skipped_agents: Vec<String> = results
        .iter()
        .filter(|r| {
            r.skipped
                && r.skip_reason.as_deref() == Some(MISSING_AGENT_PROJECT_DIR)
                && symlinked.contains(&r.agent)
        })
        .map(|r| r.agent.clone())
        .collect();
    let suffix = skipped_dir_suffix();
    format_labeled_lines(&[
        (&PC.green("universal:"), &universal, ""),
        (&PC.dim("symlinked:"), &symlinked_agents, ""),
        (&PC.yellow("copied:"), &copied_agents, ""),
        (&PC.yellow("skipped:"), &skipped_agents, &suffix),
    ])
}

pub fn log_auto_selected_skills(entries: &[(String, Option<String>)]) {
    if entries.len() != 1 {
        log_info(&format!("Installing all {} skills", entries.len()));
        return;
    }
    log_info(&format!("Skill: {}", PC.cyan(&entries[0].0)));
    if let Some(description) = &entries[0].1 {
        if !description.is_empty() {
            log_message(&PC.dim(description));
        }
    }
}

pub fn show_skill_list(entries: &[SkillListEntry], outro_message: &str) {
    out_line("");
    log_step(&PC.bold("Available Skills"));
    let print_entries = |list: &[&SkillListEntry]| {
        for entry in list {
            log_message(&format!("  {}", PC.cyan(&entry.label)));
            log_message(&format!("    {}", PC.dim(&entry.description)));
            if let Some(extra) = &entry.extra {
                log_message(&format!("    {}", PC.dim(extra)));
            }
        }
    };
    let (groups, ungrouped) = group_items_multi(entries, |e: &SkillListEntry| {
        if !e.plugin_names.is_empty() {
            e.plugin_names.iter().map(|s| s.as_str()).collect()
        } else {
            e.plugin_name.as_deref().into_iter().collect()
        }
    });
    for (title, group) in &groups {
        out_line(&PC.bold(title));
        print_entries(group);
        out_line("");
    }
    if !ungrouped.is_empty() {
        if !groups.is_empty() {
            out_line(&PC.bold("General"));
        }
        print_entries(&ungrouped);
    }
    out_line("");
    clack_outro(outro_message);
}

pub fn start_update_notice(
    is_global: bool,
    installing_skills: &[(String, Option<String>)],
) -> Option<String> {
    if crate::ui::prompts::is_quiet() {
        return None;
    }
    if !std::io::stdin().is_terminal() || !std::io::stdout().is_terminal() {
        return None;
    }
    let mut exclude = std::collections::HashSet::new();
    for (name, install_name) in installing_skills {
        exclude.insert(name.clone());
        exclude.insert(install_name.clone().unwrap_or_else(|| name.clone()));
    }
    let options = crate::commands::update::notice::UpdateNoticeOptions { cwd: None, exclude };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::commands::update::notice::get_update_notice(is_global, &options)
    })) {
        Ok(Ok(notice)) => notice,
        _ => None,
    }
}

pub fn print_update_notice(pending_notice: Option<String>) {
    if let Some(notice) = pending_notice {
        log_info(&notice);
    }
}

pub fn group_by_plugin(skills: &[Skill]) -> Vec<(Option<String>, Vec<Skill>)> {
    let (groups, ungrouped) = group_items_multi(skills, |s: &Skill| {
        if !s.plugin_names.is_empty() {
            s.plugin_names.iter().map(|n| n.as_str()).collect()
        } else {
            s.plugin_name.as_deref().into_iter().collect()
        }
    });
    let mut out: Vec<(Option<String>, Vec<Skill>)> = groups
        .into_iter()
        .map(|(title, group)| (Some(title), group.into_iter().cloned().collect()))
        .collect();
    if !ungrouped.is_empty() {
        out.push((None, ungrouped.into_iter().cloned().collect()));
    }
    out
}

pub fn push_by_plugin(map: &mut HashMap<Option<String>, Vec<Skill>>, skill: &Skill) {
    if skill.plugin_names.is_empty() {
        map.entry(skill.plugin_name.clone())
            .or_default()
            .push(skill.clone());
    } else {
        for name in &skill.plugin_names {
            map.entry(Some(name.clone()))
                .or_default()
                .push(skill.clone());
        }
    }
}

pub fn report_install_results(
    results: &[InstallResultRow],
    target_agents: &[AgentType],
    is_global: bool,
    cwd: &Path,
) {
    let successful: Vec<&InstallResultRow> = results.iter().filter(|r| r.success).collect();
    let failed: Vec<&InstallResultRow> = results.iter().filter(|r| !r.success).collect();

    if !successful.is_empty() {
        // One entry per skill (its first result) drives plugin grouping.
        let mut skill_order: Vec<&str> = Vec::new();
        let mut seen_skills: HashSet<&str> = HashSet::new();
        let mut representatives: Vec<&InstallResultRow> = Vec::new();
        for r in &successful {
            if seen_skills.insert(r.skill.as_str()) {
                skill_order.push(r.skill.as_str());
                representatives.push(r);
            }
        }
        let mut by_skill: HashMap<&str, Vec<&InstallResultRow>> = HashMap::new();
        for r in &successful {
            by_skill.entry(r.skill.as_str()).or_default().push(r);
        }

        let mut result_lines: Vec<String> = Vec::new();
        let by_skill_ref = &by_skill;
        let mut render = |lines: &mut Vec<String>, group: &[&InstallResultRow]| {
            for first in group {
                let skill_results = &by_skill_ref[first.skill.as_str()];
                if first.mode == "copy" {
                    let rows: Vec<CopyResultRow> = skill_results
                        .iter()
                        .map(|r| CopyResultRow {
                            agent: r.agent.clone(),
                            path: r.path.clone(),
                            skip_reason: r.skip_reason.clone(),
                        })
                        .collect();
                    lines.extend(build_copy_result_lines(&first.skill, &rows, cwd));
                } else {
                    let display_path: std::borrow::Cow<str> = match &first.canonical_path {
                        Some(canonical) => shorten_path(Path::new(canonical), cwd).into(),
                        None => first.skill.as_str().into(),
                    };
                    lines.push(format!("{} {display_path}", PC.green("✓")));
                    lines.extend(build_result_lines(skill_results, target_agents, is_global));
                }
            }
        };
        let reps_owned: Vec<InstallResultRow> =
            representatives.iter().map(|r| (*r).clone()).collect();
        push_by_plugin_lines(
            &mut result_lines,
            &reps_owned,
            |r: &InstallResultRow| r.plugin_name.as_deref(),
            &mut render,
        );

        let title = PC.green(&format!(
            "Installed {} skill{}",
            skill_order.len(),
            if skill_order.len() != 1 { "s" } else { "" }
        ));
        print_clack_note(&result_lines.join("\n"), &title, false);
        let _ = std::io::stdout().flush();

        let symlink_failures: Vec<&InstallResultRow> = successful
            .iter()
            .copied()
            .filter(|r| r.mode == "symlink" && r.symlink_failed)
            .collect();
        if !symlink_failures.is_empty() {
            let names: Vec<String> = symlink_failures.iter().map(|r| r.agent.clone()).collect();
            log_warn(&PC.yellow(&format!("Symlinks failed for: {}", format_list(&names, 5))));
            diagnostic_detail(&PC.dim(
                "  Files were copied instead. On Windows, enable Developer Mode for symlink support.",
            ));
        }
    }

    if !failed.is_empty() {
        out_line("");
        log_error(&PC.red(&format!("Failed to install {}", failed.len())));
        for result in &failed {
            diagnostic_detail(&format!(
                "  {} {} → {}: {}",
                PC.red("✗"),
                result.skill,
                result.agent,
                PC.dim(result.error.as_deref().unwrap_or(""))
            ));
        }
        note_exit_code(1);
    }
}

pub fn print_done(update_notice: Option<String>) {
    print_update_notice(update_notice);
    out_line("");
    clack_outro(DONE_OUTRO);
}

pub fn finish_add_install(
    results: &[InstallResultRow],
    target_agents: &[AgentType],
    is_global: bool,
    cwd: &Path,
    category_conflicts: &CategoryConflictMap,
    update_notice: Option<String>,
) {
    report_install_results(results, target_agents, is_global, cwd);
    warn_category_conflicts(category_conflicts);
    print_done(update_notice);
}

pub fn log_gitignore_result(status: &str, added: &[String], removed: &[String], dry_run: bool) {
    if status == "malformed" {
        log_warn(&format!(
            "Skipped updating {}: found {} without matching {}",
            PC.cyan(".gitignore"),
            crate::utils::gitignore::GITIGNORE_START_MARKER,
            crate::utils::gitignore::GITIGNORE_END_MARKER
        ));
        return;
    }
    if status == "unsafe" {
        log_warn(&format!(
            "Skipped updating {}: target is a symlink or not a regular file",
            PC.cyan(".gitignore")
        ));
        return;
    }
    if status != "created" && status != "updated" {
        return;
    }
    let mut summary_parts: Vec<String> = Vec::new();
    if !added.is_empty() {
        summary_parts.push(format!("+{}", added.len()));
    }
    if !removed.is_empty() {
        summary_parts.push(format!("-{}", removed.len()));
    }
    let verb = match (status, dry_run) {
        ("created", true) => "Would create",
        ("created", false) => "Created",
        (_, true) => "Would update",
        _ => "Updated",
    };
    let suffix = if summary_parts.is_empty() {
        String::new()
    } else {
        format!(" {}", PC.dim(&format!("({})", summary_parts.join(", "))))
    };
    log_info(&format!("{verb} {}{suffix}", PC.cyan(".gitignore")));
}

pub fn apply_add_gitignore(cwd: &Path, written_paths: &[String]) -> Result<()> {
    let collected =
        crate::utils::gitignore::collect_installed_paths_for_gitignore(cwd, written_paths);
    if !collected.is_empty() {
        match crate::utils::gitignore::add_paths_to_gitignore(
            &crate::utils::gitignore::AddPathsToGitignoreOptions {
                cwd: cwd.to_path_buf(),
                paths: collected,
            },
        ) {
            Ok(result) => {
                log_gitignore_result(&result.status, &result.added, &result.removed, false)
            }
            Err(error) => {
                log_warn(&format!("Could not update .gitignore: {}", error.message));
            }
        }
    }
    Ok(())
}

pub fn apply_results_gitignore(cwd: &Path, successful_results: &[InstallResultRow]) -> Result<()> {
    let mut written_paths: Vec<String> = Vec::new();
    for result in successful_results {
        if result.skipped {
            if let Some(canonical) = &result.canonical_path {
                written_paths.push(canonical.clone());
            }
        } else {
            if let Some(canonical) = &result.canonical_path {
                written_paths.push(canonical.clone());
            }
            written_paths.push(result.path.clone());
        }
    }
    written_paths.retain(|p| !p.is_empty());
    apply_add_gitignore(cwd, &written_paths)
}

// PathBuf re-export anchor for callers building written-path lists.
pub fn canonical_path_string(path: PathBuf) -> String {
    path.to_string_lossy().into_owned()
}
