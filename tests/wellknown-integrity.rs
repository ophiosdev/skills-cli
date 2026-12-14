//! Ported from referenences/vendor/skills/tests/wellknown-integrity.test.ts
//!
//! TS stubs global `fetch` and asserts the integrity error is never
//! downgraded to the unverified v1 index. Rust has no fetch seam, so each
//! case serves the v2 index, legacy index and artifact from a recording
//! `TcpListener` server (origin is `http://127.0.0.1:<port>` in place of
//! TS `https://skills.example.com`); the http scheme is allowed for
//! artifacts because the index itself is fetched over http (TS rule).
//! The digest-mismatch retry is asserted on the recorded
//! `Accept-Encoding` header of the second artifact request.
//!
//! Seam adaptations:
//! - `fetch_all_skills` returns `RemoteSkill` (no files map), so TS
//!   `skills[0].sourceUrl` asserts map to `source_url`, and content is
//!   asserted via `content`.
//! - TS `fetchSkill(origin)` (single skill by URL) maps to
//!   `fetch_skill(base, &NormalizedWellKnownEntry)` with the entry's
//!   `source_url` already resolved to the artifact URL.
//! - TS `fetchSources` maps to `commands::add::pipeline::fetch_sources`
//!   with a `ParsedSource { kind: WellKnown }`; the integrity error is
//!   asserted on `FetchedSource.error` (String) with `resolved == None`.
//! - Zip fixture bytes are python3-generated stored-zip literals
//!   (create_system=3, mode 0o100644, fixed date); sha256 digests are
//!   python3 `hashlib.sha256` literals for those exact bytes.
mod common;
use common::*;
use serde_json::{json, Value};
use skills::commands::add::pipeline::{fetch_sources, SourceRequest};
use skills::sources::wellknown::{WellKnownProvider, WELL_KNOWN_PROVIDER};
use skills::types::{ParsedSource, SourceKind};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const PROVIDER: WellKnownProvider = WELL_KNOWN_PROVIDER;
const CONTENT: &str = "---\nname: example\ndescription: Example skill.\n---\n# Example";
// sha256(CONTENT), python3 hashlib.
const CONTENT_DIGEST: &str =
    "sha256:f6345240d48b94c76d52ee48a8b424fe6aaf0413dedaf7317c80db6ad3112593";
// python3-generated stored zip of SKILL.md=CONTENT; digest below matches.
const ZIP_EXAMPLE: &[u8] = &[
    80, 75, 3, 4, 20, 0, 0, 0, 0, 0, 0, 0, 33, 0, 62, 254, 72, 205, 59, 0, 0, 0, 59, 0, 0, 0, 8, 0,
    0, 0, 83, 75, 73, 76, 76, 46, 109, 100, 45, 45, 45, 10, 110, 97, 109, 101, 58, 32, 101, 120,
    97, 109, 112, 108, 101, 10, 100, 101, 115, 99, 114, 105, 112, 116, 105, 111, 110, 58, 32, 69,
    120, 97, 109, 112, 108, 101, 32, 115, 107, 105, 108, 108, 46, 10, 45, 45, 45, 10, 35, 32, 69,
    120, 97, 109, 112, 108, 101, 80, 75, 1, 2, 20, 3, 20, 0, 0, 0, 0, 0, 0, 0, 33, 0, 62, 254, 72,
    205, 59, 0, 0, 0, 59, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 164, 129, 0, 0, 0, 0, 83,
    75, 73, 76, 76, 46, 109, 100, 80, 75, 5, 6, 0, 0, 0, 0, 1, 0, 1, 0, 54, 0, 0, 0, 97, 0, 0, 0,
    0, 0,
];
const ZIP_EXAMPLE_DIGEST: &str =
    "sha256:36fb32db07da38f44418f3c057bbeee6a9514fd23acf82dc88a989e8b8129f52";
// python3-generated stored zip of SKILL.md=CONTENT+"\n# Stale".
const ZIP_EXAMPLE_STALE: &[u8] = &[
    80, 75, 3, 4, 20, 0, 0, 0, 0, 0, 0, 0, 33, 0, 141, 211, 248, 125, 67, 0, 0, 0, 67, 0, 0, 0, 8,
    0, 0, 0, 83, 75, 73, 76, 76, 46, 109, 100, 45, 45, 45, 10, 110, 97, 109, 101, 58, 32, 101, 120,
    97, 109, 112, 108, 101, 10, 100, 101, 115, 99, 114, 105, 112, 116, 105, 111, 110, 58, 32, 69,
    120, 97, 109, 112, 108, 101, 32, 115, 107, 105, 108, 108, 46, 10, 45, 45, 45, 10, 35, 32, 69,
    120, 97, 109, 112, 108, 101, 10, 35, 32, 83, 116, 97, 108, 101, 80, 75, 1, 2, 20, 3, 20, 0, 0,
    0, 0, 0, 0, 0, 33, 0, 141, 211, 248, 125, 67, 0, 0, 0, 67, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 164, 129, 0, 0, 0, 0, 83, 75, 73, 76, 76, 46, 109, 100, 80, 75, 5, 6, 0, 0, 0, 0, 1,
    0, 1, 0, 54, 0, 0, 0, 105, 0, 0, 0, 0, 0,
];
const ZIP_EXAMPLE_STALE_DIGEST: &str =
    "sha256:299ed6252ab4e0448ec674077187ac7b81516a07d95ef39801343e350fddd729";

fn zero_digest() -> String {
    format!("sha256:{}", "0".repeat(64))
}

// ---------- recording server ----------

#[derive(Debug, Clone)]
struct Recorded {
    path: String,
    accept_encoding: Option<String>,
}
struct Resp {
    status: u16,
    body: Vec<u8>,
}
impl Resp {
    fn text(status: u16, body: &str) -> Self {
        Self {
            status,
            body: body.as_bytes().to_vec(),
        }
    }
    fn json(status: u16, v: &Value) -> Self {
        Self {
            status,
            body: v.to_string().into_bytes(),
        }
    }
    fn bytes(status: u16, body: Vec<u8>) -> Self {
        Self { status, body }
    }
}
enum Route {
    Resp(Resp),
    Close,
}
struct Server {
    base: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}
impl Server {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(&Recorded) -> Route + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind server");
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let requests: Arc<Mutex<Vec<Recorded>>> = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let handler = Arc::new(handler);
        let thread_requests = requests.clone();
        let thread_shutdown = shutdown.clone();
        let handle = std::thread::spawn(move || loop {
            if thread_shutdown.load(Ordering::Relaxed) {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let handler = handler.clone();
                    let sink = thread_requests.clone();
                    std::thread::spawn(move || {
                        let recorded = read_request(&mut stream);
                        sink.lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(recorded.clone());
                        match handler(&recorded) {
                            Route::Close => drop(stream),
                            Route::Resp(resp) => {
                                let _ = write_response(&mut stream, &resp);
                            }
                        }
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        });
        Self {
            base,
            requests,
            shutdown,
            handle: Some(handle),
        }
    }
    fn recorded(&self) -> Vec<Recorded> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    fn paths(&self) -> Vec<String> {
        self.recorded().into_iter().map(|r| r.path).collect()
    }
    fn artifact_calls(&self) -> Vec<Recorded> {
        self.recorded()
            .into_iter()
            .filter(|r| r.path == "/artifact")
            .collect()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
fn read_request(stream: &mut std::net::TcpStream) -> Recorded {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 16384 {
                    break;
                }
            }
        }
    }
    let text = String::from_utf8_lossy(&buf).into_owned();
    let path = text.split_whitespace().nth(1).unwrap_or("").to_string();
    let accept_encoding = text.lines().skip(1).find_map(|line| {
        let (k, v) = line.split_once(':')?;
        if k.trim().eq_ignore_ascii_case("accept-encoding") {
            Some(v.trim().to_string())
        } else {
            None
        }
    });
    Recorded {
        path,
        accept_encoding,
    }
}
fn write_response(stream: &mut std::net::TcpStream, resp: &Resp) -> std::io::Result<()> {
    let reason = match resp.status {
        200 => "OK",
        404 => "Not Found",
        502 => "Bad Gateway",
        _ => "X",
    };
    let head = format!(
        "HTTP/1.1 {} {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        resp.status,
        reason,
        resp.body.len()
    );
    stream.write_all(head.as_bytes())?;
    stream.write_all(&resp.body)
}

fn v2_index(ty: &str, digest: &str) -> Value {
    json!({
        "$schema": "https://schemas.agentskills.io/discovery/0.2.0/schema.json",
        "skills": [{
            "name": "example", "description": "Example", "type": ty,
            "url": "/artifact", "digest": digest,
        }],
    })
}
fn legacy_index() -> Value {
    json!({"skills": [{"name": "example", "description": "Example", "files": ["SKILL.md"]}]})
}

/// TS `serveIndexes({type, valid, v2})`: agent-skills index (v2 or 404),
/// legacy index, artifact bytes, legacy SKILL.md.
fn serve_indexes<F>(
    artifact: F,
    ty: &str,
    digest: &str,
    v2: bool,
) -> impl Fn(&Recorded) -> Route + Send + Sync + 'static
where
    F: Fn(&Recorded) -> Route + Send + Sync + 'static,
{
    let ty = ty.to_string();
    let digest = digest.to_string();
    move |req: &Recorded| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            if !v2 {
                Route::Resp(Resp::text(404, ""))
            } else {
                Route::Resp(Resp::json(200, &v2_index(&ty, &digest)))
            }
        } else if p == "/.well-known/skills/index.json" {
            Route::Resp(Resp::json(200, &legacy_index()))
        } else if p == "/artifact" {
            artifact(req)
        } else if p == "/.well-known/skills/example/SKILL.md" {
            Route::Resp(Resp::text(200, CONTENT))
        } else {
            Route::Resp(Resp::text(404, ""))
        }
    }
}

#[test]
fn does_not_downgrade_mismatched_artifact_to_v1() {
    for ty in ["skill-md", "archive"] {
        let (bytes, actual_digest): (Vec<u8>, &str) = if ty == "archive" {
            (ZIP_EXAMPLE.to_vec(), ZIP_EXAMPLE_DIGEST)
        } else {
            (CONTENT.as_bytes().to_vec(), CONTENT_DIGEST)
        };
        let artifact_bytes = bytes.clone();
        let server = Server::start(serve_indexes(
            move |_| Route::Resp(Resp::bytes(200, artifact_bytes.clone())),
            ty,
            &zero_digest(),
            true,
        ));
        let err = PROVIDER
            .fetch_all_skills(&server.base, &Default::default())
            .unwrap_err();
        assert_eq!(err.code, "SKILLS_WELLKNOWN_DIGEST_MISMATCH", "ty={ty}");
        assert!(
            err.message.contains(&format!(
                "Digest mismatch for skill 'example': expected {}, received {}.",
                zero_digest(),
                actual_digest
            )),
            "ty={ty} err={err:?}"
        );
        assert!(
            !server
                .paths()
                .iter()
                .any(|p| p == "/.well-known/skills/example/SKILL.md"),
            "ty={ty} paths={:?}",
            server.paths()
        );
        // The identity retry runs (and also mismatches) before the throw.
        let calls = server.artifact_calls();
        assert_eq!(calls.len(), 2, "ty={ty}");
        assert_eq!(
            calls[1].accept_encoding.as_deref(),
            Some("identity"),
            "ty={ty}"
        );
    }
}

#[test]
fn preserves_the_integrity_error_in_the_source_fetching_path_used_by_updates() {
    let server = Server::start(serve_indexes(
        |_| Route::Resp(Resp::text(200, CONTENT)),
        "skill-md",
        &zero_digest(),
        true,
    ));
    let request = SourceRequest {
        parsed: ParsedSource {
            kind: SourceKind::WellKnown,
            url: server.base.clone(),
            ..Default::default()
        },
        skills: vec!["example".into()],
        ..Default::default()
    };
    let fetched = fetch_sources(&[request]);
    assert_eq!(fetched.len(), 1);
    assert!(
        fetched[0].resolved.is_none(),
        "fetched={:?}",
        fetched[0].resolved
    );
    let error = fetched[0].error.clone().expect("error recorded");
    assert!(
        error.contains("Digest mismatch for skill 'example'"),
        "error={error}"
    );
    assert!(error.contains(&zero_digest()), "error={error}");
    assert!(
        !server
            .paths()
            .iter()
            .any(|p| p == "/.well-known/skills/example/SKILL.md"),
        "paths={:?}",
        server.paths()
    );
}

#[test]
fn does_not_downgrade_when_fetching_a_single_skill() {
    let server = Server::start(serve_indexes(
        |_| Route::Resp(Resp::text(200, CONTENT)),
        "skill-md",
        &zero_digest(),
        true,
    ));
    let normalized = skills::sources::wellknown::NormalizedWellKnownEntry {
        name: "example".into(),
        description: "Example".into(),
        source_url: format!("{}/artifact", server.base),
        digest: Some(zero_digest()),
    };
    let err = PROVIDER.fetch_skill(&server.base, &normalized).unwrap_err();
    assert_eq!(err.code, "SKILLS_WELLKNOWN_DIGEST_MISMATCH");
    assert!(
        err.message.contains(&format!(
            "Digest mismatch for skill 'example': expected {}, received {}.",
            zero_digest(),
            CONTENT_DIGEST
        )),
        "err={err:?}"
    );
    let calls = server.artifact_calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].accept_encoding.as_deref(), Some("identity"));
}

#[test]
fn keeps_verified_v2_artifacts_ahead_of_v1() {
    let server = Server::start(serve_indexes(
        |_| Route::Resp(Resp::text(200, CONTENT)),
        "skill-md",
        CONTENT_DIGEST,
        true,
    ));
    let skills = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].source_url, format!("{}/artifact", server.base));
    assert_eq!(skills[0].install_name, "example");
    assert_eq!(skills[0].content, CONTENT);
    assert!(
        !server
            .paths()
            .iter()
            .any(|p| p == "/.well-known/skills/example/SKILL.md"),
        "paths={:?}",
        server.paths()
    );
    assert_eq!(server.artifact_calls().len(), 1);
}

#[test]
fn still_uses_v1_when_no_v2_index_exists() {
    let server = Server::start(serve_indexes(
        |_| Route::Resp(Resp::text(404, "")),
        "skill-md",
        CONTENT_DIGEST,
        false,
    ));
    let skills = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(
        skills[0].source_url,
        format!("{}/.well-known/skills/example/SKILL.md", server.base)
    );
    assert_eq!(skills[0].content, CONTENT);
    assert!(
        server
            .paths()
            .iter()
            .any(|p| p == "/.well-known/agent-skills/index.json"),
        "paths={:?}",
        server.paths()
    );
    assert!(server.artifact_calls().is_empty());
}

#[test]
fn retries_artifact_once_with_accept_encoding_identity_on_digest_mismatch_and_succeeds() {
    for ty in ["skill-md", "archive"] {
        let (valid, stale, digest): (Vec<u8>, Vec<u8>, &str) = if ty == "archive" {
            (
                ZIP_EXAMPLE.to_vec(),
                ZIP_EXAMPLE_STALE.to_vec(),
                ZIP_EXAMPLE_DIGEST,
            )
        } else {
            (
                CONTENT.as_bytes().to_vec(),
                format!("{CONTENT}\n# Stale").into_bytes(),
                CONTENT_DIGEST,
            )
        };
        let valid2 = valid.clone();
        let stale2 = stale.clone();
        let server = Server::start(serve_indexes(
            move |req| {
                if req.accept_encoding.as_deref() == Some("identity") {
                    Route::Resp(Resp::bytes(200, valid2.clone()))
                } else {
                    Route::Resp(Resp::bytes(200, stale2.clone()))
                }
            },
            ty,
            digest,
            true,
        ));
        let skills = PROVIDER
            .fetch_all_skills(&server.base, &Default::default())
            .unwrap();
        assert_eq!(skills.len(), 1, "ty={ty}");
        assert_eq!(skills[0].name, "example", "ty={ty}");
        assert_eq!(
            skills[0].source_url,
            format!("{}/artifact", server.base),
            "ty={ty}"
        );
        assert_eq!(skills[0].content, CONTENT, "ty={ty}");

        let calls = server.artifact_calls();
        assert_eq!(calls.len(), 2, "ty={ty}");
        assert_ne!(
            calls[0].accept_encoding.as_deref(),
            Some("identity"),
            "ty={ty}"
        );
        assert_eq!(
            calls[1].accept_encoding.as_deref(),
            Some("identity"),
            "ty={ty}"
        );
    }
}

#[test]
fn still_throws_digest_mismatch_if_the_identity_retry_also_mismatches() {
    let server = Server::start(serve_indexes(
        |_| Route::Resp(Resp::bytes(200, ZIP_EXAMPLE.to_vec())),
        "archive",
        &zero_digest(),
        true,
    ));
    let err = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap_err();
    assert_eq!(err.code, "SKILLS_WELLKNOWN_DIGEST_MISMATCH");
    assert!(
        err.message.contains(&format!(
            "Digest mismatch for skill 'example': expected {}, received {}.",
            zero_digest(),
            ZIP_EXAMPLE_DIGEST
        )),
        "err={err:?}"
    );
    let calls = server.artifact_calls();
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].accept_encoding.as_deref(), Some("identity"));
}

#[test]
fn still_throws_digest_mismatch_if_the_identity_retry_fails_with_a_non_ok_response_or_network_error(
) {
    for mode in ["status", "network"] {
        let server = Server::start(serve_indexes(
            move |req| {
                if req.accept_encoding.as_deref() == Some("identity") {
                    if mode == "network" {
                        Route::Close
                    } else {
                        Route::Resp(Resp::text(502, ""))
                    }
                } else {
                    Route::Resp(Resp::text(200, CONTENT))
                }
            },
            "skill-md",
            &zero_digest(),
            true,
        ));
        let err = PROVIDER
            .fetch_all_skills(&server.base, &Default::default())
            .unwrap_err();
        assert_eq!(err.code, "SKILLS_WELLKNOWN_DIGEST_MISMATCH", "mode={mode}");
        // The retry produced no digest, so the original mismatch is kept.
        assert!(
            err.message.contains(&format!(
                "Digest mismatch for skill 'example': expected {}, received {}.",
                zero_digest(),
                CONTENT_DIGEST
            )),
            "mode={mode} err={err:?}"
        );
        assert_eq!(server.artifact_calls().len(), 2, "mode={mode}");
    }
}

#[test]
fn does_not_retry_when_the_initial_artifact_digest_already_matches() {
    let server = Server::start(serve_indexes(
        |_| Route::Resp(Resp::bytes(200, ZIP_EXAMPLE.to_vec())),
        "archive",
        ZIP_EXAMPLE_DIGEST,
        true,
    ));
    let skills = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].content, CONTENT);
    assert_eq!(server.artifact_calls().len(), 1);
}
