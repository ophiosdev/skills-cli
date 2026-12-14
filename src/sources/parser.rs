use crate::diagnostics::{Diagnostic, Result};
use crate::sources::blob::GitHubRepoInfo;
use crate::types::ParsedSource;

pub const GITHUB_FULL_NAME: &str = "";

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseSourceOptions {
    pub github_host: Option<String>,
    pub cwd: Option<String>,
}
pub fn get_owner_repo(_parsed: &ParsedSource) -> Option<String> {
    todo!("port: sources::parser::get_owner_repo")
}
pub fn parse_owner_repo(_owner_repo: &str) -> Option<(String, String)> {
    todo!("port: sources::parser::parse_owner_repo")
}
pub fn fetch_github_repo_info(
    _owner: &str,
    _repo: &str,
    _fresh: bool,
) -> Result<Option<GitHubRepoInfo>> {
    todo!("port: sources::parser::fetch_github_repo_info")
}
pub fn is_repo_private(_owner: &str, _repo: &str, _fresh: bool) -> Result<Option<bool>> {
    todo!("port: sources::parser::is_repo_private")
}
pub fn with_canonical_github_repo(
    _parsed: &ParsedSource,
    _full_name: Option<&str>,
) -> ParsedSource {
    todo!("port: sources::parser::with_canonical_github_repo")
}
pub fn lookup_github_repo(_parsed: &ParsedSource) -> Result<Option<GitHubRepoInfo>> {
    todo!("port: sources::parser::lookup_github_repo")
}
pub fn sanitize_subpath(_subpath: &str) -> Result<String> {
    todo!("port: sources::parser::sanitize_subpath")
}
pub fn parse_source(_input: &str, _options: &ParseSourceOptions) -> Result<ParsedSource> {
    todo!("port: sources::parser::parse_source")
}
pub fn parse_add_source(_input: &str) -> Result<ParsedSource> {
    todo!("port: sources::parser::parse_add_source")
}
pub fn with_github_repo_info_cache<T>(_f: impl FnOnce() -> T) -> T {
    todo!("port: sources::parser::with_github_repo_info_cache")
}
