//! Diagnostics mirroring `src/diagnostics.ts` (`SKILLS_*` codes).
use std::fmt;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    pub code: String,
    pub message: String,
}

impl Diagnostic {
    pub fn new(code: impl Into<String>, message: impl Into<String>) -> Self {
        Self {
            code: code.into(),
            message: message.into(),
        }
    }
}
impl fmt::Display for Diagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}
impl std::error::Error for Diagnostic {}

pub type Result<T> = std::result::Result<T, Diagnostic>;

pub fn format_error(error: &Diagnostic) -> String {
    todo!("port: diagnostics::format_error")
}
pub fn is_diagnostic(error: &Diagnostic, codes: &[&str]) -> bool {
    codes.contains(&error.code.as_str())
}
pub fn warn(warning: &Diagnostic) {
    todo!("port: diagnostics::warn")
}
pub fn with_warnings<T>(f: impl FnOnce() -> Result<T>) -> Result<T> {
    f()
}
pub const GIT_CLONE_DIAGNOSTIC_CODES: &[&str] = &[
    "SKILLS_UNSUPPORTED_GIT_TRANSPORT",
    "SKILLS_GIT_CLONE_TIMEOUT",
    "SKILLS_GIT_AUTH_FAILED",
    "SKILLS_GIT_SAML_SSO_BLOCKED",
    "SKILLS_GIT_CLONE_FAILED",
];
pub const REJECTED_ARCHIVE_DIAGNOSTIC_CODES: &[&str] = &[];
pub const CONFIG_DIAGNOSTIC_CODES: &[&str] = &[];
