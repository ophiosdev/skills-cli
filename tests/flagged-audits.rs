mod common;
use serde_json::json;
use skills::security::audit::{find_flagged_audits, FlaggedSkillAudit};
use skills::sources::parser::{parse_source, ParseSourceOptions};
use skills::types::{ParsedSource, Skill, SourceKind};
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::MAIN_SEPARATOR;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// upstream mocks `fetch` and `lookupGitHubRepo`. Rust seam: a local capture server
// behind `SKILLS_AUDIT_URL` (/tele/audit compact + /skills/audit/ detail) and
// `SKILLS_GITHUB_API_URL` (/repos/<owner>/<repo> visibility), with env mutation
// serialised on ENV_LOCK and restored on drop.
// upstream seam gap: the `console.warn` count/text assertion in
// `warns_only_when_github_cannot_confirm...` has no in-process capture seam
// (diagnostics::warn prints to stderr); that case asserts the observable
// wire/return effects (no audit fetch, empty result, lookup slugs) instead.

static ENV_LOCK: Mutex<()> = Mutex::new(());
static ENV_KEYS: &[&str] = &[
    "SKILLS_AUDIT_URL",
    "SKILLS_GITHUB_API_URL",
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

#[derive(Clone, Copy, PartialEq)]
enum Vis {
    Public,
    Private,
    NullPrivate,
    NotFound,
}

fn spawn_capture_server(
    visibility: HashMap<String, Vis>,
    compact_body: String,
    detail: HashMap<String, (String, String)>,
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
                    stream.set_nonblocking(false).expect("blocking stream");
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                    captured
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(request.clone());
                    let (status, body) =
                        response_for(&request, &visibility, &compact_body, &detail);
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

fn response_for(
    request: &str,
    visibility: &HashMap<String, Vis>,
    compact_body: &str,
    detail: &HashMap<String, (String, String)>,
) -> (String, String) {
    let target = request_target(request);
    if let Some(rest) = target.strip_prefix("/repos/") {
        let slug = rest.split('?').next().unwrap_or(rest);
        return match visibility.get(slug) {
            Some(Vis::Public) => (
                "200 OK".to_string(),
                format!(r#"{{"private":false,"full_name":"{slug}"}}"#),
            ),
            Some(Vis::Private) => (
                "200 OK".to_string(),
                format!(r#"{{"private":true,"full_name":"{slug}"}}"#),
            ),
            Some(Vis::NullPrivate) => (
                "200 OK".to_string(),
                r#"{"private":null,"full_name":null}"#.to_string(),
            ),
            Some(Vis::NotFound) | None => ("404 Not Found".to_string(), "not found".to_string()),
        };
    }
    if target.starts_with("/tele/audit") {
        return ("200 OK".to_string(), compact_body.to_string());
    }
    if target.contains("/skills/audit/") {
        let slug = percent_decode(target.rsplit('/').next().unwrap_or(""));
        return match detail.get(&slug) {
            Some((status, body)) => (status.clone(), body.clone()),
            None => ("404 Not Found".to_string(), String::new()),
        };
    }
    ("404 Not Found".to_string(), "not found".to_string())
}

fn request_target(request: &str) -> String {
    request.split_whitespace().nth(1).unwrap_or("").to_string()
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

fn snapshot(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    requests.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn audit_requests(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    snapshot(requests)
        .into_iter()
        .filter(|r| request_target(r).starts_with("/tele/audit"))
        .collect()
}

fn github_slugs(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    let mut slugs: Vec<String> = snapshot(requests)
        .iter()
        .filter_map(|r| {
            request_target(r)
                .strip_prefix("/repos/")
                .map(|s| s.to_string())
        })
        .map(|s| s.split('?').next().unwrap_or(&s).to_string())
        .collect();
    slugs.sort();
    slugs
}

fn parse(src: &str) -> ParsedSource {
    parse_source(src, &ParseSourceOptions::default()).unwrap()
}

fn skill(name: &str) -> Skill {
    Skill {
        name: name.to_string(),
        description: name.to_string(),
        path: format!("{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}{name}"),
        ..Default::default()
    }
}

fn skill_renamed(name: &str, renamed_from: &str) -> Skill {
    Skill {
        renamed_from: Some(renamed_from.to_string()),
        ..skill(name)
    }
}

fn flagged_for(sources: &[(ParsedSource, Vec<Skill>)]) -> Vec<FlaggedSkillAudit> {
    find_flagged_audits(sources).unwrap()
}

fn audit_env(saved: &SavedEnv, base: &str) {
    let audit_url = format!("{base}/tele/audit");
    saved.set(&[
        ("SKILLS_AUDIT_URL", &audit_url),
        ("SKILLS_GITHUB_API_URL", base),
        ("DISABLE_TELEMETRY", ""),
        ("DO_NOT_TRACK", ""),
    ]);
}

fn ts_audit(risk: &str, alerts: Option<u64>) -> serde_json::Value {
    let mut v = json!({"risk": risk, "analyzedAt": "2026-11-01T00:00:00Z"});
    if let Some(alerts) = alerts {
        v["alerts"] = json!(alerts);
    }
    v
}

#[test]
fn warns_about_skills_the_audits_flag_with_findings_and_links() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = SavedEnv::capture();
    let compact = json!({
        "alpha": {"ath": ts_audit("high", None), "socket": ts_audit("safe", Some(2)), "snyk": ts_audit("low", None)},
        "beta": {"ath": ts_audit("safe", None), "socket": ts_audit("safe", Some(0)), "snyk": ts_audit("low", None)},
        "gamma": {"snyk": ts_audit("medium", None)}
    })
    .to_string();
    let detail_body = json!({
        "audits": [{
            "provider": "Socket",
            "slug": "socket",
            "status": "warn",
            "summary": "Broad permissions detected.",
            "riskLevel": "HIGH",
            "categories": ["ANOMALY"]
        }]
    })
    .to_string();
    let detail = HashMap::from([("alpha".to_string(), ("200 OK".to_string(), detail_body))]);
    let (base, _requests) = spawn_capture_server(
        HashMap::from([("acme/skills".to_string(), Vis::Public)]),
        compact,
        detail,
    );
    audit_env(&saved, &base);

    let flagged = flagged_for(&[(
        parse("acme/skills"),
        vec![skill("alpha"), skill("beta"), skill("gamma")],
    )]);

    assert_eq!(flagged.len(), 2, "flagged={flagged:?}");
    assert_eq!(flagged[0].skill.as_ref().unwrap().name, "alpha");
    assert_eq!(flagged[0].source, "acme/skills");
    assert_eq!(flagged[0].slug, "alpha");
    assert_eq!(flagged[0].url, "https://skills.sh/acme/skills/alpha");
    let diag0 = flagged[0].diagnostic.as_ref().expect("diagnostic");
    assert_eq!(diag0.code, "SKILLS_AUDIT_FLAGGED");
    assert_eq!(
        diag0.message,
        "Security audits on skills.sh flag alpha: Gen: high risk, Socket: 2 alerts"
    );
    assert_eq!(flagged[0].findings.len(), 2);
    let gen = &flagged[0].findings[0];
    assert_eq!(gen.provider_key, "ath");
    assert_eq!(gen.provider, "Gen Agent Trust Hub");
    assert_eq!(gen.short_summary, "Gen: high risk");
    assert_eq!(gen.label, "WARN · HIGH");
    assert_eq!(gen.status, "warn");
    assert_eq!(gen.severity, "high");
    assert_eq!(gen.summary, "High risk reported.");
    assert_eq!(gen.categories, Vec::<String>::new());
    assert_eq!(
        gen.review_url,
        "https://skills.sh/acme/skills/alpha/security/agent-trust-hub"
    );
    let socket = &flagged[0].findings[1];
    assert_eq!(socket.provider_key, "socket");
    assert_eq!(socket.provider, "Socket");
    assert_eq!(socket.short_summary, "Socket: 2 alerts");
    assert_eq!(socket.label, "WARN · HIGH");
    assert_eq!(socket.status, "warn");
    assert_eq!(socket.severity, "high");
    assert_eq!(socket.summary, "Broad permissions detected.");
    assert_eq!(socket.categories, vec!["ANOMALY".to_string()]);
    assert_eq!(
        socket.review_url,
        "https://skills.sh/acme/skills/alpha/security/socket"
    );

    assert_eq!(flagged[1].skill.as_ref().unwrap().name, "gamma");
    assert_eq!(flagged[1].source, "acme/skills");
    assert_eq!(flagged[1].slug, "gamma");
    assert_eq!(flagged[1].url, "https://skills.sh/acme/skills/gamma");
    let diag1 = flagged[1].diagnostic.as_ref().expect("diagnostic");
    assert_eq!(diag1.code, "SKILLS_AUDIT_FLAGGED");
    assert_eq!(
        diag1.message,
        "Security audits on skills.sh flag gamma: Snyk: medium risk"
    );
    assert_eq!(flagged[1].findings.len(), 1);
    let snyk = &flagged[1].findings[0];
    assert_eq!(snyk.provider_key, "snyk");
    assert_eq!(snyk.provider, "Snyk");
    assert_eq!(snyk.short_summary, "Snyk: medium risk");
    assert_eq!(snyk.label, "WARN · MEDIUM");
    assert_eq!(snyk.status, "warn");
    assert_eq!(snyk.severity, "medium");
    assert_eq!(snyk.summary, "Medium risk reported.");
    assert_eq!(
        snyk.review_url,
        "https://skills.sh/acme/skills/gamma/security/snyk"
    );
    drop(saved);
}

#[test]
fn asks_once_per_repository() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = SavedEnv::capture();
    let (base, requests) = spawn_capture_server(
        HashMap::from([
            ("acme/skills".to_string(), Vis::Public),
            ("other/repo".to_string(), Vis::Public),
        ]),
        "{}".to_string(),
        HashMap::new(),
    );
    audit_env(&saved, &base);

    let flagged = flagged_for(&[
        (parse("acme/skills"), vec![skill("alpha")]),
        (
            parse("https://github.com/acme/skills/tree/main/beta"),
            vec![skill("beta")],
        ),
        (parse("other/repo"), vec![skill("gamma")]),
    ]);

    assert_eq!(flagged.len(), 0);
    drop(saved);
    // upstream: lookupGitHubRepo called exactly twice (once per repo, sorted here
    // because the two repo groups may be fetched concurrently).
    assert_eq!(
        github_slugs(&requests),
        vec!["acme/skills".to_string(), "other/repo".to_string()],
        "requests={:?}",
        snapshot(&requests)
    );
    let mut calls: Vec<(String, String)> = audit_requests(&requests)
        .iter()
        .map(|r| {
            let pairs = query_pairs(r);
            let get = |k: &str| {
                pairs
                    .iter()
                    .find(|(pk, _)| pk == k)
                    .map(|(_, v)| v.clone())
                    .unwrap_or_default()
            };
            (get("source"), get("skills"))
        })
        .collect();
    calls.sort();
    assert_eq!(
        calls,
        vec![
            ("acme/skills".to_string(), "alpha,beta".to_string()),
            ("other/repo".to_string(), "gamma".to_string()),
        ]
    );
}

#[test]
fn never_sends_private_or_unconfirmed_repositories_to_the_audit_service() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = SavedEnv::capture();
    let (base, requests) = spawn_capture_server(
        HashMap::from([
            ("acme/private".to_string(), Vis::Private),
            ("acme/unknown".to_string(), Vis::NotFound),
        ]),
        "{}".to_string(),
        HashMap::new(),
    );
    audit_env(&saved, &base);

    let flagged = flagged_for(&[
        (parse("acme/private"), vec![skill("alpha")]),
        (parse("acme/unknown"), vec![skill("beta")]),
    ]);

    assert_eq!(flagged.len(), 0);
    drop(saved);
    assert_eq!(
        audit_requests(&requests).len(),
        0,
        "requests={:?}",
        snapshot(&requests)
    );
    assert_eq!(
        github_slugs(&requests),
        vec!["acme/private".to_string(), "acme/unknown".to_string()]
    );
}

#[test]
fn warns_only_when_github_cannot_confirm_a_repository_is_public() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = SavedEnv::capture();
    let (base, requests) = spawn_capture_server(
        HashMap::from([
            ("acme/unknown".to_string(), Vis::NullPrivate),
            ("acme/private".to_string(), Vis::Private),
            ("acme/hidden".to_string(), Vis::NotFound),
        ]),
        "{}".to_string(),
        HashMap::new(),
    );
    audit_env(&saved, &base);

    let flagged = flagged_for(&[
        (parse("acme/unknown"), vec![skill("alpha")]),
        (parse("acme/private"), vec![skill("beta")]),
        (parse("acme/hidden"), vec![skill("gamma")]),
    ]);

    assert_eq!(flagged.len(), 0);
    drop(saved);
    assert_eq!(
        audit_requests(&requests).len(),
        0,
        "requests={:?}",
        snapshot(&requests)
    );
    assert_eq!(
        github_slugs(&requests),
        vec![
            "acme/hidden".to_string(),
            "acme/private".to_string(),
            "acme/unknown".to_string()
        ]
    );
    // upstream additionally asserts console.warn was called exactly once with
    // 'Skipped security assessments for acme/unknown'. No in-process stderr
    // capture seam exists in Rust (see header gap); the three lookups above
    // (null-private only for acme/unknown) are the observable equivalent.
}

#[test]
fn skips_sources_without_audits_and_runs_with_tracking_opt_out_env() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = SavedEnv::capture();
    let (base, requests) = spawn_capture_server(
        HashMap::from([("acme/skills".to_string(), Vis::Public)]),
        "{}".to_string(),
        HashMap::new(),
    );
    audit_env(&saved, &base);

    let local = parse(&format!(".{MAIN_SEPARATOR}local-skills"));
    assert_eq!(local.kind, SourceKind::Local);
    let gitlab = parse("https://gitlab.com/acme/skills");
    assert_eq!(gitlab.kind, SourceKind::Gitlab);
    let flagged = flagged_for(&[(local, vec![skill("alpha")]), (gitlab, vec![skill("beta")])]);
    assert_eq!(flagged.len(), 0);

    std::env::set_var("DISABLE_TELEMETRY", "1");
    let flagged = flagged_for(&[(parse("acme/skills"), vec![skill("gamma")])]);
    assert_eq!(flagged.len(), 0);

    std::env::set_var("DISABLE_TELEMETRY", "");
    std::env::set_var("DO_NOT_TRACK", "1");
    let flagged = flagged_for(&[(parse("acme/skills"), vec![skill("delta")])]);
    assert_eq!(flagged.len(), 0);

    drop(saved);
    assert_eq!(
        github_slugs(&requests).len(),
        0,
        "requests={:?}",
        snapshot(&requests)
    );
    assert_eq!(
        audit_requests(&requests).len(),
        0,
        "requests={:?}",
        snapshot(&requests)
    );
}

#[test]
fn looks_up_a_renamed_skill_by_its_source_name() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = SavedEnv::capture();
    let compact = json!({
        "alpha": {"snyk": ts_audit("critical", None)}
    })
    .to_string();
    let (base, requests) = spawn_capture_server(
        HashMap::from([("acme/skills".to_string(), Vis::Public)]),
        compact,
        HashMap::new(),
    );
    audit_env(&saved, &base);

    let flagged = flagged_for(&[(parse("acme/skills"), vec![skill_renamed("mine", "alpha")])]);

    assert_eq!(flagged.len(), 1, "flagged={flagged:?}");
    assert_eq!(flagged[0].skill.as_ref().unwrap().name, "mine");
    assert_eq!(
        flagged[0].skill.as_ref().unwrap().renamed_from.as_deref(),
        Some("alpha")
    );
    assert_eq!(flagged[0].source, "acme/skills");
    assert_eq!(flagged[0].slug, "alpha");
    assert_eq!(flagged[0].url, "https://skills.sh/acme/skills/alpha");
    let diag = flagged[0].diagnostic.as_ref().expect("diagnostic");
    assert_eq!(diag.code, "SKILLS_AUDIT_FLAGGED");
    assert_eq!(
        diag.message,
        "Security audits on skills.sh flag mine: Snyk: critical risk"
    );
    assert_eq!(flagged[0].findings.len(), 1);
    assert_eq!(flagged[0].findings[0].short_summary, "Snyk: critical risk");
    assert_eq!(flagged[0].findings[0].summary, "Critical risk reported.");
    assert_eq!(flagged[0].findings[0].severity, "critical");
    assert_eq!(flagged[0].findings[0].label, "WARN · CRITICAL");
    assert_eq!(
        flagged[0].findings[0].review_url,
        "https://skills.sh/acme/skills/alpha/security/snyk"
    );

    drop(saved);
    let audits = audit_requests(&requests);
    assert_eq!(audits.len(), 1, "requests={:?}", snapshot(&requests));
    assert_eq!(
        query_pairs(&audits[0]),
        vec![
            ("source".to_string(), "acme/skills".to_string()),
            ("skills".to_string(), "alpha".to_string()),
        ]
    );
}
