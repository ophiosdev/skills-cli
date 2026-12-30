//!
//! upstream stubs global `fetch`. Rust has no fetch seam in `src`, so HTTP cases
//! run against a real `TcpListener` server below that records every
//! request path and `X-Skills-Update-Check` header.
//!
//! Adaptation gap: upstream `WellKnownCheckResult` is a discriminated union
//! (`error` / `current { newSkills }` / `changed { changedSkills,
//! removedSkills, newSkills }`), but the Rust stub struct has only
//! `outdated: Vec<String>`. This port therefore maps:
//! - `changedSkills` -> `outdated`
//! - `status: 'error'` -> `Err(Diagnostic)`
//! - `current` -> `Ok` with empty `outdated`
//!   `removedSkills` / `newSkills` have no field to assert on at this API
//!   level; the removed/new upstream cases assert `outdated` excludes them here,
//!   and the CLI cases below assert the printed deleted/new-skill lines.
//!   Closing this gap needs a stub change to `WellKnownCheckResult`.
mod common;
use common::*;
use skills::commands::update::update::{check_well_known_for_updates, WellKnownUpdateItem};
use skills::sources::wellknown::{
    compute_well_known_skill_digest, set_well_known_max_index_bytes, WellKnownFileContent,
    WellKnownSkill, WellKnownSkillEntry,
};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::fs;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::sync::{Arc, Mutex, MutexGuard};

const DIGEST_A: &str = concat!(
    "sha256:", "aaaaaaaa", "aaaaaaaa", "aaaaaaaa", "aaaaaaaa", "aaaaaaaa", "aaaaaaaa", "aaaaaaaa",
    "aaaaaaaa"
);
const DIGEST_B: &str = concat!(
    "sha256:", "bbbbbbbb", "bbbbbbbb", "bbbbbbbb", "bbbbbbbb", "bbbbbbbb", "bbbbbbbb", "bbbbbbbb",
    "bbbbbbbb"
);
const DIGEST_STALE: &str = concat!(
    "sha256:", "00000000", "00000000", "00000000", "00000000", "00000000", "00000000", "00000000",
    "00000000"
);
// Digest of the v1 alpha-skill fixture below (`SKILL.md` file, sha256 over
// `path \0 content \0`), verified against the upstream algorithm in wellknown.
const ALPHA_DIGEST: &str =
    "sha256:69412e63aa2a8834390df38e2972ef3419e04096ec093dd63cb0a3de84ce26f6";
const BETA_DIGEST: &str = "sha256:fd39475a9a04893364be14ca9ffa4869b55916c8d15efa241ded0c96ae491206";

fn skill_md(name: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: {name} description\n---\n{body}\n")
}

fn v1_contents() -> HashMap<String, String> {
    HashMap::from([
        (
            "alpha-skill".to_string(),
            skill_md("alpha-skill", "# Alpha v1"),
        ),
        (
            "beta-skill".to_string(),
            skill_md("beta-skill", "# Beta v1"),
        ),
    ])
}

fn v1_index(names: &[&str]) -> String {
    v1_index_files(
        &names
            .iter()
            .map(|name| (*name, vec!["SKILL.md"]))
            .collect::<Vec<_>>(),
    )
}

fn v1_index_files(entries: &[(&str, Vec<&str>)]) -> String {
    serde_json::json!({
        "skills": entries
            .iter()
            .map(|(name, files)| serde_json::json!({
                "name": name,
                "description": format!("{name} description"),
                "files": files,
            }))
            .collect::<Vec<_>>(),
    })
    .to_string()
}

fn v2_index(base: &str, entries: &[(&str, &str)]) -> String {
    let artifacts: Vec<(&str, &str, String)> = entries
        .iter()
        .map(|(name, digest)| {
            (
                *name,
                *digest,
                format!("{base}/.well-known/skills/{name}/SKILL.md"),
            )
        })
        .collect();
    v2_index_artifacts(&artifacts)
}

fn v2_index_artifacts(entries: &[(&str, &str, String)]) -> String {
    serde_json::json!({
        "$schema": "https://schemas.agentskills.io/discovery/0.2.0/schema.json",
        "skills": entries
            .iter()
            .map(|(name, digest, url)| serde_json::json!({
                "name": name,
                "type": "skill-md",
                "description": format!("{name} description"),
                "url": url,
                "digest": digest,
            }))
            .collect::<Vec<_>>(),
    })
    .to_string()
}

fn item(name: &str, digest: &str) -> WellKnownUpdateItem {
    WellKnownUpdateItem {
        name: name.into(),
        digest: digest.into(),
        ..Default::default()
    }
}

// --- HTTP test server ---------------------------------------------------

use common::{RecordedRequest, Resp, TestServer};

#[derive(Default)]
struct WkConfig {
    agent_index: Option<String>,
    skills_index: Option<String>,
    contents: HashMap<String, String>,
    exact: HashMap<String, String>,
    content_length_override: Option<u64>,
}

fn skill_name_from_path(path: &str) -> Option<&str> {
    let segments: Vec<&str> = path.split('/').collect();
    if segments.last() != Some(&"SKILL.md") {
        return None;
    }
    for i in 0..segments.len().saturating_sub(2) {
        if segments[i] == ".well-known"
            && (segments[i + 1] == "skills" || segments[i + 1] == "agent-skills")
            && !segments[i + 2].is_empty()
        {
            return Some(segments[i + 2]);
        }
    }
    None
}

fn wk_server<F>(make_config: F) -> TestServer
where
    F: FnOnce(&str) -> WkConfig,
{
    let config: Arc<Mutex<Option<WkConfig>>> = Arc::new(Mutex::new(None));
    let thread_config = config.clone();
    let server = TestServer::start(move |req| {
        let path = &req.path;
        let is_agent_index = path.ends_with("/.well-known/agent-skills/index.json");
        let is_skills_index = path.ends_with("/.well-known/skills/index.json");
        let guard = thread_config.lock().unwrap_or_else(|e| e.into_inner());
        let Some(config) = guard.as_ref() else {
            return Resp::text(404, "");
        };
        let (status, body, override_len) = if let Some(body) = config.exact.get(path) {
            (200, body.clone(), None)
        } else if config.content_length_override.is_some() && (is_agent_index || is_skills_index) {
            (200, "{}".to_string(), config.content_length_override)
        } else if is_agent_index {
            match &config.agent_index {
                Some(body) => (200, body.clone(), None),
                None => (404, String::new(), None),
            }
        } else if is_skills_index {
            match &config.skills_index {
                Some(body) => (200, body.clone(), None),
                None => (404, String::new(), None),
            }
        } else if let Some(name) = skill_name_from_path(path) {
            match config.contents.get(name) {
                Some(body) => (200, body.clone(), None),
                None => (404, String::new(), None),
            }
        } else {
            (404, String::new(), None)
        };
        let ctype = if is_agent_index || is_skills_index {
            "application/json"
        } else {
            "text/plain"
        };
        Resp::text(status, &body)
            .with_header("content-type", ctype)
            .with_content_length(override_len.map(|n| n as usize))
    });
    *config.lock().unwrap_or_else(|e| e.into_inner()) = Some(make_config(&server.base));
    server
}

fn check_ok(
    server: &TestServer,
    items: &[WellKnownUpdateItem],
) -> skills::commands::update::update::WellKnownCheckResult {
    check_well_known_for_updates(&format!("{}/p/testpack", server.base), items).unwrap()
}

fn outdated(result: &skills::commands::update::update::WellKnownCheckResult) -> Vec<String> {
    result
        .changed_skills
        .iter()
        .filter(|changed| !changed.missing)
        .map(|changed| changed.item.name.clone())
        .collect()
}

fn assert_update_check_sent(server: &TestServer) {
    let index = index_requests(server);
    assert!(!index.is_empty(), "{:?}", server.paths());
    for request in &index {
        assert_eq!(
            request.update_check.as_deref(),
            Some("1"),
            "{}",
            request.path
        );
    }
}

fn assert_skill_file_paths(server: &TestServer, expected: &[&str]) {
    assert_eq!(
        skill_file_paths(server),
        expected.iter().map(|s| s.to_string()).collect::<Vec<_>>()
    );
}

fn index_requests(server: &TestServer) -> Vec<RecordedRequest> {
    server
        .recorded()
        .into_iter()
        .filter(|r| r.path.ends_with("/index.json"))
        .collect()
}

fn skill_file_paths(server: &TestServer) -> Vec<String> {
    server
        .paths()
        .into_iter()
        .filter(|p| p.ends_with("/SKILL.md"))
        .collect()
}

// --- compute_well_known_skill_digest ------------------------------------

fn wk_skill(files: &[(&str, &str)], digest: Option<&str>) -> WellKnownSkill {
    WellKnownSkill {
        files: files
            .iter()
            .map(|(path, content)| {
                (
                    path.to_string(),
                    WellKnownFileContent {
                        content: content.to_string(),
                        executable: false,
                    },
                )
            })
            .collect(),
        executables: HashSet::new(),
        index_entry: WellKnownSkillEntry {
            source: None,
            name: "x".into(),
            description: "d".into(),
            url: Some("https://example.com/x".into()),
            digest: digest.map(str::to_string),
            ty: None,
        },
        name: "x".into(),
    }
}

#[test]
fn digest_passes_through_v2_index_digest_when_present() {
    let skill = wk_skill(&[("SKILL.md", "content")], Some("sha256:abc"));
    assert_eq!(compute_well_known_skill_digest(&skill), "sha256:abc");
}

#[test]
fn digest_hashes_v1_files_deterministically() {
    let forward = wk_skill(&[("SKILL.md", "root"), ("notes.md", "notes")], None);
    let reversed = wk_skill(&[("notes.md", "notes"), ("SKILL.md", "root")], None);
    let digest = compute_well_known_skill_digest(&forward);
    assert_eq!(digest, compute_well_known_skill_digest(&reversed));
    assert!(digest.starts_with("sha256:"));
}

#[test]
fn digest_changes_when_file_content_changes() {
    let one = wk_skill(&[("SKILL.md", "v1")], None);
    let two = wk_skill(&[("SKILL.md", "v2")], None);
    assert_ne!(
        compute_well_known_skill_digest(&one),
        compute_well_known_skill_digest(&two)
    );
}

#[test]
fn digest_matches_ts_v1_alpha_fixture() {
    let skill = wk_skill(
        &[("SKILL.md", &skill_md("alpha-skill", "# Alpha v1"))],
        None,
    );
    assert_eq!(compute_well_known_skill_digest(&skill), ALPHA_DIGEST);
}

#[test]
fn digest_matches_ts_v1_beta_fixture() {
    let skill = wk_skill(&[("SKILL.md", &skill_md("beta-skill", "# Beta v1"))], None);
    assert_eq!(compute_well_known_skill_digest(&skill), BETA_DIGEST);
}

// --- check_well_known_for_updates over HTTP ------------------------------

static RUNTIME_MAX_LOCK: Mutex<()> = Mutex::new(());

fn lock_runtime_max() -> MutexGuard<'static, ()> {
    RUNTIME_MAX_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}

struct EnvVarGuard {
    name: &'static str,
    saved: Option<OsString>,
}

impl EnvVarGuard {
    fn set(name: &'static str, value: &str) -> Self {
        let saved = std::env::var_os(name);
        std::env::set_var(name, value);
        Self { name, saved }
    }
}

impl Drop for EnvVarGuard {
    fn drop(&mut self) {
        match &self.saved {
            Some(value) => std::env::set_var(self.name, value),
            None => std::env::remove_var(self.name),
        }
    }
}

#[test]
fn check_returns_error_when_no_index_is_served() {
    let server = wk_server(|_| WkConfig::default());
    assert!(check_well_known_for_updates(
        &format!("{}/p/testpack", server.base),
        &[item("alpha-skill", "sha256:whatever")]
    )
    .is_err());
}

#[test]
fn check_surfaces_oversized_diagnostics_and_ignores_skills_max_index_size_env() {
    let _lock = lock_runtime_max();
    set_well_known_max_index_bytes(None);
    let _env = EnvVarGuard::set("SKILLS_MAX_INDEX_SIZE", "8MiB");
    let server = wk_server(|_| WkConfig {
        content_length_override: Some(2 * 1024 * 1024),
        ..Default::default()
    });
    let error = check_well_known_for_updates(
        &format!("{}/p/testpack", server.base),
        &[item("alpha-skill", "sha256:whatever")],
    )
    .unwrap_err();
    set_well_known_max_index_bytes(None);
    let text = format!("{} {}", error.code, error.message);
    assert!(text.contains("SKILLS_WELLKNOWN_INDEX_TOO_LARGE"), "{text}");
    assert!(text.contains("wellKnown.maxIndexSize"), "{text}");
}

#[test]
fn check_honors_configured_runtime_max_index_size() {
    let _lock = lock_runtime_max();
    set_well_known_max_index_bytes(Some(2 * 1024 * 1024));
    let server = wk_server(|origin| {
        let base = format!("{origin}/p/testpack");
        let body = serde_json::json!({
            "$schema": "https://schemas.agentskills.io/discovery/0.2.0/schema.json",
            "skills": [{
                "name": "alpha-skill",
                "type": "skill-md",
                "description": "alpha-skill description",
                "url": format!("{base}/.well-known/skills/alpha-skill/SKILL.md"),
                "digest": DIGEST_A,
            }],
            "padding": "x".repeat(1024 * 1024),
        })
        .to_string();
        assert!(
            body.len() > 1024 * 1024 && body.len() < 2 * 1024 * 1024,
            "{}",
            body.len()
        );
        WkConfig {
            agent_index: Some(body),
            ..Default::default()
        }
    });
    let result = check_well_known_for_updates(
        &format!("{}/p/testpack", server.base),
        &[item("alpha-skill", DIGEST_A)],
    );
    set_well_known_max_index_bytes(None);
    assert_eq!(outdated(&result.unwrap()), Vec::<String>::new());
}

#[test]
fn check_returns_current_when_v1_content_digests_match() {
    let server = wk_server(|_| WkConfig {
        skills_index: Some(v1_index(&["alpha-skill", "beta-skill"])),
        contents: v1_contents(),
        ..Default::default()
    });
    let result = check_well_known_for_updates(
        &format!("{}/p/testpack", server.base),
        &[
            item("alpha-skill", ALPHA_DIGEST),
            item("beta-skill", BETA_DIGEST),
        ],
    )
    .unwrap();
    assert_eq!(outdated(&result), Vec::<String>::new());
}

#[test]
fn check_classifies_changed_skill_when_v1_content_changes() {
    let mut contents = v1_contents();
    contents.insert(
        "alpha-skill".to_string(),
        skill_md("alpha-skill", "# Alpha v2 CHANGED"),
    );
    let server = wk_server(move |_| WkConfig {
        skills_index: Some(v1_index(&["alpha-skill", "beta-skill"])),
        contents,
        ..Default::default()
    });
    let result = check_well_known_for_updates(
        &format!("{}/p/testpack", server.base),
        &[
            item("alpha-skill", ALPHA_DIGEST),
            item("beta-skill", BETA_DIGEST),
        ],
    )
    .unwrap();
    assert_eq!(outdated(&result), ["alpha-skill"]);
}

#[test]
fn check_classifies_skills_removed_from_index() {
    // upstream: changedSkills [], removedSkills ['beta-skill']. The Rust result
    // has no removed field, so beta-skill is only excluded from outdated;
    // the CLI deleted case below asserts the printed warning.
    let server = wk_server(|_| WkConfig {
        skills_index: Some(v1_index(&["alpha-skill"])),
        contents: v1_contents(),
        ..Default::default()
    });
    let result = check_well_known_for_updates(
        &format!("{}/p/testpack", server.base),
        &[
            item("alpha-skill", ALPHA_DIGEST),
            item("beta-skill", BETA_DIGEST),
        ],
    )
    .unwrap();
    assert_eq!(outdated(&result), Vec::<String>::new());
}

#[test]
fn check_reports_upstream_skills_as_new() {
    // upstream: status 'current', newSkills ['beta-skill']. No newSkills field
    // in the Rust result; an untracked upstream skill is not outdated.
    let server = wk_server(|_| WkConfig {
        skills_index: Some(v1_index(&["alpha-skill", "beta-skill"])),
        contents: v1_contents(),
        ..Default::default()
    });
    let result = check_well_known_for_updates(
        &format!("{}/p/testpack", server.base),
        &[item("alpha-skill", ALPHA_DIGEST)],
    )
    .unwrap();
    assert_eq!(outdated(&result), Vec::<String>::new());
}

#[test]
fn check_reports_new_skills_alongside_changes() {
    let mut contents = v1_contents();
    contents.insert(
        "alpha-skill".to_string(),
        skill_md("alpha-skill", "# Alpha v2 CHANGED"),
    );
    let server = wk_server(move |_| WkConfig {
        skills_index: Some(v1_index(&["alpha-skill", "beta-skill"])),
        contents,
        ..Default::default()
    });
    let result = check_well_known_for_updates(
        &format!("{}/p/testpack", server.base),
        &[item("alpha-skill", ALPHA_DIGEST)],
    )
    .unwrap();
    assert_eq!(outdated(&result), ["alpha-skill"]);
}

#[test]
fn check_compares_v2_digests_without_fetching_skill_files() {
    let server = wk_server(|origin| {
        let base = format!("{origin}/p/testpack");
        WkConfig {
            skills_index: Some(v2_index(
                &base,
                &[("alpha-skill", DIGEST_A), ("beta-skill", DIGEST_B)],
            )),
            contents: v1_contents(),
            ..Default::default()
        }
    });
    let result = check_well_known_for_updates(
        &format!("{}/p/testpack", server.base),
        &[
            item("alpha-skill", DIGEST_A),
            item("beta-skill", DIGEST_STALE),
        ],
    )
    .unwrap();
    assert_eq!(outdated(&result), ["beta-skill"]);
    assert!(
        server.paths().iter().all(|p| !p.ends_with("/SKILL.md")),
        "{:?}",
        server.paths()
    );
}

#[test]
fn check_sends_update_check_header_on_index_fetches() {
    let server = wk_server(|origin| {
        let base = format!("{origin}/p/testpack");
        WkConfig {
            skills_index: Some(v2_index(&base, &[("alpha-skill", DIGEST_A)])),
            ..Default::default()
        }
    });
    check_well_known_for_updates(
        &format!("{}/p/testpack", server.base),
        &[item("alpha-skill", DIGEST_A)],
    )
    .unwrap();
    let index = index_requests(&server)
        .into_iter()
        .filter(|r| r.path.ends_with("/.well-known/skills/index.json"))
        .collect::<Vec<_>>();
    assert!(!index.is_empty(), "{:?}", server.paths());
    for request in &index {
        assert_eq!(
            request.update_check.as_deref(),
            Some("1"),
            "{}",
            request.path
        );
    }
}

#[test]
fn check_treats_entries_with_missing_digests_as_changed() {
    let server = wk_server(|_| WkConfig {
        skills_index: Some(v1_index(&["alpha-skill"])),
        contents: v1_contents(),
        ..Default::default()
    });
    let result = check_well_known_for_updates(
        &format!("{}/p/testpack", server.base),
        &[item("alpha-skill", "")],
    )
    .unwrap();
    assert_eq!(outdated(&result), ["alpha-skill"]);
}

#[test]
fn check_marks_every_v1_index_fetch_and_downloads_only_tracked_skill_files() {
    let server = wk_server(|_| WkConfig {
        skills_index: Some(v1_index(&["alpha-skill", "beta-skill"])),
        contents: v1_contents(),
        ..Default::default()
    });
    check_well_known_for_updates(
        &format!("{}/p/testpack", server.base),
        &[item("alpha-skill", ALPHA_DIGEST)],
    )
    .unwrap();
    assert_update_check_sent(&server);
    assert_skill_file_paths(
        &server,
        &["/p/testpack/.well-known/skills/alpha-skill/SKILL.md"],
    );
}

#[test]
fn check_does_not_report_a_skill_as_changed_when_its_files_cannot_be_downloaded() {
    // The server serves only SKILL.md bodies, so alpha-skill's extra
    // references/README.md file 404s and alpha is incomplete: skipped
    // alongside a matching beta, an error on its own (upstream status cases).
    let server = wk_server(|_| WkConfig {
        skills_index: Some(v1_index_files(&[
            ("alpha-skill", vec!["SKILL.md", "references/README.md"]),
            ("beta-skill", vec!["SKILL.md"]),
        ])),
        contents: v1_contents(),
        ..Default::default()
    });
    let both = [
        item("alpha-skill", DIGEST_STALE),
        item("beta-skill", BETA_DIGEST),
    ];
    let result = check_ok(&server, &both);
    assert_eq!(outdated(&result), Vec::<String>::new());
    assert!(
        check_well_known_for_updates(&format!("{}/p/testpack", server.base), &both[..1]).is_err()
    );
}

// --- CLI check / update with crafted global lock -------------------------

struct CliFixture {
    _root: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    env: HashMap<String, String>,
}

impl CliFixture {
    fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let home = root.path().join("home");
        let project = root.path().join("project");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        let env = env_of(&[
            ("HOME", home.to_str().unwrap()),
            ("USERPROFILE", home.to_str().unwrap()),
        ]);
        Self {
            _root: root,
            home,
            project,
            env,
        }
    }

    fn global_lock_path(&self) -> PathBuf {
        self.home.join(format!(
            ".local{MAIN_SEPARATOR}state{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.skill-lock.json"
        ))
    }

    fn write_global_lock(&self, skills: serde_json::Value) {
        write_file(
            &self.global_lock_path(),
            &serde_json::json!({ "version": 3, "skills": skills }).to_string(),
        );
    }

    fn check(&self, extra: &[&str]) -> CliResult {
        let mut args = vec!["check", "-g"];
        args.extend_from_slice(extra);
        run_cli(&args, Some(&self.project), Some(&self.env), None, None)
    }

    fn update_global(&self) -> CliResult {
        run_cli(
            &["update", "-g", "-y"],
            Some(&self.project),
            Some(&self.env),
            None,
            None,
        )
    }
}

fn output(result: &CliResult) -> String {
    format!("{}{}", result.stdout, result.stderr)
}

fn wk_lock_entry(base: &str, artifact: &str, digest: &str) -> serde_json::Value {
    serde_json::json!({
        "source": "127.0.0.1",
        "sourceType": "well-known",
        "sourceBaseUrl": base,
        "sourceUrl": artifact,
        "skillFolderHash": "",
        "wellKnownDigest": digest,
        "installedAt": "",
        "updatedAt": "",
    })
}

fn wk_lock_entry_named(
    base: &str,
    artifact: &str,
    digest: &str,
    skill_name: &str,
) -> serde_json::Value {
    let mut entry = wk_lock_entry(base, artifact, digest);
    entry["skillName"] = serde_json::Value::String(skill_name.to_string());
    entry
}

// upstream processWellKnownUpdates: changed skills are reported in check mode
// without downloading their artifacts (v2 digests suffice).
#[test]
fn cli_check_reports_changed_skills_without_downloading_them() {
    let server = wk_server(|origin| {
        let base = format!("{origin}/p/testpack");
        WkConfig {
            skills_index: Some(v2_index(&base, &[("alpha-skill", DIGEST_A)])),
            ..Default::default()
        }
    });
    let fx = CliFixture::new();
    let artifact = format!(
        "{}/p/testpack/.well-known/skills/alpha-skill/SKILL.md",
        server.base
    );
    fx.write_global_lock(serde_json::json!({
        "alpha-skill": wk_lock_entry(&format!("{}/p/testpack", server.base), &artifact, DIGEST_STALE),
    }));

    let result = fx.check(&[]);
    let text = output(&result);
    assert_eq!(result.exit_code, 1, "{text}");
    assert!(text.contains("alpha-skill has an update"), "{text}");
    assert!(skill_file_paths(&server).is_empty(), "{:?}", server.paths());
}

// upstream: reports only genuinely new names when checking one locked skill URL.
#[test]
fn cli_check_one_locked_skill_url_reports_only_genuinely_new_names() {
    let server = wk_server(|origin| {
        let base = format!("{origin}/p/testpack");
        WkConfig {
            skills_index: Some(v2_index(
                &base,
                &[
                    ("alpha-skill", DIGEST_A),
                    ("beta-skill", DIGEST_B),
                    ("gamma-skill", DIGEST_A),
                ],
            )),
            ..Default::default()
        }
    });
    let fx = CliFixture::new();
    let alpha_url = format!(
        "{}/p/testpack/.well-known/skills/alpha-skill/SKILL.md",
        server.base
    );
    let beta_url = format!(
        "{}/p/testpack/previous-artifacts/beta-skill/SKILL.md",
        server.base
    );
    fx.write_global_lock(serde_json::json!({
        "alpha-skill": wk_lock_entry(&format!("{}/p/testpack", server.base), &alpha_url, DIGEST_STALE),
        "my-beta": wk_lock_entry_named(
            &format!("{}/p/testpack/", server.base),
            &beta_url,
            DIGEST_B,
            "beta-skill",
        ),
    }));

    let result = fx.check(&["--source", &alpha_url]);
    let text = output(&result);
    assert_eq!(result.exit_code, 1, "{text}");
    assert!(text.contains("alpha-skill has an update"), "{text}");
    assert!(
        text.contains("1 new skill(s) available from this source:"),
        "{text}"
    );
    assert!(text.contains("gamma-skill"), "{text}");
    assert!(!text.contains("beta-skill"), "{text}");
}

// upstream it.each([undefined, BASE_URL]): valid records next to an empty
// (null) global lock entry are still checked.
fn cli_check_next_to_empty_entry(with_source: bool) {
    let server = wk_server(|origin| {
        let base = format!("{origin}/p/testpack");
        WkConfig {
            skills_index: Some(v2_index(&base, &[("alpha-skill", DIGEST_A)])),
            ..Default::default()
        }
    });
    let fx = CliFixture::new();
    let artifact = format!(
        "{}/p/testpack/.well-known/skills/alpha-skill/SKILL.md",
        server.base
    );
    fx.write_global_lock(serde_json::json!({
        "alpha-skill": wk_lock_entry(&format!("{}/p/testpack", server.base), &artifact, DIGEST_STALE),
        "empty": serde_json::Value::Null,
    }));

    let base_url = format!("{}/p/testpack", server.base);
    let args: Vec<&str> = if with_source {
        vec!["--source", &base_url]
    } else {
        Vec::new()
    };
    let result = fx.check(&args);
    let text = output(&result);
    assert_eq!(result.exit_code, 1, "{text}");
    assert!(text.contains("alpha-skill has an update"), "{text}");
}

#[test]
fn cli_check_next_to_empty_lock_entry_without_source() {
    cli_check_next_to_empty_entry(false);
}

#[test]
fn cli_check_next_to_empty_lock_entry_with_base_source() {
    cli_check_next_to_empty_entry(true);
}

// upstream: does not recommend the same installed artifact from another
// collection entry point. my-beta was installed from the /docs collection
// against the root beta artifact, so root checks must not relist beta;
// delta only exists under the other collection's artifact URL, so the
// root delta is still new.
#[test]
fn cli_check_does_not_recommend_same_artifact_from_another_entry_point() {
    const DIGEST_GAMMA: &str = concat!(
        "sha256:", "cccccccc", "cccccccc", "cccccccc", "cccccccc", "cccccccc", "cccccccc",
        "cccccccc", "cccccccc"
    );
    const DIGEST_DELTA_ROOT: &str = concat!(
        "sha256:", "dddddddd", "dddddddd", "dddddddd", "dddddddd", "dddddddd", "dddddddd",
        "dddddddd", "dddddddd"
    );
    const DIGEST_DELTA_OTHER: &str = concat!(
        "sha256:", "eeeeeeee", "eeeeeeee", "eeeeeeee", "eeeeeeee", "eeeeeeee", "eeeeeeee",
        "eeeeeeee", "eeeeeeee"
    );
    let server = wk_server(|origin| {
        let root_index = v2_index_artifacts(&[
            ("alpha", DIGEST_A, format!("{origin}/alpha/SKILL.md")),
            ("beta", DIGEST_B, format!("{origin}/beta/SKILL.md")),
            ("gamma", DIGEST_GAMMA, format!("{origin}/gamma/SKILL.md")),
            (
                "delta",
                DIGEST_DELTA_ROOT,
                format!("{origin}/delta/SKILL.md"),
            ),
        ]);
        let docs_index =
            v2_index_artifacts(&[("beta", DIGEST_B, format!("{origin}/beta/SKILL.md"))]);
        let other_index = v2_index_artifacts(&[(
            "delta",
            DIGEST_DELTA_OTHER,
            format!("{origin}/other/delta/SKILL.md"),
        )]);
        WkConfig {
            exact: HashMap::from([
                (
                    "/.well-known/agent-skills/index.json".to_string(),
                    root_index,
                ),
                (
                    "/docs/.well-known/agent-skills/index.json".to_string(),
                    docs_index,
                ),
                (
                    "/other/.well-known/agent-skills/index.json".to_string(),
                    other_index,
                ),
            ]),
            ..Default::default()
        }
    });
    let fx = CliFixture::new();
    let origin = &server.url;
    fx.write_global_lock(serde_json::json!({
        "alpha": wk_lock_entry(origin, &format!("{origin}/alpha/SKILL.md"), DIGEST_A),
        "my-beta": wk_lock_entry_named(
            &format!("{origin}/docs"),
            &format!("{origin}/beta/SKILL.md"),
            DIGEST_B,
            "beta",
        ),
        "other-delta": wk_lock_entry_named(
            &format!("{origin}/other"),
            &format!("{origin}/other/delta/SKILL.md"),
            DIGEST_DELTA_OTHER,
            "delta",
        ),
    }));

    let alpha_url = format!("{origin}/alpha/SKILL.md");
    for extra in [&["alpha"][..], &["--source", &alpha_url][..]] {
        let result = fx.check(extra);
        let text = output(&result);
        assert!(
            text.contains("2 new skill(s) available from this source:"),
            "{text}"
        );
        assert!(text.contains("gamma, delta"), "{text}");
        assert!(!text.contains("beta"), "{text}");
    }
}

// upstream: reports deleted skills from a filtered well-known group.
#[test]
fn cli_check_reports_deleted_skills_from_filtered_group() {
    let server = wk_server(|origin| {
        let base = format!("{origin}/p/testpack");
        WkConfig {
            skills_index: Some(v2_index(&base, &[("beta-skill", DIGEST_B)])),
            ..Default::default()
        }
    });
    let fx = CliFixture::new();
    let artifact = |name: &str| {
        format!(
            "{}/p/testpack/.well-known/skills/{name}/SKILL.md",
            server.base
        )
    };
    fx.write_global_lock(serde_json::json!({
        "alpha-skill": wk_lock_entry(&format!("{}/p/testpack", server.base), &artifact("alpha-skill"), DIGEST_A),
        "beta-skill": wk_lock_entry(&format!("{}/p/testpack", server.base), &artifact("beta-skill"), DIGEST_B),
    }));

    let result = fx.check(&[]);
    let text = output(&result);
    assert!(
        text.contains("appear to have been deleted upstream"),
        "{text}"
    );
    assert!(text.contains("alpha-skill"), "{text}");
    assert!(!text.contains("beta-skill appear"), "{text}");

    let entries = parse_json_entries(&fx.check(&["--json"]).stdout);
    let status = |name: &str| {
        let entry = entries
            .as_array()
            .unwrap()
            .iter()
            .find(|entry| entry["name"] == name)
            .unwrap();
        (entry["status"].clone(), entry["reason"].clone())
    };
    assert_eq!(
        status("alpha-skill"),
        ("skipped".into(), "Deleted upstream".into())
    );
    assert_eq!(
        status("beta-skill"),
        ("missing".into(), serde_json::Value::Null)
    );
}

// upstream: prints diagnostic details when a well-known index exceeds the size limit.
#[test]
fn cli_check_prints_diagnostics_for_oversized_index() {
    let server = wk_server(|_| WkConfig {
        content_length_override: Some(2 * 1024 * 1024),
        ..Default::default()
    });
    let fx = CliFixture::new();
    let artifact = format!(
        "{}/p/testpack/.well-known/skills/alpha-skill/SKILL.md",
        server.base
    );
    fx.write_global_lock(serde_json::json!({
        "alpha-skill": wk_lock_entry(&format!("{}/p/testpack", server.base), &artifact, DIGEST_A),
    }));

    let result = fx.check(&[]);
    let text = output(&result);
    assert!(
        text.contains(&format!(
            "Failed to check skills from {}/p/testpack",
            server.base
        )),
        "{text}"
    );
    assert!(text.contains("SKILLS_WELLKNOWN_INDEX_TOO_LARGE"), "{text}");
    assert!(text.contains("wellKnown.maxIndexSize"), "{text}");
    // upstream #3047: an unfetchable well-known source counts as failed.
    assert_eq!(result.exit_code, 1, "{text}");
    assert!(!text.contains("All global skills are up to date"), "{text}");
}

fn find_installed_skill_md(home: &Path, name: &str) -> Option<PathBuf> {
    let mut stack = vec![home.to_path_buf()];
    while let Some(dir) = stack.pop() {
        for entry in fs::read_dir(&dir).ok()?.flatten() {
            let path = entry.path();
            if path.is_dir() {
                stack.push(path);
            } else if path.file_name().is_some_and(|f| f == "SKILL.md")
                && path
                    .parent()
                    .is_some_and(|p| p.file_name().is_some_and(|f| f == name))
            {
                return Some(path);
            }
        }
    }
    None
}

// CLI update (not just check): a stale v1 digest is refreshed by
// downloading and installing the current v1 files.
#[test]
fn cli_update_installs_changed_v1_skill_and_refreshes_digest() {
    let server = wk_server(|_| WkConfig {
        skills_index: Some(v1_index(&["alpha-skill", "beta-skill"])),
        contents: v1_contents(),
        ..Default::default()
    });
    let fx = CliFixture::new();
    let artifact = format!(
        "{}/p/testpack/.well-known/skills/alpha-skill/SKILL.md",
        server.base
    );
    fx.write_global_lock(serde_json::json!({
        "alpha-skill": wk_lock_entry(&format!("{}/p/testpack", server.base), &artifact, DIGEST_STALE),
    }));

    let result = fx.update_global();
    let text = output(&result);
    assert_eq!(result.exit_code, 0, "{text}");
    assert!(text.contains("Updated alpha-skill"), "{text}");

    let installed = find_installed_skill_md(&fx.home, "alpha-skill")
        .expect("installed alpha-skill SKILL.md under home");
    assert!(fs::read_to_string(&installed)
        .unwrap()
        .contains("# Alpha v1"));

    let lock: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(fx.global_lock_path()).unwrap()).unwrap();
    assert_eq!(
        lock["skills"]["alpha-skill"]["wellKnownDigest"],
        serde_json::Value::String(ALPHA_DIGEST.to_string())
    );
}

#[test]
fn restores_a_missing_v1_skill_without_overwriting_local_edits_or_leftover_files() {
    let server = TestServer::routes();
    server.set_resp(
        "/.well-known/agent-skills/index.json",
        Resp::json(
            200,
            serde_json::json!({"skills": [{"name": "demo", "description": "Demo", "files": ["SKILL.md"]}]}),
        ),
    );
    server.set_text(
        "/.well-known/agent-skills/demo/SKILL.md",
        200,
        "---\nname: demo\ndescription: Demo\n---\n# Demo\n",
    );
    let fx = CliFixture::new();
    let run = |args: &[&str]| run_cli(args, Some(&fx.project), Some(&fx.env), None, None);
    let cli_json = |args: &[&str], exit_code: i32| {
        let mut args = args.to_vec();
        args.push("--json");
        let result = run(&args);
        assert_eq!(result.exit_code, exit_code, "{}", output(&result));
        parse_json_entries(&result.stdout)[0].clone()
    };

    let added = run(&["add", &server.base, "-s", "demo", "-a", "codex", "-y"]);
    assert_ok_both(&added);
    let dir = fx.project.join(".agents").join("skills").join("demo");
    let file = dir.join("SKILL.md");
    let original = fs::read_to_string(&file).unwrap();
    let lock = fx.project.join("skills-lock.json");
    let mtime = || fs::metadata(&lock).unwrap().modified().unwrap();
    let before = mtime();
    fs::remove_dir_all(&dir).unwrap();

    let missing = cli_json(&["check"], 1);
    assert_eq!(missing["name"], "demo");
    assert_eq!(missing["status"], "missing");
    assert!(!dir.exists());
    assert_eq!(mtime(), before);

    assert_eq!(cli_json(&["update", "-y"], 0)["status"], "updated");
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
    assert_eq!(cli_json(&["check"], 0)["status"], "up_to_date");

    let after_restore = mtime();
    let edited = "---\nname: demo\ndescription: [unfinished\n---\nLocal changes\n";
    let notes = dir.join("notes.txt");
    fs::write(&file, edited).unwrap();
    fs::write(&notes, "Keep me").unwrap();

    let modified = cli_json(&["check"], 1);
    assert_eq!(modified["status"], "modified");
    assert_eq!(modified["modified"], true);
    assert_eq!(cli_json(&["update", "-y"], 0)["status"], "up_to_date");
    assert_eq!(fs::read_to_string(&file).unwrap(), edited);
    assert_eq!(fs::read_to_string(&notes).unwrap(), "Keep me");

    fs::remove_file(&file).unwrap();
    let skipped = cli_json(&["update", "-y"], 0);
    assert_eq!(skipped["status"], "skipped");
    assert!(skipped["reason"].as_str().unwrap().contains("not empty"));
    assert_eq!(fs::read_to_string(&notes).unwrap(), "Keep me");
    assert!(!file.exists());
    assert_eq!(mtime(), after_restore);

    fs::remove_file(&notes).unwrap();
    assert_eq!(cli_json(&["update", "-y"], 0)["status"], "updated");
    assert_eq!(fs::read_to_string(&file).unwrap(), original);
}

#[test]
fn restores_a_renamed_v2_global_skill_only_after_its_last_agent_copy_disappears() {
    // The index controls the install directory even when the frontmatter name differs.
    let content = skill_md("Alpha", "# Alpha");
    let digest = {
        use sha2::Digest;
        let hash = sha2::Sha256::digest(content.as_bytes());
        let hex: String = hash.iter().map(|b| format!("{b:02x}")).collect();
        format!("sha256:{hex}")
    };
    let body = content.clone();
    let server = wk_server(move |origin| {
        let base = format!("{origin}/p/testpack");
        WkConfig {
            skills_index: Some(v2_index(&base, &[("alpha-skill", &digest)])),
            contents: HashMap::from([("alpha-skill".to_string(), body)]),
            ..Default::default()
        }
    });
    let fx = CliFixture::new();
    let added = run_cli(
        &[
            "add",
            &format!("{}/p/testpack", server.base),
            "-g",
            "-a",
            "claude-code",
            "--copy",
            "--rename",
            "my-alpha",
            "-y",
        ],
        Some(&fx.project),
        Some(&fx.env),
        None,
        None,
    );
    assert_ok_both(&added);
    let copy = fx.home.join(".claude").join("skills").join("my-alpha");
    let canonical = fx.home.join(".agents").join("skills").join("my-alpha");
    let original = fs::read_to_string(copy.join("SKILL.md")).unwrap();
    assert!(!canonical.exists());

    assert_eq!(fx.check(&[]).exit_code, 0);
    fs::remove_dir_all(&copy).unwrap();
    let checked = fx.check(&["--json"]);
    assert_eq!(checked.exit_code, 1, "{}", output(&checked));
    let entries = parse_json_entries(&checked.stdout);
    assert_eq!(entries[0]["name"], "my-alpha");
    assert_eq!(entries[0]["status"], "missing");

    let updated = fx.update_global();
    assert_ok_both(&updated);
    assert!(output(&updated).contains("Updated my-alpha"));
    let restored = find_installed_skill_md(&fx.home, "my-alpha").expect("restored my-alpha");
    assert_eq!(fs::read_to_string(restored).unwrap(), original);
}

#[test]
fn redacts_credentials_from_json_progress_and_collection_change_hints() {
    let server = TestServer::routes();
    let publish = |names: &[&str], alpha: &str| {
        server.set_resp(
            "/p/testpack/.well-known/skills/index.json",
            Resp::json(200, serde_json::from_str(&v1_index(names)).unwrap()),
        );
        for (name, body) in [("alpha-skill", alpha), ("beta-skill", "# Beta v1")] {
            server.set_text(
                &format!("/p/testpack/.well-known/skills/{name}/SKILL.md"),
                200,
                &skill_md(name, body),
            );
        }
    };
    let base = format!("{}/p/testpack", server.base);
    let fx = CliFixture::new();
    let read_entry = || {
        serde_json::from_str::<serde_json::Value>(&read_text(&fx.global_lock_path())).unwrap()
            ["skills"]["alpha-skill"]
            .clone()
    };
    let run = |args: &[&str]| run_cli(args, Some(&fx.project), Some(&fx.env), None, None);
    let hint = format!("skills add {base} --skill beta-skill");

    // A source that cannot be read names the collection without its query.
    let source = format!("{base}?access_token=test-secret");
    let artifact = format!("{base}/.well-known/skills/alpha-skill/SKILL.md");
    fx.write_global_lock(serde_json::json!({
        "alpha-skill": wk_lock_entry(&source, &artifact, DIGEST_A),
    }));
    assert_output_contains(
        &fx.check(&[]),
        &format!("Failed to check skills from {source}"),
    );
    for args in [
        &["check", "-g", "--json"][..],
        &["update", "-g", "--json", "--yes"],
    ] {
        let failed = run(args);
        assert_output_not_contains(&failed, "test-secret");
        assert_stderr_contains(&failed, &format!("Failed to check skills from {base}"));
        assert_eq!(parse_json_entries(&failed.stdout)[0]["status"], "failed");
    }

    publish(&["alpha-skill"], "# Alpha v1");
    fx.write_global_lock(serde_json::json!({}));
    assert_ok_both(&run(&["add", &source, "-g", "-a", "universal", "-y"]));
    let entry = read_entry();
    assert_eq!(entry["sourceBaseUrl"], source.as_str());

    publish(&["alpha-skill", "beta-skill"], "# Alpha v1");
    let current = run(&["check", "-g", "--json"]);
    assert_output_not_contains(&current, "test-secret");
    assert_stderr_contains(&current, &hint);

    let userinfo = source
        .replace("://", "://mock-user:mock-password@")
        .replace("?access_token=test-secret", "");
    let mut with_userinfo = entry.clone();
    with_userinfo["sourceBaseUrl"] = userinfo.as_str().into();
    fx.write_global_lock(serde_json::json!({ "alpha-skill": with_userinfo }));
    publish(&["beta-skill"], "# Alpha v1");
    let removed = run(&["update", "-g", "--json", "--yes"]);
    assert_output_not_contains(&removed, "mock-");
    assert_stderr_contains(&removed, &hint);
    assert_stderr_contains(&removed, "appear to have been deleted upstream");
    assert_eq!(read_entry()["sourceBaseUrl"], userinfo.as_str());

    publish(&["alpha-skill", "beta-skill"], "# Alpha v2");
    let updated = run(&["update", "-g", "--json", "--yes"]);
    assert_eq!(parse_json_entries(&updated.stdout)[0]["status"], "updated");
    assert_output_not_contains(&updated, "mock-");
    assert_eq!(read_entry()["sourceBaseUrl"], userinfo.as_str());
    assert_ne!(read_entry()["wellKnownDigest"], entry["wellKnownDigest"]);
}
