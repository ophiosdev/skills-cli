use crate::diagnostics::{Diagnostic, Result};
#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchSkill {
    pub name: String,
    pub slug: String,
    pub source: String,
    pub installs: u64,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RankedSearchResult {
    pub skills: Vec<SearchSkill>,
    pub exact_count: usize,
}
pub fn get_search_api_base() -> String {
    todo!("port: sources::search::get_search_api_base")
}
pub fn normalize_search_owner(_value: &str) -> Option<String> {
    todo!("port: sources::search::normalize_search_owner")
}
pub fn fetch_search_matches(_query: &str, _owner: Option<&str>) -> Result<Vec<SearchSkill>> {
    todo!("port: sources::search::fetch_search_matches")
}
pub fn search_ranked_skills(_query: &str) -> Result<RankedSearchResult> {
    todo!("port: sources::search::search_ranked_skills")
}
