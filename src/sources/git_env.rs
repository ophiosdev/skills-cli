#[derive(Debug, Clone, PartialEq, Default)]
pub struct GitConfigParameter {
    pub key: String,
    pub value: Option<String>,
}
pub const NO_REPO_EXECUTABLES: &[&str] = &["core.hooksPath=/dev/null", "core.fsmonitor=false"];
pub fn parse_git_config_parameters(_raw: &str) -> Option<Vec<GitConfigParameter>> {
    todo!("port: sources::git_env::parse_git_config_parameters")
}
pub fn git_env_for_other_repo() -> Vec<(String, String)> {
    todo!("port: sources::git_env::git_env_for_other_repo")
}
