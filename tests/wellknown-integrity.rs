//!
//! upstream stubs global `fetch` and asserts the integrity error is never
//! downgraded to the unverified v1 index. Rust has no fetch seam, so each
//! case serves the v2 index, legacy index and artifact from a recording
//! `TcpListener` server (origin is `http://127.0.0.1:<port>` in place of
//! upstream `https://skills.example.com`); the http scheme is allowed for
//! artifacts because the index itself is fetched over http (upstream rule).
//! The digest-mismatch retry is asserted on the recorded
//! `Accept-Encoding` header of the second artifact request.
//!
//! Seam adaptations:
//! - `fetch_all_skills` returns `RemoteSkill` (no files map), so upstream
//!   `skills[0].sourceUrl` asserts map to `source_url`, and content is
//!   asserted via `content`.
//! - upstream `fetchSkill(origin)` (single skill by URL) maps to
//!   `fetch_skill(base, &NormalizedWellKnownEntry)` with the entry's
//!   `source_url` already resolved to the artifact URL.
//! - upstream `fetchSources` maps to `skills::pipeline::fetch_sources`
//!   with a `ParsedSource { kind: WellKnown }`; the integrity error is
//!   asserted on `FetchedSource.error` (String) with `resolved == None`.
//! - Zip fixture bytes are python3-generated stored-zip literals
//!   (create_system=3, mode 0o100644, fixed date); sha256 digests are
//!   python3 `hashlib.sha256` literals for those exact bytes.
use serde_json::{json, Value};
use skills::skills::pipeline::{fetch_sources, SourceRequest};
use skills::sources::wellknown::{WellKnownProvider, WELL_KNOWN_PROVIDER};
use skills::types::{ParsedSource, SourceKind};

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

mod common;
use common::{zero_digest, RecordedRequest as Recorded, Resp, Route, TestServer as Server};

fn artifact_calls(server: &Server) -> Vec<Recorded> {
    server
        .recorded()
        .into_iter()
        .filter(|r| r.path == "/artifact")
        .collect()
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

/// upstream `serveIndexes({type, valid, v2})`: agent-skills index (v2 or 404),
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
                Route::Resp(Resp::json(200, v2_index(&ty, &digest)))
            }
        } else if p == "/.well-known/skills/index.json" {
            Route::Resp(Resp::json(200, legacy_index()))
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
        let server = Server::start_routed(serve_indexes(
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
        let calls = artifact_calls(&server);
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
    let server = Server::start_routed(serve_indexes(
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
    let server = Server::start_routed(serve_indexes(
        |_| Route::Resp(Resp::text(200, CONTENT)),
        "skill-md",
        &zero_digest(),
        true,
    ));
    let normalized = skills::sources::wellknown::NormalizedWellKnownEntry {
        source: None,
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
    let calls = artifact_calls(&server);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].accept_encoding.as_deref(), Some("identity"));
}

#[test]
fn keeps_verified_v2_artifacts_ahead_of_v1() {
    let server = Server::start_routed(serve_indexes(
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
    assert_eq!(artifact_calls(&server).len(), 1);
}

#[test]
fn still_uses_v1_when_no_v2_index_exists() {
    let server = Server::start_routed(serve_indexes(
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
    assert!(artifact_calls(&server).is_empty());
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
        let server = Server::start_routed(serve_indexes(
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

        let calls = artifact_calls(&server);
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
    let server = Server::start_routed(serve_indexes(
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
    let calls = artifact_calls(&server);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[1].accept_encoding.as_deref(), Some("identity"));
}

#[test]
fn still_throws_digest_mismatch_if_the_identity_retry_fails_with_a_non_ok_response_or_network_error(
) {
    for mode in ["status", "network"] {
        let server = Server::start_routed(serve_indexes(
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
        assert_eq!(artifact_calls(&server).len(), 2, "mode={mode}");
    }
}

#[test]
fn does_not_retry_when_the_initial_artifact_digest_already_matches() {
    let server = Server::start_routed(serve_indexes(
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
    assert_eq!(artifact_calls(&server).len(), 1);
}
