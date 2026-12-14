use crate::diagnostics::Diagnostic as Diag;
use crate::diagnostics::{Diagnostic, Result};
use crate::types::AgentType;
use std::path::PathBuf;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UseOptions {
    pub skill: Option<String>,
    pub agent: Option<Vec<String>>,
    pub full_depth: bool,
    pub bypass_audit: bool,
    pub audit: bool,
    pub no_config: bool,
    pub help: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseUseOptionsResult {
    pub source: Vec<String>,
    pub options: UseOptions,
    pub errors: Vec<Diag>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct UseSkill {
    pub name: String,
    pub skill_md: String,
    pub support_dir: Option<PathBuf>,
    pub has_supporting_files: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct MaterializedUseSkill {
    pub temp_root: PathBuf,
    pub skill_dir: PathBuf,
    pub skill_md: String,
    pub has_supporting_files: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct BuildUsePromptInput {
    pub skill_md: String,
    pub support_dir: Option<PathBuf>,
    pub has_supporting_files: bool,
}
pub fn parse_use_options(_args: &[String]) -> Result<ParseUseOptionsResult> {
    todo!("port: commands::use_::parse_use_options")
}
pub fn build_use_prompt(_input: &BuildUsePromptInput) -> String {
    todo!("port: commands::use_::build_use_prompt")
}
pub fn materialize_use_skill(_skill: &UseSkill) -> Result<MaterializedUseSkill> {
    todo!("port: commands::use_::materialize_use_skill")
}
pub fn run_use(_source_args: &[String], _options: &UseOptions) -> Result<i32> {
    todo!("port: commands::use_::run_use")
}
pub fn launch_agent_interactively(_agent: AgentType, _prompt: &str) -> Result<i32> {
    todo!("port: commands::use_::launch_agent_interactively")
}
