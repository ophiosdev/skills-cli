//!
//! upstream stubs `fetch` and asserts on the mock's recorded calls. Rust has no
//! fetch injection in `fetch_gitea_repo_tree(origin, owner_repo, ref)`, so
//! each case runs against a localhost `TcpListener` server (the `origin`
//! argument points at it) and assertions read the recorded request paths and
//! headers. upstream returns `null` on failure; the Rust signature returns
//! `Result<RepoTree>`, so `null` maps to `Err` (paired with exact request
//! assertions in every case). The upstream token-resolver callback
//! (`() => 'test-token'`) has no Rust parameter: the credential is passed via
//! the `GITEA_TOKEN` env var, which `get_gitea_token()` reads.
mod common;

use common::env_guard;
use common::{Resp, TestServer as Server};

#[test]
fn falls_back_from_head_to_main_and_filters_submodule_entries() {
    let _guard = env_guard(&[("GITEA_TOKEN", None)]);
    let server = Server::queue(
        vec![
            Resp::text(404, "not found"),
            Resp::json(
                200,
                serde_json::json!({
                    "sha": "a".repeat(40),
                    "tree": [
                        { "path": "skills", "type": "tree", "sha": "b".repeat(40) },
                        { "path": "skills/review/SKILL.md", "type": "blob", "sha": "c".repeat(40) },
                        { "path": "vendor/lib", "type": "commit", "sha": "d".repeat(40) },
                    ],
                }),
            ),
        ],
        Resp::text(404, "not found"),
    );

    let tree = skills::sources::blob::fetch_gitea_repo_tree(&server.base, "acme/skills", None)
        .expect("main tree");

    assert_eq!(tree.branch, "main");
    assert_eq!(tree.sha, "a".repeat(40));
    let paths: Vec<&str> = tree.tree.iter().map(|entry| entry.path.as_str()).collect();
    assert_eq!(paths, ["skills", "skills/review/SKILL.md"]);
    assert_eq!(
        server.paths(),
        [
            "/api/v1/repos/acme/skills/git/trees/HEAD?recursive=true",
            "/api/v1/repos/acme/skills/git/trees/main?recursive=true",
        ]
    );
}

#[test]
fn sends_gitea_token_credentials_and_uses_the_requested_ref_only() {
    let _guard = env_guard(&[("GITEA_TOKEN", Some("test-token".to_string()))]);
    let server = Server::queue(vec![], Resp::text(404, "not found"));

    let result = skills::sources::blob::fetch_gitea_repo_tree(
        &server.base,
        "acme/skills",
        Some("release-1"),
    );

    assert!(result.is_err());
    let recorded = server.recorded();
    assert_eq!(recorded.len(), 1);
    assert_eq!(
        recorded[0].path,
        "/api/v1/repos/acme/skills/git/trees/release-1?recursive=true"
    );
    // Basic base64("test-token:") -- the upstream token resolver callback is
    // represented by the GITEA_TOKEN env var (no callback parameter exists).
    assert_eq!(
        recorded[0].authorization.as_deref(),
        Some("Basic dGVzdC10b2tlbjo=")
    );
}

#[test]
fn returns_error_for_a_malformed_tree_payload() {
    let _guard = env_guard(&[("GITEA_TOKEN", None)]);
    let server = Server::queue(
        vec![Resp::json(200, serde_json::json!({ "nope": true }))],
        Resp::json(200, serde_json::json!({ "nope": true })),
    );

    let result =
        skills::sources::blob::fetch_gitea_repo_tree(&server.base, "acme/skills", Some("main"));

    assert!(result.is_err());
    assert_eq!(
        server.paths(),
        ["/api/v1/repos/acme/skills/git/trees/main?recursive=true"]
    );
}
