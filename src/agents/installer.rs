use crate::diagnostics::{Diagnostic, Result};
use crate::sources::blob::BlobSkill;
use crate::sources::wellknown::WellKnownSkill;
use crate::types::{AgentType, InstallMode, Skill};
use std::path::{Path, PathBuf};

pub use crate::skills::sanitize::sanitize_name;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstallOptions {
    pub global: bool,
    pub cwd: Option<PathBuf>,
    pub subagent: Option<String>,
    pub mode: Option<InstallMode>,
    pub create_missing_agent_root: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstalledTarget {
    pub agent: AgentType,
    pub path: String,
    pub mode: String,
    pub canonical_path: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstalledSkill {
    pub name: String,
    pub description: String,
    pub path: String,
    pub canonical_path: String,
    pub scope: String,
    pub agents: Vec<AgentType>,
    pub targets: Vec<InstalledTarget>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstallResult {
    pub success: bool,
    pub path: String,
    pub canonical_path: Option<String>,
    pub mode: String,
    pub skipped: bool,
    pub skip_reason: Option<String>,
    pub symlink_failed: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ListInstalledOptions {
    pub global: bool,
    pub cwd: Option<PathBuf>,
    pub agent_filter: Vec<AgentType>,
}
pub fn paths_overlap(_path_a: &Path, _path_b: &Path) -> bool {
    todo!("port: agents::installer::paths_overlap")
}
pub fn should_skip_project_agent_dir(
    _agent_type: AgentType,
    _is_global: bool,
    _cwd: &Path,
    _create_missing_agent_root: bool,
) -> bool {
    todo!("port: agents::installer::should_skip_project_agent_dir")
}
pub fn is_dir_entry_or_symlink_to_dir(_entry: &Path) -> bool {
    todo!("port: agents::installer::is_dir_entry_or_symlink_to_dir")
}
pub fn get_canonical_skills_dir(_global: bool, _cwd: Option<&Path>) -> PathBuf {
    todo!("port: agents::installer::get_canonical_skills_dir")
}
pub fn get_agent_base_dir(
    _agent_type: AgentType,
    _global: bool,
    _cwd: Option<&Path>,
    _subagent: Option<&str>,
) -> PathBuf {
    todo!("port: agents::installer::get_agent_base_dir")
}
pub fn find_category_dir_skills(_path: &Path) -> Vec<String> {
    todo!("port: agents::installer::find_category_dir_skills")
}
pub fn resolve_parent_symlinks(_path: &Path) -> PathBuf {
    todo!("port: agents::installer::resolve_parent_symlinks")
}
pub fn install_skill_for_agent(
    _skill: &Skill,
    _agent_type: AgentType,
    _options: &InstallOptions,
) -> Result<PathBuf> {
    todo!("port: agents::installer::install_skill_for_agent")
}
pub fn set_installed_skill_name(_path: &Path, _name: &str) -> Result<()> {
    todo!("port: agents::installer::set_installed_skill_name")
}
pub fn copy_directory(_src: &Path, _dest: &Path, _agent_type: Option<AgentType>) -> Result<()> {
    todo!("port: agents::installer::copy_directory")
}
pub fn is_skill_installed(
    _skill_name: &str,
    _agent_type: AgentType,
    _options: &InstallOptions,
) -> bool {
    todo!("port: agents::installer::is_skill_installed")
}
pub fn get_install_path(
    _skill_name: &str,
    _agent_type: AgentType,
    _options: &InstallOptions,
) -> PathBuf {
    todo!("port: agents::installer::get_install_path")
}
pub fn get_canonical_path(_skill_name: &str, _options: &InstallOptions) -> PathBuf {
    todo!("port: agents::installer::get_canonical_path")
}
pub fn install_well_known_skill_for_agent(
    _skill: &WellKnownSkill,
    _agent_type: AgentType,
    _options: &InstallOptions,
) -> Result<PathBuf> {
    todo!("port: agents::installer::install_well_known_skill_for_agent")
}
pub fn install_blob_skill_for_agent(
    _skill: &BlobSkill,
    _agent_type: AgentType,
    _options: &InstallOptions,
) -> Result<PathBuf> {
    todo!("port: agents::installer::install_blob_skill_for_agent")
}
pub fn list_installed_skills(_options: &ListInstalledOptions) -> Vec<InstalledSkill> {
    todo!("port: agents::installer::list_installed_skills")
}
