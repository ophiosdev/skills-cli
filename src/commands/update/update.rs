use crate::diagnostics::{Diagnostic, Result};
use crate::lock::global::SkillLockEntry;
use crate::types::SkillsConfig;
use serde::{Deserialize, Serialize};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Default)]
pub enum UpdateScope {
    #[default]
    All,
    Global,
    Project,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateCheckOptions {
    pub global: bool,
    pub project: bool,
    pub yes: bool,
    pub prune: bool,
    pub discover: bool,
    pub bypass_audit: bool,
    pub audit: bool,
    pub no_telemetry: bool,
    pub no_config: bool,
    pub source: Option<String>,
    pub skills: Vec<String>,
    pub report_outdated: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SkippedSkill {
    pub name: String,
    pub reason: String,
    #[serde(rename = "sourceUrl")]
    pub source_url: String,
    #[serde(rename = "sourceType")]
    pub source_type: String,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WellKnownUpdateItem {
    pub name: String,
    pub skill_name: Option<String>,
    pub digest: String,
    pub subagents: Vec<String>,
    pub install_mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct WellKnownCheckResult {
    pub outdated: Vec<String>,
}
pub fn parse_update_options(_args: &[String]) -> Result<UpdateCheckOptions> {
    todo!("port: commands::update::update::parse_update_options")
}
pub fn has_project_skills(_cwd: Option<&Path>) -> bool {
    todo!("port: commands::update::update::has_project_skills")
}
pub fn resolve_update_scope(_options: &UpdateCheckOptions) -> UpdateScope {
    todo!("port: commands::update::update::resolve_update_scope")
}
pub fn matches_skill_filter(_name: &str, _filter: Option<&[String]>) -> bool {
    todo!("port: commands::update::update::matches_skill_filter")
}
pub fn get_skip_reason(_entry: &SkillLockEntry) -> Option<String> {
    todo!("port: commands::update::update::get_skip_reason")
}
pub fn get_install_source(_skill: &SkippedSkill) -> String {
    todo!("port: commands::update::update::get_install_source")
}
pub fn print_skipped_skills(_skipped: &[SkippedSkill]) {
    todo!("port: commands::update::update::print_skipped_skills")
}
pub fn check_well_known_for_updates(
    _base_url: &str,
    _items: &[WellKnownUpdateItem],
) -> Result<WellKnownCheckResult> {
    todo!("port: commands::update::update::check_well_known_for_updates")
}
pub fn pin_project_skill_commits(_names: &[String], _cwd: &Path) -> Result<()> {
    todo!("port: commands::update::update::pin_project_skill_commits")
}
pub fn update_global_skills(_options: &UpdateCheckOptions) -> Result<i32> {
    todo!("port: commands::update::update::update_global_skills")
}
pub fn update_project_skills(_options: &UpdateCheckOptions) -> Result<i32> {
    todo!("port: commands::update::update::update_project_skills")
}
pub fn run_update(_args: &[String], _mode: &str) -> Result<i32> {
    todo!("port: commands::update::update::run_update")
}
