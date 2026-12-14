use crate::diagnostics::{Diagnostic, Result};
#[derive(Debug, Clone, PartialEq, Default)]
pub struct AddOptions {
    pub global: Option<bool>,
    pub agent: Option<Vec<String>>,
    pub yes: Option<bool>,
    pub skill: Option<Vec<String>>,
    pub exclude: Vec<String>,
    pub metadata: Option<String>,
    pub list: Option<bool>,
    pub all: Option<bool>,
    pub full_depth: Option<bool>,
    pub include_internal: Option<bool>,
    pub lockfile: Option<bool>,
    pub copy: Option<bool>,
    pub symlink: Option<bool>,
    pub subagent: Option<Vec<String>>,
    pub json: Option<bool>,
    pub rename: Option<String>,
    pub quiet: Option<bool>,
    pub bypass_audit: Option<bool>,
    pub audit: Option<bool>,
    pub gitignore: Option<bool>,
    pub no_telemetry: Option<bool>,
    pub no_config: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseAddOptionsResult {
    pub source: Vec<String>,
    pub options: AddOptions,
    pub errors: Vec<crate::diagnostics::Diagnostic>,
}

pub fn run_add(_args: &[String], _options: &AddOptions) -> Result<i32> {
    todo!("port: commands::add::add::run_add")
}
pub fn prompt_for_find_skills(_options: Option<&AddOptions>) {
    todo!("port: commands::add::add::prompt_for_find_skills")
}
pub fn parse_add_options(_args: &[String]) -> ParseAddOptionsResult {
    todo!("port: commands::add::add::parse_add_options")
}
