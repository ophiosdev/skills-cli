//!
//! upstream mocks `fetch` (queued responses) and `execFile` (`gh` always errors),
//! then asserts `tryBlobInstall` calls `onFallback` exactly once with
//! `{ reason: 'rate-limited' | 'tree-unavailable' }` -- or stays silent.
//! The Rust stub has no callback: `TryBlobInstallOptions` only carries
//! `subpath`/`skill_filter`, and `try_blob_install` returns
//! `Result<Option<BlobInstallResult>>`. Adaptations below:
//! - `onFallback` reason -> observable session effect: after a rate-limit
//!   response the next `fetch_repo_tree` skips the anonymous request and
//!   sends `Authorization` first; after a plain 404 it does not. The exact
//!   reason value is not observable until an `on_fallback` field (and a
//!   `RateLimited` variant; the current enum only has `TreeUnavailable`
//!   plus unrelated variants) is added to the stub.
//! - token/credential state -> `GITHUB_TOKEN`/`GH_TOKEN` env vars.
//! - `gh api` failures -> a fake `gh` script failing on PATH (unix).
//! - the explicit-`ref` case has no Rust option field (`ref` is missing);
//!   the malformed-owner early return on the same upstream guard line is asserted
//!   instead (null result, zero requests).
//!   upstream `null` maps to `Ok(None)`.
mod common;

use std::io::{Read, Write};
use std::time::Duration;

use common::env_guard;
use common::{gh_log_lines, path_with, Resp, TestServer as Server};

fn api_env<'a>(
    base: &'a str,
    extra: &'a [(&'a str, Option<String>)],
) -> Vec<(&'a str, Option<String>)> {
    let mut pairs: Vec<(&str, Option<String>)> = vec![
        ("SKILLS_GITHUB_API_URL", Some(base.to_string())),
        ("SKILLS_DOWNLOAD_URL", Some(base.to_string())),
        ("SKILLS_RAW_URL", Some(base.to_string())),
        ("SKILLS_GITHUB_RAW_URL", Some(base.to_string())),
        ("GITHUB_TOKEN", None),
        ("GH_TOKEN", None),
        ("GH_HOST", None),
    ];
    pairs.extend(extra.iter().cloned());
    pairs
}

#[test]
fn server_waits_for_complete_request_headers() {
    let server = Server::queue(
        vec![Resp::json(200, serde_json::json!({ "ok": true }))],
        Resp::not_found(),
    );
    let mut stream =
        std::net::TcpStream::connect(server.base.strip_prefix("http://").unwrap()).unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(2)))
        .unwrap();

    std::thread::sleep(Duration::from_millis(50));
    assert!(server.recorded().is_empty());
    stream.write_all(b"GET /delayed HTTP/1.1\r\n").unwrap();
    std::thread::sleep(Duration::from_millis(50));
    assert!(server.recorded().is_empty());
    stream
        .write_all(b"Host: localhost\r\nConnection: close\r\n\r\n")
        .unwrap();

    let mut response = String::new();
    stream.read_to_string(&mut response).unwrap();
    assert!(response.starts_with("HTTP/1.1 200"), "{response}");
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(recorded[0].path, "/delayed");
}

/// Fake `gh` that always fails like upstream `ghNotAuthenticated`. Returns the log
/// path; the fake bin dir is prepended to PATH by the caller.
#[cfg(unix)]
fn fake_gh_error(dir: &std::path::Path) -> std::path::PathBuf {
    use std::os::unix::fs::PermissionsExt;
    let bin = dir.join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = dir.join("gh.log");
    let script = bin.join("gh");
    std::fs::write(
        &script,
        "#!/bin/sh\necho \"$@\" >> \"$GH_FAKE_LOG\"\necho 'gh is not authenticated' >&2\nexit 1\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    log
}

#[cfg(unix)]

const SAMPLE_TREE: &str = r#"{"sha":"deadbeef","tree":[{"path":"README.md","type":"blob","sha":"aaaa"},{"path":"skills","type":"tree","sha":"bbbb"}]}"#;

#[cfg(unix)]
#[test]
fn reports_rate_limited_when_the_rate_limit_stops_the_tree_read() {
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh_error(dir.path());
    let bin = dir.path().join("bin");
    let server = Server::queue(
        vec![
            Resp::rate_limited(),
            Resp::json(200, serde_json::from_str(SAMPLE_TREE).unwrap()),
        ],
        Resp::rate_limited(),
    );
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel/skills",
        &skills::sources::blob::TryBlobInstallOptions::default(),
    )
    .expect("try blob install");

    assert_eq!(result, None);
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].path,
        "/repos/vercel/skills/git/trees/HEAD?recursive=1"
    );
    assert_eq!(recorded[0].authorization, None);
    // upstream: `gh api` asked once per candidate branch (HEAD, main, master).
    let gh_lines = gh_log_lines(&gh_log);
    assert_eq!(gh_lines.len(), 3, "gh log: {gh_lines:?}");
    for line in &gh_lines {
        assert!(
            line.contains("repos/vercel/skills/git/trees/"),
            "gh args: {line}"
        );
    }

    // Rate-limited reason is observable through session state: the next
    // tree read skips the anonymous request and authenticates first.
    std::env::set_var("GITHUB_TOKEN", "ghp_fake_token");
    let tree = skills::sources::blob::fetch_repo_tree("vercel/skills", Some("main"))
        .expect("authenticated retry");
    assert_eq!(tree.sha, "deadbeef");
    assert_eq!(tree.branch, "main");
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 2);
    assert_eq!(
        recorded[1].path,
        "/repos/vercel/skills/git/trees/main?recursive=1"
    );
    assert_eq!(
        recorded[1].authorization.as_deref(),
        Some("Bearer ghp_fake_token")
    );
}

#[cfg(unix)]
#[test]
fn reports_tree_unavailable_not_rate_limited_for_other_tree_failures() {
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh_error(dir.path());
    let bin = dir.path().join("bin");
    let server = Server::queue(
        vec![
            Resp::not_found(),
            Resp::not_found(),
            Resp::json(200, serde_json::from_str(SAMPLE_TREE).unwrap()),
        ],
        Resp::not_found(),
    );
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel/skills",
        &skills::sources::blob::TryBlobInstallOptions::default(),
    )
    .expect("try blob install");

    assert_eq!(result, None);
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].path,
        "/repos/vercel/skills/git/trees/HEAD?recursive=1"
    );
    let gh_lines = gh_log_lines(&gh_log);
    assert_eq!(gh_lines.len(), 3, "gh log: {gh_lines:?}");

    // A 404 must NOT set the session rate-limit flag: the next read still
    // tries anonymously first, then retries with the token.
    std::env::set_var("GITHUB_TOKEN", "ghp_fake_token");
    let tree = skills::sources::blob::fetch_repo_tree("vercel/skills", Some("main"))
        .expect("authenticated retry");
    assert_eq!(tree.sha, "deadbeef");
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 3);
    assert_eq!(
        recorded[1].path,
        "/repos/vercel/skills/git/trees/main?recursive=1"
    );
    assert_eq!(recorded[1].authorization, None);
    assert_eq!(
        recorded[2].authorization.as_deref(),
        Some("Bearer ghp_fake_token")
    );
}

#[cfg(unix)]
#[test]
fn stays_silent_for_an_explicit_ref_which_skips_the_fast_path() {
    // upstream passes `{ ref: 'v1.0.0', onFallback }` and expects no fetch and no
    // callback. Rust `TryBlobInstallOptions` has no `ref` (or `on_fallback`)
    // field yet, so the same early-return line is exercised through its
    // other guard: a malformed owner/repo also returns `None` silently.
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh_error(dir.path());
    let bin = dir.path().join("bin");
    let server = Server::queue(vec![], Resp::not_found());
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel",
        &skills::sources::blob::TryBlobInstallOptions {
            subpath: None,
            skill_filter: None,
            ..Default::default()
        },
    )
    .expect("try blob install");

    assert_eq!(result, None);
    assert_eq!(server.recorded().len(), 0);
    assert_eq!(gh_log_lines(&gh_log).len(), 0);
}

#[test]
fn stays_silent_when_the_repository_has_no_skills() {
    let server = Server::queue(
        vec![Resp::json(
            200,
            serde_json::json!({
                "sha": "deadbeef",
                "tree": [{ "path": "README.md", "type": "blob", "sha": "aaaa" }],
            }),
        )],
        Resp::not_found(),
    );
    let _guard = env_guard(&api_env(&server.base, &[]));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel/skills",
        &skills::sources::blob::TryBlobInstallOptions::default(),
    )
    .expect("try blob install");

    assert_eq!(result, None);
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].path,
        "/repos/vercel/skills/git/trees/HEAD?recursive=1"
    );
    assert_eq!(
        recorded
            .iter()
            .filter(|r| r.path.contains("/api/download/"))
            .count(),
        0
    );
}

#[cfg(unix)]
#[test]
fn works_without_a_callback() {
    // Rust has no callback parameter at all; this still pins the upstream outcome:
    // a rate-limited tree read resolves to `None` instead of erroring.
    let dir = tempfile::tempdir().unwrap();
    let gh_log = fake_gh_error(dir.path());
    let bin = dir.path().join("bin");
    let server = Server::queue(vec![Resp::rate_limited()], Resp::rate_limited());
    let _guard = env_guard(&api_env(
        &server.base,
        &[
            ("PATH", Some(path_with(&bin))),
            ("GH_FAKE_LOG", Some(gh_log.to_string_lossy().into_owned())),
        ],
    ));
    skills::sources::blob::reset_repo_tree_auth_state();

    let result = skills::sources::blob::try_blob_install(
        "vercel/skills",
        &skills::sources::blob::TryBlobInstallOptions::default(),
    )
    .expect("try blob install without callback");

    assert_eq!(result, None);
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].path,
        "/repos/vercel/skills/git/trees/HEAD?recursive=1"
    );
}
