//!
//! Seam notes (upstream injects `runNtn`/`download` fakes; Rust stubs have no
//! injection parameters):
//! - Library cases run against a real fake `ntn` executable script on PATH
//!   (tempdir bin dir, process PATH swapped under an env lock). The script
//!   logs every argv line to $FAKE_NTN_LOG and answers routes exactly like
//!   the upstream fixtures, so call-arg assertions port 1:1.
//! - Archive downloads (prepare/download cases) use a recording TcpListener
//!   archive server on 127.0.0.1 serving a real .tgz; the upstream `download`
//!   spy assertion becomes "server saw GET /<file>.tgz" and the returned
//!   root is the extracted dir checked on disk.
//! - CLI cases pass the fake bin dir via run_cli env PATH override.
//! - Stub-shape deviations to fix in /work/src/commands/notion_test.rs:
//!   parse_notion_skill_url returns Option<Value> (upstream: Option<String> page
//!   id — asserted here via Value::String), fetch_notion_pack_directory
//!   returns Vec<String> (upstream: NotionDirectory{id,version_id,url} — asserted
//!   via contained url), download_notion_url returns Result<PathBuf>
//!   (upstream: Option<DownloadedSource>, null for plain URLs — asserted is_err),
//!   prepare_notion_pack_source() takes no options (upstream: {yes, runNtn,
//!   download, discover}) and PreparedNotionPackSource lacks root/temp dirs.
use common::*;
use serde_json::{json, Value};
use skills::commands::notion_test::{
    download_notion_url, fetch_notion_pack_directory, fetch_notion_packs,
    fetch_notion_workspace_name, is_notion_pack_url, is_notion_source, notion_pack_url,
    notion_page_url, parse_notion_skill_url, prepare_notion_pack_source,
    prepare_notion_skill_source, NotionDownloadRoot, NotionPack, NtnApiOptions,
};
use skills::skills::discovery::{discover_skills, DiscoverSkillsOptions};
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

mod common;

const PAGE_ID: &str = "c169bd0a-546a-45d4-8344-ffacad25d763";
const A64: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";
const B64: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const C64: &str = "cccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccccc";

// ---------- env / fake ntn helpers ----------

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

fn chmod_755(_path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

fn list_response(results: Value, has_more: bool, next_cursor: Option<&str>) -> String {
    json!({
        "object": "list",
        "results": results,
        "next_cursor": next_cursor,
        "has_more": has_more,
        "type": "plugin",
    })
    .to_string()
}

fn me_response(workspace_name: Value) -> String {
    json!({"object": "user", "type": "bot", "bot": {"workspace_name": workspace_name}}).to_string()
}

fn pack_json(id: &str, name: &str, description: Option<&str>, version_id: &str) -> Value {
    match description {
        Some(d) => json!({"id": id, "name": name, "description": d, "version_id": version_id}),
        None => json!({"id": id, "name": name, "version_id": version_id}),
    }
}

fn directory_json(id: &str, version_id: &str, url: &str) -> String {
    json!({"id": id, "version_id": version_id, "url": url}).to_string()
}

fn json_case(pattern: &str, body: &str) -> String {
    format!("'{pattern}') cat <<'EOF'\n{body}\nEOF\n;;\n")
}

struct FakeNtn {
    _root: tempfile::TempDir,
    bin: PathBuf,
    log: PathBuf,
}

impl FakeNtn {
    fn calls(&self) -> Vec<Vec<String>> {
        let text = std::fs::read_to_string(&self.log).unwrap_or_default();
        text.lines()
            .filter(|l| !l.is_empty())
            .map(|l| l.split_whitespace().map(|s| s.to_string()).collect())
            .collect()
    }
    fn path_with_old(&self) -> String {
        path_prepended(&self.bin, &std::env::var("PATH").unwrap_or_default())
    }
    fn env(&self) -> EnvOverride {
        EnvOverride::new(&[
            ("PATH", self.path_with_old()),
            ("FAKE_NTN_LOG", self.log.to_string_lossy().into_owned()),
        ])
    }
    fn cli_env(&self) -> HashMap<String, String> {
        env_of(&[
            ("PATH", &self.path_with_old()),
            ("FAKE_NTN_LOG", &self.log.to_string_lossy()),
        ])
    }
}

fn fake_ntn(script_body: String) -> FakeNtn {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = root.path().join("ntn-calls.log");
    std::fs::write(&log, "").unwrap();
    let script = format!("#!/bin/sh\nprintf '%s\\n' \"$*\" >> \"$FAKE_NTN_LOG\"\n{script_body}");
    let path = bin.join("ntn");
    std::fs::write(&path, script).unwrap();
    chmod_755(&path);
    FakeNtn {
        _root: root,
        bin,
        log,
    }
}

fn route_script(cases: &str) -> String {
    format!("case \"$2\" in\n{cases}*) printf 'unknown route %s\\n' \"$*\" >&2; exit 1 ;;\nesac\n")
}

// ---------- archive server / tar helpers ----------

fn make_tgz(files: &[(&str, &str)]) -> Vec<u8> {
    let stage = tempfile::tempdir().unwrap();
    for (rel, content) in files {
        write_file(&stage.path().join(rel), content);
    }
    // Archive lives outside the staged tree so tar does not include itself.
    let out_dir = tempfile::tempdir().unwrap();
    let archive = out_dir.path().join("out.tgz");
    let status = std::process::Command::new("tar")
        .args([
            "-czf",
            archive.to_str().unwrap(),
            "-C",
            stage.path().to_str().unwrap(),
            ".",
        ])
        .status()
        .unwrap();
    assert!(status.success(), "tar failed");
    std::fs::read(&archive).unwrap()
}

fn spawn_archive_server(body: Vec<u8>) -> (String, Arc<Mutex<Vec<String>>>) {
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
                    if let Some(target) = request.split_whitespace().nth(1) {
                        captured
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(target.to_string());
                    }
                    let resp = format!(
                        "HTTP/1.1 200 OK\r\nContent-Type: application/gzip\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        body.len()
                    );
                    stream.write_all(resp.as_bytes()).ok();
                    stream.write_all(&body).ok();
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

fn pack(id: &str, name: &str, version_id: &str) -> NotionPack {
    NotionPack {
        id: id.into(),
        name: name.into(),
        description: String::new(),
        version_id: version_id.into(),
        skill_count: None,
    }
}

// ---------- pure helpers: isNotionSource / parseNotionSkillUrl / lock URLs ----------

#[test]
fn recognizes_notion_and_uppercase_notion_as_source() {
    assert!(is_notion_source("notion"));
    assert!(is_notion_source("NOTION"));
}

#[test]
fn does_not_treat_similar_sources_as_notion() {
    for source in [
        "notion-test",
        "https://www.notion.so/acme/Skills-123",
        "https://acme.notion.site/Skills-123",
        "notion.example",
        "https://example.com/notion",
        "owner/notion",
    ] {
        assert!(!is_notion_source(source), "{source}");
    }
}

#[test]
fn extracts_page_id_from_notion_page_urls() {
    for source in [
        "https://app.notion.com/p/notiondevs/Capture-meeting-decisions-c169bd0a546a45d48344ffacad25d763?source=copy_link",
        "https://www.notion.so/Capture-meeting-decisions-c169bd0a546a45d48344ffacad25d763",
        "https://notion.so/acme/c169bd0a-546a-45d4-8344-ffacad25d763",
    ] {
        assert_eq!(
            parse_notion_skill_url(source),
            Some(json!(PAGE_ID)),
            "{source}"
        );
    }
}

#[test]
fn does_not_treat_non_page_sources_as_notion_skill_urls() {
    for source in [
        "notion",
        "vercel-labs/agent-skills",
        "https://github.com/vercel-labs/agent-skills",
        "https://notion.so/acme",
        "https://notion.example.com/p/c169bd0a546a45d48344ffacad25d763",
        "./local-skill",
    ] {
        assert_eq!(parse_notion_skill_url(source), None, "{source}");
    }
}

#[test]
fn builds_and_recognizes_lock_urls() {
    assert_eq!(notion_pack_url("pack-team"), "notion://packs/pack-team");
    // upstream percent-encodes the pack id in the lock URL.
    assert_eq!(notion_pack_url(">tO?"), "notion://packs/%3EtO%3F");
    assert_eq!(
        notion_page_url(PAGE_ID),
        "https://www.notion.so/c169bd0a546a45d48344ffacad25d763"
    );
    assert!(is_notion_pack_url("notion://packs/pack-team"));
    assert!(is_notion_pack_url("notion://packs/%3EtO%3F"));
    assert!(!is_notion_pack_url("https://example.com/skill.md"));
    assert!(!is_notion_pack_url("notion://packs/"));
}

// ---------- fetchNotionPacks ----------

#[cfg(unix)]
#[test]
fn paginated_pack_listing_uses_only_list_calls_and_never_fetches_details() {
    let page1 = list_response(
        json!([pack_json(">tO?", "Company-wide", Some(""), A64)]),
        true,
        Some("next123"),
    );
    let page2 = list_response(
        json!([pack_json(
            "6be44900-5769-4e54-ba7e-a6411285f214",
            "Draft Skills",
            Some("Draft plugin pack"),
            B64
        )]),
        false,
        None,
    );
    let body = format!(
        "case \"$*\" in\n*start_cursor==next123*) cat <<'EOF'\n{page2}\nEOF\n;;\n*) cat <<'EOF'\n{page1}\nEOF\n;;\nesac\n"
    );
    let fake = fake_ntn(body);
    let _env = fake.env();
    let packs = fetch_notion_packs(&NtnApiOptions::default()).expect("list packs");

    assert_eq!(
        packs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["Company-wide", "Draft Skills"]
    );
    assert_eq!(packs[0].id, ">tO?");
    assert_eq!(packs[0].description, "");
    assert_eq!(packs[0].version_id, A64);
    assert_eq!(packs[1].id, "6be44900-5769-4e54-ba7e-a6411285f214");
    assert_eq!(packs[1].description, "Draft plugin pack");
    assert_eq!(packs[1].version_id, B64);

    let calls = fake.calls();
    assert_eq!(calls.len(), 2, "calls={calls:?}");
    assert_eq!(
        calls[0],
        [
            "api",
            "/v1/ai/plugins",
            "page_size==100",
            "--notion-version",
            "2026-03-11"
        ]
    );
    assert_eq!(
        calls[1],
        [
            "api",
            "/v1/ai/plugins",
            "page_size==100",
            "start_cursor==next123",
            "--notion-version",
            "2026-03-11"
        ]
    );
    let joined = calls
        .iter()
        .flatten()
        .cloned()
        .collect::<Vec<_>>()
        .join(" ");
    assert!(!joined.contains("/v1/ai/plugins/>tO?"), "{joined}");
    assert!(
        !joined.contains("/v1/ai/plugins/6be44900-5769-4e54-ba7e-a6411285f214"),
        "{joined}"
    );
}

#[cfg(unix)]
#[test]
fn accepts_omitted_pack_descriptions_from_alpha_api() {
    let body_json = list_response(
        json!([pack_json("~R\\;", "Product Design", None, A64)]),
        false,
        None,
    );
    let fake = fake_ntn(route_script(&json_case("/v1/ai/plugins", &body_json)));
    let _env = fake.env();
    let packs = fetch_notion_packs(&NtnApiOptions::default()).expect("list packs");
    assert_eq!(packs.len(), 1);
    assert_eq!(packs[0].id, "~R\\;");
    assert_eq!(packs[0].name, "Product Design");
    assert_eq!(packs[0].description, "");
    assert_eq!(packs[0].version_id, A64);
}

#[cfg(unix)]
#[test]
fn skips_untitled_packs_without_dropping_valid_packs() {
    let body_json = list_response(
        json!([
            pack_json("3c2e06b0-59c4-801c-8759-e7644ddb1138", "", Some(""), A64),
            pack_json(
                "dbd17050-94d4-4c94-b311-ac5f9e49ea87",
                "Weekly Metrics Review",
                Some("Analyzes a metrics table."),
                B64
            ),
        ]),
        false,
        None,
    );
    let fake = fake_ntn(route_script(&json_case("/v1/ai/plugins", &body_json)));
    let _env = fake.env();
    let packs = fetch_notion_packs(&NtnApiOptions::default()).expect("list packs");
    assert_eq!(
        packs.iter().map(|p| p.name.as_str()).collect::<Vec<_>>(),
        ["Weekly Metrics Review"]
    );
    assert_eq!(packs[0].id, "dbd17050-94d4-4c94-b311-ac5f9e49ea87");
    assert_eq!(packs[0].description, "Analyzes a metrics table.");
}

#[cfg(unix)]
#[test]
fn rejects_repeated_pagination_cursors_after_second_call() {
    let body_json = list_response(json!([]), true, Some("same123"));
    let fake = fake_ntn(route_script(&json_case("/v1/ai/plugins", &body_json)));
    let _env = fake.env();
    let err = fetch_notion_packs(&NtnApiOptions::default()).expect_err("repeated cursor");
    assert_eq!(
        err.message,
        "Notion Agent Plugins pagination returned an invalid cursor"
    );
    let calls = fake.calls();
    assert_eq!(calls.len(), 2, "calls={calls:?}");
    assert_eq!(
        calls[1],
        [
            "api",
            "/v1/ai/plugins",
            "page_size==100",
            "start_cursor==same123",
            "--notion-version",
            "2026-03-11"
        ]
    );
}

#[cfg(unix)]
#[test]
fn reports_invalid_json_returned_by_ntn_for_packs_list() {
    let fake = fake_ntn("printf 'not json\\n'\n".into());
    let _env = fake.env();
    let err = fetch_notion_packs(&NtnApiOptions::default()).expect_err("invalid json");
    assert_eq!(
        err.message,
        "ntn returned invalid JSON for the Notion packs list"
    );
}

// ---------- fetchNotionPackDirectory ----------

#[cfg(unix)]
#[test]
fn rejects_invalid_directory_urls() {
    for url in [
        "data:text/plain,hello",
        "file:///etc/hosts",
        "http://downloads.example/company-wide.tgz",
    ] {
        let dir_json = directory_json("pack", A64, url);
        let fake = fake_ntn(route_script(&json_case("/v1/ai/plugins/pack", &dir_json)));
        let _env = fake.env();
        let err = fetch_notion_pack_directory(
            &pack("pack", "Company-wide", A64),
            &NtnApiOptions::default(),
        )
        .expect_err("invalid directory url");
        assert!(
            err.message.contains("directory response is invalid"),
            "{url}: message={}",
            err.message
        );
    }
}

#[cfg(unix)]
#[test]
fn allows_loopback_http_directory_urls() {
    let dir_json = directory_json("pack", A64, "http://127.0.0.1:1/x.tgz");
    let fake = fake_ntn(route_script(&json_case("/v1/ai/plugins/pack", &dir_json)));
    let _env = fake.env();
    let directory = fetch_notion_pack_directory(
        &pack("pack", "Company-wide", A64),
        &NtnApiOptions::default(),
    )
    .expect("loopback allowed");
    assert!(
        directory.iter().any(|s| s == "http://127.0.0.1:1/x.tgz"),
        "directory={directory:?}"
    );
}

#[cfg(unix)]
#[test]
fn percent_encodes_opaque_pack_id_for_lazy_directory_lookup() {
    let dir_json = directory_json(">tO?", A64, "https://downloads.example/company-wide.tgz");
    let fake = fake_ntn(route_script(&json_case(
        "/v1/ai/plugins/%3EtO%3F",
        &dir_json,
    )));
    let _env = fake.env();
    let directory = fetch_notion_pack_directory(
        &pack(">tO?", "Company-wide", A64),
        &NtnApiOptions::default(),
    )
    .expect("directory lookup");
    assert!(
        directory
            .iter()
            .any(|s| s == "https://downloads.example/company-wide.tgz"),
        "directory={directory:?}"
    );
    let calls = fake.calls();
    assert_eq!(calls.len(), 1, "calls={calls:?}");
    assert_eq!(
        calls[0],
        [
            "api",
            "/v1/ai/plugins/%3EtO%3F",
            "--notion-version",
            "2026-03-11"
        ]
    );
}

// ---------- prepareNotionPackSource ----------

#[cfg(unix)]
#[test]
fn stages_selected_packs_as_one_grouped_local_install_source() {
    let archive = make_tgz(&[(
        "skills/write-update/SKILL.md",
        "---\nname: write-update\ndescription: Write a company update\n---\n",
    )]);
    let (base, archive_requests) = spawn_archive_server(archive);
    let cases = format!(
        "{}{}{}",
        json_case("/v1/users/me", &me_response(json!("Acme HQ"))),
        json_case(
            "/v1/ai/plugins",
            &list_response(
                json!([pack_json(">tO?", "Company-wide", Some(""), A64)]),
                false,
                None
            )
        ),
        json_case(
            "/v1/ai/plugins/%3EtO%3F",
            &directory_json(">tO?", A64, &format!("{base}/company-wide.tgz"))
        ),
    );
    let fake = fake_ntn(route_script(&cases));
    let _env = fake.env();

    let prepared = prepare_notion_pack_source().expect("prepare pack source");
    assert_eq!(prepared.pack_count, 1);
    assert_eq!(prepared.skill_count, 1);
    assert_eq!(prepared.downloads.len(), 1);
    assert_eq!(prepared.downloads[0].url, "notion://packs/%3EtO%3F");
    assert!(
        prepared.downloads[0]
            .root_dir
            .to_string_lossy()
            .ends_with(&format!("packs{MAIN_SEPARATOR}pack-1-company-wide")),
        "root_dir={}",
        prepared.downloads[0].root_dir.display()
    );

    // Staging root is the parent of packs/ (upstream prepared.rootDir).
    let staging = prepared.downloads[0]
        .root_dir
        .parent()
        .and_then(|p| p.parent())
        .expect("packs dir parent")
        .to_path_buf();
    let staged = discover_skills(
        &staging,
        None,
        &DiscoverSkillsOptions {
            full_depth: true,
            ..DiscoverSkillsOptions::default()
        },
    )
    .expect("discover staged");
    assert_eq!(
        staged
            .iter()
            .map(|s| (s.name.as_str(), s.plugin_name.as_deref()))
            .collect::<Vec<_>>(),
        [("write-update", Some("Company-wide"))]
    );

    let calls = fake.calls();
    assert_eq!(
        calls.len(),
        3,
        "list + workspace probe + directory: {calls:?}"
    );
    let flat: Vec<Vec<String>> = calls.clone();
    assert!(
        flat.iter().any(|c| c
            == &[
                "api",
                "/v1/ai/plugins",
                "page_size==100",
                "--notion-version",
                "2026-03-11"
            ]),
        "{calls:?}"
    );
    assert!(
        flat.iter()
            .any(|c| c == &["api", "/v1/users/me", "--notion-version", "2026-03-11"]),
        "{calls:?}"
    );
    assert!(
        flat.iter().any(|c| c
            == &[
                "api",
                "/v1/ai/plugins/%3EtO%3F",
                "--notion-version",
                "2026-03-11"
            ]),
        "{calls:?}"
    );
    assert!(
        archive_requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|t| t == "/company-wide.tgz"),
        "requests={:?}",
        archive_requests.lock().unwrap_or_else(|e| e.into_inner())
    );
    std::fs::remove_dir_all(&staging).ok();
}

// ---------- prepareNotionSkillSource / workspace ----------

fn skill_source_fixture(me_body_case: &str) -> (FakeNtn, String, Arc<Mutex<Vec<String>>>) {
    let archive = make_tgz(&[(
        "SKILL.md",
        "---\nname: capture-meeting-decisions\ndescription: Capture decisions from meeting notes\n---\n",
    )]);
    let (base, requests) = spawn_archive_server(archive);
    let dir_json = directory_json(
        PAGE_ID,
        C64,
        &format!("{base}/capture-meeting-decisions.tgz"),
    );
    let cases = format!(
        "{}{}",
        me_body_case,
        json_case(&format!("/v1/ai/skills/{PAGE_ID}"), &dir_json),
    );
    (fake_ntn(route_script(&cases)), base, requests)
}

#[cfg(unix)]
#[test]
fn downloads_skill_directory_for_page_id_as_local_install_source() {
    let (fake, _base, archive_requests) =
        skill_source_fixture(&json_case("/v1/users/me", &me_response(json!("Acme HQ"))));
    let _env = fake.env();
    let prepared = prepare_notion_skill_source(PAGE_ID).expect("prepare skill source");

    assert_eq!(
        prepared.downloads,
        vec![NotionDownloadRoot {
            url: "https://www.notion.so/c169bd0a546a45d48344ffacad25d763".into(),
            root_dir: prepared.root_dir.clone(),
        }]
    );
    assert!(
        prepared.temp_dir.is_dir(),
        "temp_dir={}",
        prepared.temp_dir.display()
    );
    assert_eq!(
        std::fs::read_to_string(prepared.root_dir.join("SKILL.md")).unwrap(),
        "---\nname: capture-meeting-decisions\ndescription: Capture decisions from meeting notes\n---\n"
    );
    let calls = fake.calls();
    assert!(
        calls.iter().any(|c| c
            == &vec![
                "api".to_string(),
                format!("/v1/ai/skills/{PAGE_ID}"),
                "--notion-version".to_string(),
                "2026-03-11".to_string(),
            ]),
        "calls={calls:?}"
    );
    assert!(
        archive_requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .any(|t| t == "/capture-meeting-decisions.tgz"),
        "download must be called with the directory url: {:?}",
        archive_requests.lock().unwrap_or_else(|e| e.into_inner())
    );
    let skills = discover_skills(&prepared.root_dir, None, &DiscoverSkillsOptions::default())
        .expect("discover skill");
    assert_eq!(
        skills.iter().map(|s| s.name.as_str()).collect::<Vec<_>>(),
        ["capture-meeting-decisions"]
    );
}

#[cfg(unix)]
#[test]
fn reports_invalid_json_returned_by_ntn_for_a_skill() {
    let fake = fake_ntn("printf 'not json\\n'\n".into());
    let _env = fake.env();
    let err = prepare_notion_skill_source(PAGE_ID).expect_err("invalid skill json");
    assert_eq!(
        err.message,
        format!("ntn returned invalid JSON for Notion skill {PAGE_ID}")
    );
}

#[cfg(unix)]
#[test]
fn still_installs_skill_when_workspace_lookup_fails() {
    let (fake, _base, _requests) = skill_source_fixture(
        "'/v1/users/me') printf 'workspace probe exploded\\n' >&2; exit 1 ;;\n",
    );
    let _env = fake.env();
    let prepared =
        prepare_notion_skill_source(PAGE_ID).expect("workspace failure must not block install");
    assert!(prepared.root_dir.join("SKILL.md").exists());
    assert_eq!(prepared.downloads.len(), 1);
    assert_eq!(
        prepared.downloads[0].url,
        "https://www.notion.so/c169bd0a546a45d48344ffacad25d763"
    );
    assert_eq!(prepared.downloads[0].root_dir, prepared.root_dir);
}

// ---------- fetchNotionWorkspaceName ----------

#[cfg(unix)]
#[test]
fn reads_workspace_name_from_authenticated_ntn_session() {
    let fake = fake_ntn(route_script(&json_case(
        "/v1/users/me",
        &me_response(json!("Notion Developers")),
    )));
    let _env = fake.env();
    let name = fetch_notion_workspace_name(&NtnApiOptions::default())
        .expect("workspace lookup")
        .expect("workspace present");
    assert_eq!(name, "Notion Developers");
    let calls = fake.calls();
    assert_eq!(calls.len(), 1, "calls={calls:?}");
    assert_eq!(
        calls[0],
        ["api", "/v1/users/me", "--notion-version", "2026-03-11"]
    );
}

#[cfg(unix)]
#[test]
fn returns_none_rather_than_throwing_on_bad_workspace_responses() {
    // invalid JSON
    let fake = fake_ntn("printf 'not json\\n'\n".into());
    let _env = fake.env();
    assert_eq!(
        fetch_notion_workspace_name(&NtnApiOptions::default()).expect("must not throw"),
        None
    );
    drop(_env);

    // missing bot field
    let fake = fake_ntn(route_script(&json_case(
        "/v1/users/me",
        &json!({"object": "user"}).to_string(),
    )));
    let _env = fake.env();
    assert_eq!(
        fetch_notion_workspace_name(&NtnApiOptions::default()).expect("must not throw"),
        None
    );
    drop(_env);

    // non-string workspace name
    let fake = fake_ntn(route_script(&json_case(
        "/v1/users/me",
        &me_response(json!(42)),
    )));
    let _env = fake.env();
    assert_eq!(
        fetch_notion_workspace_name(&NtnApiOptions::default()).expect("must not throw"),
        None
    );
    drop(_env);

    // ntn failure (nonzero exit)
    let fake = fake_ntn("printf 'ntn api failed\\n' >&2; exit 1\n".into());
    let _env = fake.env();
    assert_eq!(
        fetch_notion_workspace_name(&NtnApiOptions::default()).expect("must not throw"),
        None
    );
}

// ---------- downloadNotionUrl (lock URLs) ----------

#[cfg(unix)]
#[test]
fn downloads_locked_pack_through_fresh_ntn_directory_url() {
    let archive = make_tgz(&[("SKILL.md", "team pack skill body\n")]);
    let (base, _requests) = spawn_archive_server(archive);
    let cases = format!(
        "{}{}",
        json_case(
            "/v1/ai/plugins",
            &list_response(
                json!([pack_json("pack-team", "Team", Some(""), "v2")]),
                false,
                None
            )
        ),
        json_case(
            "/v1/ai/plugins/pack-team",
            &directory_json("pack-team", "v2", &format!("{base}/team.tgz"))
        ),
    );
    let fake = fake_ntn(route_script(&cases));
    let _env = fake.env();
    let root = download_notion_url("notion://packs/pack-team").expect("download locked pack");
    assert_eq!(
        std::fs::read_to_string(root.join("SKILL.md")).unwrap(),
        "team pack skill body\n"
    );
    let calls = fake.calls();
    assert!(
        calls.iter().any(|c| c[1] == "/v1/ai/plugins"),
        "calls={calls:?}"
    );
    assert!(
        calls.iter().any(|c| c[1] == "/v1/ai/plugins/pack-team"),
        "calls={calls:?}"
    );
    std::fs::remove_dir_all(root.parent().unwrap_or(&root)).ok();
}

#[cfg(unix)]
#[test]
fn fails_when_locked_pack_is_no_longer_in_workspace() {
    let fake = fake_ntn(route_script(&json_case(
        "/v1/ai/plugins",
        &list_response(json!([]), false, None),
    )));
    let _env = fake.env();
    let err = download_notion_url("notion://packs/pack-gone").expect_err("pack gone");
    assert_eq!(err.message, "No matching Notion packs found for: pack-gone");
}

#[cfg(unix)]
#[test]
fn downloads_locked_skill_page_through_fresh_ntn_directory_url() {
    let archive = make_tgz(&[("SKILL.md", "page skill body\n")]);
    let (base, _requests) = spawn_archive_server(archive);
    let fake = fake_ntn(route_script(&json_case(
        &format!("/v1/ai/skills/{PAGE_ID}"),
        &directory_json(PAGE_ID, "p2", &format!("{base}/page.tgz")),
    )));
    let _env = fake.env();
    let root = download_notion_url("https://www.notion.so/c169bd0a546a45d48344ffacad25d763")
        .expect("download locked page");
    assert_eq!(
        std::fs::read_to_string(root.join("SKILL.md")).unwrap(),
        "page skill body\n"
    );
    let calls = fake.calls();
    assert_eq!(calls.len(), 1, "calls={calls:?}");
    assert_eq!(calls[0][1], format!("/v1/ai/skills/{PAGE_ID}"));
    std::fs::remove_dir_all(root.parent().unwrap_or(&root)).ok();
}

#[test]
fn leaves_other_urls_to_plain_download_without_calling_ntn() {
    let fake = fake_ntn("exit 99\n".into());
    let _env = fake.env();
    // upstream: downloadNotionUrl returns null for non-Notion URLs; the Rust stub
    // returns Result<PathBuf>, so plain-URL handling is an Err with no ntn call.
    let result = download_notion_url("https://example.com/skill.md");
    assert!(
        result.is_err(),
        "expected plain-download fallback error, got {result:?}"
    );
    assert!(
        fake.calls().is_empty(),
        "ntn must not be called: {:?}",
        fake.calls()
    );
}

// ---------- CLI via run_cli PATH override ----------

#[cfg(unix)]
#[test]
fn cli_lists_packs_from_fake_ntn_on_path() {
    let cases = format!(
        "{}{}",
        json_case("/v1/users/me", &me_response(json!("Acme HQ"))),
        json_case(
            "/v1/ai/plugins",
            &list_response(
                json!([
                    pack_json(">tO?", "Company-wide", Some(""), A64),
                    pack_json(
                        "6be44900-5769-4e54-ba7e-a6411285f214",
                        "Draft Skills",
                        Some("Draft plugin pack"),
                        B64
                    ),
                ]),
                false,
                None,
            )
        ),
    );
    let fake = fake_ntn(route_script(&cases));
    let env = fake.cli_env();
    let project = tempfile::tempdir().unwrap();
    let result = run_cli(
        &["add", "notion", "--list"],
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
        result.stdout.contains("Company-wide"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("Draft Skills"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("Draft plugin pack"),
        "stdout={}",
        result.stdout
    );
    let calls = fake.calls();
    assert!(
        calls.iter().any(|c| c
            == &[
                "api",
                "/v1/ai/plugins",
                "page_size==100",
                "--notion-version",
                "2026-03-11"
            ]),
        "calls={calls:?}"
    );
    // --list installs nothing.
    assert!(!project.path().join("skills-lock.json").exists());
}

#[test]
fn cli_explains_how_to_get_ntn_when_it_is_not_installed() {
    let empty_bin = tempfile::tempdir().unwrap();
    let env = env_of(&[("PATH", &empty_bin.path().to_string_lossy())]);
    let project = tempfile::tempdir().unwrap();
    let result = run_cli(
        &["add", "notion", "--list"],
        Some(project.path()),
        Some(&env),
        None,
        None,
    );
    assert_ne!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains("Notion CLI (ntn) is required"),
        "output={combined}"
    );
    assert!(combined.contains("ntn login"), "output={combined}");
}
