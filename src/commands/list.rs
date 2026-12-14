use crate::diagnostics::{Diagnostic, Result};
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ListOptions {
    pub global: Option<bool>,
    pub agent: Option<Vec<String>>,
    pub json: bool,
    pub no_config: bool,
}
pub fn parse_list_options(_args: &[String]) -> Result<ListOptions> {
    todo!("port: commands::list::parse_list_options")
}
pub fn run_list(_args: &[String]) -> Result<i32> {
    todo!("port: commands::list::run_list")
}
