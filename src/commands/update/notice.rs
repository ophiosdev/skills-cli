use crate::diagnostics::{Diagnostic, Result};
use std::collections::HashSet;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UpdateNoticeOptions {
    pub cwd: Option<PathBuf>,
    pub exclude: HashSet<String>,
}
pub fn should_check_for_updates() -> bool {
    todo!("port: commands::update::notice::should_check_for_updates")
}
pub fn count_outdated_skills(
    _global: bool,
    _options: &UpdateNoticeOptions,
) -> Result<Option<usize>> {
    todo!("port: commands::update::notice::count_outdated_skills")
}
pub fn get_update_notice(_global: bool, _options: &UpdateNoticeOptions) -> Result<Option<String>> {
    todo!("port: commands::update::notice::get_update_notice")
}
