use crate::diagnostics::Diagnostic as Diag;
use crate::diagnostics::{Diagnostic, Result};
use crate::sources::search::SearchSkill;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FindOptions {
    pub owner: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseFindOptionsResult {
    pub query: String,
    pub options: FindOptions,
    pub errors: Vec<Diag>,
}
pub fn parse_find_options(_args: &[String]) -> Result<ParseFindOptionsResult> {
    todo!("port: commands::find::parse_find_options")
}
pub fn search_skills_api(_query: &str, _owner: Option<&str>) -> Result<Vec<SearchSkill>> {
    todo!("port: commands::find::search_skills_api")
}
pub fn search_skills(_query: &str, _owner: Option<&str>) -> Result<Vec<SearchSkill>> {
    todo!("port: commands::find::search_skills")
}
pub fn run_find(_args: &[String]) -> Result<i32> {
    todo!("port: commands::find::run_find")
}
