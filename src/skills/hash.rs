use crate::diagnostics::{Diagnostic, Result};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct HashedFile {
    pub path: String,
    pub content: Vec<u8>,
}
pub fn is_excluded(_name: &str, _is_directory: bool) -> bool {
    todo!("port: skills::hash::is_excluded")
}
pub fn is_excluded_path(_relative_path: &str) -> bool {
    todo!("port: skills::hash::is_excluded_path")
}
pub fn hash_skill_files(_files: &[HashedFile]) -> Result<String> {
    todo!("port: skills::hash::hash_skill_files")
}
pub fn compute_skill_folder_hash(_skill_dir: &Path) -> Result<String> {
    todo!("port: skills::hash::compute_skill_folder_hash")
}
pub fn compute_skill_file_hash(_skill_dir: &Path, _skill_file_name: &str) -> Result<String> {
    todo!("port: skills::hash::compute_skill_file_hash")
}
pub fn collect_skill_folder_files(_skill_dir: &Path) -> Result<Vec<HashedFile>> {
    todo!("port: skills::hash::collect_skill_folder_files")
}
pub fn link_root(_skill_dir: &Path) -> Result<PathBuf> {
    todo!("port: skills::hash::link_root")
}
pub fn is_allowed_link_target(_root: &Path, _target: &Path) -> bool {
    todo!("port: skills::hash::is_allowed_link_target")
}
