use skills::sources::blob::{reset_repo_tree_auth_state, GitHubRepoInfo};
use skills::sources::parser::{
    fetch_github_repo_info, is_repo_private, lookup_github_repo, parse_source,
    with_github_repo_info_cache, ParseSourceOptions,
};
use skills::types::{ParsedSource, SourceKind};
use std::collections::VecDeque;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

fn parse(input: &str) -> skills::diagnostics::Result<ParsedSource> {
    parse_source(input, &ParseSourceOptions::default())
}

fn assert_parsed(
    got: &ParsedSource,
    label: &str,
    kind: SourceKind,
    url: &str,
    reference: Option<&str>,
    subpath: Option<&str>,
    filter: Option<&str>,
) {
    assert_eq!(got.kind, kind, "{label}: kind");
    assert_eq!(got.url, url, "{label}: url");
    assert_eq!(got.r#ref.as_deref(), reference, "{label}: ref");
    assert_eq!(got.subpath.as_deref(), subpath, "{label}: subpath");
    assert_eq!(got.skill_filter.as_deref(), filter, "{label}: skill_filter");
    assert_eq!(got.local_path, None, "{label}: local_path");
}

fn assert_parse(
    input: &str,
    kind: SourceKind,
    url: &str,
    reference: Option<&str>,
    subpath: Option<&str>,
    filter: Option<&str>,
) {
    let got = parse(input).unwrap();
    assert_parsed(&got, input, kind, url, reference, subpath, filter);
}

fn assert_err_contains<T: std::fmt::Debug>(
    result: skills::diagnostics::Result<T>,
    needle: &str,
    label: &str,
) {
    let err = result.unwrap_err();
    assert!(err.to_string().contains(needle), "{label}: {err}");
}

// Env mutation is serialized across this test binary: GH_HOST and
// SKILLS_GITHUB_API_URL tests hold ENV_LOCK for their whole body, and
// parse-only tests take the same lock so a concurrent GH_HOST case cannot
// leak into a default-options parse.
static ENV_LOCK: Mutex<()> = Mutex::new(());

fn serial() -> MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(&'static str, Option<OsString>)>,
}

impl EnvGuard {
    fn new(pairs: &[(&'static str, Option<String>)]) -> Self {
        let lock = serial();
        let mut saved: Vec<(&'static str, Option<OsString>)> = Vec::new();
        for (key, value) in pairs {
            if !saved.iter().any(|(k, _)| k == key) {
                saved.push((key, std::env::var_os(key)));
            }
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
        Self { _lock: lock, saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in &self.saved {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

fn gh_host_env() -> EnvGuard {
    EnvGuard::new(&[
        ("GH_HOST", Some("github.example.com".to_string())),
        ("SKILLS_GITHUB_API_URL", None),
        ("GITHUB_TOKEN", None),
        ("GH_TOKEN", None),
    ])
}

#[derive(Debug, Clone)]
enum Script {
    Respond(u16, String),
    Drop,
}

fn ok_repo(private: bool, full_name: &str) -> Script {
    Script::Respond(
        200,
        format!(r#"{{"private":{private},"full_name":"{full_name}"}}"#),
    )
}

struct ScriptedServer {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
}

fn spawn_scripted(queue: Vec<Script>) -> ScriptedServer {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind scripted server");
    listener.set_nonblocking(true).expect("nonblocking");
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    let queue: Arc<Mutex<VecDeque<Script>>> = Arc::new(Mutex::new(queue.into_iter().collect()));
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(10);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let _ = stream.set_read_timeout(Some(Duration::from_millis(500)));
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let raw = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let path = raw
                        .lines()
                        .next()
                        .and_then(|line| line.split_whitespace().nth(1))
                        .unwrap_or("")
                        .to_string();
                    captured
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(path);
                    match queue.lock().unwrap_or_else(|e| e.into_inner()).pop_front() {
                        Some(Script::Drop) => {}
                        Some(Script::Respond(status, body)) => {
                            let resp = format!(
                                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                        }
                        None => {
                            let body = "";
                            let resp = format!(
                                "HTTP/1.1 404 X\r\nContent-Length: {0}\r\nConnection: close\r\n\r\n{body}",
                                body.len()
                            );
                            let _ = stream.write_all(resp.as_bytes());
                        }
                    }
                }
                Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => break,
            }
        }
    });
    ScriptedServer { base, requests }
}

impl ScriptedServer {
    fn repos_hits(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .filter(|p| p.starts_with("/repos/"))
            .cloned()
            .collect()
    }
}

fn memo_env(server: &ScriptedServer, empty_bin: &Path) -> EnvGuard {
    EnvGuard::new(&[
        ("SKILLS_GITHUB_API_URL", Some(server.base.clone())),
        ("PATH", Some(empty_bin.to_string_lossy().into_owned())),
        ("GITHUB_TOKEN", None),
        ("GH_TOKEN", None),
    ])
}

#[test]
fn prefix_shorthand_fragments_preserve_ref_and_selector() {
    let _serialize = serial();
    for fragment in [
        "#release%40v1@review",
        "#release%2540v1@review",
        "#main@code%40review",
        "#main@code%2520review",
        "#@review",
        "#feature/install@review",
    ] {
        let prefixed = parse(&format!("github:owner/repo{fragment}")).unwrap();
        let shorthand = parse(&format!("owner/repo{fragment}")).unwrap();
        assert_eq!(prefixed, shorthand, "{fragment}");
    }
    for fragment in ["#release%40v1", "#release%2540v1", "#feature/install"] {
        let prefixed = parse(&format!("gitlab:owner/repo{fragment}")).unwrap();
        let full = parse(&format!("https://gitlab.com/owner/repo{fragment}")).unwrap();
        assert_eq!(prefixed, full, "{fragment}");
    }
}

#[test]
fn parses_custom_gitlab_domain_and_deep_subgroups() {
    let _serialize = serial();
    assert_parse(
        "https://git.corp.com/group/subgroup/project/-/tree/main/src",
        SourceKind::Gitlab,
        "https://git.corp.com/group/subgroup/project.git",
        Some("main"),
        Some("src"),
        None,
    );
}

#[test]
fn parses_gitlab_tree_without_path() {
    let _serialize = serial();
    assert_parse(
        "https://gitlab.example.com/org/repo/-/tree/v1.0",
        SourceKind::Gitlab,
        "https://gitlab.example.com/org/repo.git",
        Some("v1.0"),
        None,
        None,
    );
}

#[test]
fn parses_custom_gitlab_domain_with_port() {
    let _serialize = serial();
    assert_parse(
        "https://git.corp.com:8443/group/repo/-/tree/main",
        SourceKind::Gitlab,
        "https://git.corp.com:8443/group/repo.git",
        Some("main"),
        None,
        None,
    );
}

#[test]
fn parses_http_gitlab_source() {
    let _serialize = serial();
    assert_parse(
        "http://git.local/group/repo/-/tree/dev",
        SourceKind::Gitlab,
        "http://git.local/group/repo.git",
        Some("dev"),
        None,
        None,
    );
}

#[test]
fn parses_personal_gitlab_project() {
    let _serialize = serial();
    assert_parse(
        "https://gitlab.com/~user/project/-/tree/main",
        SourceKind::Gitlab,
        "https://gitlab.com/~user/project.git",
        Some("main"),
        None,
        None,
    );
}

#[test]
fn azure_repos_https_is_git() {
    let _serialize = serial();
    assert_parse(
        "https://dev.azure.com/fabrikam/Fiber/_git/skills",
        SourceKind::Git,
        "https://dev.azure.com/fabrikam/Fiber/_git/skills",
        None,
        None,
        None,
    );
}

#[test]
fn parses_azure_devops_server_with_port_and_tfs() {
    let _serialize = serial();
    assert_parse(
        "http://ado.example.com:8080/tfs/DefaultCollection/MyProject/_git/skills",
        SourceKind::Git,
        "http://ado.example.com:8080/tfs/DefaultCollection/MyProject/_git/skills",
        None,
        None,
        None,
    );
}

#[test]
fn custom_git_domain_with_git_suffix_is_generic_git() {
    let _serialize = serial();
    assert_parse(
        "https://git.mycompany.com/my-group/my-repo.git",
        SourceKind::Git,
        "https://git.mycompany.com/my-group/my-repo.git",
        None,
        None,
        None,
    );
}

#[test]
fn generic_web_urls_use_well_known_handling() {
    let _serialize = serial();
    assert_parse(
        "https://google.com/search/result",
        SourceKind::WellKnown,
        "https://google.com/search/result",
        None,
        None,
        None,
    );
}

#[test]
fn raw_github_files_are_direct_downloads() {
    let _serialize = serial();
    let url = "https://raw.githubusercontent.com/owner/repo/main/SKILL.md";
    assert_parse(url, SourceKind::Download, url, None, None, None);
}

#[test]
fn official_gitlab_parsing_is_retained() {
    let _serialize = serial();
    assert_parse(
        "https://gitlab.com/owner/repo",
        SourceKind::Gitlab,
        "https://gitlab.com/owner/repo.git",
        None,
        None,
        None,
    );
}

#[test]
fn parses_github_shorthand_and_full_url() {
    let _serialize = serial();
    assert_parse(
        "vercel-labs/agent-skills",
        SourceKind::Github,
        "https://github.com/vercel-labs/agent-skills.git",
        None,
        None,
        None,
    );
    assert_parse(
        "https://github.com/owner/repo/tree/main/path",
        SourceKind::Github,
        "https://github.com/owner/repo.git",
        Some("main"),
        Some("path"),
        None,
    );
}

#[test]
fn github_blob_anchor_is_not_ref() {
    let _serialize = serial();
    assert_parse(
        "https://github.com/owner/repo/blob/main/README.md#L10",
        SourceKind::Github,
        "https://github.com/owner/repo.git",
        None,
        None,
        None,
    );
}

#[test]
fn parses_github_shorthand_ref_and_trailing_slash() {
    let _serialize = serial();
    assert_parse(
        "vercel-labs/agent-skills#feature/install",
        SourceKind::Github,
        "https://github.com/vercel-labs/agent-skills.git",
        Some("feature/install"),
        None,
        None,
    );
    assert_parse(
        "vercel-labs/agent-skills/",
        SourceKind::Github,
        "https://github.com/vercel-labs/agent-skills.git",
        None,
        None,
        None,
    );
}

#[test]
fn parses_ssh_git_url_ref() {
    let _serialize = serial();
    assert_parse(
        "git@github.com:owner/repo.git#feature/install",
        SourceKind::Git,
        "git@github.com:owner/repo.git",
        Some("feature/install"),
        None,
        None,
    );
}

#[test]
fn gh_host_shorthand_uses_enterprise_host_env_only() {
    let _env = gh_host_env();
    assert_parse(
        "acme/agent-skills",
        SourceKind::Git,
        "https://github.example.com/acme/agent-skills.git",
        None,
        None,
        None,
    );
}

#[test]
fn gh_host_prefixed_source_uses_enterprise_host_env_only() {
    let _env = gh_host_env();
    assert_parse(
        "github:acme/agent-skills@review",
        SourceKind::Git,
        "https://github.example.com/acme/agent-skills.git",
        None,
        None,
        Some("review"),
    );
}

#[test]
fn parses_explicit_github_enterprise_tree_url_env_only() {
    let _env = gh_host_env();
    assert_parse(
        "https://github.example.com/acme/agent-skills/tree/main/skills/review",
        SourceKind::Git,
        "https://github.example.com/acme/agent-skills.git",
        Some("main"),
        Some("skills/review"),
        None,
    );
}

#[test]
fn enterprise_tree_url_ignores_query_and_rejects_traversal() {
    let _env = gh_host_env();
    assert_parse(
        "https://github.example.com/acme/agent-skills/tree/main/skills/review/?x=1",
        SourceKind::Git,
        "https://github.example.com/acme/agent-skills.git",
        Some("main"),
        Some("skills/review"),
        None,
    );
    assert_err_contains(
        parse("https://github.example.com/acme/agent-skills/tree/main/../../etc"),
        "Unsafe subpath",
        "https://github.example.com/acme/agent-skills/tree/main/../../etc",
    );
}

#[test]
fn gh_host_does_not_override_explicit_github_com() {
    let _env = gh_host_env();
    assert_parse(
        "https://github.com/owner/repo",
        SourceKind::Github,
        "https://github.com/owner/repo.git",
        None,
        None,
        None,
    );
}

#[test]
fn bare_domains_route_to_well_known() {
    let _serialize = serial();
    for domain in [
        "openagreements.org",
        "skills.example.com",
        "skills.example.com:8443",
        "my-skills.example-host.com",
    ] {
        assert_parse(
            domain,
            SourceKind::WellKnown,
            &format!("https://{domain}"),
            None,
            None,
            None,
        );
    }
}

#[test]
fn git_fallback_inputs_stay_git() {
    let _serialize = serial();
    for input in [
        "repo.git",
        "repo.GIT",
        "intranet",
        "github.com",
        "gitlab.com",
        "raw.githubusercontent.com",
        "example.com:99999",
        "127.0.0.1",
        "1.2.3",
    ] {
        assert_parse(input, SourceKind::Git, input, None, None, None);
    }
}

#[test]
fn existing_local_targets_stay_git() {
    let _serialize = serial();
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("example.com")).unwrap();
    std::fs::create_dir_all(dir.path().join("bare.example.com.git")).unwrap();
    std::fs::write(dir.path().join("skills.bundle"), "").unwrap();
    let opts = ParseSourceOptions {
        cwd: Some(dir.path().display().to_string()),
        github_host: None,
    };
    for input in ["example.com", "bare.example.com", "skills.bundle"] {
        let got = parse_source(input, &opts).unwrap();
        assert_parsed(&got, input, SourceKind::Git, input, None, None, None);
    }
}

#[test]
fn existing_local_targets_still_route_https_and_dot_slash() {
    let _serialize = serial();
    let dir = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(dir.path().join("example.com")).unwrap();
    let opts = ParseSourceOptions {
        cwd: Some(dir.path().display().to_string()),
        github_host: None,
    };
    let https = parse_source("https://example.com", &opts).unwrap();
    assert_parsed(
        &https,
        "https://example.com",
        SourceKind::WellKnown,
        "https://example.com",
        None,
        None,
        None,
    );
    let expected = dir.path().join("example.com").display().to_string();
    let local = parse_source("./example.com", &opts).unwrap();
    assert_eq!(local.kind, SourceKind::Local, "./example.com: kind");
    assert_eq!(local.url, expected, "./example.com: url");
    assert_eq!(
        local.local_path.as_deref(),
        Some(expected.as_str()),
        "./example.com: local_path"
    );
    assert_eq!(local.r#ref, None, "./example.com: ref");
    assert_eq!(local.subpath, None, "./example.com: subpath");
    assert_eq!(local.skill_filter, None, "./example.com: skill_filter");
}

#[test]
fn deduplicates_lookups_across_fetch_is_private_and_lookup_regardless_of_case() {
    let bin = tempfile::tempdir().unwrap();
    let server = spawn_scripted(vec![ok_repo(false, "Owner/Repo")]);
    let _env = memo_env(&server, bin.path());
    reset_repo_tree_auth_state();

    with_github_repo_info_cache(|| {
        let info = fetch_github_repo_info("Owner", "Repo", false)
            .expect("fetch repo info")
            .expect("repo info");
        assert_eq!(
            info,
            GitHubRepoInfo {
                private: Some(false),
                full_name: Some("Owner/Repo".to_string())
            }
        );
        let private = is_repo_private("owner", "repo", false).expect("is private");
        assert_eq!(private, Some(false));
        let parsed = parse("OWNER/REPO").unwrap();
        assert_parsed(
            &parsed,
            "OWNER/REPO",
            SourceKind::Github,
            "https://github.com/OWNER/REPO.git",
            None,
            None,
            None,
        );
        let looked_up = lookup_github_repo(&parsed)
            .expect("lookup repo")
            .expect("looked up info");
        assert_eq!(looked_up, info);
    });

    assert_eq!(server.repos_hits(), ["/repos/Owner/Repo".to_string()]);
}

#[test]
fn memoizes_sequential_lookups_within_single_cache_scope() {
    let bin = tempfile::tempdir().unwrap();
    let server = spawn_scripted(vec![ok_repo(false, "acme/public")]);
    let _env = memo_env(&server, bin.path());
    reset_repo_tree_auth_state();

    with_github_repo_info_cache(|| {
        let private = is_repo_private("acme", "public", false).expect("is private");
        assert_eq!(private, Some(false));
        let info = fetch_github_repo_info("ACME", "PUBLIC", false)
            .expect("fetch repo info")
            .expect("repo info");
        assert_eq!(
            info,
            GitHubRepoInfo {
                private: Some(false),
                full_name: Some("acme/public".to_string())
            }
        );
    });

    assert_eq!(server.repos_hits(), ["/repos/acme/public".to_string()]);
}

#[test]
fn fresh_check_bypasses_cached_visibility() {
    let bin = tempfile::tempdir().unwrap();
    let server = spawn_scripted(vec![
        ok_repo(false, "acme/repo"),
        ok_repo(true, "acme/repo"),
    ]);
    let _env = memo_env(&server, bin.path());
    reset_repo_tree_auth_state();

    with_github_repo_info_cache(|| {
        let private = is_repo_private("acme", "repo", false).expect("is private");
        assert_eq!(private, Some(false));
        let fresh = is_repo_private("acme", "repo", true).expect("is private fresh");
        assert_eq!(fresh, Some(true));
    });

    assert_eq!(
        server.repos_hits(),
        [
            "/repos/acme/repo".to_string(),
            "/repos/acme/repo".to_string()
        ]
    );
}

#[test]
fn does_not_reuse_cached_visibility_across_separate_operations() {
    let bin = tempfile::tempdir().unwrap();
    let server = spawn_scripted(vec![
        ok_repo(false, "acme/repo"),
        Script::Respond(404, String::new()),
    ]);
    let _env = memo_env(&server, bin.path());
    reset_repo_tree_auth_state();

    let first =
        with_github_repo_info_cache(|| is_repo_private("acme", "repo", false).expect("is private"));
    assert_eq!(first, Some(false));
    let second =
        with_github_repo_info_cache(|| is_repo_private("acme", "repo", false).expect("is private"));
    assert_eq!(second, None);

    assert_eq!(
        server.repos_hits(),
        [
            "/repos/acme/repo".to_string(),
            "/repos/acme/repo".to_string()
        ]
    );
}

#[test]
fn evicts_transient_errors_so_subsequent_calls_can_retry() {
    let bin = tempfile::tempdir().unwrap();
    let server = spawn_scripted(vec![
        Script::Drop,
        Script::Respond(503, String::new()),
        ok_repo(false, "acme/public"),
    ]);
    let _env = memo_env(&server, bin.path());
    reset_repo_tree_auth_state();

    with_github_repo_info_cache(|| {
        let first = is_repo_private("acme", "public", false).expect("is private");
        assert_eq!(first, None);
        let second = is_repo_private("acme", "public", false).expect("is private");
        assert_eq!(second, None);
        let third = is_repo_private("acme", "public", false).expect("is private");
        assert_eq!(third, Some(false));
    });

    assert_eq!(
        server.repos_hits(),
        [
            "/repos/acme/public".to_string(),
            "/repos/acme/public".to_string(),
            "/repos/acme/public".to_string(),
        ]
    );
}
