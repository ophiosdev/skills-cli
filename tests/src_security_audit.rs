mod common;
use serde_json::json;
use skills::security::audit::{
    build_json_security, build_security_lines, fetch_audit_data, is_flagged_audit, AuditResponse,
    PartnerAudit, SkillAuditData,
};
use skills::skills::sanitize::strip_terminal_escapes;
use std::collections::HashMap;
use std::sync::{Arc, Mutex};

// upstream shape gap: `AuditResponse` here is `{skills: {slug: SkillAuditData}}` with a
// single `Option<PartnerAudit>` per skill, while upstream is
// `Record<slug, Record<providerKey, PartnerAudit>>`. Fixtures below therefore
// carry the one provider upstream asserts on in `audit` (provider name in
// `PartnerAudit.provider`, as in tests/rename.rs); multi-provider
// fields upstream also emits (e.g. `gen` beside `socket` in buildJsonSecurity) cannot
// be represented alongside it and are reported as gaps where they occur.

use common::{percent_decode, query_pairs, request_target, snapshot, SavedEnv};
static ENV_LOCK: Mutex<()> = Mutex::new(());
static ENV_KEYS: &[&str] = &["SKILLS_AUDIT_URL", "DISABLE_TELEMETRY", "DO_NOT_TRACK"];

fn partner(risk: &str, alerts: Option<u64>) -> PartnerAudit {
    PartnerAudit {
        risk: risk.into(),
        alerts,
        analyzed_at: "2026-08-31T00:00:00Z".into(),
        ..Default::default()
    }
}

fn response_slug(slug: &str, audit: PartnerAudit) -> AuditResponse {
    AuditResponse {
        skills: HashMap::from([(
            slug.to_string(),
            SkillAuditData {
                audit: Some(audit),
                findings: vec![],
            },
        )]),
    }
}

fn render(data: &AuditResponse) -> String {
    strip_terminal_escapes(
        &build_security_lines(
            Some(data),
            &[(
                "connected-service-automation".to_string(),
                "connected-service-automation".to_string(),
            )],
            "colinalexander/super-skills",
        )
        .join("\n"),
    )
}

/// Capture server for `fetch_audit_data`: `SKILLS_AUDIT_URL` points at
/// `/tele/audit` (compact upstream `AuditResponse` JSON); any path containing
/// `/skills/audit/` is the detail-enrichment route keyed by trailing slug.
use common::{capture_server, Resp};

fn spawn_fetch_server(
    compact_body: String,
    detail_status: String,
    detail_body: String,
) -> (String, Arc<Mutex<Vec<String>>>) {
    capture_server(move |req| {
        let (status, body) = if req.path.starts_with("/tele/audit") {
            ("200 OK".to_string(), compact_body.clone())
        } else if req.path.contains("/skills/audit/") {
            (detail_status.clone(), detail_body.clone())
        } else {
            ("404 Not Found".to_string(), "not found".to_string())
        };
        let code: u16 = status
            .split_whitespace()
            .next()
            .unwrap_or("200")
            .parse()
            .unwrap_or(200);
        Resp::text(code, &body).with_header("content-type", "application/json")
    })
}

#[test]
fn enriches_only_flagged_skills_and_deduplicates_slugs() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = SavedEnv::capture(ENV_KEYS);
    let compact = json!({
        "warned": {"socket": {"risk": "medium", "alerts": 1, "analyzedAt": "2026-08-31T00:00:00Z"}},
        "safe": {"socket": {"risk": "safe", "alerts": 0, "analyzedAt": "2026-08-31T00:00:00Z"}}
    })
    .to_string();
    let detail = json!({
        "audits": [{
            "provider": "Socket",
            "slug": "socket",
            "status": "warn",
            "summary": "One actionable warning.",
            "auditedAt": "2026-08-31T00:00:00Z",
            "riskLevel": "MEDIUM"
        }]
    })
    .to_string();
    let (base, requests) = spawn_fetch_server(compact, "200 OK".to_string(), detail);
    let audit_url = format!("{base}/tele/audit");
    saved.set_pairs(&[
        ("SKILLS_AUDIT_URL", &audit_url),
        ("DISABLE_TELEMETRY", ""),
        ("DO_NOT_TRACK", ""),
    ]);

    let result = fetch_audit_data(
        "owner/repo",
        &[
            "warned".to_string(),
            "safe".to_string(),
            "warned".to_string(),
        ],
        3000,
    )
    .unwrap()
    .expect("audit data");

    drop(saved);
    let all = snapshot(&requests);
    assert_eq!(all.len(), 2, "fetch calls={all:?}");
    let compact_reqs: Vec<&String> = all
        .iter()
        .filter(|r| request_target(r).starts_with("/tele/audit"))
        .collect();
    assert_eq!(compact_reqs.len(), 1, "requests={all:?}");
    assert_eq!(
        query_pairs(compact_reqs[0]),
        vec![
            ("source".to_string(), "owner/repo".to_string()),
            ("skills".to_string(), "warned,safe".to_string()),
        ]
    );
    let detail_reqs: Vec<&String> = all
        .iter()
        .filter(|r| request_target(r).contains("/skills/audit/"))
        .collect();
    assert_eq!(detail_reqs.len(), 1, "requests={all:?}");
    assert_eq!(
        percent_decode(&request_target(detail_reqs[0])),
        "/api/v1/skills/audit/owner/repo/warned"
    );

    let warned = result.skills["warned"]
        .audit
        .as_ref()
        .expect("warned audit");
    assert_eq!(warned.provider.as_deref(), Some("Socket"));
    assert_eq!(warned.status.as_deref(), Some("warn"));
    assert_eq!(warned.summary.as_deref(), Some("One actionable warning."));
    assert_eq!(warned.risk_level.as_deref(), Some("MEDIUM"));
    assert_eq!(warned.risk, "medium");
    assert_eq!(warned.alerts, Some(1));
    let safe = result.skills["safe"].audit.as_ref().expect("safe audit");
    assert_eq!(safe.summary, None);
    assert_eq!(safe.risk, "safe");
    assert_eq!(safe.alerts, Some(0));
}

#[test]
fn preserves_compact_findings_when_detail_enrichment_fails() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = SavedEnv::capture(ENV_KEYS);
    let compact = json!({
        "warned": {"socket": {"risk": "low", "alerts": 1, "analyzedAt": "2026-08-31T00:00:00Z"}}
    })
    .to_string();
    let (base, requests) = spawn_fetch_server(
        compact,
        "503 Service Unavailable".to_string(),
        String::new(),
    );
    let audit_url = format!("{base}/tele/audit");
    saved.set_pairs(&[
        ("SKILLS_AUDIT_URL", &audit_url),
        ("DISABLE_TELEMETRY", ""),
        ("DO_NOT_TRACK", ""),
    ]);

    let result = fetch_audit_data("owner/repo", &["warned".to_string()], 3000)
        .unwrap()
        .expect("audit data");

    drop(saved);
    assert_eq!(
        snapshot(&requests).len(),
        2,
        "requests={:?}",
        snapshot(&requests)
    );
    let warned = result.skills["warned"]
        .audit
        .as_ref()
        .expect("warned audit");
    assert_eq!(warned.risk, "low");
    assert_eq!(warned.alerts, Some(1));
    assert_eq!(warned.summary, None);
    assert_eq!(warned.provider, None);
    assert_eq!(warned.status, None);
}

#[test]
fn flags_medium_high_critical_risk_alerts_or_warn_fail_status() {
    assert!(!is_flagged_audit(None));
    assert!(!is_flagged_audit(Some(&partner("safe", Some(0)))));
    assert!(!is_flagged_audit(Some(&partner("low", Some(0)))));
    assert!(is_flagged_audit(Some(&partner("medium", None))));
    assert!(is_flagged_audit(Some(&partner("high", None))));
    assert!(is_flagged_audit(Some(&partner("critical", None))));
    assert!(is_flagged_audit(Some(&partner("low", Some(1)))));
    for status in ["warn", "fail"] {
        let mut a = partner("safe", None);
        a.status = Some(status.into());
        assert!(is_flagged_audit(Some(&a)), "status={status}");
    }
}

#[test]
fn shows_enriched_warning_details_and_provider_specific_review_url() {
    let mut audit = partner("medium", Some(1));
    audit.provider = Some("Socket".into());
    audit.status = Some("warn".into());
    audit.summary = Some("Broad scope permits high-impact external actions.".into());
    audit.risk_level = Some("MEDIUM".into());
    audit.categories = Some(vec!["ANOMALY".to_string()]);
    let output = render(&response_slug("connected-service-automation", audit));

    assert!(
        output.contains("Review before installing:"),
        "output={output}"
    );
    assert!(
        output.contains("connected-service-automation · Socket · WARN · MEDIUM · ANOMALY"),
        "output={output}"
    );
    assert!(
        output.contains("Broad scope permits high-impact external actions."),
        "output={output}"
    );
    assert!(
        output.contains(
            "https://skills.sh/colinalexander/super-skills/connected-service-automation/security/socket"
        ),
        "output={output}"
    );
}

#[test]
fn falls_back_to_compact_alert_when_detail_enrichment_unavailable() {
    let mut audit = partner("low", Some(1));
    audit.provider = Some("Socket".into());
    let output = render(&response_slug("connected-service-automation", audit));

    assert!(
        output.contains("connected-service-automation · Socket · WARN · LOW"),
        "output={output}"
    );
    assert!(output.contains("1 alert reported."), "output={output}");
    assert!(
        output.contains("/connected-service-automation/security/socket"),
        "output={output}"
    );
}

#[test]
fn keeps_passing_audits_compact() {
    let mut audit = partner("safe", Some(0));
    audit.provider = Some("Socket".into());
    let output = render(&response_slug("connected-service-automation", audit));

    assert!(
        !output.contains("Review before installing:"),
        "output={output}"
    );
    assert!(output.contains("0 alerts"), "output={output}");
}

#[test]
fn strips_terminal_escapes_from_remote_audit_text() {
    let mut audit = partner("medium", Some(1));
    audit.provider = Some("\u{1b}]8;;https://example.com\u{7}Socket\u{1b}]8;;\u{7}".into());
    audit.status = Some("warn".into());
    audit.summary = Some("\u{1b}[31mRemote warning\u{1b}[0m".into());
    audit.risk_level = Some("MEDIUM".into());
    let output = build_security_lines(
        Some(&response_slug("connected-service-automation", audit)),
        &[(
            "connected-service-automation".to_string(),
            "connected-service-automation".to_string(),
        )],
        "colinalexander/super-skills",
    )
    .join("\n");

    assert!(
        !output.contains("\u{1b}]8;;https://example.com"),
        "output={output:?}"
    );
    assert!(
        !output.contains("\u{1b}[31mRemote warning"),
        "output={output:?}"
    );
    let stripped = strip_terminal_escapes(&output);
    assert!(
        stripped.contains("Socket · WARN · MEDIUM"),
        "output={stripped}"
    );
    assert!(stripped.contains("Remote warning"), "output={stripped}");
}

#[test]
fn returns_compact_json_with_flagged_false_when_all_audits_pass() {
    // upstream fixture also carries ath:{risk:'safe'} -> gen:'safe'. Single-audit stub
    // shape cannot hold ath beside socket (see header gap), so this asserts the
    // socket half of the upstream object literally; `gen` must be None under the stub.
    let mut audit = partner("safe", Some(0));
    audit.provider = Some("Socket".into());
    let json_info = build_json_security(
        Some(&response_slug("safe", audit)),
        "safe",
        Some("owner/repo"),
    );

    assert_eq!(json_info.gen, None);
    assert_eq!(json_info.socket, Some(json!("0 alerts")));
    assert_eq!(json_info.snyk, None);
    assert!(!json_info.flagged);
    assert_eq!(json_info.findings, None);
    assert_eq!(
        json_info.details.as_deref(),
        Some("https://skills.sh/owner/repo")
    );
}

#[test]
fn includes_sanitized_findings_and_review_urls_when_flagged() {
    let mut audit = partner("high", None);
    audit.provider = Some("Snyk".into());
    audit.status = Some("fail".into());
    audit.summary = Some("\u{1b}[31mExecutes arbitrary shell\u{1b}[0m".into());
    audit.risk_level = Some("HIGH".into());
    audit.categories = Some(vec!["COMMAND_EXECUTION".to_string()]);
    let json_info = build_json_security(
        Some(&response_slug("risky", audit)),
        "risky",
        Some("owner/repo"),
    );

    assert_eq!(json_info.gen, None);
    assert_eq!(json_info.socket, None);
    assert_eq!(json_info.snyk, Some(json!("high")));
    assert!(json_info.flagged);
    let findings = json_info.findings.as_ref().expect("findings");
    assert_eq!(findings.len(), 1);
    assert_eq!(findings[0].provider, "Snyk");
    assert_eq!(findings[0].status, "fail");
    assert_eq!(findings[0].severity, "high");
    assert_eq!(findings[0].summary, "Executes arbitrary shell");
    assert_eq!(
        findings[0].categories,
        Some(vec!["COMMAND_EXECUTION".to_string()])
    );
    assert_eq!(
        findings[0].review_url.as_deref(),
        Some("https://skills.sh/owner/repo/risky/security/snyk")
    );
    assert_eq!(
        json_info.details.as_deref(),
        Some("https://skills.sh/owner/repo")
    );
}
