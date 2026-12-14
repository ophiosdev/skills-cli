//! Ported from referenences/vendor/skills/src/security/audit.test.ts
mod common;
use common::*;
use serde_json::json;
use skills::security::audit::{
    build_json_security, build_security_lines, fetch_audit_data, is_flagged_audit, AuditResponse,
    PartnerAudit, SkillAuditData,
};
use skills::skills::sanitize::strip_terminal_escapes;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// TS shape gap: `AuditResponse` here is `{skills: {slug: SkillAuditData}}` with a
// single `Option<PartnerAudit>` per skill, while TS is
// `Record<slug, Record<providerKey, PartnerAudit>>`. Fixtures below therefore
// carry the one provider TS asserts on in `audit` (provider name in
// `PartnerAudit.provider`, as in tests/rename-telemetry.rs); multi-provider
// fields TS also emits (e.g. `gen` beside `socket` in buildJsonSecurity) cannot
// be represented alongside it and are reported as gaps where they occur.

static ENV_LOCK: Mutex<()> = Mutex::new(());
static ENV_KEYS: &[&str] = &[
    "SKILLS_AUDIT_URL",
    "SKILLS_TELEMETRY_URL",
    "DISABLE_TELEMETRY",
    "DO_NOT_TRACK",
];

struct SavedEnv(Vec<(&'static str, Option<std::ffi::OsString>)>);
impl SavedEnv {
    fn capture() -> Self {
        SavedEnv(ENV_KEYS.iter().map(|k| (*k, std::env::var_os(k))).collect())
    }
    fn set(&self, pairs: &[(&str, &str)]) {
        for (k, v) in pairs {
            std::env::set_var(k, v);
        }
    }
}
impl Drop for SavedEnv {
    fn drop(&mut self) {
        for (k, v) in self.0.drain(..) {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
    }
}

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

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn request_target(request: &str) -> String {
    request.split_whitespace().nth(1).unwrap_or("").to_string()
}

fn query_pairs(request: &str) -> Vec<(String, String)> {
    let target = request_target(request);
    let query = target.split_once('?').map(|(_, q)| q).unwrap_or("");
    query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect()
}

/// Capture server for `fetch_audit_data`: `SKILLS_AUDIT_URL` points at
/// `/tele/audit` (compact TS `AuditResponse` JSON); any path containing
/// `/skills/audit/` is the detail-enrichment route keyed by trailing slug.
fn spawn_fetch_server(
    compact_body: String,
    detail_status: String,
    detail_body: String,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                    captured
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(request.clone());
                    let target = request_target(&request);
                    let (status, body) = if target.starts_with("/tele/audit") {
                        ("200 OK".to_string(), compact_body.clone())
                    } else if target.contains("/skills/audit/") {
                        (detail_status.clone(), detail_body.clone())
                    } else {
                        ("404 Not Found".to_string(), "not found".to_string())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    (base, requests)
}

fn snapshot(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    requests.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

#[test]
fn enriches_only_flagged_skills_and_deduplicates_slugs() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = SavedEnv::capture();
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
    saved.set(&[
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
    let saved = SavedEnv::capture();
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
    saved.set(&[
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
    assert_eq!(is_flagged_audit(None), false);
    assert_eq!(is_flagged_audit(Some(&partner("safe", Some(0)))), false);
    assert_eq!(is_flagged_audit(Some(&partner("low", Some(0)))), false);
    assert_eq!(is_flagged_audit(Some(&partner("medium", None))), true);
    assert_eq!(is_flagged_audit(Some(&partner("high", None))), true);
    assert_eq!(is_flagged_audit(Some(&partner("critical", None))), true);
    assert_eq!(is_flagged_audit(Some(&partner("low", Some(1)))), true);
    for status in ["warn", "fail"] {
        let mut a = partner("safe", None);
        a.status = Some(status.into());
        assert_eq!(is_flagged_audit(Some(&a)), true, "status={status}");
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
    // TS fixture also carries ath:{risk:'safe'} -> gen:'safe'. Single-audit stub
    // shape cannot hold ath beside socket (see header gap), so this asserts the
    // socket half of the TS object literally; `gen` must be None under the stub.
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
    assert_eq!(json_info.flagged, false);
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
    assert_eq!(json_info.flagged, true);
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
