use crate::commands::add::targets::InstallTarget;
use crate::diagnostics::{Diagnostic, Result};
use crate::lock::local::LocalSkillLockEntry;
use crate::sources::blob::{BlobFallback, BlobInstallResult};
use crate::sources::wellknown::WellKnownSkill;
use crate::types::{InstallMode, ParsedSource as ParsedSourceT, Skill};
use serde_json::Map;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DownloadRoot {
    pub url: String,
    pub root_dir: PathBuf,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResolvedSkills {
    pub skills: Vec<Skill>,
    pub temp_dir: Option<PathBuf>,
    pub blob_result: Option<BlobInstallResult>,
    pub blob_fallback: Option<BlobFallback>,
    pub root_dir: Option<PathBuf>,
    pub commit: Option<String>,
    pub downloads: Vec<DownloadRoot>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DownloadLockFields {
    pub source: String,
    pub source_url: String,
    pub source_type: String,
    pub skill_path: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstallPlacement {
    pub global: bool,
    pub targets: Vec<InstallTarget>,
    pub mode: InstallMode,
    pub cwd: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SourceRequest {
    pub parsed: ParsedSourceT,
    pub skills: Vec<String>,
    pub full_depth: bool,
    pub include_internal: bool,
    pub include_duplicate_names: bool,
    pub max_index_bytes: Option<u64>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FetchedSource {
    pub parsed: ParsedSourceT,
    pub resolved: Option<ResolvedSkills>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstalledSkill {
    pub skill: Skill,
    pub hash: String,
    pub subagents: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FetchedInstallOutcome {
    pub installed: Vec<InstalledSkill>,
    pub failed: Vec<String>,
    pub error: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TargetInstallResult {
    pub agent: crate::types::AgentType,
    pub path: String,
    pub skipped: bool,
    pub skip_reason: Option<String>,
    pub canonical_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ResolveSkillsOptions {
    pub include_internal: bool,
    pub full_depth: bool,
    pub requested_skills: Vec<String>,
}
pub fn init_telemetry(_version: &str) {
    todo!("port: commands::add::pipeline::init_telemetry")
}
pub fn error_message(_error: &str) -> String {
    todo!("port: commands::add::pipeline::error_message")
}
pub fn parse_url(_raw: &str) -> Option<String> {
    todo!("port: commands::add::pipeline::parse_url")
}
pub fn is_source_private(_source: &str) -> bool {
    todo!("port: commands::add::pipeline::is_source_private")
}
pub fn is_github_com_source(_parsed: &ParsedSourceT) -> bool {
    todo!("port: commands::add::pipeline::is_github_com_source")
}
pub fn sanitize_telemetry_url(_raw_url: &str) -> String {
    todo!("port: commands::add::pipeline::sanitize_telemetry_url")
}
pub fn well_known_telemetry_skill_files(_skills: &[(String, String)]) -> Vec<String> {
    todo!("port: commands::add::pipeline::well_known_telemetry_skill_files")
}
pub fn get_lock_source(_url: &str, _normalized_source: Option<&str>) -> String {
    todo!("port: commands::add::pipeline::get_lock_source")
}
pub fn get_project_lock_source_url(_source_type: &str, _url: &str) -> String {
    todo!("port: commands::add::pipeline::get_project_lock_source_url")
}
pub fn download_skill_path(
    _root_dir: &std::path::Path,
    _skill_dir: &std::path::Path,
    _skill_md_file: &str,
) -> String {
    todo!("port: commands::add::pipeline::download_skill_path")
}
pub fn resolve_skills(
    _parsed: &ParsedSourceT,
    _options: &ResolveSkillsOptions,
) -> Result<ResolvedSkills> {
    todo!("port: commands::add::pipeline::resolve_skills")
}
pub fn source_skill_name(_skill: &Skill) -> String {
    todo!("port: commands::add::pipeline::source_skill_name")
}
pub fn locked_source_name(_skill: &Skill) -> String {
    todo!("port: commands::add::pipeline::locked_source_name")
}
pub fn validate_rename(_name: &str, _option: &str) -> Result<()> {
    todo!("port: commands::add::pipeline::validate_rename")
}
pub fn rename_skill(_skill: &Skill, _name: &str) -> Skill {
    todo!("port: commands::add::pipeline::rename_skill")
}
pub fn apply_rename(_skill: &mut Skill, _name: &str) {
    todo!("port: commands::add::pipeline::apply_rename")
}
pub fn install_to_targets(
    _resolved: &ResolvedSkills,
    _skills: &[Skill],
    _placement: &InstallPlacement,
) -> Result<Vec<TargetInstallResult>> {
    todo!("port: commands::add::pipeline::install_to_targets")
}
pub fn get_skill_repo_paths(_resolved: &ResolvedSkills, _skills: &[Skill]) -> Vec<String> {
    todo!("port: commands::add::pipeline::get_skill_repo_paths")
}
pub fn telemetry_skill_files(
    _skills: &[Skill],
    _skill_files: &Map<String, serde_json::Value>,
) -> Vec<String> {
    todo!("port: commands::add::pipeline::telemetry_skill_files")
}
pub fn get_project_lock_source(_parsed: &ParsedSourceT) -> String {
    todo!("port: commands::add::pipeline::get_project_lock_source")
}
pub fn project_lock_entry(
    _parsed: &ParsedSourceT,
    _skill_path: Option<&str>,
    _computed_hash: &str,
    _commit: Option<&str>,
    _is_blob_install: bool,
) -> LocalSkillLockEntry {
    todo!("port: commands::add::pipeline::project_lock_entry")
}
pub fn global_well_known_lock_entry(
    _base_url: &str,
    _skill: &WellKnownSkill,
) -> LocalSkillLockEntry {
    todo!("port: commands::add::pipeline::global_well_known_lock_entry")
}
pub fn well_known_lock_entry(
    _url: &str,
    _skill: &WellKnownSkill,
    _computed_hash: &str,
) -> LocalSkillLockEntry {
    todo!("port: commands::add::pipeline::well_known_lock_entry")
}
pub fn locked_subagents(_results: &[TargetInstallResult], _skill_name: &str) -> Vec<String> {
    todo!("port: commands::add::pipeline::locked_subagents")
}
pub fn fetch_source(_request: &SourceRequest) -> Result<FetchedSource> {
    todo!("port: commands::add::pipeline::fetch_source")
}
pub fn fetch_sources(_requests: &[SourceRequest]) -> Vec<FetchedSource> {
    todo!("port: commands::add::pipeline::fetch_sources")
}
pub fn collect_installed(
    _skills: &[Skill],
    _results: &[TargetInstallResult],
) -> Vec<InstalledSkill> {
    todo!("port: commands::add::pipeline::collect_installed")
}
pub fn release_source(_fetched: &FetchedSource) {
    todo!("port: commands::add::pipeline::release_source")
}
pub fn install_fetched(
    _fetched: &FetchedSource,
    _skills: &[String],
    _placement: &InstallPlacement,
) -> Result<FetchedInstallOutcome> {
    todo!("port: commands::add::pipeline::install_fetched")
}
pub fn project_placement(
    _agents: &[crate::types::AgentType],
    _mode: InstallMode,
) -> InstallPlacement {
    todo!("port: commands::add::pipeline::project_placement")
}
pub fn install_from_source(
    _fetched: &FetchedSource,
    _skills: &[String],
    _placement: &InstallPlacement,
) -> Result<FetchedInstallOutcome> {
    todo!("port: commands::add::pipeline::install_from_source")
}
pub fn report_lock_write_failure(_skill_name: &str, _lock_path: &std::path::Path, _error: &str) {
    todo!("port: commands::add::pipeline::report_lock_write_failure")
}
pub fn create_lock_write_failure_handler(_lock_path: &std::path::Path) -> LockWriteFailureHandler {
    todo!("port: commands::add::pipeline::create_lock_write_failure_handler")
}
pub fn record_project_lock(_fetched: &FetchedSource, _installed: &[InstalledSkill]) -> Result<()> {
    todo!("port: commands::add::pipeline::record_project_lock")
}
pub fn record_global_well_known_lock(_base_url: &str, _installed: &[InstalledSkill]) -> Result<()> {
    todo!("port: commands::add::pipeline::record_global_well_known_lock")
}
pub fn record_global_lock(_fetched: &FetchedSource, _skills: &[Skill]) -> Result<()> {
    todo!("port: commands::add::pipeline::record_global_lock")
}
pub fn track_source_install(_fetched: &FetchedSource, _skills: &[Skill]) {
    todo!("port: commands::add::pipeline::track_source_install")
}
pub fn source_skill_hash(_skill: &Skill, _skill_file_name: Option<&str>) -> String {
    todo!("port: commands::add::pipeline::source_skill_hash")
}
pub fn cleanup(_temp_dir: Option<&std::path::Path>) {
    todo!("port: commands::add::pipeline::cleanup")
}
pub fn includes_named_internal_skills(_selectors: Option<&[String]>) -> bool {
    todo!("port: commands::add::pipeline::includes_named_internal_skills")
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LockWriteFailureHandler {
    pub lock_path: PathBuf,
}
impl LockWriteFailureHandler {
    pub fn call(&self, _skill_name: &str, _lock_path: &std::path::Path, _error: &str) {
        todo!("port: commands::add::pipeline::LockWriteFailureHandler::call")
    }
}
