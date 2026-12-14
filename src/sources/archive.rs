use crate::diagnostics::{Diagnostic, Result};
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ArchiveLimits {
    pub max_extracted_bytes: u64,
    pub max_entries: usize,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ZipEntry {
    pub path: String,
    pub contents: Vec<u8>,
}
pub fn read_zip_archive(_bytes: &[u8], _limits: &ArchiveLimits) -> Result<Vec<ZipEntry>> {
    todo!("port: sources::archive::read_zip_archive")
}
