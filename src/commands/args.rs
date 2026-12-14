use crate::diagnostics::Diagnostic as Diag;
use crate::diagnostics::{Diagnostic, Result};
use serde_json::{Map, Value};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct OptionSpec {
    pub name: String,
    /// "boolean" | "string" | "list"
    pub ty: String,
    pub short: Option<String>,
    pub value: Option<String>,
    pub single: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseCliArgsOptions {
    pub allow_unknown: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedCliArgs {
    pub values: Value,
    pub positionals: Vec<String>,
    pub unknown: Vec<String>,
    pub errors: Vec<Diag>,
}
pub fn parse_cli_args(
    _args: &[String],
    _specs: &[OptionSpec],
    _options: &ParseCliArgsOptions,
) -> ParsedCliArgs {
    todo!("port: commands::args::parse_cli_args")
}
pub fn throw_first_error(_errors: &[Diag]) -> Result<()> {
    todo!("port: commands::args::throw_first_error")
}
pub fn verify_cli_args(
    _args: &[String],
    _specs: &[OptionSpec],
    _options: &ParseCliArgsOptions,
) -> Result<ParsedCliArgs> {
    todo!("port: commands::args::verify_cli_args")
}
