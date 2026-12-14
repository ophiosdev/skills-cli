//! Ported from referenences/vendor/skills/tests/telemetry-endpoints.test.ts
mod common;
use common::*;
use serde_json::{json, Map};
use skills::security::audit::{fetch_audit_data, AuditResponse};
use skills::utils::telemetry::{flush_telemetry, is_telemetry_env_opted_out, track};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// TS stubs global `fetch`. Rust seam: local capture server behind
// `SKILLS_TELEMETRY_URL` (/tele/t) and `SKILLS_AUDIT_URL` (/tele/audit); env
// mutation is serialised on ENV_LOCK and restored on drop. The TS origin
// assertions (`https://www.skills.sh/tele/t`) become pathname+query assertions
// against the capture server (origin is the env override by convention).
// TS seam gaps: `vi.getTimerCount() === 0` (clears-exit-timeout) and the
// AbortSignal `aborted` flag have no Rust introspection seam; both are
// asserted via observable effects (flush returns promptly instead of waiting
// out the timeout / the held response).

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

#[derive(Clone, Copy, PartialEq)]
enum Mode {
    Immediate,
    HoldTelemetry,
}

fn spawn_capture_server(mode: Mode) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(15);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let captured = captured.clone();
                    std::thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                        let mut buf = [0u8; 8192];
                        let n = stream.read(&mut buf).unwrap_or(0);
                        let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                        captured
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(request.clone());
                        let target = request_target(&request);
                        if mode == Mode::HoldTelemetry && target.starts_with("/tele/t") {
                            // Never resolves in time: flush must abort instead.
                            std::thread::sleep(Duration::from_secs(3));
                        }
                        let body = "{}";
                        let resp = format!(
                            "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                    });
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
    let mut pairs: Vec<(String, String)> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(|p| {
            let (k, v) = p.split_once('=').unwrap_or((p, ""));
            (percent_decode(k), percent_decode(v))
        })
        .collect();
    pairs
}

fn query_get(pairs: &[(String, String)], key: &str) -> Option<String> {
    pairs.iter().find(|(k, _)| k == key).map(|(_, v)| v.clone())
}

fn snapshot(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    requests.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn requests_to(requests: &Arc<Mutex<Vec<String>>>, prefix: &str) -> Vec<String> {
    snapshot(requests)
        .into_iter()
        .filter(|r| request_target(r).starts_with(prefix))
        .collect()
}

fn wait_for_count(requests: &Arc<Mutex<Vec<String>>>, prefix: &str, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(3);
    while Instant::now() < deadline {
        if requests_to(requests, prefix).len() >= count {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn endpoint_env(saved: &SavedEnv, base: &str) {
    let tele_url = format!("{base}/tele/t");
    let audit_url = format!("{base}/tele/audit");
    saved.set(&[
        ("SKILLS_TELEMETRY_URL", &tele_url),
        ("SKILLS_AUDIT_URL", &audit_url),
        ("DISABLE_TELEMETRY", ""),
        ("DO_NOT_TRACK", ""),
    ]);
}

fn track_install() {
    let event = Map::from_iter([
        ("event".to_string(), json!("install")),
        ("source".to_string(), json!("mattpocock/skills")),
        ("skills".to_string(), json!("ask-matt")),
    ]);
    track(&event);
}

fn fetch_audits() -> Option<AuditResponse> {
    fetch_audit_data(
        "mattpocock/skills",
        &["ask-matt".to_string(), "tdd".to_string()],
        3000,
    )
    .unwrap()
}

#[test]
fn sends_event_and_audit_requests_directly_to_skills_sh_with_query_data() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = SavedEnv::capture();
    let (base, requests) = spawn_capture_server(Mode::Immediate);
    endpoint_env(&saved, &base);

    track_install();
    flush_telemetry(1);
    assert_eq!(fetch_audits(), Some(AuditResponse::default()));

    wait_for_count(&requests, "/tele/t", 1);
    wait_for_count(&requests, "/tele/audit", 1);
    drop(saved);

    let events = requests_to(&requests, "/tele/t");
    assert_eq!(events.len(), 1, "requests={:?}", snapshot(&requests));
    assert_eq!(
        request_target(&events[0]).split('?').next(),
        Some("/tele/t")
    );
    let event_pairs = query_pairs(&events[0]);
    assert_eq!(query_get(&event_pairs, "event").as_deref(), Some("install"));
    assert_eq!(
        query_get(&event_pairs, "source").as_deref(),
        Some("mattpocock/skills")
    );
    assert_eq!(
        query_get(&event_pairs, "skills").as_deref(),
        Some("ask-matt")
    );

    let audits = requests_to(&requests, "/tele/audit");
    assert_eq!(audits.len(), 1, "requests={:?}", snapshot(&requests));
    assert_eq!(
        request_target(&audits[0]).split('?').next(),
        Some("/tele/audit")
    );
    let audit_pairs = query_pairs(&audits[0]);
    assert_eq!(
        query_get(&audit_pairs, "source").as_deref(),
        Some("mattpocock/skills")
    );
    assert_eq!(
        query_get(&audit_pairs, "skills").as_deref(),
        Some("ask-matt,tdd")
    );
    assert_eq!(
        snapshot(&requests).len(),
        2,
        "requests={:?}",
        snapshot(&requests)
    );
}

fn honors_opt_out(env: &str, value: &str) {
    let saved = SavedEnv::capture();
    let (base, requests) = spawn_capture_server(Mode::Immediate);
    endpoint_env(&saved, &base);
    std::env::set_var(env, value);
    assert_eq!(is_telemetry_env_opted_out(), true, "env={env}={value}");

    track_install();
    let fetched = fetch_audit_data("mattpocock/skills", &["ask-matt".to_string()], 3000).unwrap();
    assert_eq!(fetched, None, "env={env}={value}");
    flush_telemetry(1);

    drop(saved);
    assert_eq!(
        snapshot(&requests).len(),
        0,
        "env={env}={value} requests={:?}",
        snapshot(&requests)
    );
}

fn keeps_enabled(env: &str, value: &str) {
    let saved = SavedEnv::capture();
    let (base, requests) = spawn_capture_server(Mode::Immediate);
    endpoint_env(&saved, &base);
    std::env::set_var(env, value);
    assert_eq!(is_telemetry_env_opted_out(), false, "env={env}={value}");

    track_install();
    flush_telemetry(1);
    let fetched = fetch_audit_data("mattpocock/skills", &["ask-matt".to_string()], 3000).unwrap();
    assert_eq!(fetched, Some(AuditResponse::default()), "env={env}={value}");

    wait_for_count(&requests, "/tele/t", 1);
    wait_for_count(&requests, "/tele/audit", 1);
    drop(saved);
    assert_eq!(
        requests_to(&requests, "/tele/t").len(),
        1,
        "env={env}={value} requests={:?}",
        snapshot(&requests)
    );
    assert_eq!(
        requests_to(&requests, "/tele/audit").len(),
        1,
        "env={env}={value} requests={:?}",
        snapshot(&requests)
    );
    assert_eq!(
        snapshot(&requests).len(),
        2,
        "env={env}={value} requests={:?}",
        snapshot(&requests)
    );
}

#[test]
fn honors_do_not_track_1_for_both_endpoints() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    honors_opt_out("DO_NOT_TRACK", "1");
}

#[test]
fn honors_do_not_track_true_for_both_endpoints() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    honors_opt_out("DO_NOT_TRACK", "true");
}

#[test]
fn honors_disable_telemetry_1_for_both_endpoints() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    honors_opt_out("DISABLE_TELEMETRY", "1");
}

#[test]
fn honors_disable_telemetry_true_for_both_endpoints() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    honors_opt_out("DISABLE_TELEMETRY", "true");
}

#[test]
fn keeps_telemetry_and_audits_enabled_when_do_not_track_0() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    keeps_enabled("DO_NOT_TRACK", "0");
}

#[test]
fn keeps_telemetry_and_audits_enabled_when_do_not_track_false() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    keeps_enabled("DO_NOT_TRACK", "false");
}

#[test]
fn keeps_telemetry_and_audits_enabled_when_disable_telemetry_0() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    keeps_enabled("DISABLE_TELEMETRY", "0");
}

#[test]
fn keeps_telemetry_and_audits_enabled_when_disable_telemetry_false() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    keeps_enabled("DISABLE_TELEMETRY", "false");
}

#[test]
fn clears_the_exit_timeout_once_telemetry_settles() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = SavedEnv::capture();
    let (base, requests) = spawn_capture_server(Mode::Immediate);
    endpoint_env(&saved, &base);

    track_install();
    let started = Instant::now();
    flush_telemetry(5000);
    let elapsed = started.elapsed();
    // TS: vi.getTimerCount() === 0 after settle (no lingering 5s timer).
    // Rust proxy: flush returns long before the 5s timeout once settled.
    assert!(elapsed < Duration::from_secs(5), "flush took {elapsed:?}");

    wait_for_count(&requests, "/tele/t", 1);
    drop(saved);
    let events = requests_to(&requests, "/tele/t");
    assert_eq!(events.len(), 1, "requests={:?}", snapshot(&requests));
    let pairs = query_pairs(&events[0]);
    assert_eq!(query_get(&pairs, "event").as_deref(), Some("install"));
    assert_eq!(
        query_get(&pairs, "source").as_deref(),
        Some("mattpocock/skills")
    );
    assert_eq!(query_get(&pairs, "skills").as_deref(), Some("ask-matt"));
}

#[test]
fn passes_an_abort_signal_to_fetch_and_aborts_in_flight_requests_on_timeout() {
    let _lock = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let saved = SavedEnv::capture();
    let (base, requests) = spawn_capture_server(Mode::HoldTelemetry);
    endpoint_env(&saved, &base);

    track_install();
    // In-flight request has started (TS: capturedSignal defined, not aborted).
    wait_for_count(&requests, "/tele/t", 1);
    assert_eq!(
        requests_to(&requests, "/tele/t").len(),
        1,
        "requests={:?}",
        snapshot(&requests)
    );

    let started = Instant::now();
    flush_telemetry(10);
    let elapsed = started.elapsed();
    // TS: capturedSignal.aborted === true after flush(10). Rust proxy: flush
    // returns promptly instead of waiting out the held 3s response.
    assert!(elapsed < Duration::from_secs(2), "flush took {elapsed:?}");

    drop(saved);
    let pairs = query_pairs(&requests_to(&requests, "/tele/t")[0]);
    assert_eq!(query_get(&pairs, "event").as_deref(), Some("install"));
    assert_eq!(
        query_get(&pairs, "source").as_deref(),
        Some("mattpocock/skills")
    );
    assert_eq!(query_get(&pairs, "skills").as_deref(), Some("ask-matt"));
}
