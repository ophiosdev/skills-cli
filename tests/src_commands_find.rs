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
mod common;
use common::*;
use serde_json::{json, Value};
use skills::commands::find::{parse_find_options, search_skills_api};
use skills::sources::search::{get_search_api_base, normalize_search_owner, search_ranked_skills};
use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

// ---------- helpers ----------

fn parse(args: &[&str]) -> skills::commands::find::ParseFindOptionsResult {
    parse_find_options(&args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>()).unwrap()
}

fn messages(r: &skills::commands::find::ParseFindOptionsResult) -> Vec<&str> {
    r.errors.iter().map(|e| e.message.as_str()).collect()
}

fn skill_json(name: &str, installs: u64) -> Value {
    json!({
        "id": format!("owner/repo/{name}"),
        "name": name,
        "source": "owner/repo",
        "installs": installs,
    })
}

/// Recording /api/search server. `routes` maps decoded `q` -> (status, body).
/// Unmapped queries return 200 with no skills (upstream stubSearch default).
fn spawn_search_server(
    routes: HashMap<String, (u16, String)>,
) -> (String, Arc<Mutex<Vec<String>>>) {
    capture_server_paths(move |req| {
        let q = query_params(&req.path)
            .get("q")
            .cloned()
            .unwrap_or_default();
        let (status, body) = routes
            .get(&q)
            .cloned()
            .unwrap_or_else(|| (200, skills_body(&[])));
        Resp::text(status, &body).with_header("content-type", "application/json")
    })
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
fn failed_searches_are_reported_without_fallback_requests() {
    for (label, status, body, detail) in [
        ("HTTP 503", 503, "", "HTTP 503"),
        (
            "invalid JSON",
            200,
            "<html>blocked</html>",
            "Invalid search response",
        ),
    ] {
        let mut routes = HashMap::new();
        routes.insert("react native".to_string(), (status, body.to_string()));
        let (base, requests) = spawn_search_server(routes);
        let result = run_cli(
            &["find", "react native"],
            None,
            Some(&cli_env(&base)),
            None,
            None,
        );
        assert_eq!(result.exit_code, 1, "{label}");
        assert!(!result.stdout.contains("No skills"), "{label}");
        assert!(result.stderr.contains("SKILLS_SEARCH_FAILED"), "{label}");
        assert!(result.stderr.contains(detail), "{label}: {}", result.stderr);
        assert!(!result.stderr.contains("blocked"), "{label}");
        assert_eq!(recorded_qs(&requests), ["react native"], "{label}");
    }
    // Nothing listens here, so the connection itself fails.
    let env = cli_env("http://127.0.0.1:1");
    let result = run_cli(&["find", "react"], None, Some(&env), None, None);
    assert_eq!(result.exit_code, 1);
    assert!(
        result.stderr.contains("Search request failed"),
        "{}",
        result.stderr
    );
}

#[test]
fn exact_results_survive_failed_partial_searches() {
    let mut routes = HashMap::new();
    routes.insert(
        "react native".to_string(),
        (200, skills_body(&[skill_json("react-native", 1)])),
    );
    for term in ["react", "native"] {
        routes.insert(term.to_string(), (503, String::new()));
    }
    let (base, _requests) = spawn_search_server(routes);
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);
    let result = search_ranked_skills("react native").unwrap();
    assert_eq!(result.exact_count, 1);
    assert_eq!(names(&result.skills), ["react-native"]);
}

#[test]
fn prints_reusable_add_arguments_for_repository_and_well_known_results() {
    let url = "https://registry.example/catalog";
    let results = [
        skill_json("demo", 4),
        serde_json::json!({ "id": "test", "source": url, "name": "test", "installs": 2 }),
        serde_json::json!({
            "id": "vercel.com/deploy-to-vercel",
            "source": "vercel.com",
            "name": "deploy-to-vercel",
            "installs": 1,
        }),
        serde_json::json!({
            "id": "review",
            "source": format!("{url}#overview"),
            "name": "Review %20",
            "installs": 1,
        }),
    ];
    let mut routes = HashMap::new();
    routes.insert("test".to_string(), (200, skills_body(&results)));
    let (base, _requests) = spawn_search_server(routes);
    let result = run_cli(&["find", "test"], None, Some(&cli_env(&base)), None, None);
    assert_ok(&result);
    let args: Vec<&str> = result
        .stdout
        .lines()
        .filter(|line| line.ends_with(" install") || line.ends_with(" installs"))
        .filter_map(|line| line.split(' ').next())
        .collect();
    assert_eq!(
        args,
        [
            "owner/repo@demo",
            "https://registry.example/catalog#@test",
            "https://vercel.com#@deploy-to-vercel",
            "https://registry.example/catalog#@Review%20%2520",
        ]
    );
    let filters: Vec<Option<String>> = args
        .iter()
        .map(|arg| {
            skills::sources::parser::parse_add_source(arg)
                .unwrap()
                .skill_filter
        })
        .collect();
    let expected = ["demo", "test", "deploy-to-vercel", "Review %20"];
    assert_eq!(filters, expected.map(|name| Some(name.to_string())));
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
    assert_stdout_contains(&result, "owner/repo@next-bundle-optimizer");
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
    assert_stdout_not_contains(&result, "https://skills.sh");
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
    assert!(!has_logo(&result.stdout), "{}", result.stdout);
    assert_stdout_contains(&result, "Tip: if running in a coding agent");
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

/// Reads from a pty until `needle` appears or the output ends.
#[cfg(unix)]
fn read_until(stdout: &mut impl std::io::Read, needle: &str, output: &mut Vec<u8>) {
    let mut buf = [0u8; 4096];
    while !String::from_utf8_lossy(output).contains(needle) {
        match stdout.read(&mut buf) {
            Ok(n) if n > 0 => output.extend_from_slice(&buf[..n]),
            _ => break,
        }
    }
}

/// Types `keys` with `gap` between them once the prompt is ready, and returns
/// all output. Keys typed before the first frame would be discarded.
#[cfg(unix)]
fn type_into_prompt(mut child: std::process::Child, keys: &[&str], gap: u64) -> String {
    use std::io::{Read, Write};
    let gap = std::time::Duration::from_millis(gap);
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut output = Vec::new();
    if !keys.is_empty() {
        read_until(&mut stdout, "esc cancel", &mut output);
        std::thread::sleep(std::time::Duration::from_millis(300));
    }
    let keys: Vec<Vec<u8>> = keys.iter().map(|key| key.as_bytes().to_vec()).collect();
    let writer = std::thread::spawn(move || {
        for key in keys {
            let _ = stdin.write_all(&key);
            let _ = stdin.flush();
            std::thread::sleep(gap);
        }
        stdin
    });
    let _ = stdout.read_to_end(&mut output);
    let _ = writer.join();
    let _ = child.wait();
    String::from_utf8_lossy(&output).into_owned()
}

#[cfg(unix)]
#[test]
fn interactive_prompt_accepts_unicode_backspaces_code_points_and_escape_cancels() {
    // The prompt needs a TTY stdin; drive it through a pty allocated by
    // `script(1)` when available.
    let script_ok = std::process::Command::new("script")
        .args(["-qec", "true", "/dev/null"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !script_ok {
        return;
    }
    let mut routes: HashMap<String, (u16, String)> = HashMap::new();
    routes.insert(
        "𠮷中".to_string(),
        (
            200,
            skills_body(&[skill_json("one", 10), skill_json("two", 20)]),
        ),
    );
    routes.insert(
        "café".to_string(),
        (200, skills_body(&[skill_json("one", 10)])),
    );
    let (base, requests) = spawn_search_server(routes);
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();

    let bin = cli_bin();
    let cmdline = format!("'{}' find", bin.display());
    let child = std::process::Command::new("script")
        .args(["-qec", &cmdline, "/dev/null"])
        .current_dir(project.path())
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home.path())
        .env("TERM", "xterm")
        .env("SKILLS_API_URL", &base)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn script");
    let keys = ["𠮷", "中", "\u{7f}", "\u{7f}", "café", "\u{1b}\u{3}"];
    let stdout = type_into_prompt(child, &keys, 120);
    assert!(stdout.contains("Search skills:"), "{stdout}");
    assert!(stdout.contains("𠮷中"), "{stdout}");
    assert!(stdout.contains("café"), "{stdout}");
    assert!(stdout.contains("Search cancelled"), "{stdout}");
    let targets = recorded_targets(&requests);
    let queries: Vec<&str> = targets
        .iter()
        .filter_map(|t| t.split("q=").nth(1))
        .collect();
    // Recorded targets are percent-encoded URLs.
    assert!(
        queries.iter().any(|q| q.contains("%F0%A0%AE%B7%E4%B8%AD")),
        "{queries:?}"
    );
    assert!(
        queries
            .last()
            .map(|q| q.contains("caf%C3%A9"))
            .unwrap_or(false),
        "{queries:?}"
    );
}

/// Runs the interactive prompt in a pty. The first response is slow, so the
/// `Enter` sent with the last character is typed while that search runs.
#[cfg(unix)]
#[test]
fn interactive_prompt_ignores_enter_typed_during_a_search() {
    use std::io::Write;
    use std::time::Duration;
    let script_ok = std::process::Command::new("script")
        .args(["-qec", "true", "/dev/null"])
        .stdout(std::process::Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !script_ok {
        return;
    }
    let mut routes = HashMap::new();
    routes.insert(
        "re".to_string(),
        (200, skills_body(&[skill_json("unseen-result", 10)])),
    );
    let (base, _requests) = spawn_search_server(routes);
    let project = tempfile::tempdir().unwrap();
    let home = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new("script")
        .args([
            "-qec",
            &format!("'{}' find", cli_bin().display()),
            "/dev/null",
        ])
        .current_dir(project.path())
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home.path())
        .env("TERM", "xterm")
        .env("SKILLS_API_URL", &base)
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .spawn()
        .expect("spawn script");
    let mut stdin = child.stdin.take().unwrap();
    let mut stdout = child.stdout.take().unwrap();
    let mut output = Vec::new();
    read_until(&mut stdout, "esc cancel", &mut output);
    // Stale terminal events are discarded before the first frame.
    std::thread::sleep(Duration::from_millis(300));
    stdin.write_all(b"re\r").unwrap();
    stdin.flush().unwrap();
    read_until(&mut stdout, "unseen-result", &mut output);
    std::thread::sleep(Duration::from_millis(300));
    stdin.write_all(b"\x03").unwrap();
    stdin.flush().unwrap();
    read_until(&mut stdout, "Search cancelled", &mut output);
    let _ = child.kill();
    let _ = child.wait();
    let output = String::from_utf8_lossy(&output);
    assert!(output.contains("Search cancelled"), "{output}");
    assert!(!output.contains("Installing"), "{output}");
}

/// Runs `find` in a 40-column pty and returns its output once `keys` are typed.
#[cfg(unix)]
fn find_in_narrow_pty(args: &str, base: &str, keys: &[&str]) -> Option<String> {
    use std::process::{Command, Stdio};
    let script_ok = Command::new("script")
        .args(["-qec", "true", "/dev/null"])
        .stdout(Stdio::null())
        .status()
        .is_ok_and(|status| status.success());
    if !script_ok {
        return None;
    }
    let home = tempfile::tempdir().unwrap();
    let child = Command::new("script")
        .args([
            "-qec",
            &format!("stty cols 40; '{}' find {args}", cli_bin().display()),
            "/dev/null",
        ])
        .current_dir(home.path())
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home.path())
        .env("TERM", "xterm")
        .env("SKILLS_API_URL", base)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("spawn script");
    Some(type_into_prompt(child, keys, 600))
}

#[cfg(unix)]
#[test]
fn shows_the_logo_only_above_the_interactive_picker_and_clears_wrapped_results() {
    let hit = skill_json("a-skill-name-that-wraps-in-a-narrow-terminal", 10);
    let routes = HashMap::from([
        (
            "de".to_string(),
            (200, skills_body(std::slice::from_ref(&hit))),
        ),
        ("demo".to_string(), (200, skills_body(&[hit]))),
    ]);
    let (base, _requests) = spawn_search_server(routes);
    let Some(query) = find_in_narrow_pty("demo", &base, &[]) else {
        return;
    };
    assert!(query.contains("Install with"), "{query}");
    assert!(!has_logo(&query), "{query}");

    let picker = find_in_narrow_pty("", &base, &["de", "\u{1b}[B", "\u{3}"]).unwrap();
    assert!(has_logo(&picker), "{picker}");
    assert!(picker.contains("Search cancelled"), "{picker}");
    // Prompt, blank, result, blank, hint: the result wraps, so redrawing after
    // the arrow key must move up more than those five lines.
    let last_frame = picker.rfind("Search skills:").unwrap();
    let redraw = picker[..last_frame].rfind("\u{1b}[J").unwrap();
    let up = picker[..redraw].rfind("\u{1b}[").unwrap();
    let rows: usize = picker[up + 2..redraw]
        .trim_end_matches('A')
        .parse()
        .unwrap_or_else(|_| panic!("{picker:?}"));
    assert!(rows > 5, "moved up {rows} rows: {picker:?}");
}
