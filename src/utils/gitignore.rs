use crate::diagnostics::{Diagnostic, Result};
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum GitignoreMode {
    #[default]
    Off,
    Managed,
    All,
}

pub const GITIGNORE_START_MARKER: &str = "";
pub const GITIGNORE_END_MARKER: &str = "";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ManagedBlock {
    pub start_line: usize,
    pub end_line: usize,
    pub entries: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GitignoreRule {
    pub negated: bool,
    pub dir_only: bool,
    pub pattern: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SyncedSkillPath {
    pub rel_path: String,
    pub is_dir: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateSyncGitignoreResult {
    pub status: String,
    pub added: Vec<String>,
    pub removed: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AddPathsToGitignoreOptions {
    pub cwd: PathBuf,
    pub paths: Vec<SyncedSkillPath>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateSyncGitignoreOptions {
    pub cwd: PathBuf,
    pub mode: GitignoreMode,
    pub frozen: bool,
    pub dry_run: bool,
    pub current_paths: Vec<SyncedSkillPath>,
}
pub fn find_git_root(_cwd: &Path) -> Option<PathBuf> {
    todo!("port: utils::gitignore::find_git_root")
}
pub fn find_managed_block(_lines: &[String]) -> Option<ManagedBlock> {
    todo!("port: utils::gitignore::find_managed_block")
}
pub fn strip_managed_block(_content: &str) -> String {
    todo!("port: utils::gitignore::strip_managed_block")
}
pub fn update_managed_block(
    _existing_content: Option<&str>,
    _entries: &[String],
) -> Option<String> {
    todo!("port: utils::gitignore::update_managed_block")
}
pub fn compile_gitignore_rule(_raw_line: &str) -> GitignoreRule {
    todo!("port: utils::gitignore::compile_gitignore_rule")
}
pub fn parse_gitignore_rules(_content: &str) -> Vec<GitignoreRule> {
    todo!("port: utils::gitignore::parse_gitignore_rules")
}
pub fn format_gitignore_entry(_rel_path: &Path) -> String {
    todo!("port: utils::gitignore::format_gitignore_entry")
}
pub fn parse_managed_entry_path(_entry: &str) -> Option<String> {
    todo!("port: utils::gitignore::parse_managed_entry_path")
}
pub fn has_symlink_parent_dir(_dest: &Path, _cwd: &Path) -> bool {
    todo!("port: utils::gitignore::has_symlink_parent_dir")
}
pub fn collect_installed_paths_for_gitignore(
    _cwd: &Path,
    _paths: &[String],
) -> Vec<SyncedSkillPath> {
    todo!("port: utils::gitignore::collect_installed_paths_for_gitignore")
}
pub fn add_paths_to_gitignore(
    _options: &AddPathsToGitignoreOptions,
) -> Result<UpdateSyncGitignoreResult> {
    todo!("port: utils::gitignore::add_paths_to_gitignore")
}
pub fn update_sync_gitignore(
    _options: &UpdateSyncGitignoreOptions,
) -> Result<UpdateSyncGitignoreResult> {
    todo!("port: utils::gitignore::update_sync_gitignore")
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UserGitignoreChecker {
    pub cwd: PathBuf,
    pub git_root: Option<PathBuf>,
    pub cwd_gitignore_content: Option<String>,
}

impl UserGitignoreChecker {
    pub fn new(cwd: &Path, git_root: Option<&Path>, cwd_gitignore_content: Option<&str>) -> Self {
        todo!("port: utils::gitignore::UserGitignoreChecker::new")
    }
    pub fn is_path_ignored(&self, _rel_path: &str, _is_dir: bool) -> bool {
        todo!("port: utils::gitignore::UserGitignoreChecker::is_path_ignored")
    }
    pub fn is_covered_by_user_rules(&self, _rel_path: &str, _is_dir: bool) -> bool {
        todo!("port: utils::gitignore::UserGitignoreChecker::is_covered_by_user_rules")
    }
}
