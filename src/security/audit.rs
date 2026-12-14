use crate::diagnostics::Diagnostic as Diag;
use crate::diagnostics::{Diagnostic, Result};
use crate::types::Skill;
use serde::{Deserialize, Serialize};

pub use crate::security::audit_policy::{get_audit_policy, set_audit_policy, AuditPolicy};

pub const AUDIT_PROVIDERS: &[&str] = &["gen", "socket", "snyk"];
pub type AuditProviderKey = String;
pub type AuditProvider = String;

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct PartnerAudit {
    pub risk: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub alerts: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub score: Option<f64>,
    #[serde(rename = "analyzedAt", default)]
    pub analyzed_at: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub status: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<String>,
    #[serde(rename = "riskLevel", default, skip_serializing_if = "Option::is_none")]
    pub risk_level: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub categories: Option<Vec<String>>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct SkillAuditData {
    #[serde(default)]
    pub audit: Option<PartnerAudit>,
    #[serde(default)]
    pub findings: Vec<AuditFinding>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AuditResponse {
    #[serde(default)]
    pub skills: std::collections::HashMap<String, SkillAuditData>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AuditFinding {
    #[serde(rename = "providerKey", default)]
    pub provider_key: String,
    #[serde(default)]
    pub provider: String,
    #[serde(rename = "shortSummary", default)]
    pub short_summary: String,
    #[serde(default)]
    pub label: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default)]
    pub categories: Vec<String>,
    #[serde(rename = "reviewUrl", default)]
    pub review_url: String,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FlaggedSkillAudit {
    pub skill: Option<Skill>,
    pub source: String,
    pub slug: String,
    pub url: String,
    pub findings: Vec<AuditFinding>,
    pub diagnostic: Option<Diag>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct JsonSecurityFinding {
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub status: String,
    #[serde(default)]
    pub severity: String,
    #[serde(default)]
    pub summary: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub categories: Option<Vec<String>>,
    #[serde(rename = "reviewUrl", default, skip_serializing_if = "Option::is_none")]
    pub review_url: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct JsonSecurityInfo {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub gen: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub socket: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub snyk: Option<serde_json::Value>,
    #[serde(default)]
    pub flagged: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub findings: Option<Vec<JsonSecurityFinding>>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub details: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ConfirmFlaggedOptions {
    pub prompt: bool,
}
pub fn is_audit_enabled() -> bool {
    todo!("port: security::audit::is_audit_enabled")
}
pub fn is_flagged_audit(_audit: Option<&PartnerAudit>) -> bool {
    todo!("port: security::audit::is_flagged_audit")
}
pub fn skill_audit_url(_source: &str, _slug: &str) -> String {
    todo!("port: security::audit::skill_audit_url")
}
pub fn provider_audit_url(_source: &str, _slug: &str, _provider_slug: &str) -> String {
    todo!("port: security::audit::provider_audit_url")
}
pub fn has_flagged_audits(_data: Option<&AuditResponse>, _slugs: &[String]) -> bool {
    todo!("port: security::audit::has_flagged_audits")
}
pub fn extract_skill_findings(
    _data: Option<&SkillAuditData>,
    _source: Option<&str>,
    _slug: &str,
) -> Vec<AuditFinding> {
    todo!("port: security::audit::extract_skill_findings")
}
pub fn fetch_audit_data(
    _source: &str,
    _skill_slugs: &[String],
    _timeout_ms: u64,
) -> Result<Option<AuditResponse>> {
    todo!("port: security::audit::fetch_audit_data")
}
pub fn find_flagged_audits(
    _sources: &[(crate::types::ParsedSource, Vec<Skill>)],
) -> Result<Vec<FlaggedSkillAudit>> {
    todo!("port: security::audit::find_flagged_audits")
}
pub fn format_flagged_findings(_entries: &[(String, Vec<AuditFinding>)]) -> Vec<String> {
    todo!("port: security::audit::format_flagged_findings")
}
pub fn build_security_lines(
    _data: Option<&AuditResponse>,
    _skills: &[(String, String)],
    _source: &str,
) -> Vec<String> {
    todo!("port: security::audit::build_security_lines")
}
pub fn build_json_security(
    _data: Option<&AuditResponse>,
    _slug: &str,
    _source: Option<&str>,
) -> JsonSecurityInfo {
    todo!("port: security::audit::build_json_security")
}
pub fn report_flagged_audit(_flagged_audit: &FlaggedSkillAudit) {
    todo!("port: security::audit::report_flagged_audit")
}
pub fn confirm_flagged_skill(_flagged_audit: Option<&FlaggedSkillAudit>) -> Result<bool> {
    todo!("port: security::audit::confirm_flagged_skill")
}
