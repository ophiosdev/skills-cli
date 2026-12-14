use crate::diagnostics::{Diagnostic, Result};
use crate::utils::gitignore::GitignoreMode;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SyncOptions {
    pub agent: Option<Vec<String>>,
    pub yes: bool,
    pub copy: bool,
    pub symlink: bool,
    pub dry_run: bool,
    pub cleanup: bool,
    pub include: Vec<String>,
    pub exclude: Vec<String>,
    pub remote: bool,
    pub recursive: bool,
    pub frozen_lockfile: bool,
    pub gitignore: Option<GitignoreMode>,
    pub no_telemetry: bool,
    pub no_config: bool,
}
pub fn run_sync(_args: &[String], _options: &SyncOptions) -> Result<i32> {
    todo!("port: commands::sync::run_sync")
}
pub fn parse_sync_options(_args: &[String]) -> Result<SyncOptions> {
    todo!("port: commands::sync::parse_sync_options")
}
