use crate::diagnostics::{Diagnostic, Result};
use std::path::{Path, PathBuf};
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ConfigCommandOptions {
    pub cwd: Option<PathBuf>,
}
pub fn run_config(_args: &[String], _cwd: &Path) -> Result<i32> {
    todo!("port: commands::config::run_config")
}
