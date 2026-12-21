//!
//! Seam notes:
//! - upstream stubs global `fetch`; Rust has no fetch seam. Library cases point
//!   `SKILLS_API_URL` (read by get_search_api_base in /work/src/sources/search.rs)
//!   at a recording TcpListener server under an env lock, keyed by decoded
//!   `q` exactly like the upstream stubSearch tables. CLI cases pass the same env
//!   override through run_cli.
//! - upstream drives fan-out/merging through `searchSkills(query, owner)` returning
//!   `{skills, exactCount}`; the Rust stub returns Vec<SearchSkill> there, so
//!   fan-out cases call `search_ranked_skills` from sources::search, which
//!   carries the RankedSearchResult{skills, exact_count} shape.
//! - The interactive Ctrl+P/Ctrl+N TTY test has no Rust seam (piped stdin in
//!   run_cli is never a TTY and the prompt loop is private); it is replaced
//!   by the non-interactive tip branch the same code path guards. Noted as a
//!   gap — see report.
use common::*;
use serde_json::{json, Value};
use skills::commands::find::{parse_find_options, search_skills_api};
use skills::sources::search::{get_search_api_base, normalize_search_owner, search_ranked_skills};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

mod common;

// ---------- helpers ----------

fn parse(args: &[&str]) -> skills::commands::find::ParseFindOptionsResult {
    parse_find_options(&args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>()).unwrap()
}

fn messages(r: &skills::commands::find::ParseFindOptionsResult) -> Vec<&str> {
    r.errors.iter().map(|e| e.message.as_str()).collect()
}

static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvOverride {
    _guard: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<OsString>)>,
}

impl EnvOverride {
    fn new(pairs: &[(&str, String)]) -> Self {
        let guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
        let mut saved = Vec::new();
        for (k, v) in pairs {
            saved.push(((*k).to_string(), std::env::var_os(k)));
            std::env::set_var(k, v);
        }
        Self {
            _guard: guard,
            saved,
        }
    }
}

impl Drop for EnvOverride {
    fn drop(&mut self) {
        for (k, v) in self.saved.drain(..) {
            match v {
                Some(v) => std::env::set_var(&k, v),
                None => std::env::remove_var(&k),
            }
        }
    }
}

fn skill_json(name: &str, installs: u64) -> Value {
    json!({
        "id": format!("owner/repo/{name}"),
        "name": name,
        "source": "owner/repo",
        "installs": installs,
    })
}

fn skills_body(skills: &[Value]) -> String {
    json!({"skills": skills}).to_string()
}

/// Recording /api/search server. `routes` maps decoded `q` -> (status, body).
/// Unmapped queries return 200 with no skills (upstream stubSearch default).
fn spawn_search_server(
    routes: HashMap<String, (u16, String)>,
) -> (String, Arc<Mutex<Vec<String>>>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
    let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
    let captured = requests.clone();
    std::thread::spawn(move || {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    stream
                        .set_read_timeout(Some(Duration::from_millis(500)))
                        .ok();
                    let mut buf = [0u8; 8192];
                    let n = stream.read(&mut buf).unwrap_or(0);
                    let request = String::from_utf8_lossy(&buf[..n]).into_owned();
                    let target = request.split_whitespace().nth(1).unwrap_or("").to_string();
                    captured
                        .lock()
                        .unwrap_or_else(|e| e.into_inner())
                        .push(target.clone());
                    let q = query_params(&target).get("q").cloned().unwrap_or_default();
                    let (status, body) = routes
                        .get(&q)
                        .cloned()
                        .unwrap_or_else(|| (200, skills_body(&[])));
                    let reason = if status == 200 { "OK" } else { "Error" };
                    let resp = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).ok();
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

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'+' => {
                out.push(b' ');
                i += 1;
            }
            b'%' if i + 2 < bytes.len() => {
                if let Ok(b) = u8::from_str_radix(&s[i + 1..i + 3], 16) {
                    out.push(b);
                    i += 3;
                } else {
                    out.push(bytes[i]);
                    i += 1;
                }
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn query_params(target: &str) -> HashMap<String, String> {
    let query = target.split('?').nth(1).unwrap_or("");
    let mut map = HashMap::new();
    for pair in query.split('&').filter(|p| !p.is_empty()) {
        let mut it = pair.splitn(2, '=');
        let k = percent_decode(it.next().unwrap_or(""));
        let v = percent_decode(it.next().unwrap_or(""));
        map.insert(k, v);
    }
    map
}

fn recorded_targets(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    requests.lock().unwrap_or_else(|e| e.into_inner()).clone()
}

fn recorded_qs(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    recorded_targets(requests)
        .iter()
        .map(|t| query_params(t).get("q").cloned().unwrap_or_default())
        .collect()
}

fn names(skills: &[skills::sources::search::SearchSkill]) -> Vec<&str> {
    skills.iter().map(|s| s.name.as_str()).collect()
}

fn cli_env(base: &str) -> HashMap<String, String> {
    env_of(&[("SKILLS_API_URL", base)])
}

// ---------- parseFindOptions ----------

#[test]
fn separates_and_normalizes_an_owner_from_a_multi_word_query() {
    let r = parse(&["react", "native", "--owner", "Vercel"]);
    assert_eq!(r.query, "react native");
    assert_eq!(r.options.owner.as_deref(), Some("vercel"));
    assert!(r.errors.is_empty());
    assert_eq!(
        normalize_search_owner(" Vercel ").as_deref(),
        Some("vercel")
    );
}

#[test]
fn supports_owner_equals_form() {
    let r = parse(&["--owner=vercel-labs", "next"]);
    assert_eq!(r.query, "next");
    assert_eq!(r.options.owner.as_deref(), Some("vercel-labs"));
    assert!(r.errors.is_empty());
}

#[test]
fn rejects_missing_and_invalid_owners() {
    assert_eq!(
        messages(&parse(&["react", "--owner"])),
        ["--owner requires a GitHub owner"]
    );
    assert_eq!(
        messages(&parse(&["react", "--owner", "not/an/owner"])),
        ["--owner must be a valid GitHub owner"]
    );
}

#[test]
fn rejects_unknown_options() {
    assert_eq!(
        messages(&parse(&["react", "--global"])),
        ["Unknown option: --global"]
    );
}

// ---------- searchSkillsAPI ----------

#[test]
fn api_search_sends_owner_as_query_parameter_without_limit() {
    let (base, requests) = spawn_search_server(HashMap::new());
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);
    let results = search_skills_api("react native", Some("vercel")).expect("search api");
    assert!(results.is_empty());
    let targets = recorded_targets(&requests);
    assert_eq!(targets.len(), 1, "targets={targets:?}");
    assert_eq!(targets[0], "/api/search?q=react+native&owner=vercel");
    let params = query_params(&targets[0]);
    assert_eq!(params.get("q").map(|s| s.as_str()), Some("react native"));
    assert_eq!(params.get("owner").map(|s| s.as_str()), Some("vercel"));
    assert!(!params.contains_key("limit"));
    assert!(targets[0].split('?').next() == Some("/api/search"));
}

#[test]
fn api_search_preserves_relevance_order_over_install_counts() {
    let skills = vec![
        skill_json("eval-harness", 100),
        skill_json("hyperframes-registry", 732200),
    ];
    let mut routes = HashMap::new();
    routes.insert("eval".to_string(), (200, skills_body(&skills)));
    let (base, requests) = spawn_search_server(routes);
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);
    let results = search_skills_api("eval", None).expect("search api");
    assert_eq!(names(&results), ["eval-harness", "hyperframes-registry"]);
    assert_eq!(
        results.iter().map(|s| s.slug.as_str()).collect::<Vec<_>>(),
        ["owner/repo/eval-harness", "owner/repo/hyperframes-registry"]
    );
    assert_eq!(
        results.iter().map(|s| s.installs).collect::<Vec<_>>(),
        [100, 732200]
    );
    assert!(results.iter().all(|s| s.source == "owner/repo"));
    assert_eq!(recorded_targets(&requests), ["/api/search?q=eval"]);
}

#[test]
fn api_search_returns_empty_when_the_request_fails() {
    // upstream searchSkillsAPI catches every failure and resolves to [].
    let mut routes = HashMap::new();
    routes.insert("boom".to_string(), (500, "server error".to_string()));
    let (base, requests) = spawn_search_server(routes);
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);
    let results = search_skills_api("boom", None).expect("api wrapper must swallow failures");
    assert!(results.is_empty());
    assert_eq!(recorded_targets(&requests), ["/api/search?q=boom"]);
}

// ---------- searchSkills fan-out / ranking ----------

#[test]
fn does_not_fan_out_when_exact_query_has_enough_results() {
    let many: Vec<Value> = (0..10).map(|i| skill_json(&format!("s-{i}"), 1)).collect();
    let mut routes = HashMap::new();
    routes.insert(
        "next bundle analyzer".to_string(),
        (200, skills_body(&many)),
    );
    let (base, requests) = spawn_search_server(routes);
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);
    let result = search_ranked_skills("next bundle analyzer").expect("ranked search");
    assert_eq!(result.exact_count, 10);
    assert_eq!(result.skills.len(), 10);
    assert_eq!(
        result
            .skills
            .iter()
            .map(|s| s.name.clone())
            .collect::<Vec<_>>(),
        (0..10).map(|i| format!("s-{i}")).collect::<Vec<_>>()
    );
    assert_eq!(result.skills[0].name, "s-0");
    assert_eq!(result.skills[9].name, "s-9");
    assert_eq!(recorded_qs(&requests), ["next bundle analyzer"]);
}

#[test]
fn does_not_fan_out_for_single_term_queries() {
    let (base, requests) = spawn_search_server(HashMap::new());
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);
    let result = search_ranked_skills("analyzer").expect("ranked search");
    assert_eq!(result.exact_count, 0);
    assert!(result.skills.is_empty());
    assert_eq!(recorded_qs(&requests), ["analyzer"]);
    assert_eq!(recorded_targets(&requests), ["/api/search?q=analyzer"]);
}

#[test]
fn appends_partial_matches_when_extra_term_hides_relevant_skill() {
    let mut routes = HashMap::new();
    routes.insert(
        "next bundle analyzer".to_string(),
        (200, skills_body(&[skill_json("next-bundle-analyzer", 1)])),
    );
    routes.insert(
        "bundle analyzer".to_string(),
        (
            200,
            skills_body(&[
                skill_json("bundle-analyzer", 1),
                skill_json("next-bundle-analyzer", 1),
            ]),
        ),
    );
    routes.insert(
        "next analyzer".to_string(),
        (200, skills_body(&[skill_json("next-bundle-analyzer", 1)])),
    );
    routes.insert(
        "next bundle".to_string(),
        (
            200,
            skills_body(&[
                skill_json("next-bundle-optimizer", 3700),
                skill_json("next-perf", 1),
            ]),
        ),
    );
    let (base, requests) = spawn_search_server(routes);
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);
    let result = search_ranked_skills("next bundle analyzer").expect("ranked search");
    assert_eq!(result.exact_count, 1);
    assert_eq!(
        names(&result.skills),
        [
            "next-bundle-analyzer",
            "next-bundle-optimizer",
            "bundle-analyzer",
            "next-perf"
        ]
    );
    let qs = recorded_qs(&requests);
    assert_eq!(qs.len(), 4, "qs={qs:?}");
    assert_eq!(qs[0], "next bundle analyzer");
    assert_eq!(
        qs.iter().cloned().collect::<HashSet<_>>(),
        [
            "next bundle analyzer".to_string(),
            "bundle analyzer".to_string(),
            "next analyzer".to_string(),
            "next bundle".to_string(),
        ]
        .into_iter()
        .collect::<HashSet<_>>()
    );
}

#[test]
fn ranks_skills_found_by_more_subqueries_first() {
    let mut routes = HashMap::new();
    routes.insert(
        "a b".to_string(),
        (200, skills_body(&[skill_json("only-ab", 1)])),
    );
    routes.insert(
        "a c".to_string(),
        (200, skills_body(&[skill_json("both", 1)])),
    );
    routes.insert(
        "b c".to_string(),
        (200, skills_body(&[skill_json("both", 1)])),
    );
    let (base, requests) = spawn_search_server(routes);
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);
    let result = search_ranked_skills("a b c").expect("ranked search");
    assert_eq!(result.exact_count, 0);
    assert_eq!(names(&result.skills), ["both", "only-ab"]);
    assert_eq!(recorded_qs(&requests).len(), 4);
}

#[test]
fn failed_partial_subqueries_do_not_fail_the_whole_search() {
    // upstream: partial lists catch to []; one 500 subquery drops out, the rest merge.
    let mut routes = HashMap::new();
    routes.insert(
        "next bundle analyzer".to_string(),
        (200, skills_body(&[skill_json("next-bundle-analyzer", 1)])),
    );
    routes.insert("bundle analyzer".to_string(), (500, "boom".to_string()));
    routes.insert(
        "next analyzer".to_string(),
        (200, skills_body(&[skill_json("next-bundle-analyzer", 1)])),
    );
    routes.insert(
        "next bundle".to_string(),
        (
            200,
            skills_body(&[skill_json("next-bundle-optimizer", 3700)]),
        ),
    );
    let (base, requests) = spawn_search_server(routes);
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);
    let result =
        search_ranked_skills("next bundle analyzer").expect("partial failure must not fail search");
    assert_eq!(result.exact_count, 1);
    assert_eq!(
        names(&result.skills),
        ["next-bundle-analyzer", "next-bundle-optimizer"]
    );
    assert_eq!(recorded_qs(&requests).len(), 4);
}

// ---------- runFind non-interactive (CLI) ----------

#[test]
fn cli_prints_every_result_in_api_order_for_non_interactive_query() {
    let skills: Vec<Value> = (1..=25)
        .map(|i| skill_json(&format!("skill-{i}"), i as u64))
        .collect();
    let mut routes = HashMap::new();
    routes.insert("owner/repo".to_string(), (200, skills_body(&skills)));
    let (base, requests) = spawn_search_server(routes);
    let env = cli_env(&base);
    let project = tempfile::tempdir().unwrap();
    let result = run_cli(
        &["find", "owner/repo"],
        Some(project.path()),
        Some(&env),
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let mut last = 0usize;
    for i in 1..=25 {
        let needle = format!("owner/repo@skill-{i}");
        let pos = result
            .stdout
            .find(&needle)
            .unwrap_or_else(|| panic!("missing {needle} in stdout={}", result.stdout));
        assert!(pos >= last, "skill-{i} out of order in {}", result.stdout);
        last = pos;
    }
    assert!(
        result
            .stdout
            .contains(&format!("{base}/owner/repo/skill-1")),
        "stdout={}",
        result.stdout
    );
    assert!(
        result
            .stdout
            .contains(&format!("{base}/owner/repo/skill-25")),
        "stdout={}",
        result.stdout
    );
    assert_eq!(recorded_qs(&requests), ["owner/repo"]);
}

#[test]
fn cli_labels_partial_matches_in_non_interactive_output() {
    let mut routes = HashMap::new();
    routes.insert(
        "next bundle".to_string(),
        (
            200,
            skills_body(&[skill_json("next-bundle-optimizer", 3700)]),
        ),
    );
    let (base, requests) = spawn_search_server(routes);
    let env = cli_env(&base);
    let project = tempfile::tempdir().unwrap();
    let result = run_cli(
        &["find", "next", "bundle", "analyzer"],
        Some(project.path()),
        Some(&env),
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result
            .stdout
            .contains("No skills matched every term in \"next bundle analyzer\". Partial matches:"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("owner/repo@next-bundle-optimizer"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result
            .stdout
            .contains(&format!("{base}/owner/repo/next-bundle-optimizer")),
        "stdout={}",
        result.stdout
    );
    // Exact query plus the three dropped-term subqueries.
    assert_eq!(
        recorded_qs(&requests).len(),
        4,
        "qs={:?}",
        recorded_qs(&requests)
    );
    assert_eq!(recorded_qs(&requests)[0], "next bundle analyzer");
}

#[test]
fn cli_uses_normalized_and_sanitized_skills_api_url_for_requests_and_links() {
    let mut routes = HashMap::new();
    routes.insert(
        "react".to_string(),
        (200, skills_body(&[skill_json("react-best-practices", 1)])),
    );
    let (base, requests) = spawn_search_server(routes);
    let dirty_base = format!("\u{1b}[31m{base}/skills///\u{1b}[0m\n");
    let env = cli_env(&dirty_base);
    let project = tempfile::tempdir().unwrap();
    let result = run_cli(
        &["find", "react"],
        Some(project.path()),
        Some(&env),
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(recorded_targets(&requests), ["/skills/api/search?q=react"]);
    assert!(
        result
            .stdout
            .contains(&format!("{base}/skills/owner/repo/react-best-practices")),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stdout.contains("https://skills.sh"),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stdout.contains('\u{1b}'),
        "stdout must not contain ESC"
    );
}

#[test]
fn cli_without_query_and_non_tty_prints_tip_usage_instead_of_interactive_prompt() {
    // Adjacent branch to the upstream Ctrl+P/Ctrl+N interactive test: with piped
    // stdin the prompt never starts. The TTY keypress navigation itself has
    // no Rust seam in this harness.
    let project = tempfile::tempdir().unwrap();
    let result = run_cli(&["find"], Some(project.path()), None, None, None);
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains("Tip: if running in a coding agent"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result
            .stdout
            .contains("Usage: skills find <query> [--owner <owner>]"),
        "stdout={}",
        result.stdout
    );
}

// ---------- getSearchApiBase ----------

#[test]
fn search_api_base_defaults_when_unset_blank_or_only_slashes() {
    let _env = EnvOverride::new(&[("SKILLS_API_URL", String::new())]);
    assert_eq!(get_search_api_base(), "https://skills.sh");
    std::env::set_var("SKILLS_API_URL", "   ");
    assert_eq!(get_search_api_base(), "https://skills.sh");
    std::env::set_var("SKILLS_API_URL", "///");
    assert_eq!(get_search_api_base(), "https://skills.sh");
}

#[test]
fn search_api_base_strips_trailing_slashes_and_terminal_escapes() {
    let _env = EnvOverride::new(&[(
        "SKILLS_API_URL",
        "https://hub.internal.example///".to_string(),
    )]);
    assert_eq!(get_search_api_base(), "https://hub.internal.example");

    std::env::set_var(
        "SKILLS_API_URL",
        "\u{1b}]8;;https://evil.example\u{7}https://hub.internal.example/sub/\u{1b}]8;;\u{7}",
    );
    assert_eq!(get_search_api_base(), "https://hub.internal.example/sub");

    std::env::set_var(
        "SKILLS_API_URL",
        "\u{1b}[31mhttps://hub.internal.example/skills///\u{1b}[0m\n",
    );
    assert_eq!(get_search_api_base(), "https://hub.internal.example/skills");
}
