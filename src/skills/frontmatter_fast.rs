use crate::diagnostics::{Diagnostic, Result};
use serde_json::Map;
pub fn frontmatter_offset(_raw: &str) -> usize {
    todo!("port: skills::frontmatter_fast::frontmatter_offset")
}
pub fn try_fast_parse_simple_yaml(_body: &str) -> Option<Map<String, serde_json::Value>> {
    todo!("port: skills::frontmatter_fast::try_fast_parse_simple_yaml")
}
pub fn match_frontmatter(_raw: &str) -> Option<(usize, usize)> {
    todo!("port: skills::frontmatter_fast::match_frontmatter")
}
pub fn parse_frontmatter_async(
    _raw: &str,
) -> Result<crate::skills::frontmatter::ParsedFrontmatter> {
    todo!("port: skills::frontmatter_fast::parse_frontmatter_async")
}
