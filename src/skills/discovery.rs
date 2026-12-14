use crate::diagnostics::{Diagnostic, Result};
use crate::types::Skill;
use std::path::{Path, PathBuf};

pub const CONTAINER_SKIP_DIRS: &[&str] = &[];

#[derive(Debug, Clone, PartialEq, Default)]
pub struct DiscoverSkillsOptions {
    pub include_internal: bool,
    pub full_depth: bool,
    pub include_duplicate_names: bool,
    pub known_skill_dirs: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseSkillMdOptions {
    pub include_internal: bool,
    pub silent_missing: bool,
}
pub fn should_install_internal_skills() -> bool {
    todo!("port: skills::discovery::should_install_internal_skills")
}
pub fn is_internal_skill(_metadata: &serde_json::Value) -> bool {
    todo!("port: skills::discovery::is_internal_skill")
}
pub fn find_skill_md_file(_dir: &Path) -> Option<PathBuf> {
    todo!("port: skills::discovery::find_skill_md_file")
}
pub fn has_skill_md(_dir: &Path) -> bool {
    todo!("port: skills::discovery::has_skill_md")
}
pub fn get_skill_display_name(_skill: &Skill) -> String {
    todo!("port: skills::discovery::get_skill_display_name")
}
pub fn is_skill_glob(_query: &str) -> bool {
    todo!("port: skills::discovery::is_skill_glob")
}
pub fn is_subpath_safe(_base_path: &Path, _subpath: &str) -> bool {
    todo!("port: skills::discovery::is_subpath_safe")
}
pub fn parse_skill_md(
    _skill_md_path: &Path,
    _options: &ParseSkillMdOptions,
) -> Result<Option<Skill>> {
    todo!("port: skills::discovery::parse_skill_md")
}
pub fn discover_skills(
    _base_path: &Path,
    _subpath: Option<&str>,
    _options: &DiscoverSkillsOptions,
) -> Result<Vec<Skill>> {
    todo!("port: skills::discovery::discover_skills")
}
pub fn filter_skills(_skills: &[Skill], _input_names: &[String]) -> Vec<Skill> {
    todo!("port: skills::discovery::filter_skills")
}
pub fn match_skill_glob(_query: &str, _skill_name: &str) -> bool {
    todo!("port: skills::discovery::match_skill_glob")
}
pub fn split_exclude_patterns(_value: &str) -> Vec<String> {
    todo!("port: skills::discovery::split_exclude_patterns")
}
pub fn match_skill_exclusions(_skill: &Skill, _patterns: &[String]) -> bool {
    todo!("port: skills::discovery::match_skill_exclusions")
}
pub fn filter_skills_for_add(_skills: &[Skill], _selectors: &[String]) -> Vec<Skill> {
    todo!("port: skills::discovery::filter_skills_for_add")
}
