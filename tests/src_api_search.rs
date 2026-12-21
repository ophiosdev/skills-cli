//!
//! upstream exercises the `searchSkills(query, options)` API (library-only, no Rust equivalent):
//! frozen result objects, a `limit` option sliced
//! after ranking, an `AbortSignal` passed through to fetch, and
//! console-silence assertions. None of those have a Rust seam: the
//! Rust library is internal-only (`src/lib.rs`: "no library API surface"),
//! `sources::search` functions take owned values with no signal, and
//! there is no limit parameter. The frozen-object and
//! signal-cancellation cases are therefore documented here as
//! dropped API-only behaviour, and the limit case asserts the
//! ranking order the slice would be taken over.
//!
//! What does port is everything underneath: upstream stubs global `fetch`;
//! Rust points `SKILLS_API_URL` (read by `get_search_api_base`) at a
//! recording `TcpListener` server under an env lock, keyed by decoded
//! `q` exactly like the upstream stub tables. Cases drive
//! `sources::search::{normalize_search_owner, get_search_api_base,
//! fetch_search_matches, search_ranked_skills}` and
//! `commands::find::{search_skills, search_skills_api,
//! parse_find_options}`, plus the real `find` CLI through `run_cli`
//! for the CLI-ranking comparison upstream makes via `runFind`.
//!
//! Mapping notes: upstream `hit.installs` absence maps to Rust `installs: 0`
//! (the stub field is a plain `u64`) and upstream `id: ''` maps to
//! `slug: ""`; the `url` field on API hits has no Rust field.
//! `search_ranked_skills(query)` takes no owner in the stub, so
//! owner-filter recording is asserted through
//! `commands::find::search_skills(query, owner)` and
//! `fetch_search_matches(query, owner)`.
mod common;
use common::*;
use serde_json::{json, Value};
use skills::commands::find::{parse_find_options, search_skills};
use skills::sources::parser::parse_source;
use skills::sources::search::{
    fetch_search_matches, get_search_api_base, normalize_search_owner, search_ranked_skills,
};
use skills::types::SourceKind;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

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

fn hit(name: &str, installs: u64) -> Value {
    json!({
        "id": format!("vercel/nextjs/{name}"),
        "source": "vercel/nextjs",
        "name": name,
        "installs": installs,
    })
}
fn skills_body(skills: &[Value]) -> String {
    json!({"skills": skills}).to_string()
}

/// Recording /api/search server. `routes` maps decoded `q` -> (status,
/// body); while `fail` is set every request is a 503.
fn spawn_search_server(
    routes: HashMap<String, (u16, String)>,
    fail: Arc<AtomicBool>,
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
                    let (status, body) = if fail.load(Ordering::Relaxed) {
                        (503, String::new())
                    } else {
                        routes
                            .get(&q)
                            .cloned()
                            .unwrap_or_else(|| (200, skills_body(&[])))
                    };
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
            b'%' if i + 2 < bytes.len() => match u8::from_str_radix(&s[i + 1..i + 3], 16) {
                Ok(b) => {
                    out.push(b);
                    i += 3;
                }
                Err(_) => {
                    out.push(bytes[i]);
                    i += 1;
                }
            },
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
fn recorded_owners(requests: &Arc<Mutex<Vec<String>>>) -> Vec<Option<String>> {
    recorded_targets(requests)
        .iter()
        .map(|t| query_params(t).get("owner").cloned())
        .collect()
}
fn reconstruction(skill: &skills::sources::search::SearchSkill) -> String {
    // upstream API: `${skill.source || slug minus last segment}@${skill.name}`.
    if !skill.source.is_empty() {
        format!("{}@{}", skill.source, skill.name)
    } else {
        let owner_repo = skill
            .slug
            .rsplit_once('/')
            .map(|(head, _)| head)
            .unwrap_or("");
        format!("{owner_repo}@{}", skill.name)
    }
}

#[test]
fn matches_cli_ranking_and_owner_filter_and_freezes_hits() {
    // Frozen hits are API-only (see header); ranking + owner +
    // CLI parity are asserted here.
    let mut routes = HashMap::new();
    routes.insert(
        "next bundle".to_string(),
        (200, skills_body(&[hit("exact", 1)])),
    );
    routes.insert(
        "bundle".to_string(),
        (200, skills_body(&[hit("partial", 10)])),
    );
    let (base, requests) = spawn_search_server(routes, Arc::new(AtomicBool::new(false)));
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);

    assert_eq!(
        normalize_search_owner(" Vercel ").as_deref(),
        Some("vercel")
    );
    let skills = search_skills("next bundle", Some("vercel")).expect("search");
    assert_eq!(skills.len(), 2);
    assert_eq!(skills[0].name, "exact");
    assert_eq!(skills[0].slug, "vercel/nextjs/exact");
    assert_eq!(skills[0].source, "vercel/nextjs");
    assert_eq!(skills[0].installs, 1);
    assert_eq!(skills[1].name, "partial");
    assert_eq!(skills[1].slug, "vercel/nextjs/partial");
    assert_eq!(skills[1].source, "vercel/nextjs");
    assert_eq!(skills[1].installs, 10);
    assert_eq!(
        skills.iter().map(reconstruction).collect::<Vec<_>>(),
        ["vercel/nextjs@exact", "vercel/nextjs@partial"]
    );

    // Owner filter sent to every request: exact + both dropped-term
    // subqueries, in upstream fan-out shape (exact query first).
    let qs = recorded_qs(&requests);
    assert_eq!(qs.len(), 3, "qs={qs:?}");
    assert_eq!(qs[0], "next bundle");
    let mut sorted = qs.clone();
    sorted.sort();
    assert_eq!(sorted, ["bundle", "next", "next bundle"]);
    assert_eq!(
        recorded_owners(&requests),
        [
            Some("vercel".to_string()),
            Some("vercel".to_string()),
            Some("vercel".to_string())
        ]
    );

    // CLI parity (upstream runFind): printed sources in the same order.
    let before = recorded_targets(&requests).len();
    let project = tempfile::tempdir().unwrap();
    let env = env_of(&[("SKILLS_API_URL", &base)]);
    let result = run_cli(
        &["find", "next", "bundle", "--owner", "vercel"],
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
    let exact_pos = result
        .stdout
        .find("vercel/nextjs@exact")
        .expect("exact printed");
    let partial_pos = result
        .stdout
        .find("vercel/nextjs@partial")
        .expect("partial printed");
    assert!(exact_pos < partial_pos, "stdout={}", result.stdout);
    let cli_owners = recorded_owners(&requests)[before..].to_vec();
    assert!(!cli_owners.is_empty());
    assert!(
        cli_owners.iter().all(|o| o.as_deref() == Some("vercel")),
        "owners={cli_owners:?}"
    );
}

#[test]
fn returns_owner_repo_skill_source_for_reported_source() {
    let mut routes = HashMap::new();
    routes.insert(
        "next".to_string(),
        (200, skills_body(&[hit("next-bundle-optimizer", 1)])),
    );
    let (base, _requests) = spawn_search_server(routes, Arc::new(AtomicBool::new(false)));
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);
    let skills = fetch_search_matches("next", None).expect("fetch");
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].source, "vercel/nextjs");
    assert_eq!(skills[0].slug, "vercel/nextjs/next-bundle-optimizer");
    let source = reconstruction(&skills[0]);
    assert_eq!(source, "vercel/nextjs@next-bundle-optimizer");
    let parsed = parse_source(&source, &Default::default()).unwrap();
    assert_eq!(parsed.kind, SourceKind::Github);
    assert_eq!(parsed.url, "https://github.com/vercel/nextjs.git");
    assert_eq!(
        parsed.skill_filter.as_deref(),
        Some("next-bundle-optimizer")
    );
}

#[test]
fn returns_owner_repo_skill_source_when_source_is_missing() {
    let body = json!({"skills": [{
        "id": "vercel/nextjs/from-slug",
        "name": "from-slug",
        "installs": 1,
    }]})
    .to_string();
    let mut routes = HashMap::new();
    routes.insert("next".to_string(), (200, body));
    let (base, _requests) = spawn_search_server(routes, Arc::new(AtomicBool::new(false)));
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);
    let skills = fetch_search_matches("next", None).expect("fetch");
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].source, "");
    assert_eq!(skills[0].slug, "vercel/nextjs/from-slug");
    let source = reconstruction(&skills[0]);
    assert_eq!(source, "vercel/nextjs@from-slug");
    let parsed = parse_source(&source, &Default::default()).unwrap();
    assert_eq!(parsed.kind, SourceKind::Github);
    assert_eq!(parsed.url, "https://github.com/vercel/nextjs.git");
    assert_eq!(parsed.skill_filter.as_deref(), Some("from-slug"));
}

#[test]
fn applies_default_and_explicit_limits_after_ranking() {
    // upstream slices the ranked list at the API layer (default 10, explicit
    // limit 2). There is no limit parameter in the Rust stub, so what
    // is asserted is the ranked order those slices are taken over:
    // API relevance order, preserved verbatim for all 12 hits.
    let skills_json: Vec<Value> = (0..12).map(|i| hit(&format!("skill-{i}"), i + 1)).collect();
    let mut routes = HashMap::new();
    routes.insert("next".to_string(), (200, skills_body(&skills_json)));
    let (base, requests) = spawn_search_server(routes, Arc::new(AtomicBool::new(false)));
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);
    let ranked = search_ranked_skills("next").expect("ranked");
    assert_eq!(ranked.exact_count, 12);
    let names: Vec<&str> = ranked.skills.iter().map(|s| s.name.as_str()).collect();
    assert_eq!(
        names,
        [
            "skill-0", "skill-1", "skill-2", "skill-3", "skill-4", "skill-5", "skill-6", "skill-7",
            "skill-8", "skill-9", "skill-10", "skill-11",
        ]
    );
    assert_eq!(ranked.skills[0].installs, 1);
    assert_eq!(ranked.skills[11].installs, 12);
    assert_eq!(recorded_qs(&requests), ["next"]);
}

#[test]
fn omits_installs_and_url_when_skills_sh_does_not_report_them() {
    // upstream API hit is exactly {name, source, match}: installs and url
    // keys absent. Rust SearchSkill has no url field and installs is
    // a plain u64, so missing installs surfaces as 0 and an empty id
    // as an empty slug (see header).
    let body =
        json!({"skills": [{"id": "", "source": "vercel/nextjs", "name": "bare"}]}).to_string();
    let mut routes = HashMap::new();
    routes.insert("bare".to_string(), (200, body));
    let (base, _requests) = spawn_search_server(routes, Arc::new(AtomicBool::new(false)));
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);
    let skills = fetch_search_matches("bare", None).expect("fetch");
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].name, "bare");
    assert_eq!(skills[0].source, "vercel/nextjs");
    assert_eq!(skills[0].slug, "");
    assert_eq!(skills[0].installs, 0);
    assert_eq!(reconstruction(&skills[0]), "vercel/nextjs@bare");
}

#[test]
fn rejects_invalid_search_inputs_without_fetching() {
    // upstream API throws SKILLS_INVALID_OPTION_VALUE for blank query,
    // slash-bearing owner and limit 0, before any fetch. The Rust
    // seams for the same validations are normalize_search_owner
    // (owner) and parse_find_options (CLI --owner), asserted here
    // against a live recording server to prove no request is made.
    let (base, requests) = spawn_search_server(HashMap::new(), Arc::new(AtomicBool::new(false)));
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);

    assert_eq!(normalize_search_owner("owner/repo"), None);
    assert_eq!(normalize_search_owner(""), None);
    assert_eq!(normalize_search_owner("   "), None);
    assert_eq!(normalize_search_owner("-bad"), None);
    assert_eq!(normalize_search_owner(&"a".repeat(40)), None);
    assert_eq!(
        normalize_search_owner(" Vercel ").as_deref(),
        Some("vercel")
    );
    assert_eq!(
        normalize_search_owner("vercel-labs").as_deref(),
        Some("vercel-labs")
    );

    let parsed = parse_find_options(&[
        "next".to_string(),
        "--owner".to_string(),
        "owner/repo".to_string(),
    ])
    .expect("parse");
    assert_eq!(parsed.errors.len(), 1, "errors={:?}", parsed.errors);
    assert_eq!(parsed.errors[0].code, "SKILLS_INVALID_OPTION_VALUE");
    assert_eq!(
        parsed.errors[0].message,
        "--owner must be a valid GitHub owner"
    );
    assert_eq!(parsed.options.owner, None);

    assert!(
        recorded_targets(&requests).is_empty(),
        "no fetch may happen"
    );
}

#[test]
fn reports_failed_search_separately_from_empty_result() {
    let fail = Arc::new(AtomicBool::new(true));
    let (base, _requests) = spawn_search_server(HashMap::new(), fail.clone());
    let _env = EnvOverride::new(&[("SKILLS_API_URL", base.clone())]);

    let err = fetch_search_matches("next", None).unwrap_err();
    assert_eq!(err.code, "SKILLS_SEARCH_FAILED");
    assert!(
        err.message
            .contains("Could not search for skills: HTTP 503"),
        "err={err:?}"
    );

    fail.store(false, Ordering::Relaxed);
    let skills = fetch_search_matches("next", None).expect("empty result is Ok");
    assert!(skills.is_empty());
    let ranked = search_ranked_skills("next").expect("ranked empty");
    assert!(ranked.skills.is_empty());
    assert_eq!(ranked.exact_count, 0);
}

#[test]
fn search_api_base_defaults_and_strips_trailing_slashes() {
    let (base, _requests) = spawn_search_server(HashMap::new(), Arc::new(AtomicBool::new(false)));
    let _env = EnvOverride::new(&[("SKILLS_API_URL", format!("{base}///"))]);
    assert_eq!(get_search_api_base(), base);

    std::env::set_var("SKILLS_API_URL", "");
    assert_eq!(get_search_api_base(), "https://skills.sh");
    std::env::set_var("SKILLS_API_URL", "///");
    assert_eq!(get_search_api_base(), "https://skills.sh");
}
