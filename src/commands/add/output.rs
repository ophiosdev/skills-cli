//! Summary/result rendering and .gitignore application, port of
//! `commands/add/output`.

use crate::agents::definitions::{agents, is_universal_agent, reads_canonical_globally};
use crate::agents::installer::{
    find_category_dir_skills, get_canonical_path, get_install_path, is_skill_installed,
    InstallOptions,
};
use crate::diagnostics::{warn, Diagnostic, Result};
use crate::skills::pipeline::{note_exit_code, TargetInstallResult};
use crate::skills::targets::{
    clack_outro, format_rail_section, log_error, log_info, log_message, log_step, log_success,
    log_warn, out_line, print_confirmation_note, target_display_name, target_key, InstallTarget,
};
use crate::types::{AgentType, InstallMode, Skill};
use crate::ui::color::PC;
use crate::ui::format::{
    format_display_path, format_list, kebab_to_title, pluralize, shorten_path,
};
use std::collections::{HashMap, HashSet};
use std::io::{IsTerminal, Write};
use std::path::{Path, PathBuf};

pub fn done_outro() -> String {
    format!(
        "{}{}",
        PC.green("Done!"),
        PC.dim(" Review skills before use; they run with full agent permissions.")
    )
}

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

/// Label, label color, items, suffix.
type LabeledLine<'a> = (&'a str, fn(&str) -> String, &'a [String], &'a str);

const GREEN: fn(&str) -> String = |text| PC.green(text);
const YELLOW: fn(&str) -> String = |text| PC.yellow(text);
const DIM: fn(&str) -> String = |text| PC.dim(text);

fn format_labeled_lines(rows: &[LabeledLine]) -> Vec<String> {
    const MAX_SHOW: usize = 3;
    rows.iter()
        .filter(|(_, _, items, _)| !items.is_empty())
        .map(|(label, color, items, suffix)| {
            let count = if items.len() > MAX_SHOW {
                PC.dim(&format!(" ({})", items.len()))
            } else {
                String::new()
            };
            format!(
                "  {}{count}{} {}{suffix}",
                color(label),
                color(":"),
                format_list(items, MAX_SHOW)
            )
        })
        .collect()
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
    let mode_label = if install_mode == InstallMode::Symlink {
        "symlink"
    } else {
        "copy"
    };
    let subagent_names: Vec<String> = targets
        .iter()
        .filter(|t| t.subagent.is_some())
        .map(|t| target_display_name(t))
        .collect();
    format_labeled_lines(&[
        ("universal", GREEN, &universal, ""),
        (mode_label, DIM, &symlinked, ""),
        ("copy", DIM, &subagent_names, ""),
    ])
}

/// Distinct destination folders of one skill, in target order.
fn dest_paths(
    skill_name: &str,
    targets: &[InstallTarget],
    install_mode: InstallMode,
    is_global: bool,
    cwd: &Path,
) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = Vec::new();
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
        if !out.contains(&dest) {
            out.push(dest);
        }
    }
    out
}

pub fn build_summary_path_lines(
    skill_name: &str,
    targets: &[InstallTarget],
    install_mode: InstallMode,
    is_global: bool,
    cwd: &Path,
) -> Vec<String> {
    let mut lines: Vec<String> = dest_paths(skill_name, targets, install_mode, is_global, cwd)
        .iter()
        .map(|dest| PC.cyan(&shorten_path(dest, cwd)))
        .collect();
    if lines.len() > 4 {
        let more = PC.dim(&format!("… +{} more paths", lines.len() - 3));
        lines.truncate(3);
        lines.push(more);
    }
    lines
}

/// The lines every group has in common, when there are several equal groups.
fn common_lines(groups: &[&Vec<String>]) -> Option<Vec<String>> {
    let first = *groups.first()?;
    (groups.len() > 1 && !first.is_empty() && groups.iter().all(|lines| *lines == first))
        .then(|| first.clone())
}

fn count_overwritten_skills(plan: &InstallPlan) -> usize {
    plan.overwrite_status
        .iter()
        .filter(|(skill_name, by_target)| {
            let conflicts = plan.category_conflicts.get(*skill_name);
            by_target.iter().any(|(key, overwrites)| {
                *overwrites && !conflicts.is_some_and(|m| m.contains_key(key))
            })
        })
        .count()
}

pub fn format_confirm_proceed_message(plan: &InstallPlan, has_flagged_risk: bool) -> String {
    if has_flagged_risk {
        return "Security findings flagged above. Proceed with installation anyway?".to_string();
    }
    match count_overwritten_skills(plan) {
        0 => "Proceed with installation?".to_string(),
        count => format!(
            "Proceed with installation? ({} will be overwritten)",
            pluralize(count, "existing skill")
        ),
    }
}

/// Entries grouped by folder label, both in first-seen order.
fn push_by_dir<T>(by_dir: &mut Vec<(String, Vec<T>)>, dir: String, entry: T) {
    match by_dir.iter_mut().find(|(label, _)| *label == dir) {
        Some((_, bucket)) => bucket.push(entry),
        None => by_dir.push((dir, vec![entry])),
    }
}

/// Folder and leaf name of a skill path, as shown in the summary tree.
fn split_display_path(path: &Path, cwd: &Path) -> (String, String) {
    (
        path.parent()
            .map(|dir| format_display_path(dir, cwd))
            .unwrap_or_default(),
        path.file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_default(),
    )
}

/// Dimmed plugin title aligned after the longest leaf name.
fn plugin_suffix(plugin: Option<&str>, leaf: &str, max_leaf_width: usize) -> String {
    plugin.map_or_else(String::new, |plugin| {
        let gap = (max_leaf_width + 2).saturating_sub(leaf.chars().count());
        format!(
            "{}{}",
            " ".repeat(gap.max(2)),
            PC.dim(&kebab_to_title(plugin))
        )
    })
}

fn max_width<'a>(names: impl Iterator<Item = &'a String>) -> usize {
    names.map(|name| name.chars().count()).max().unwrap_or(0)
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

/// Items ordered by plugin group, ungrouped ones last.
fn order_by_plugin<'a, T>(
    items: &'a [T],
    plugin_of: impl Fn(&'a T) -> Option<&'a str>,
) -> Vec<&'a T> {
    let (groups, ungrouped) = group_items(items, plugin_of);
    groups
        .into_iter()
        .flat_map(|(_, group)| group)
        .chain(ungrouped)
        .collect()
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
    let (plan, lines) =
        build_install_summary(items, targets, install_mode, is_global, cwd, by_plugin);
    print_confirmation_note(&lines.join("\n"), "Installation Summary", interactive);
    let _ = std::io::stdout().flush();
    plan
}

/// The install plan and the summary tree that describes it.
pub fn build_install_summary(
    items: &[SummaryItem],
    targets: &[InstallTarget],
    install_mode: InstallMode,
    is_global: bool,
    cwd: &Path,
    by_plugin: bool,
) -> (InstallPlan, Vec<String>) {
    struct TreeEntry<'a> {
        leaf: String,
        extra_paths: Vec<String>,
        plugin: Option<&'a str>,
        details: Vec<String>,
    }

    let skill_names: Vec<&str> = items.iter().map(|i| i.name.as_str()).collect();
    let plan = check_install_plan(&skill_names, targets, is_global);
    let ordered: Vec<&SummaryItem> = if by_plugin {
        order_by_plugin(items, |item: &SummaryItem| item.plugin_name.as_deref())
    } else {
        items.iter().collect()
    };

    let planned: Vec<(Vec<&InstallTarget>, Vec<String>)> = ordered
        .iter()
        .map(|item| {
            let conflicts = plan.category_conflicts.get(&item.name);
            let planned_targets: Vec<&InstallTarget> = targets
                .iter()
                .filter(|t| !conflicts.is_some_and(|m| m.contains_key(&target_key(t))))
                .collect();
            let lines = build_target_summary_lines(&planned_targets, install_mode, is_global);
            (planned_targets, lines)
        })
        .collect();

    // Agent lines that apply to every skill are shown once, below the tree.
    let shared_agent_lines = match (ordered.as_slice(), planned.as_slice()) {
        ([item], [(_, lines)]) => {
            let has_conflict = plan
                .category_conflicts
                .get(&item.name)
                .is_some_and(|m| !m.is_empty());
            let overwrites = plan
                .overwrite_status
                .get(&item.name)
                .is_some_and(|m| m.values().any(|overwrites| *overwrites));
            (!lines.is_empty() && !has_conflict && !overwrites).then(|| lines.clone())
        }
        _ => common_lines(&planned.iter().map(|(_, lines)| lines).collect::<Vec<_>>()),
    };

    let mut by_dir: Vec<(String, Vec<TreeEntry>)> = Vec::new();
    for (item, (planned_targets, agent_lines)) in ordered.iter().zip(&planned) {
        let paths = dest_paths(&item.name, targets, install_mode, is_global, cwd);
        let (dir, leaf) = match paths.first() {
            Some(path) => split_display_path(path, cwd),
            None => (String::new(), item.name.clone()),
        };
        let conflicts = plan.category_conflicts.get(&item.name);
        let overwrites = plan.overwrite_status.get(&item.name);
        let overwriting: Vec<String> = planned_targets
            .iter()
            .filter(|t| overwrites.is_some_and(|m| m.get(&target_key(t)) == Some(&true)))
            .map(|t| target_display_name(t))
            .collect();

        let mut details = Vec::new();
        if shared_agent_lines.is_none() {
            details.extend(agent_lines.iter().cloned());
        }
        details.extend(item.extra.iter().cloned());
        details.extend(format_labeled_lines(&[(
            "overwrites",
            YELLOW,
            &overwriting,
            "",
        )]));
        for target in targets {
            if let Some(conflict) = conflicts.and_then(|m| m.get(&target_key(target))) {
                details.push(category_conflict_line(
                    &target_display_name(target),
                    conflict,
                ));
            }
        }
        let entry = TreeEntry {
            leaf,
            extra_paths: paths
                .iter()
                .skip(1)
                .map(|path| format_display_path(path, cwd))
                .collect(),
            plugin: item.plugin_name.as_deref().filter(|_| by_plugin),
            details,
        };
        push_by_dir(&mut by_dir, dir, entry);
    }

    let mut lines: Vec<String> = Vec::new();
    for (dir_index, (dir, entries)) in by_dir.iter().enumerate() {
        if dir_index > 0 {
            lines.push(String::new());
        }
        if !dir.is_empty() {
            lines.push(PC.dim(dir));
        }
        let max_leaf_width = max_width(entries.iter().map(|entry| &entry.leaf));
        for (index, entry) in entries.iter().enumerate() {
            if index > 0 && (shared_agent_lines.is_none() || !entry.details.is_empty()) {
                lines.push(String::new());
            }
            lines.push(format!(
                "  {}{}",
                PC.cyan(&entry.leaf),
                plugin_suffix(entry.plugin, &entry.leaf, max_leaf_width)
            ));
            let extra = &entry.extra_paths;
            let shown = if extra.len() <= 3 { extra.len() } else { 2 };
            for path in &extra[..shown] {
                lines.push(format!("    {}", PC.dim(&format!("+ {path}"))));
            }
            if extra.len() > shown {
                let more = format!("… +{} more paths", extra.len() - shown);
                lines.push(format!("    {}", PC.dim(&more)));
            }
            lines.extend(entry.details.iter().map(|line| format!("  {line}")));
        }
    }
    if let Some(shared) = shared_agent_lines {
        lines.push(String::new());
        lines.extend(shared.iter().map(|line| line.trim_start().to_string()));
    }

    (plan, lines)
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
            seen_paths.push(short_path);
        }
    }
    let shown = if seen_paths.len() <= 4 {
        seen_paths.len()
    } else {
        3
    };
    for short_path in &seen_paths[..shown] {
        lines.push(format!("  {} {short_path}", PC.dim("→")));
    }
    if seen_paths.len() > shown {
        let more = format!("… +{} more paths", seen_paths.len() - shown);
        lines.push(format!("  {}", PC.dim(&more)));
    }
    let suffix = skipped_dir_suffix();
    lines.extend(format_labeled_lines(&[(
        "skipped",
        YELLOW,
        &skipped_agents,
        &suffix,
    )]));
    lines
}

pub fn build_result_lines(
    results: &[&InstallResultRow],
    target_agents: &[AgentType],
    is_global: bool,
    failed_agents: &HashSet<&str>,
) -> Vec<String> {
    let (universal, symlinked) = split_agents_by_canonical(target_agents, is_global);
    let installed_universal: Vec<String> = universal
        .iter()
        .filter(|name| !failed_agents.contains(name.as_str()))
        .cloned()
        .collect();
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
        ("universal", GREEN, &installed_universal, ""),
        ("symlinked", DIM, &symlinked_agents, ""),
        ("copied", YELLOW, &copied_agents, ""),
        ("skipped", YELLOW, &skipped_agents, &suffix),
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
    let options = crate::utils::update_notice::UpdateNoticeOptions { cwd: None, exclude };
    match std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        crate::utils::update_notice::get_update_notice(is_global, &options)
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

/// The tree of installed skills below the `Installed N skills` title. Empty
/// when no result succeeded.
pub fn build_install_result_lines(
    results: &[InstallResultRow],
    target_agents: &[AgentType],
    is_global: bool,
    cwd: &Path,
) -> Vec<String> {
    let successful: Vec<&InstallResultRow> = results.iter().filter(|r| r.success).collect();
    let failed: Vec<&InstallResultRow> = results.iter().filter(|r| !r.success).collect();
    // One entry per skill drives the tree: its first result that names a
    // canonical folder, else its first result.
    let mut skill_order: Vec<&str> = Vec::new();
    let mut by_skill: HashMap<&str, Vec<&InstallResultRow>> = HashMap::new();
    for r in &successful {
        let rows = by_skill.entry(r.skill.as_str()).or_default();
        if rows.is_empty() {
            skill_order.push(r.skill.as_str());
        }
        rows.push(r);
    }
    let representatives: Vec<InstallResultRow> = skill_order
        .iter()
        .map(|skill| {
            let rows = &by_skill[skill];
            let row = rows
                .iter()
                .find(|r| r.canonical_path.is_some())
                .unwrap_or(&rows[0]);
            (*row).clone()
        })
        .collect();

    let symlink_details: Vec<(&str, Vec<String>)> = representatives
        .iter()
        .filter(|r| r.mode != "copy")
        .map(|r| {
            let failed_agents: HashSet<&str> = failed
                .iter()
                .filter(|f| f.skill == r.skill)
                .map(|f| f.agent.as_str())
                .collect();
            let rows = &by_skill[r.skill.as_str()];
            (
                r.skill.as_str(),
                build_result_lines(rows, target_agents, is_global, &failed_agents),
            )
        })
        .collect();
    let shared_details = if symlink_details.len() == representatives.len() {
        common_lines(&symlink_details.iter().map(|(_, l)| l).collect::<Vec<_>>())
    } else {
        None
    };

    let mut by_dir: Vec<(String, Vec<(String, &InstallResultRow)>)> = Vec::new();
    let mut copied: Vec<&InstallResultRow> = Vec::new();
    for row in order_by_plugin(&representatives, |r: &InstallResultRow| {
        r.plugin_name.as_deref()
    }) {
        if row.mode == "copy" {
            copied.push(row);
            continue;
        }
        let (dir, leaf) = match &row.canonical_path {
            Some(path) => split_display_path(Path::new(path), cwd),
            None => (String::new(), row.skill.clone()),
        };
        push_by_dir(&mut by_dir, dir, (leaf, row));
    }

    let mut lines: Vec<String> = Vec::new();
    for (dir, entries) in &by_dir {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        if !dir.is_empty() {
            lines.push(PC.dim(dir));
        }
        let max_leaf_width = max_width(entries.iter().map(|(leaf, _)| leaf));
        for (index, (leaf, row)) in entries.iter().enumerate() {
            if index > 0 && shared_details.is_none() {
                lines.push(String::new());
            }
            let suffix = plugin_suffix(row.plugin_name.as_deref(), leaf, max_leaf_width);
            lines.push(format!("  {} {leaf}{suffix}", PC.green("✓")));
            if shared_details.is_none() {
                let details = symlink_details
                    .iter()
                    .find(|(skill, _)| *skill == row.skill);
                for line in details.map_or(&[][..], |(_, lines)| lines.as_slice()) {
                    lines.push(format!("  {line}"));
                }
            }
        }
    }
    for row in copied {
        if !lines.is_empty() {
            lines.push(String::new());
        }
        let rows: Vec<CopyResultRow> = by_skill[row.skill.as_str()]
            .iter()
            .map(|r| CopyResultRow {
                agent: r.agent.clone(),
                path: r.path.clone(),
                skip_reason: r.skip_reason.clone(),
            })
            .collect();
        lines.extend(build_copy_result_lines(&row.skill, &rows, cwd));
    }
    if let Some(shared) = shared_details {
        lines.push(String::new());
        lines.extend(shared.iter().map(|line| line.trim_start().to_string()));
    }
    lines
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
        let lines = build_install_result_lines(results, target_agents, is_global, cwd);
        let installed: HashSet<&str> = successful.iter().map(|r| r.skill.as_str()).collect();
        let title = PC.green(&format!(
            "Installed {}",
            pluralize(installed.len(), "skill")
        ));
        log_success(&format_rail_section(&title, &lines.join("\n")));
        let _ = std::io::stdout().flush();

        let mut symlink_failures: Vec<String> = Vec::new();
        for r in &successful {
            if r.mode == "symlink" && r.symlink_failed && !symlink_failures.contains(&r.agent) {
                symlink_failures.push(r.agent.clone());
            }
        }
        if !symlink_failures.is_empty() {
            log_warn(&format!(
                "{}\n{}",
                PC.yellow(&format!(
                    "Symlinks failed for: {}",
                    format_list(&symlink_failures, 5)
                )),
                PC.dim(
                    "Files were copied instead. On Windows, enable Developer Mode for symlink support."
                )
            ));
        }
    }

    if !failed.is_empty() {
        let mut lines = vec![PC.red(&format!("Failed to install {}", failed.len()))];
        lines.extend(failed.iter().map(|result| {
            format!(
                "{} {} → {}: {}",
                PC.red("✗"),
                result.skill,
                result.agent,
                PC.dim(result.error.as_deref().unwrap_or(""))
            )
        }));
        log_error(&lines.join("\n"));
        note_exit_code(1);
    }
}

pub fn print_done(update_notice: Option<String>) {
    print_update_notice(update_notice);
    clack_outro(&done_outro());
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
