use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct UpdateSourceEntry {
    pub source: String,
    #[serde(rename = "sourceUrl", default, skip_serializing_if = "Option::is_none")]
    pub source_url: Option<String>,
    #[serde(
        rename = "sourceType",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub source_type: Option<String>,
    #[serde(rename = "ref", default, skip_serializing_if = "Option::is_none")]
    pub r#ref: Option<String>,
    #[serde(rename = "skillPath", default, skip_serializing_if = "Option::is_none")]
    pub skill_path: Option<String>,
    #[serde(
        rename = "sourceBaseUrl",
        default,
        skip_serializing_if = "Option::is_none"
    )]
    pub source_base_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LocalUpdateSourceEntry {
    pub source: String,
    pub source_url: Option<String>,
    pub source_type: Option<String>,
    pub r#ref: Option<String>,
    pub skill_path: Option<String>,
    pub skill_name: Option<String>,
}
pub fn matches_update_source(_entry: &UpdateSourceEntry, _source: Option<&str>) -> bool {
    todo!("port: commands::update::source::matches_update_source")
}
pub fn format_source_input(_source_url: &str, _r: Option<&str>) -> String {
    todo!("port: commands::update::source::format_source_input")
}
pub fn build_github_compare_url(
    _clone_source: &str,
    _installed: Option<&str>,
    _upstream: Option<&str>,
) -> Option<String> {
    todo!("port: commands::update::source::build_github_compare_url")
}
pub fn build_local_clone_source(_entry: &LocalUpdateSourceEntry) -> Option<String> {
    todo!("port: commands::update::source::build_local_clone_source")
}
pub fn should_use_full_depth_for_update(_entry: &LocalUpdateSourceEntry) -> bool {
    todo!("port: commands::update::source::should_use_full_depth_for_update")
}
pub fn locked_subpath_for_update(_entry: &LocalUpdateSourceEntry) -> Option<String> {
    todo!("port: commands::update::source::locked_subpath_for_update")
}
pub fn build_update_install_source(_entry: &UpdateSourceEntry) -> Option<String> {
    todo!("port: commands::update::source::build_update_install_source")
}
pub fn build_local_update_source(_entry: &LocalUpdateSourceEntry) -> Option<String> {
    todo!("port: commands::update::source::build_local_update_source")
}
