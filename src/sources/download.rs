use crate::diagnostics::{Diagnostic, Result};
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DownloadedSource {
    pub root_dir: PathBuf,
    pub temp_dir: PathBuf,
    pub kind: String,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct DownloadSourceOptions {
    pub download_max_bytes: Option<u64>,
    pub extract_max_bytes: Option<u64>,
    pub extract_max_files: Option<usize>,
}
pub fn download_source(_url: &str, _options: &DownloadSourceOptions) -> Result<DownloadedSource> {
    todo!("port: sources::download::download_source")
}
