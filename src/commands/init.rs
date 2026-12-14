use crate::diagnostics::{Diagnostic, Result};
#[derive(Debug, Clone, PartialEq, Default)]
pub struct InitOptions {
    pub name: Option<String>,
}
pub fn parse_init_options(_args: &[String]) -> Result<InitOptions> {
    todo!("port: commands::init::parse_init_options")
}
pub fn run_init(_args: &[String]) -> Result<i32> {
    todo!("port: commands::init::run_init")
}
