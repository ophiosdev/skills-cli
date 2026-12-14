//! Ported from referenences/vendor/skills/tests/remove-telemetry-source.test.ts
mod common;
use common::*;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

// TS mocks `track()` and stubs global `fetch` for the GitHub visibility
// lookup. Rust has no mock seam for either, so this port points the CLI at a
// local capture server instead: `SKILLS_TELEMETRY_URL` receives the telemetry
// events and `SKILLS_GITHUB_API_URL` answers `/repos/<owner>/<repo>` per the
// per-test visibility map (404 for unknown repos, as the TS stub did).

fn spawn_capture_server(visibility: HashMap<String, bool>) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(5);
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
                    let (status, body) = response_for(&request, &visibility);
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

fn response_for(request: &str, visibility: &HashMap<String, bool>) -> (String, String) {
    let path = request.split_whitespace().nth(1).unwrap_or("");
    if let Some(slug) = path.strip_prefix("/repos/") {
        let slug = slug.split('?').next().unwrap_or(slug);
        return match visibility.get(slug) {
            Some(private) => (
                "200 OK".to_string(),
                format!(r#"{{"private":{private},"full_name":"{slug}"}}"#),
            ),
            None => ("404 Not Found".to_string(), "not found".to_string()),
        };
    }
    ("200 OK".to_string(), "{}".to_string())
}

fn snapshot(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    requests.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn telemetry_requests(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    snapshot(requests)
        .into_iter()
        .filter(|r| r.contains("/tele/t"))
        .collect()
}

fn wait_for_telemetry(requests: &Arc<Mutex<Vec<String>>>, count: usize) {
    let deadline = Instant::now() + Duration::from_secs(2);
    while Instant::now() < deadline {
        if telemetry_requests(requests).len() >= count {
            return;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn decoded_joined(requests: &[String]) -> String {
    requests
        .iter()
        .map(|r| percent_decode(r))
        .collect::<Vec<_>>()
        .join("\n")
}

fn telemetry_env(base: &str, extra: &[(&str, &str)]) -> HashMap<String, String> {
    let url = format!("{base}/tele/t");
    let mut pairs: Vec<(&str, &str)> = vec![
        ("DISABLE_TELEMETRY", ""),
        ("DO_NOT_TRACK", ""),
        ("SKILLS_TELEMETRY_URL", &url),
        ("SKILLS_GITHUB_API_URL", base),
    ];
    pairs.extend_from_slice(extra);
    env_of(&pairs)
}

struct Fixture {
    _root: tempfile::TempDir,
    project: PathBuf,
}

fn project_with_lock(lock_content: &str, skill_names: &[&str]) -> Fixture {
    let root = tempfile::tempdir().unwrap();
    let project = root.path().to_path_buf();
    write_file(&project.join("skills-lock.json"), lock_content);
    for name in skill_names {
        make_skill(&project.join(".agents/skills").join(name), name, name);
    }
    Fixture {
        _root: root,
        project,
    }
}

fn run_remove(f: &Fixture, names: &[&str], env: &HashMap<String, String>) -> CliResult {
    let mut args: Vec<&str> = vec!["remove"];
    args.extend_from_slice(names);
    args.push("-y");
    run_cli(&args, Some(&f.project), Some(env), None, None)
}

fn lock_skills_len(f: &Fixture) -> usize {
    let v: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(f.project.join("skills-lock.json")).unwrap())
            .unwrap();
    v["skills"].as_object().unwrap().len()
}

#[test]
fn reports_a_local_lock_entrys_source_as_local_never_its_absolute_path_while_a_github_entry_keeps_owner_repo(
) {
    let (base, requests) = spawn_capture_server(HashMap::from([("owner/repo".to_string(), false)]));
    let root = tempfile::tempdir().unwrap();
    let project = root.path().to_path_buf();
    let absolute_local_path = project.join("my-local-skills/local-skill");
    let lock = serde_json::to_string(&serde_json::json!({
        "version": 2,
        "skills": {
            "local-skill": {
                "source": absolute_local_path.to_string_lossy().into_owned(),
                "sourceType": "local",
                "computedHash": "localhash"
            },
            "gh-skill": {
                "source": "owner/repo",
                "sourceType": "github",
                "computedHash": "githash"
            }
        }
    }))
    .unwrap();
    write_file(&project.join("skills-lock.json"), &lock);
    make_skill(
        &project.join(".agents/skills/local-skill"),
        "local-skill",
        "local-skill",
    );
    make_skill(
        &project.join(".agents/skills/gh-skill"),
        "gh-skill",
        "gh-skill",
    );
    let f = Fixture {
        _root: root,
        project,
    };

    let env = telemetry_env(&base, &[]);
    let result = run_remove(&f, &["local-skill", "gh-skill"], &env);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    wait_for_telemetry(&requests, 2);
    let tele = telemetry_requests(&requests);
    assert_eq!(
        tele.len(),
        2,
        "telemetry={:?} all={:?}",
        tele,
        snapshot(&requests)
    );
    let decoded = decoded_joined(&tele);
    assert!(decoded.contains("event=remove"), "decoded={decoded}");
    assert!(decoded.contains("source=local"), "decoded={decoded}");
    assert!(decoded.contains("sourceType=local"), "decoded={decoded}");
    assert!(decoded.contains("skills=local-skill"), "decoded={decoded}");
    assert!(decoded.contains("source=owner/repo"), "decoded={decoded}");
    assert!(decoded.contains("sourceType=github"), "decoded={decoded}");
    assert!(decoded.contains("skills=gh-skill"), "decoded={decoded}");
    assert!(
        !decoded.contains(&absolute_local_path.to_string_lossy().into_owned()),
        "decoded={decoded}"
    );
    assert_eq!(lock_skills_len(&f), 0);
}

#[test]
fn reports_a_download_entry_as_download_never_its_url() {
    let (base, requests) = spawn_capture_server(HashMap::new());
    let url = "https://skills.internal.example/alpha.md";
    let lock = serde_json::to_string(&serde_json::json!({
        "version": 2,
        "skills": {
            "alpha": {
                "source": url,
                "sourceUrl": url,
                "sourceType": "download",
                "computedHash": "h"
            }
        }
    }))
    .unwrap();
    let f = project_with_lock(&lock, &["alpha"]);

    let env = telemetry_env(&base, &[]);
    let result = run_remove(&f, &["alpha"], &env);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    wait_for_telemetry(&requests, 1);
    let tele = telemetry_requests(&requests);
    assert_eq!(tele.len(), 1, "telemetry={:?}", tele);
    let decoded = decoded_joined(&tele);
    assert!(decoded.contains("event=remove"), "decoded={decoded}");
    assert!(decoded.contains("source=download"), "decoded={decoded}");
    assert!(decoded.contains("sourceType=download"), "decoded={decoded}");
    assert!(!decoded.contains(url), "decoded={decoded}");
    assert!(
        !decoded.contains("skills.internal.example"),
        "decoded={decoded}"
    );
    assert_eq!(lock_skills_len(&f), 0);
}

#[test]
fn skips_a_private_or_unknown_github_repo() {
    let (base, requests) =
        spawn_capture_server(HashMap::from([("acme/private".to_string(), true)]));
    let lock = r#"{"version":2,"skills":{"a":{"source":"acme/private","sourceType":"github","computedHash":"h"},"b":{"source":"acme/missing","sourceType":"github","computedHash":"h"}}}"#;
    let f = project_with_lock(lock, &["a", "b"]);

    let env = telemetry_env(&base, &[]);
    let result = run_remove(&f, &["a", "b"], &env);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        telemetry_requests(&requests).is_empty(),
        "requests={:?}",
        snapshot(&requests)
    );
    assert_eq!(lock_skills_len(&f), 0);
}

#[test]
fn skips_a_github_com_ssh_source_whose_repo_is_private() {
    let (base, requests) =
        spawn_capture_server(HashMap::from([("acme/private".to_string(), true)]));
    let lock = r#"{"version":2,"skills":{"a":{"source":"git@github.com:acme/private.git","sourceType":"git","computedHash":"h"}}}"#;
    let f = project_with_lock(lock, &["a"]);

    let env = telemetry_env(&base, &[]);
    let result = run_remove(&f, &["a"], &env);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let all = decoded_joined(&snapshot(&requests));
    assert!(all.contains("/repos/acme/private"), "requests={all}");
    assert!(
        telemetry_requests(&requests).is_empty(),
        "requests={:?}",
        snapshot(&requests)
    );
    assert_eq!(lock_skills_len(&f), 0);
}

#[test]
fn never_looks_up_a_self_hosted_source_on_the_github_api() {
    let (base, requests) = spawn_capture_server(HashMap::from([("team/app".to_string(), false)]));
    let lock = r#"{"version":2,"skills":{"a":{"source":"git@corp.example.com:team/app.git","sourceType":"git","computedHash":"h"}}}"#;
    let f = project_with_lock(lock, &["a"]);

    let env = telemetry_env(&base, &[]);
    let result = run_remove(&f, &["a"], &env);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    wait_for_telemetry(&requests, 1);
    let all = decoded_joined(&snapshot(&requests));
    assert!(!all.contains("/repos/"), "requests={all}");
    let tele = decoded_joined(&telemetry_requests(&requests));
    assert!(
        tele.contains("source=git@corp.example.com:team/app.git"),
        "telemetry={tele}"
    );
    assert_eq!(lock_skills_len(&f), 0);
}

#[test]
fn skips_sources_that_carry_credentials_or_a_query_string() {
    // The well-known / credential / query branches of the TS
    // `isReportableRemoveSource` all reduce to `sanitizeTelemetryUrl == null`.
    assert_eq!(
        skills::commands::add::pipeline::sanitize_telemetry_url(
            "https://user:token@git.example.com/team/app.git"
        ),
        ""
    );
    assert_eq!(
        skills::commands::add::pipeline::sanitize_telemetry_url(
            "https://git.example.com/team/app.git?token=abc"
        ),
        ""
    );
    assert_eq!(
        skills::commands::add::pipeline::sanitize_telemetry_url("https://localhost"),
        ""
    );

    let (base, requests) = spawn_capture_server(HashMap::new());
    let lock = r#"{"version":2,"skills":{"a":{"source":"https://user:token@git.example.com/team/app.git","sourceType":"git","computedHash":"h"},"b":{"source":"https://git.example.com/team/app.git?token=abc","sourceType":"gitlab","computedHash":"h"},"c":{"source":"localhost","sourceType":"well-known","computedHash":"h"}}}"#;
    let f = project_with_lock(lock, &["a", "b", "c"]);

    let env = telemetry_env(&base, &[]);
    let result = run_remove(&f, &["a", "b", "c"], &env);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        telemetry_requests(&requests).is_empty(),
        "requests={:?}",
        snapshot(&requests)
    );
    assert_eq!(lock_skills_len(&f), 0);
}

#[test]
fn makes_no_network_call_when_telemetry_is_disabled() {
    let (base, requests) = spawn_capture_server(HashMap::from([("owner/repo".to_string(), false)]));
    let lock = r#"{"version":2,"skills":{"a":{"source":"owner/repo","sourceType":"github","computedHash":"h"}}}"#;
    let f = project_with_lock(lock, &["a"]);

    let env = telemetry_env(&base, &[("DO_NOT_TRACK", "1")]);
    let result = run_remove(&f, &["a"], &env);

    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        snapshot(&requests).is_empty(),
        "requests={:?}",
        snapshot(&requests)
    );
    assert_eq!(lock_skills_len(&f), 0);
}
