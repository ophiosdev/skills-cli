use crate::diagnostics::{Diagnostic, Result};
#[derive(Debug, Clone, PartialEq, Default)]
pub struct NpmSkillsEntry {
    pub package: String,
    pub skills: Vec<String>,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct RemoteSkillsRequest {
    pub source: String,
    pub skills: Vec<String>,
    pub parsed: Option<crate::types::ParsedSource>,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedSkillsField {
    pub local: Vec<String>,
    pub npm: Vec<NpmSkillsEntry>,
    pub remote: Vec<RemoteSkillsRequest>,
    pub errors: Vec<crate::diagnostics::Diagnostic>,
}
pub fn parse_skills_field(
    _entries: &[serde_json::Value],
    _declarer: &str,
) -> Result<ParsedSkillsField> {
    todo!("port: skills::package_field::parse_skills_field")
}
