use crate::diagnostics::{Diagnostic, Result};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;

pub const BLOB_ALLOWED_REPOS: &[&str] = &[];

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SkillSnapshotFile {
    pub path: String,
    pub contents: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SkillDownloadResponse {
    pub files: Vec<SkillSnapshotFile>,
    pub hash: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BlobSkill {
    pub files: Vec<SkillSnapshotFile>,
    pub executables: HashSet<String>,
    pub snapshot_hash: String,
    pub repo_path: String,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct TreeEntry {
    pub path: String,
    #[serde(rename = "type")]
    pub ty: String,
    pub sha: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub size: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct RepoTree {
    pub sha: String,
    pub branch: String,
    pub tree: Vec<TreeEntry>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct GitHubRepoInfo {
    pub private: Option<bool>,
    pub full_name: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BlobInstallResult {
    pub skills: Vec<BlobSkill>,
    pub tree: RepoTree,
    pub commit: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum BlobFallbackReason {
    NotAllowed,
    NotFound,
    Private,
    TreeUnavailable,
    NoSkills,
    Other(String),
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BlobFallback {
    pub reason: Option<BlobFallbackReason>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TryBlobInstallOptions {
    pub subpath: Option<String>,
    pub skill_filter: Option<String>,
}
pub fn to_skill_slug(_name: &str) -> String {
    todo!("port: sources::blob::to_skill_slug")
}
pub fn reset_repo_tree_auth_state() {
    todo!("port: sources::blob::reset_repo_tree_auth_state")
}
pub fn fetch_repo_info(_owner_repo: &str, _fresh: bool) -> Result<Option<GitHubRepoInfo>> {
    todo!("port: sources::blob::fetch_repo_info")
}
pub fn fetch_repo_tree(_owner_repo: &str, _r: Option<&str>) -> Result<RepoTree> {
    todo!("port: sources::blob::fetch_repo_tree")
}
pub fn fetch_gitea_repo_tree(
    _origin: &str,
    _owner_repo: &str,
    _r: Option<&str>,
) -> Result<RepoTree> {
    todo!("port: sources::blob::fetch_gitea_repo_tree")
}
pub fn fetch_tree_commit(_owner_repo: &str, _tree: &RepoTree) -> Result<Option<String>> {
    todo!("port: sources::blob::fetch_tree_commit")
}
pub fn get_skill_folder_hash_from_tree(_tree: &RepoTree, _skill_path: &str) -> Option<String> {
    todo!("port: sources::blob::get_skill_folder_hash_from_tree")
}
pub fn find_skill_md_paths(
    _tree: &RepoTree,
    _subpath: Option<&str>,
    _extra_containers: &[String],
) -> Vec<String> {
    todo!("port: sources::blob::find_skill_md_paths")
}
pub fn try_blob_install(
    _owner_repo: &str,
    _options: &TryBlobInstallOptions,
) -> Result<Option<BlobInstallResult>> {
    todo!("port: sources::blob::try_blob_install")
}
