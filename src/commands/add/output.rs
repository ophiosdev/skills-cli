use crate::commands::add::targets::InstallTarget;
use crate::diagnostics::{Diagnostic, Result};
use crate::types::{AgentType, InstallMode, Skill};
use std::collections::HashMap;
use std::path::Path;

pub const DONE_OUTRO: &str = "";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CategoryConflict {
    pub path: String,
    pub skills: Vec<String>,
}
pub type CategoryConflictMap = HashMap<String, Vec<CategoryConflict>>;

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
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstallResultRow {
    pub agent: String,
    pub path: String,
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
pub fn format_project_exclusive_prompt_message(_agent: AgentType, _skills: &[Skill]) -> String {
    todo!("port: commands::add::output::format_project_exclusive_prompt_message")
}
pub fn check_install_plan(
    _skill_names: &[String],
    _targets: &[InstallTarget],
    _is_global: bool,
) -> InstallPlan {
    todo!("port: commands::add::output::check_install_plan")
}
pub fn category_conflict_line(_target_name: &str, _conflict: &CategoryConflict) -> String {
    todo!("port: commands::add::output::category_conflict_line")
}
pub fn warn_category_conflicts(_conflicts_by_skill: &CategoryConflictMap) {
    todo!("port: commands::add::output::warn_category_conflicts")
}
pub fn build_target_summary_lines(
    _targets: &[InstallTarget],
    _install_mode: InstallMode,
    _is_global: bool,
) -> Vec<String> {
    todo!("port: commands::add::output::build_target_summary_lines")
}
pub fn build_summary_path_lines(
    _skill_name: &str,
    _targets: &[InstallTarget],
    _install_mode: InstallMode,
    _is_global: bool,
    _cwd: &Path,
) -> Vec<String> {
    todo!("port: commands::add::output::build_summary_path_lines")
}
pub fn render_install_summary(
    _items: &[SummaryItem],
    _targets: &[InstallTarget],
    _install_mode: InstallMode,
    _is_global: bool,
    _cwd: &Path,
) -> Vec<String> {
    todo!("port: commands::add::output::render_install_summary")
}
pub fn build_copy_result_lines(
    _skill_name: &str,
    _results: &[CopyResultRow],
    _cwd: &Path,
) -> Vec<String> {
    todo!("port: commands::add::output::build_copy_result_lines")
}
pub fn build_result_lines(_results: &[InstallResultRow]) -> Vec<String> {
    todo!("port: commands::add::output::build_result_lines")
}
pub fn log_auto_selected_skills(_entries: &[(String, Option<String>)]) {
    todo!("port: commands::add::output::log_auto_selected_skills")
}
pub fn show_skill_list(_entries: &[SkillListEntry], _outro_message: &str) {
    todo!("port: commands::add::output::show_skill_list")
}
pub fn start_update_notice(_is_global: bool, _installing_skills: &[(String, Option<String>)]) {
    todo!("port: commands::add::output::start_update_notice")
}
pub fn print_update_notice(_pending_notice: Option<String>) {
    todo!("port: commands::add::output::print_update_notice")
}
pub fn group_by_plugin(_skills: &[Skill]) -> Vec<(Option<String>, Vec<Skill>)> {
    todo!("port: commands::add::output::group_by_plugin")
}
pub fn push_by_plugin(_map: &mut HashMap<Option<String>, Vec<Skill>>, _skill: &Skill) {
    todo!("port: commands::add::output::push_by_plugin")
}
pub fn report_install_results(
    _results: &[InstallResultRow],
    _target_agents: &[AgentType],
    _is_global: bool,
    _cwd: &Path,
) {
    todo!("port: commands::add::output::report_install_results")
}
pub fn print_done(_update_notice: Option<String>) {
    todo!("port: commands::add::output::print_done")
}
pub fn finish_add_install(
    _results: &[InstallResultRow],
    _target_agents: &[AgentType],
    _is_global: bool,
    _cwd: &Path,
    _category_conflicts: &CategoryConflictMap,
) {
    todo!("port: commands::add::output::finish_add_install")
}
pub fn log_gitignore_result(_status: &str, _added: &[String], _removed: &[String], _dry_run: bool) {
    todo!("port: commands::add::output::log_gitignore_result")
}
pub fn apply_add_gitignore(_cwd: &Path, _written_paths: &[String]) -> Result<()> {
    todo!("port: commands::add::output::apply_add_gitignore")
}
pub fn apply_results_gitignore(
    _cwd: &Path,
    _successful_results: &[InstallResultRow],
) -> Result<()> {
    todo!("port: commands::add::output::apply_results_gitignore")
}
