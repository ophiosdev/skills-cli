use crate::diagnostics::{Diagnostic, Result};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GitHubRepoUrl {
    pub owner: String,
    pub repo: String,
    pub slug: String,
    pub ssh_url: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct CloneOptions {
    pub subpath: Option<String>,
}
pub fn is_commit_sha(_r: &str) -> bool {
    todo!("port: sources::git::is_commit_sha")
}
pub fn is_missing_ref_error(_message: &str) -> bool {
    todo!("port: sources::git::is_missing_ref_error")
}
pub fn is_github_sso_auth_error(_message: &str) -> bool {
    todo!("port: sources::git::is_github_sso_auth_error")
}
pub fn parse_github_repo_url(_url: &str) -> Option<GitHubRepoUrl> {
    todo!("port: sources::git::parse_github_repo_url")
}
pub fn is_github_https_clone_url(_url: &str) -> bool {
    todo!("port: sources::git::is_github_https_clone_url")
}
pub fn normalize_sparse_subpath(_subpath: Option<&str>) -> Option<String> {
    todo!("port: sources::git::normalize_sparse_subpath")
}
pub fn clone_repo(_url: &str, _r: Option<&str>, _options: &CloneOptions) -> Result<PathBuf> {
    todo!("port: sources::git::clone_repo")
}
pub fn get_git_tree_hash(_repo_dir: &std::path::Path, _skill_path: &str) -> Result<Option<String>> {
    todo!("port: sources::git::get_git_tree_hash")
}
pub fn get_head_commit(_repo_dir: &std::path::Path) -> Result<Option<String>> {
    todo!("port: sources::git::get_head_commit")
}
pub fn get_remote_head_commit(_url: &str, _r: Option<&str>) -> Result<Option<String>> {
    todo!("port: sources::git::get_remote_head_commit")
}
pub fn is_git_path_missing(_repo_dir: &std::path::Path, _path: &str) -> bool {
    todo!("port: sources::git::is_git_path_missing")
}
pub fn cleanup_temp_dir(_dir: &std::path::Path) -> Result<()> {
    todo!("port: sources::git::cleanup_temp_dir")
}
