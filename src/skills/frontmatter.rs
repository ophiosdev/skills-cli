use crate::diagnostics::{Diagnostic, Result};
use serde_json::Map;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedFrontmatter {
    pub data: Map<String, serde_json::Value>,
    pub content: String,
}
pub fn parse_frontmatter(_raw: &str) -> Result<ParsedFrontmatter> {
    todo!("port: skills::frontmatter::parse_frontmatter")
}
pub fn set_frontmatter_name(_raw: &str, _name: &str) -> Result<String> {
    todo!("port: skills::frontmatter::set_frontmatter_name")
}
