use crate::diagnostics::{Diagnostic, Result};
use std::path::{Path, PathBuf};
pub fn mark_clone(_dir: &Path) -> Result<()> {
    todo!("port: sources::clone_marker::mark_clone")
}
pub fn unmark_clone(_dir: &Path) -> Result<()> {
    todo!("port: sources::clone_marker::unmark_clone")
}
pub fn find_clone_root(_path: &Path) -> Option<PathBuf> {
    todo!("port: sources::clone_marker::find_clone_root")
}
