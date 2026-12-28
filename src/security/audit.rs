use crate::diagnostics::warn;
use crate::diagnostics::Diagnostic as Diag;
use crate::diagnostics::{Diagnostic, Result};
use crate::skills::discovery::get_skill_display_name;
use crate::skills::sanitize::{sanitize_metadata, strip_terminal_escapes};
use crate::sources::parser::{get_owner_repo, lookup_github_repo};
use crate::types::{Skill, SourceKind};
use crate::ui::color::PC;
use serde::{Deserialize, Deserializer, Serialize};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

pub use crate::security::audit_policy::{get_audit_policy, set_audit_policy, AuditPolicy};

pub const AUDIT_PROVIDERS: &[&str] = &["ath", "socket", "snyk"];
pub type AuditProviderKey = String;
pub type AuditProvider = String;

struct ProviderMeta {
    key: &'static str,
    short_label: &'static str,
    label: &'static str,
    slug: &'static str,
}

const PROVIDERS: &[ProviderMeta] = &[
    ProviderMeta {
        key: "ath",
        short_label: "Gen",
        label: "Gen Agent Trust Hub",
        slug: "agent-trust-hub",
    },
    ProviderMeta {
        key: "socket",
        short_label: "Socket",
        label: "Socket",
        slug: "socket",
    },
    ProviderMeta {
        key: "snyk",
        short_label: "Snyk",
        label: "Snyk",
        slug: "snyk",
    },
];

const FLAGGED_RISKS: &[&str] = &["medium", "high", "critical"];
const DEFAULT_AUDIT_URL: &str = "https://www.skills.sh/tele/audit";
const DEFAULT_AUDIT_DETAIL_ROOT: &str = "https://skills.sh";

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
    // shortcut: multi-provider map lives on the primary audit (serde-skipped) so existing
    // SkillAuditData{audit,findings} literals keep compiling; move to SkillAuditData.providers
    // when those constructors are updated.
    #[serde(default, skip)]
    pub providers: HashMap<String, PartnerAudit>,
}

#[derive(Debug, Clone, PartialEq, Default, Serialize)]
pub struct SkillAuditData {
    #[serde(default)]
    pub audit: Option<PartnerAudit>,
    #[serde(default)]
    pub findings: Vec<AuditFinding>,
}

impl<'de> Deserialize<'de> for SkillAuditData {
    fn deserialize<D>(deserializer: D) -> std::result::Result<Self, D::Error>
    where
        D: Deserializer<'de>,
    {
        let map = serde_json::Map::<String, serde_json::Value>::deserialize(deserializer)?;
        // Legacy serialized shape {audit, findings}.
        if map.contains_key("audit") || map.contains_key("findings") {
            let audit = match map.get("audit") {
                Some(v) if !v.is_null() => Some(
                    serde_json::from_value(v.clone())
                        .map_err(|e| serde::de::Error::custom(e.to_string()))?,
                ),
                _ => None,
            };
            let findings = match map.get("findings") {
                Some(v) if !v.is_null() => serde_json::from_value(v.clone())
                    .map_err(|e| serde::de::Error::custom(e.to_string()))?,
                _ => Vec::new(),
            };
            return Ok(Self { audit, findings });
        }
        // upstream wire shape: Record<providerKey, PartnerAudit>.
        let mut providers: HashMap<String, PartnerAudit> = HashMap::new();
        for (key, value) in &map {
            if value.is_null() {
                continue;
            }
            if let Ok(mut partner) = serde_json::from_value::<PartnerAudit>(value.clone()) {
                partner.providers.clear();
                providers.insert(key.clone(), partner);
            }
        }
        let primary_key = PROVIDERS
            .iter()
            .map(|m| m.key)
            .find(|k| providers.contains_key(*k))
            .map(|k| k.to_string())
            .or_else(|| providers.keys().min().cloned());
        let audit = primary_key.and_then(|key| {
            providers.get(&key).cloned().map(|mut primary| {
                primary.providers = providers.clone();
                primary
            })
        });
        Ok(Self {
            audit,
            findings: Vec::new(),
        })
    }
}

#[derive(Debug, Clone, PartialEq, Default, Serialize, Deserialize)]
pub struct AuditResponse {
    #[serde(default)]
    pub skills: HashMap<String, SkillAuditData>,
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

// -- helpers ----------------------------------------------------------------

fn meta_by_key(key: &str) -> &'static ProviderMeta {
    PROVIDERS
        .iter()
        .find(|m| m.key == key)
        .unwrap_or(&PROVIDERS[0])
}

fn first_present_key(providers: &HashMap<String, PartnerAudit>) -> Option<String> {
    PROVIDERS
        .iter()
        .map(|m| m.key)
        .find(|k| providers.contains_key(*k))
        .map(|k| k.to_string())
        .or_else(|| providers.keys().min().cloned())
}

/// Legacy single-audit fixtures carry no provider key; infer it from the
/// provider display name ("Socket"/"Snyk"/"Gen ..."), defaulting to Gen.
fn infer_provider_key(audit: &PartnerAudit) -> &'static str {
    let provider = sanitize_metadata(audit.provider.as_deref().unwrap_or("")).to_lowercase();
    if provider.contains("socket") {
        "socket"
    } else if provider.contains("snyk") {
        "snyk"
    } else {
        "ath"
    }
}

/// Known-provider audits for a skill, in AUDIT_PROVIDERS order.
fn effective_providers(data: &SkillAuditData) -> Vec<(&'static ProviderMeta, &PartnerAudit)> {
    let Some(primary) = data.audit.as_ref() else {
        return Vec::new();
    };
    if !primary.providers.is_empty() {
        return PROVIDERS
            .iter()
            .filter_map(|meta| primary.providers.get(meta.key).map(|a| (meta, a)))
            .collect();
    }
    vec![(meta_by_key(infer_provider_key(primary)), primary)]
}

fn all_audits(data: &SkillAuditData) -> Vec<&PartnerAudit> {
    let Some(primary) = data.audit.as_ref() else {
        return Vec::new();
    };
    if !primary.providers.is_empty() {
        let mut out: Vec<&PartnerAudit> = PROVIDERS
            .iter()
            .filter_map(|meta| primary.providers.get(meta.key))
            .collect();
        let known: HashSet<&str> = PROVIDERS.iter().map(|m| m.key).collect();
        let mut unknown: Vec<&str> = primary
            .providers
            .keys()
            .map(String::as_str)
            .filter(|k| !known.contains(k))
            .collect();
        unknown.sort();
        for key in unknown {
            if let Some(a) = primary.providers.get(key) {
                out.push(a);
            }
        }
        return out;
    }
    vec![primary]
}

fn has_any_audit_entry(data: &SkillAuditData) -> bool {
    !all_audits(data).is_empty() || !data.findings.is_empty()
}

fn skill_has_flagged_audit(data: &SkillAuditData) -> bool {
    let audits = all_audits(data);
    if audits.is_empty() {
        return !data.findings.is_empty();
    }
    audits.iter().any(|a| is_flagged_audit(Some(a)))
}

fn format_alert_count(count: u64) -> String {
    format!("{} alert{}", count, if count == 1 { "" } else { "s" })
}

fn form_encode(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    for byte in value.bytes() {
        match byte {
            b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'*' | b'-' | b'.' | b'_' => {
                out.push(byte as char)
            }
            b' ' => out.push('+'),
            _ => out.push_str(&format!("%{:02X}", byte)),
        }
    }
    out
}

fn encode_source_path(source: &str) -> String {
    source
        .split('/')
        .map(crate::utils::url::encode_uri_component)
        .collect::<Vec<_>>()
        .join("/")
}

pub fn source_audit_base_url(source: &str) -> String {
    format!("https://skills.sh/{}", encode_source_path(source))
}

fn audit_skill_display_name(skill: &Skill) -> String {
    let display = get_skill_display_name(skill);
    if display.is_empty() {
        skill.name.clone()
    } else {
        display
    }
}

fn audit_skill_slug(skill: &Skill) -> String {
    skill
        .renamed_from
        .clone()
        .unwrap_or_else(|| audit_skill_display_name(skill))
}

fn capitalize_risk(risk: &str) -> String {
    let mut chars = risk.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().collect::<String>() + chars.as_str(),
        None => "Unknown".to_string(),
    }
}

/// (compact endpoint URL, detail root) from the SKILLS_AUDIT_URL seam.
/// The seam may be the full `{base}/tele/audit` endpoint or just `{base}`.
fn audit_endpoints() -> (String, String) {
    let env = std::env::var("SKILLS_AUDIT_URL")
        .ok()
        .map(|v| v.trim().to_string())
        .filter(|v| !v.is_empty());
    match env {
        None => (
            DEFAULT_AUDIT_URL.to_string(),
            DEFAULT_AUDIT_DETAIL_ROOT.to_string(),
        ),
        Some(value) => {
            let trimmed = value.trim_end_matches('/').to_string();
            if let Some(root) = trimmed.strip_suffix("/tele/audit") {
                let root = root.trim_end_matches('/').to_string();
                (trimmed, root)
            } else {
                (format!("{trimmed}/tele/audit"), trimmed)
            }
        }
    }
}

fn fetch_text_with_timeout(url: &str, timeout_ms: u64) -> Option<String> {
    let agent = ureq::Agent::new_with_config(
        ureq::Agent::config_builder()
            .http_status_as_error(false)
            .timeout_global(Some(Duration::from_millis(timeout_ms)))
            .build(),
    );
    let response = agent
        .get(url)
        .header("Accept", "application/json")
        .header("User-Agent", "skills-cli")
        .call()
        .ok()?;
    if !(200..300).contains(&response.status().as_u16()) {
        return None;
    }
    let body = response.into_body().read_to_vec().ok()?;
    Some(String::from_utf8_lossy(&body).into_owned())
}

#[derive(Debug, Deserialize, Default)]
struct AuditDetail {
    #[serde(default)]
    slug: String,
    #[serde(default)]
    provider: Option<String>,
    #[serde(default)]
    status: Option<String>,
    #[serde(default)]
    summary: Option<String>,
    #[serde(rename = "riskLevel", default)]
    risk_level: Option<String>,
    #[serde(default)]
    categories: Option<Vec<String>>,
}

fn apply_detail(audit: &mut PartnerAudit, detail: &AuditDetail) {
    audit.provider = detail.provider.clone();
    audit.status = detail.status.clone();
    audit.summary = detail.summary.clone();
    audit.risk_level = detail.risk_level.clone();
    audit.categories = detail.categories.clone();
}

fn enrich_with_detail(data: &mut SkillAuditData, provider_key: &str, detail: &AuditDetail) {
    let Some(primary) = data.audit.as_mut() else {
        return;
    };
    let primary_is_key = if !primary.providers.is_empty() {
        first_present_key(&primary.providers).as_deref() == Some(provider_key)
    } else {
        infer_provider_key(primary) == provider_key
    };
    if !primary.providers.is_empty() {
        if let Some(entry) = primary.providers.get_mut(provider_key) {
            apply_detail(entry, detail);
        }
    }
    if primary_is_key {
        apply_detail(primary, detail);
    }
}

// -- public API --------------------------------------------------------------

pub fn is_audit_enabled() -> bool {
    let policy = get_audit_policy();
    if let Some(policy) = policy.as_ref() {
        if policy.force_enabled == Some(true) {
            return true;
        }
        if policy.enabled == Some(false) {
            return false;
        }
        if policy.enabled == Some(true) {
            return !crate::security::audit_policy::is_audit_env_opted_out();
        }
    }
    // upstream fallback isTelemetryEnabled(): env opt-out, else configured ?? true.
    // Telemetry tracking is not ported, so the configured value defaults true.
    !crate::security::audit_policy::is_audit_env_opted_out()
}

pub fn is_critical_audit(audit: Option<&PartnerAudit>) -> bool {
    let Some(audit) = audit else { return false };
    audit.risk == "critical"
        || audit
            .risk_level
            .as_deref()
            .is_some_and(|level| level.to_lowercase() == "critical")
}

pub fn is_flagged_audit(audit: Option<&PartnerAudit>) -> bool {
    let Some(audit) = audit else { return false };
    audit.status.as_deref() == Some("warn")
        || audit.status.as_deref() == Some("fail")
        || audit.alerts.unwrap_or(0) > 0
        || FLAGGED_RISKS.contains(&audit.risk.as_str())
        || is_critical_audit(Some(audit))
}

pub fn skill_audit_url(source: &str, slug: &str) -> String {
    format!(
        "{}/{}",
        source_audit_base_url(source),
        crate::utils::url::encode_uri_component(slug)
    )
}

pub fn provider_audit_url(source: &str, slug: &str, provider_slug: &str) -> String {
    format!(
        "{}/security/{}",
        skill_audit_url(source, slug),
        crate::utils::url::encode_uri_component(provider_slug)
    )
}

pub fn has_flagged_audits(data: Option<&AuditResponse>, slugs: &[String]) -> bool {
    let Some(data) = data else { return false };
    slugs
        .iter()
        .any(|slug| data.skills.get(slug).is_some_and(skill_has_flagged_audit))
}

pub fn has_critical_audits(data: Option<&AuditResponse>, slugs: &[String]) -> bool {
    let Some(data) = data else { return false };
    slugs.iter().any(|slug| {
        data.skills
            .get(slug)
            .is_some_and(|skill| all_audits(skill).iter().any(|a| is_critical_audit(Some(a))))
    })
}

pub fn has_critical_findings(findings: &[AuditFinding]) -> bool {
    findings
        .iter()
        .any(|finding| finding.severity.to_lowercase() == "critical")
}

/// `SKILLS_AUDIT_BLOCKED` diagnostic (upstream catalog entry).
pub fn audit_blocked_diagnostic(skills: &[String], url: &str) -> Diagnostic {
    Diagnostic::new(
        "SKILLS_AUDIT_BLOCKED",
        format!(
            "Blocked due to critical security audit findings on skills.sh: {}",
            skills.join(", ")
        ),
    )
    .with_fix(format!(
        "Review the findings at {url}. Re-run with --bypass-audit (or --yes on add/update) to proceed anyway."
    ))
}

pub fn extract_skill_findings(
    data: Option<&SkillAuditData>,
    source: Option<&str>,
    slug: &str,
) -> Vec<AuditFinding> {
    let Some(data) = data else { return Vec::new() };
    let effective = effective_providers(data);
    if effective.is_empty() {
        return data.findings.clone();
    }
    let source = source.filter(|s| !s.is_empty());
    let mut findings = Vec::new();
    for (meta, partner) in effective {
        if !is_flagged_audit(Some(partner)) {
            continue;
        }
        let alert_count = partner.alerts.unwrap_or(0);
        let status = {
            let sanitized = sanitize_metadata(
                &partner
                    .status
                    .clone()
                    .unwrap_or_else(|| "warn".into())
                    .to_lowercase(),
            );
            if sanitized.is_empty() {
                "warn".to_string()
            } else {
                sanitized
            }
        };
        let severity = if partner.risk == "critical" {
            "critical".to_string()
        } else {
            let raw = partner
                .risk_level
                .clone()
                .unwrap_or_else(|| partner.risk.clone())
                .to_lowercase();
            let sanitized = sanitize_metadata(&raw);
            if sanitized.is_empty() {
                "unknown".to_string()
            } else {
                sanitized
            }
        };
        let upper_status = status.to_uppercase();
        let upper_severity = severity.to_uppercase();
        let short_detail = if meta.key == "socket" && alert_count > 0 {
            format_alert_count(alert_count)
        } else if FLAGGED_RISKS.contains(&partner.risk.as_str()) {
            format!("{} risk", partner.risk)
        } else if alert_count > 0 {
            format_alert_count(alert_count)
        } else {
            status.clone()
        };
        let fallback_summary = if alert_count > 0 {
            format!("{} reported.", format_alert_count(alert_count))
        } else {
            format!("{} risk reported.", capitalize_risk(&partner.risk))
        };
        let categories: Vec<String> = partner
            .categories
            .clone()
            .unwrap_or_default()
            .iter()
            .map(|c| sanitize_metadata(c))
            .filter(|c| !c.is_empty())
            .collect();
        findings.push(AuditFinding {
            provider_key: meta.key.to_string(),
            provider: sanitize_metadata(partner.provider.as_deref().unwrap_or(meta.label)),
            short_summary: format!("{}: {}", meta.short_label, short_detail),
            label: sanitize_metadata(&if upper_severity == "UNKNOWN"
                || upper_severity == upper_status
            {
                upper_status.clone()
            } else {
                format!("{upper_status} · {upper_severity}")
            }),
            status,
            severity,
            summary: sanitize_metadata(partner.summary.as_deref().unwrap_or(&fallback_summary)),
            categories,
            review_url: source
                .map(|s| provider_audit_url(s, slug, meta.slug))
                .unwrap_or_default(),
        });
    }
    findings
}

pub fn fetch_audit_data(
    source: &str,
    skill_slugs: &[String],
    timeout_ms: u64,
) -> Result<Option<AuditResponse>> {
    if !is_audit_enabled() {
        return Ok(None);
    }
    let policy = get_audit_policy();
    let mut seen: HashSet<String> = HashSet::new();
    let mut unique_slugs: Vec<String> = Vec::new();
    for slug in skill_slugs {
        if !seen.insert(slug.clone()) {
            continue;
        }
        let excluded = crate::config::schema::is_audit_excluded(
            policy.as_ref().map(|p| p.exclude.as_slice()),
            source,
            Some(slug),
        );
        if !excluded {
            unique_slugs.push(slug.clone());
        }
    }
    if unique_slugs.is_empty() {
        return Ok(None);
    }

    let (compact_url, detail_root) = audit_endpoints();
    let query = format!(
        "source={}&skills={}",
        form_encode(source),
        form_encode(&unique_slugs.join(","))
    );
    let Some(body) = fetch_text_with_timeout(&format!("{compact_url}?{query}"), timeout_ms) else {
        return Ok(None);
    };
    let mut skills: HashMap<String, SkillAuditData> =
        match serde_json::from_str::<HashMap<String, SkillAuditData>>(&body) {
            Ok(map) => map,
            Err(_) => return Ok(None),
        };

    let flagged_slugs: Vec<String> = unique_slugs
        .iter()
        .filter(|slug| skills.get(*slug).is_some_and(skill_has_flagged_audit))
        .cloned()
        .collect();

    for slug in &flagged_slugs {
        let url = format!(
            "{detail_root}/api/v1/skills/audit/{}/{}",
            crate::utils::url::encode_uri_component(source),
            crate::utils::url::encode_uri_component(slug)
        );
        let Some(detail_body) = fetch_text_with_timeout(&url, timeout_ms) else {
            continue;
        };
        let Ok(value) = serde_json::from_str::<serde_json::Value>(&detail_body) else {
            continue;
        };
        let Some(audits) = value.get("audits").and_then(|v| v.as_array()) else {
            continue;
        };
        let details: Vec<AuditDetail> = audits
            .iter()
            .filter_map(|item| serde_json::from_value(item.clone()).ok())
            .collect();
        let Some(entry) = skills.get_mut(slug) else {
            continue;
        };
        for detail in &details {
            let Some(meta) = PROVIDERS.iter().find(|m| m.slug == detail.slug) else {
                continue;
            };
            enrich_with_detail(entry, meta.key, detail);
        }
    }

    Ok(Some(AuditResponse { skills }))
}

pub fn find_flagged_audits(
    sources: &[(crate::types::ParsedSource, Vec<Skill>)],
) -> Result<Vec<FlaggedSkillAudit>> {
    // Group by GitHub owner/repo, preserving first-appearance order.
    let mut groups: Vec<(String, crate::types::ParsedSource, Vec<Skill>)> = Vec::new();
    for (parsed, skills) in sources {
        if parsed.kind != SourceKind::Github || skills.is_empty() {
            continue;
        }
        let Some(repo) = get_owner_repo(parsed) else {
            continue;
        };
        if let Some(group) = groups.iter_mut().find(|(r, _, _)| *r == repo) {
            group.2.extend(skills.iter().cloned());
        } else {
            groups.push((repo, parsed.clone(), skills.clone()));
        }
    }
    if groups.is_empty() || !is_audit_enabled() {
        return Ok(Vec::new());
    }

    let mut found = Vec::new();
    for (repo, parsed, skills) in &groups {
        // upstream: isPrivate = lookup?.private; warn only when it is exactly null.
        // parser.rs maps a null wire `private` to Some(false) with no canonical
        // full_name, so that shape is treated as an unconfirmed (null) lookup.
        let info = lookup_github_repo(parsed).ok().flatten();
        let unconfirmed = match info.as_ref() {
            None => false,
            Some(info) if info.private == Some(false) => info.full_name.is_none(),
            Some(info) => info.private.is_none(),
        };
        if unconfirmed {
            warn(&Diagnostic::new(
                "SKILLS_AUDIT_SKIPPED",
                format!(
                    "Skipped security assessments for {repo}: GitHub did not confirm it is public, often because of a rate limit"
                ),
            ));
        }
        let confirmed_public = matches!(
            info.as_ref(),
            Some(info) if info.private == Some(false) && info.full_name.is_some()
        );
        if !confirmed_public {
            continue;
        }

        let slugs: Vec<String> = skills.iter().map(audit_skill_slug).collect();
        let audits = fetch_audit_data(repo, &slugs, 3000).ok().flatten();
        for skill in skills {
            let slug = audit_skill_slug(skill);
            let findings = extract_skill_findings(
                audits.as_ref().and_then(|a| a.skills.get(&slug)),
                Some(repo),
                &slug,
            );
            if findings.is_empty() {
                continue;
            }
            let url = skill_audit_url(repo, &slug);
            let display_name = audit_skill_display_name(skill);
            let flagged: Vec<String> = findings.iter().map(|f| f.short_summary.clone()).collect();
            let diagnostic = Diagnostic::new(
                "SKILLS_AUDIT_FLAGGED",
                format!(
                    "Security audits on skills.sh flag {display_name}: {}",
                    flagged.join(", ")
                ),
            );
            found.push(FlaggedSkillAudit {
                skill: Some(skill.clone()),
                source: repo.clone(),
                slug: slug.clone(),
                url,
                findings,
                diagnostic: Some(diagnostic),
            });
        }
    }
    Ok(found)
}

fn wrap_text(text: &str, max_width: usize) -> Vec<String> {
    let collapsed = strip_terminal_escapes(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let mut lines = Vec::new();
    let mut current = String::new();
    for word in collapsed.split(' ') {
        if word.is_empty() {
            continue;
        }
        if !current.is_empty() && current.chars().count() + word.chars().count() + 1 > max_width {
            lines.push(current);
            current = word.to_string();
        } else if current.is_empty() {
            current = word.to_string();
        } else {
            current.push(' ');
            current.push_str(word);
        }
    }
    if !current.is_empty() {
        lines.push(current);
    }
    lines
}

/// `Critical`, `High`, … (or the status when the severity is unknown).
fn format_severity_badge(finding: &AuditFinding) -> String {
    let severity = finding.severity.to_lowercase();
    let known = !severity.is_empty() && severity != "unknown";
    let source = if known { &severity } else { &finding.status };
    let mut chars = source.chars();
    let text = match chars.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), chars.as_str()),
        None => String::new(),
    };
    if severity == "critical" {
        PC.red(&PC.bold(&text))
    } else if severity == "high" || finding.status.eq_ignore_ascii_case("fail") {
        PC.red(&text)
    } else {
        PC.yellow(&text)
    }
}

/// One block per skill: name, each finding with its wrapped summary, and one
/// review URL (upstream `formatFlaggedFindings`).
fn format_flagged_entries(
    entries: &[(String, Vec<AuditFinding>, Option<String>)],
    heading: Option<&str>,
) -> Vec<String> {
    const MAX_LINE_WIDTH: usize = 80;
    let mut out = Vec::new();
    let flagged = entries
        .iter()
        .filter(|(_, findings, _)| !findings.is_empty());
    for (index, (display_name, findings, review_url)) in flagged.enumerate() {
        if index == 0 {
            if let Some(heading) = heading {
                out.push(PC.yellow(&PC.bold(heading)));
            }
        }
        if index > 0 || heading.is_some() {
            out.push(String::new());
        }
        out.push(PC.cyan(&sanitize_metadata(display_name)));
        for finding in findings {
            let head = format!(
                "  {} {} {}",
                finding.provider,
                PC.dim("·"),
                format_severity_badge(finding)
            );
            let categories = finding.categories.join(", ").replace('_', " ");
            let head_width = strip_terminal_escapes(&head).chars().count();
            if categories.is_empty() {
                out.push(head);
            } else if head_width + 3 + categories.chars().count() <= MAX_LINE_WIDTH {
                out.push(format!("{head}{}", PC.dim(&format!(" · {categories}"))));
            } else {
                out.push(head);
                for line in wrap_text(&categories, MAX_LINE_WIDTH - 4) {
                    out.push(format!("    {}", PC.dim(&line)));
                }
            }
            for line in wrap_text(&finding.summary, MAX_LINE_WIDTH - 4) {
                out.push(format!("    {}", PC.dim(&line)));
            }
        }
        let url = review_url.as_deref().unwrap_or(&findings[0].review_url);
        if !url.is_empty() {
            out.push(format!("  {}", PC.dim(url)));
        }
    }
    out
}

pub fn format_flagged_findings(entries: &[(String, Vec<AuditFinding>)]) -> Vec<String> {
    let entries: Vec<_> = entries
        .iter()
        .map(|(name, findings)| (name.clone(), findings.clone(), None))
        .collect();
    format_flagged_entries(&entries, None)
}

/// `Risk: MEDIUM · 2 issues` -> `2 issues` (the diagnostic already names the
/// risk).
fn strip_risk_prefix(summary: &str) -> &str {
    let strip = || {
        let head = summary.get(..5)?;
        if !head.eq_ignore_ascii_case("risk:") {
            return None;
        }
        let rest = summary[5..].trim_start();
        let after = rest.trim_start_matches(|c: char| c.is_ascii_alphabetic());
        if after.len() == rest.len() {
            return None;
        }
        after.trim_start().strip_prefix(['·', ':', '-'])
    };
    strip().unwrap_or(summary).trim()
}

fn format_compact_finding(finding: &AuditFinding) -> Vec<String> {
    let summary = strip_risk_prefix(&finding.summary);
    let categories = finding.categories.join(", ").replace('_', " ");
    if !summary.is_empty() && summary.chars().count() <= 56 && categories.is_empty() {
        return vec![format!(
            "{} {} {}",
            finding.provider,
            PC.dim("·"),
            PC.dim(summary)
        )];
    }
    let mut lines = vec![if categories.is_empty() {
        finding.provider.clone()
    } else {
        format!(
            "{} {} {}",
            finding.provider,
            PC.dim("·"),
            PC.dim(&categories)
        )
    }];
    lines.extend(
        wrap_text(summary, 76)
            .iter()
            .map(|line| format!("  {}", PC.dim(line))),
    );
    lines
}

fn pad_visible(text: &str, width: usize) -> String {
    let visible = strip_terminal_escapes(text).chars().count();
    let mut padded = text.to_string();
    if width > visible {
        padded.push_str(&" ".repeat(width - visible));
    }
    padded
}

fn format_audit_cell(audit: Option<&PartnerAudit>, is_socket: bool) -> String {
    let Some(audit) = audit else {
        return PC.dim("--");
    };
    if is_socket {
        let alerts = audit.alerts.unwrap_or(0);
        return if alerts > 0 {
            PC.red(&format_alert_count(alerts))
        } else {
            PC.green("0 alerts")
        };
    }
    match audit.risk.as_str() {
        "critical" => PC.red(&PC.bold("Critical")),
        "high" => PC.red("High"),
        "medium" => PC.yellow("Medium"),
        "low" => PC.green("Low"),
        "safe" => PC.green("Safe"),
        _ => PC.dim("--"),
    }
}

pub fn build_security_lines(
    data: Option<&AuditResponse>,
    skills: &[(String, String)],
    source: &str,
) -> Vec<String> {
    let Some(data) = data else { return Vec::new() };
    let has_any = skills
        .iter()
        .any(|(slug, _)| data.skills.get(slug).is_some_and(has_any_audit_entry));
    if !has_any {
        return Vec::new();
    }

    let display_names: Vec<String> = skills
        .iter()
        .map(|(_, display)| sanitize_metadata(display))
        .collect();
    let name_column_width = display_names
        .iter()
        .map(|n| n.chars().count())
        .max()
        .unwrap_or(0)
        .min(36);

    let flagged_entries: Vec<(String, Vec<AuditFinding>, Option<String>)> = skills
        .iter()
        .map(|(slug, display)| {
            (
                display.clone(),
                extract_skill_findings(data.skills.get(slug), Some(source), slug),
                Some(skill_audit_url(source, slug)),
            )
        })
        .collect();
    let flagged_lines = format_flagged_entries(&flagged_entries, Some("Review before installing:"));

    let mut lines = vec![format!(
        "{}{}{}{}",
        pad_visible("", name_column_width + 2),
        pad_visible(&PC.dim("Gen"), 11),
        pad_visible(&PC.dim("Socket"), 12),
        PC.dim("Snyk")
    )];

    for (index, (slug, _)) in skills.iter().enumerate() {
        let entry = data.skills.get(slug);
        let by_key: HashMap<&str, &PartnerAudit> = entry
            .map(|e| {
                effective_providers(e)
                    .into_iter()
                    .map(|(meta, audit)| (meta.key, audit))
                    .collect()
            })
            .unwrap_or_default();
        let raw_name = &display_names[index];
        let label = if raw_name.chars().count() > name_column_width {
            let take = name_column_width.saturating_sub(1);
            format!("{}…", raw_name.chars().take(take).collect::<String>())
        } else {
            raw_name.clone()
        };
        lines.push(format!(
            "{}{}{}{}",
            pad_visible(&PC.cyan(&label), name_column_width + 2),
            pad_visible(&format_audit_cell(by_key.get("ath").copied(), false), 11),
            pad_visible(&format_audit_cell(by_key.get("socket").copied(), true), 12),
            format_audit_cell(by_key.get("snyk").copied(), false)
        ));
    }

    lines.push(String::new());
    if flagged_lines.is_empty() {
        lines.push(format!(
            "{} {}",
            PC.dim("Details:"),
            PC.dim(&source_audit_base_url(source))
        ));
    } else {
        lines.extend(flagged_lines);
    }
    lines
}

pub fn build_json_security(
    data: Option<&AuditResponse>,
    slug: &str,
    source: Option<&str>,
) -> JsonSecurityInfo {
    let Some(data) = data else {
        return JsonSecurityInfo::default();
    };
    let Some(entry) = data.skills.get(slug) else {
        return JsonSecurityInfo::default();
    };
    let effective = effective_providers(entry);
    if effective.is_empty() && entry.findings.is_empty() {
        return JsonSecurityInfo::default();
    }
    let by_key: HashMap<&str, &PartnerAudit> = effective
        .iter()
        .map(|(meta, audit)| (meta.key, *audit))
        .collect();
    let findings = extract_skill_findings(Some(entry), source, slug);
    let flagged = !findings.is_empty();
    JsonSecurityInfo {
        gen: by_key
            .get("ath")
            .map(|a| serde_json::Value::String(a.risk.clone())),
        socket: by_key
            .get("socket")
            .map(|a| serde_json::Value::String(format_alert_count(a.alerts.unwrap_or(0)))),
        snyk: by_key
            .get("snyk")
            .map(|a| serde_json::Value::String(a.risk.clone())),
        flagged,
        findings: if flagged {
            Some(
                findings
                    .iter()
                    .map(|f| JsonSecurityFinding {
                        provider: f.provider.clone(),
                        status: f.status.clone(),
                        severity: f.severity.clone(),
                        summary: f.summary.clone(),
                        categories: if f.categories.is_empty() {
                            None
                        } else {
                            Some(f.categories.clone())
                        },
                        review_url: Some(f.review_url.clone()),
                    })
                    .collect(),
            )
        } else {
            None
        },
        details: source.filter(|s| !s.is_empty()).map(source_audit_base_url),
    }
}

pub fn report_flagged_audit(flagged_audit: &FlaggedSkillAudit) {
    if let Some(diagnostic) = flagged_audit.diagnostic.as_ref() {
        warn(diagnostic);
    }
    let lines: Vec<String> = flagged_audit
        .findings
        .iter()
        .flat_map(format_compact_finding)
        .collect();
    if lines.is_empty() {
        return;
    }
    if crate::ui::prompts::is_in_clack_flow() {
        crate::ui::prompts::clack_warn_detail(&lines.join("\n"));
    } else {
        eprintln!("{}", lines.join("\n"));
    }
}

/// Prompt on a flagged audit in interactive runs; in non-interactive runs
/// report it and block only when findings are critical and `--yes` was not
/// explicitly given (upstream `confirmFlaggedSkill`). `message` is a template
/// whose first `{}` is replaced with the sanitized skill display name.
pub fn confirm_flagged_skill(
    flagged_audit: Option<&FlaggedSkillAudit>,
    prompt: bool,
    explicit_yes: bool,
    message: &str,
    on_decline: &dyn Fn(&str),
) -> Result<bool> {
    let Some(flagged_audit) = flagged_audit else {
        return Ok(true);
    };
    let skill_name = sanitize_metadata(
        &flagged_audit
            .skill
            .as_ref()
            .map(audit_skill_display_name)
            .unwrap_or_else(|| flagged_audit.slug.clone()),
    );

    if prompt {
        crate::ui::prompts::with_clack_warnings(|| report_flagged_audit(flagged_audit));
        let message = message.replacen("{}", &skill_name, 1);
        let confirmed = crate::ui::prompts::prompt_confirm(&message, false);
        if confirmed == Some(true) {
            return Ok(true);
        }
        on_decline(&skill_name);
        return Ok(false);
    }

    report_flagged_audit(flagged_audit);
    if !explicit_yes && has_critical_findings(&flagged_audit.findings) {
        return Err(audit_blocked_diagnostic(&[skill_name], &flagged_audit.url));
    }
    Ok(true)
}
