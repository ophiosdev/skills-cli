//!
//! Seam notes (stub shapes in /work/src differ from upstream):
//! - upstream `UseSkill` is a blob/well-known/disk union with `files`/`executables`;
//!   the Rust stub has only {name, skill_md, support_dir, has_supporting_files}.
//!   Materialize tests therefore stage real files in a temp dir and pass it as
//!   `support_dir` (the disk-shaped mapping already used by
//!   tests/installer-nested-symlink.rs), asserting the same on-disk results.
//! - upstream injects a fake `AgentSpawn`; the Rust stub `launch_agent_interactively`
//!   takes no spawn parameter, so spawn cases use a fake agent executable
//!   (`claude`/`codex`/`cursor` shell script on PATH, in-process under an env
//!   lock, plus one CLI case via run_cli PATH override) that records $1.
//! - upstream CLI fetch-mock cases run through run_cli against a recording
//!   TcpListener well-known/archive server instead of global fetch.
use skills::commands::use_::{
    build_use_prompt, launch_agent_interactively, materialize_use_skill, parse_use_options,
    BuildUsePromptInput, UseSkill,
};
use skills::types::AgentType;
use std::collections::HashMap;
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

mod common;
use common::*;

// ---------- helpers ----------

fn parse(args: &[&str]) -> skills::commands::use_::ParseUseOptionsResult {
    parse_use_options(&args.iter().map(|s| (*s).to_string()).collect::<Vec<_>>()).unwrap()
}

fn messages(r: &skills::commands::use_::ParseUseOptionsResult) -> Vec<&str> {
    r.errors.iter().map(|e| e.message.as_str()).collect()
}

fn write_skill(dir: &Path, name: &str, body: &str) -> PathBuf {
    let skill_dir = dir.to_path_buf();
    std::fs::create_dir_all(&skill_dir).unwrap();
    write_file(
        &skill_dir.join("SKILL.md"),
        &format!("---\nname: {name}\ndescription: {name} description\n---\n\n# {name}\n\n{body}\n"),
    );
    skill_dir
}

fn extract_support_dir(stdout: &str) -> Option<String> {
    let marker = "Supporting files for this skill were downloaded to:\n";
    stdout
        .split(marker)
        .nth(1)?
        .split('\n')
        .next()
        .map(|s| s.to_string())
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

fn old_path() -> String {
    std::env::var("PATH").unwrap_or_default()
}

fn chmod_755(_path: &Path) {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(_path, std::fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// Fake agent executable: records argv[1] (the prompt) to $FAKE_AGENT_LOG.
fn write_fake_agent(bin: &Path, name: &str, exit_code: i32) {
    std::fs::create_dir_all(bin).unwrap();
    let script = format!("#!/bin/sh\nprintf '%s' \"$1\" > \"$FAKE_AGENT_LOG\"\nexit {exit_code}\n");
    let path = bin.join(name);
    std::fs::write(&path, script).unwrap();
    chmod_755(&path);
}

fn fake_agent_env(bin: &Path, log: &Path) -> HashMap<String, String> {
    env_of(&[
        ("PATH", &format!("{}:{}", bin.display(), old_path())),
        ("FAKE_AGENT_LOG", &log.to_string_lossy()),
    ])
}

struct Route {
    key: String,
    status: u16,
    body: Vec<u8>,
    content_type: &'static str,
}

fn spawn_recording_server(routes: Vec<Route>) -> (String, Arc<Mutex<Vec<String>>>) {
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
                    let path = target.split('?').next().unwrap_or("").to_string();
                    let hit = routes.iter().find(|r| {
                        if let Some(prefix) = r.key.strip_suffix('*') {
                            path.starts_with(prefix)
                        } else {
                            r.key == path
                        }
                    });
                    let (status, reason, body, ctype) = match hit {
                        Some(r) => (
                            r.status,
                            reason_for(r.status),
                            r.body.clone(),
                            r.content_type,
                        ),
                        None => (404, "Not Found", b"not found".to_vec(), "text/plain"),
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} {reason}\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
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

fn reason_for(status: u16) -> &'static str {
    match status {
        200 => "OK",
        404 => "Not Found",
        429 => "Too Many Requests",
        _ => "Error",
    }
}

fn request_paths(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    requests
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|t| t.split('?').next().unwrap_or("").to_string())
        .collect()
}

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

// ---------- parseUseOptions ----------

#[test]
fn parses_owner_repo_at_skill_as_source() {
    let r = parse(&["vercel-labs/agent-skills@web-design-guidelines"]);
    assert_eq!(r.source, ["vercel-labs/agent-skills@web-design-guidelines"]);
    assert!(r.options.skill.is_none());
    assert_eq!(messages(&r), Vec::<&str>::new());
}

#[test]
fn parses_skill_and_s_selectors() {
    for flag in ["--skill", "-s"] {
        let r = parse(&["vercel-labs/agent-skills", flag, "web-design-guidelines"]);
        assert_eq!(
            r.options.skill.as_deref(),
            Some("web-design-guidelines"),
            "{flag}"
        );
        assert!(r.errors.is_empty(), "{flag}: {:?}", r.errors);
    }
}

#[test]
fn rejects_repeated_skill_selectors_and_unknown_flags() {
    let r = parse(&[
        "vercel-labs/agent-skills",
        "--skill",
        "one",
        "--skill",
        "two",
        "--wat",
    ]);
    assert_eq!(
        messages(&r),
        [
            "Only one --skill value can be provided",
            "Unknown option: --wat"
        ]
    );
}

#[test]
fn parses_openclaw_sources_like_other_github_owners() {
    let r = parse(&["openclaw/skills@demo"]);
    assert_eq!(r.source, ["openclaw/skills@demo"]);
    assert!(r.errors.is_empty());
}

#[test]
fn parses_agent_and_a_values() {
    for (flag, name) in [("--agent", "claude-code"), ("-a", "codex")] {
        let r = parse(&["vercel-labs/agent-skills", flag, name]);
        assert_eq!(
            r.options.agent.as_deref(),
            Some(&[name.to_string()][..]),
            "{flag}"
        );
        assert!(r.errors.is_empty(), "{flag}: {:?}", r.errors);
    }
}

#[test]
fn rejects_wildcard_missing_invalid_and_multiple_agents() {
    let wildcard = parse(&["source", "--agent", "*"]);
    assert_eq!(
        messages(&wildcard),
        ["skills use --agent does not support '*'; specify exactly one agent."]
    );
    let missing = parse(&["source", "--agent", "--skill", "web-design-guidelines"]);
    assert_eq!(messages(&missing), ["--agent requires an agent name"]);
    let invalid = parse(&["source", "--agent", "not-an-agent"]);
    assert_eq!(messages(&invalid), ["Invalid agents: not-an-agent"]);
    let multiple = parse(&["source", "--agent", "claude-code", "codex"]);
    assert_eq!(
        messages(&multiple),
        ["skills use --agent accepts exactly one agent."]
    );
}

// ---------- buildUsePrompt ----------

#[test]
fn prompt_inlines_skill_md_without_support_directory() {
    let prompt = build_use_prompt(&BuildUsePromptInput {
        skill_md: "# Skill\nDo the thing.".into(),
        support_dir: None,
        has_supporting_files: false,
    });
    assert_eq!(
        prompt,
        "You are being given a Skill to execute for the user's next request.\n\n\
         Use the following SKILL.md as your instructions:\n\n\
         <SKILL.md>\n# Skill\nDo the thing.\n</SKILL.md>\n"
    );
    assert!(!prompt.contains("Supporting files for this skill were downloaded to:"));
}

#[test]
fn prompt_includes_support_directory_when_supporting_files_exist() {
    let prompt = build_use_prompt(&BuildUsePromptInput {
        skill_md: "# Skill".into(),
        support_dir: Some(PathBuf::from(format!(
            "{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skills-use-abc{MAIN_SEPARATOR}my-skill"
        ))),
        has_supporting_files: true,
    });
    assert_eq!(
        prompt,
        format!(
            "You are being given a Skill to execute for the user's next request.\n\n\
         Use the following SKILL.md as your instructions:\n\n\
         <SKILL.md>\n# Skill\n</SKILL.md>\n\n\
         Supporting files for this skill were downloaded to:\n\
         {MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skills-use-abc{MAIN_SEPARATOR}my-skill\n\n\
         When the SKILL.md references relative paths, read them from that directory.\n"
        )
    );
    assert!(prompt.contains(&format!(
        "{MAIN_SEPARATOR}tmp{MAIN_SEPARATOR}skills-use-abc{MAIN_SEPARATOR}my-skill"
    )));
    assert!(prompt.contains("When the SKILL.md references relative paths"));
}

#[test]
fn prompt_omits_support_section_when_support_dir_is_none_even_if_flagged() {
    let prompt = build_use_prompt(&BuildUsePromptInput {
        skill_md: "# Skill".into(),
        support_dir: None,
        has_supporting_files: true,
    });
    assert_eq!(
        prompt,
        "You are being given a Skill to execute for the user's next request.\n\n\
         Use the following SKILL.md as your instructions:\n\n\
         <SKILL.md>\n# Skill\n</SKILL.md>\n"
    );
}

// ---------- materializeUseSkill ----------

#[test]
fn materializes_blob_shaped_files_to_skills_use_temp_directory() {
    let src = tempfile::tempdir().unwrap();
    write_file(&src.path().join("SKILL.md"), "# Blob Skill");
    write_file(
        &src.path().join(format!("scripts{MAIN_SEPARATOR}run.sh")),
        "echo hi",
    );
    let skill = UseSkill {
        name: "Blob Skill".into(),
        skill_md: "# Blob Skill".into(),
        support_dir: Some(src.path().to_path_buf()),
        has_supporting_files: true,
    };
    let materialized = materialize_use_skill(&skill).expect("materialize succeeds");
    assert!(
        materialized
            .temp_root
            .to_string_lossy()
            .contains("skills-use-"),
        "tempRoot={}",
        materialized.temp_root.display()
    );
    assert!(materialized.skill_dir.starts_with(&materialized.temp_root));
    assert_eq!(
        materialized
            .skill_dir
            .file_name()
            .unwrap()
            .to_str()
            .unwrap(),
        "blob-skill"
    );
    assert_eq!(
        std::fs::read_to_string(
            materialized
                .skill_dir
                .join(format!("scripts{MAIN_SEPARATOR}run.sh"))
        )
        .unwrap(),
        "echo hi"
    );
    assert_eq!(
        std::fs::read_to_string(materialized.skill_dir.join("SKILL.md")).unwrap(),
        "# Blob Skill"
    );
    assert_eq!(materialized.skill_md, "# Blob Skill");
    assert!(materialized.has_supporting_files);
    std::fs::remove_dir_all(&materialized.temp_root).ok();
}

#[test]
fn materializes_well_known_shaped_files_and_preserves_executable_bit() {
    let src = tempfile::tempdir().unwrap();
    write_file(&src.path().join("SKILL.md"), "# Well Known Skill");
    write_file(&src.path().join("reference.md"), "Reference");
    write_file(
        &src.path().join(format!("scripts{MAIN_SEPARATOR}run.sh")),
        "#!/bin/sh",
    );
    chmod_755(&src.path().join(format!("scripts{MAIN_SEPARATOR}run.sh")));
    let skill = UseSkill {
        name: "Well Known Skill".into(),
        skill_md: "# Well Known Skill".into(),
        support_dir: Some(src.path().to_path_buf()),
        has_supporting_files: true,
    };
    let materialized = materialize_use_skill(&skill).expect("materialize succeeds");
    assert_eq!(
        materialized
            .skill_dir
            .file_name()
            .unwrap()
            .to_str()
            .unwrap(),
        "well-known-skill"
    );
    assert_eq!(
        std::fs::read_to_string(materialized.skill_dir.join("reference.md")).unwrap(),
        "Reference"
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let run_mode = std::fs::metadata(
            materialized
                .skill_dir
                .join(format!("scripts{MAIN_SEPARATOR}run.sh")),
        )
        .unwrap()
        .permissions()
        .mode();
        let ref_mode = std::fs::metadata(materialized.skill_dir.join("reference.md"))
            .unwrap()
            .permissions()
            .mode();
        assert_ne!(run_mode & 0o111, 0, "scripts/run.sh must be executable");
        assert_eq!(ref_mode & 0o111, 0, "reference.md must not be executable");
    }
    assert!(materialized.has_supporting_files);
    std::fs::remove_dir_all(&materialized.temp_root).ok();
}

#[test]
fn materializes_single_skill_md_without_supporting_files() {
    let src = tempfile::tempdir().unwrap();
    write_file(&src.path().join("SKILL.md"), "Only instructions.");
    let skill = UseSkill {
        name: "single-skill".into(),
        skill_md: "Only instructions.".into(),
        support_dir: Some(src.path().to_path_buf()),
        has_supporting_files: false,
    };
    let materialized = materialize_use_skill(&skill).expect("materialize succeeds");
    assert!(!materialized.has_supporting_files);
    assert_eq!(
        std::fs::read_to_string(materialized.skill_dir.join("SKILL.md")).unwrap(),
        "Only instructions."
    );
    std::fs::remove_dir_all(&materialized.temp_root).ok();
}

// ---------- launchAgentInteractively (fake executable on PATH) ----------

#[test]
fn starts_claude_code_interactively_with_prompt_argument() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    let log = root.path().join("agent.log");
    write_fake_agent(&bin, "claude", 0);
    let _env = EnvOverride::new(&[
        ("PATH", format!("{}:{}", bin.display(), old_path())),
        ("FAKE_AGENT_LOG", log.to_string_lossy().into_owned()),
    ]);
    let code = launch_agent_interactively(AgentType::ClaudeCode, "prompt body").expect("launch");
    assert_eq!(code, 0);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "prompt body");
}

#[test]
fn starts_codex_interactively_with_prompt_argument() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    let log = root.path().join("agent.log");
    write_fake_agent(&bin, "codex", 0);
    let _env = EnvOverride::new(&[
        ("PATH", format!("{}:{}", bin.display(), old_path())),
        ("FAKE_AGENT_LOG", log.to_string_lossy().into_owned()),
    ]);
    let code = launch_agent_interactively(AgentType::Codex, "prompt body").expect("launch");
    assert_eq!(code, 0);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "prompt body");
}

#[test]
fn returns_nonzero_agent_exit_codes() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    let log = root.path().join("agent.log");
    write_fake_agent(&bin, "codex", 37);
    let _env = EnvOverride::new(&[
        ("PATH", format!("{}:{}", bin.display(), old_path())),
        ("FAKE_AGENT_LOG", log.to_string_lossy().into_owned()),
    ]);
    let code = launch_agent_interactively(AgentType::Codex, "prompt body").expect("launch");
    assert_eq!(code, 37);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "prompt body");
}

#[test]
fn reports_missing_agent_executables() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("empty-bin");
    std::fs::create_dir_all(&bin).unwrap();
    let log = root.path().join("agent.log");
    let _env = EnvOverride::new(&[
        ("PATH", bin.to_string_lossy().into_owned()),
        ("FAKE_AGENT_LOG", log.to_string_lossy().into_owned()),
    ]);
    let err = launch_agent_interactively(AgentType::ClaudeCode, "prompt body")
        .expect_err("missing claude must be an error");
    assert!(
        err.message.contains("command not found: claude"),
        "message={}",
        err.message
    );
    assert!(!log.exists());
}

#[test]
fn rejects_valid_but_unsupported_agents_without_spawning() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    let log = root.path().join("agent.log");
    write_fake_agent(&bin, "cursor", 0);
    let _env = EnvOverride::new(&[
        ("PATH", format!("{}:{}", bin.display(), old_path())),
        ("FAKE_AGENT_LOG", log.to_string_lossy().into_owned()),
    ]);
    let err = launch_agent_interactively(AgentType::Cursor, "prompt body")
        .expect_err("cursor is unsupported");
    assert_eq!(err.message, "Running Cursor is not supported yet.");
    assert!(!log.exists(), "unsupported agent must never be spawned");
}

// ---------- CLI behavior: well-known / archive (recording server) ----------

fn wellknown_routes() -> Vec<Route> {
    let skills: Vec<serde_json::Value> = ["healthy", "broken"]
        .iter()
        .map(|name| {
            serde_json::json!({
                "name": name,
                "description": format!("{name} skill."),
                "files": ["SKILL.md", "reference.txt"],
            })
        })
        .collect();
    let index = serde_json::json!({ "skills": skills }).to_string();
    let skill =
        |name: &str| format!("---\nname: {name}\ndescription: {name} skill.\n---\n# {name}");
    vec![
        Route {
            key: "/.well-known/agent-skills/index.json".into(),
            status: 200,
            body: index.into_bytes(),
            content_type: "application/json",
        },
        Route {
            key: "/.well-known/agent-skills/healthy/SKILL.md".into(),
            status: 200,
            body: skill("healthy").into_bytes(),
            content_type: "text/markdown",
        },
        Route {
            key: "/.well-known/agent-skills/broken/SKILL.md".into(),
            status: 200,
            body: skill("broken").into_bytes(),
            content_type: "text/markdown",
        },
        Route {
            key: "/.well-known/agent-skills/healthy/reference.txt".into(),
            status: 200,
            body: b"Healthy reference".to_vec(),
            content_type: "text/plain",
        },
        Route {
            key: "/.well-known/agent-skills/broken/reference.txt".into(),
            status: 429,
            body: b"rate limited".to_vec(),
            content_type: "text/plain",
        },
    ]
}

#[test]
fn cli_only_downloads_supporting_files_for_selected_healthy_well_known_skill() {
    let (base, requests) = spawn_recording_server(wellknown_routes());
    let project = tempfile::tempdir().unwrap();
    let result = run_cli(
        &["use", &base, "--skill", "healthy"],
        Some(project.path()),
        None,
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains("# healthy"),
        "stdout={}",
        result.stdout
    );
    let support_dir = extract_support_dir(&result.stdout).expect("support dir printed");
    assert_eq!(
        std::fs::read_to_string(Path::new(&support_dir).join("reference.txt")).unwrap(),
        "Healthy reference"
    );
    std::fs::remove_dir_all(Path::new(&support_dir).parent().unwrap()).ok();
    let paths = request_paths(&requests);
    assert!(
        !paths
            .iter()
            .any(|p| p == "/.well-known/agent-skills/broken/reference.txt"),
        "broken reference must not be fetched: {paths:?}"
    );
    assert!(
        !paths.iter().any(|p| p.is_empty() || p == "/"),
        "page URL itself must not be fetched: {paths:?}"
    );
}

#[test]
fn cli_broken_well_known_skill_reports_429_and_prints_no_prompt() {
    let (base, requests) = spawn_recording_server(wellknown_routes());
    let project = tempfile::tempdir().unwrap();
    let result = run_cli(
        &["use", &base, "--skill", "broken"],
        Some(project.path()),
        None,
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(result.stdout, "");
    assert!(
        result
            .stderr
            .contains("reference.txt\" for skill \"broken\" (HTTP 429)"),
        "stderr={}",
        result.stderr
    );
    let paths = request_paths(&requests);
    assert!(
        !paths
            .iter()
            .any(|p| p == "/.well-known/agent-skills/healthy/reference.txt"),
        "healthy reference must not be fetched: {paths:?}"
    );
    assert!(
        !paths.iter().any(|p| p.is_empty() || p == "/"),
        "page URL itself must not be fetched: {paths:?}"
    );
}

#[test]
fn cli_uses_direct_archive_when_well_known_discovery_misses() {
    let skill_md =
        "---\nname: direct-skill\ndescription: direct-skill description\n---\n\n# direct-skill\n\nDirect archive body.\n";
    let archive = make_tgz(&[("SKILL.md", skill_md), ("reference.md", "Reference")]);
    let (base, _requests) = spawn_recording_server(vec![Route {
        key: "/direct-skill".into(),
        status: 200,
        body: archive,
        content_type: "application/gzip",
    }]);
    let project = tempfile::tempdir().unwrap();
    let direct_url = format!("{base}/direct-skill?signature=secret");
    let result = run_cli(
        &["use", &direct_url],
        Some(project.path()),
        None,
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stdout.contains("Direct archive body."),
        "stdout={}",
        result.stdout
    );
    let support_dir = extract_support_dir(&result.stdout).expect("support dir printed");
    assert_eq!(
        std::fs::read_to_string(Path::new(&support_dir).join("reference.md")).unwrap(),
        "Reference"
    );
    std::fs::remove_dir_all(Path::new(&support_dir).parent().unwrap()).ok();
}

#[test]
fn cli_reports_rate_limited_pack_index_without_downloading_the_page() {
    let (base, requests) = spawn_recording_server(vec![Route {
        key: "/p/example-pack/.well-known/*".into(),
        status: 429,
        body: Vec::new(),
        content_type: "text/plain",
    }]);
    let project = tempfile::tempdir().unwrap();
    let pack_url = format!("{base}/p/example-pack");
    let result = run_cli(&["use", &pack_url], Some(project.path()), None, None, None);
    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stderr.contains("HTTP 429"),
        "stderr={}",
        result.stderr
    );
    let paths = request_paths(&requests);
    assert!(
        paths
            .iter()
            .any(|p| p.starts_with("/p/example-pack/.well-known/")),
        "index must be fetched: {paths:?}"
    );
    assert!(
        !paths.iter().any(|p| p == "/p/example-pack"),
        "pack page must not be downloaded: {paths:?}"
    );
}

// ---------- CLI behavior: local skills ----------

#[test]
fn cli_prints_only_generated_prompt_for_single_local_skill() {
    let test_dir = tempfile::tempdir().unwrap();
    write_skill(
        &test_dir.path().join("single"),
        "single-skill",
        "Single skill body.",
    );
    let src = test_dir.path().to_string_lossy().into_owned();
    let result = run_cli(&["use", &src], Some(test_dir.path()), None, None, None);
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(result.stderr, "");
    assert!(
        result.stdout.contains("You are being given a Skill"),
        "stdout={}",
        result.stdout
    );
    assert!(
        result.stdout.contains("Single skill body."),
        "stdout={}",
        result.stdout
    );
    assert!(
        !result.stdout.contains('\u{2588}'),
        "no logo block: {}",
        result.stdout
    );
    assert!(
        !result.stdout.contains("skills add"),
        "stdout={}",
        result.stdout
    );
}

#[test]
fn cli_includes_temp_directory_only_when_supporting_files_exist() {
    let test_dir = tempfile::tempdir().unwrap();
    let skill_dir = write_skill(
        &test_dir
            .path()
            .join(format!("skills{MAIN_SEPARATOR}with-files")),
        "with-files",
        "Use script.",
    );
    write_file(
        &skill_dir.join(format!("scripts{MAIN_SEPARATOR}run.sh")),
        "echo with-files",
    );
    let src = test_dir.path().to_string_lossy().into_owned();
    let result = run_cli(
        &["use", &src, "--skill", "with-files"],
        Some(test_dir.path()),
        None,
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let support_dir = extract_support_dir(&result.stdout).expect("support dir printed");
    assert_eq!(
        std::fs::read_to_string(
            Path::new(&support_dir).join(format!("scripts{MAIN_SEPARATOR}run.sh"))
        )
        .unwrap(),
        "echo with-files"
    );
    std::fs::remove_dir_all(Path::new(&support_dir).parent().unwrap()).ok();
}

#[test]
fn cli_omits_temp_directory_section_for_skill_with_only_skill_md() {
    let test_dir = tempfile::tempdir().unwrap();
    write_skill(
        &test_dir.path().join("single"),
        "single-skill",
        "Only instructions.",
    );
    let src = test_dir.path().to_string_lossy().into_owned();
    let result = run_cli(&["use", &src], Some(test_dir.path()), None, None, None);
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        !result
            .stdout
            .contains("Supporting files for this skill were downloaded to:"),
        "stdout={}",
        result.stdout
    );
}

#[test]
fn cli_fails_with_available_names_when_multiple_skills_have_no_selector() {
    let test_dir = tempfile::tempdir().unwrap();
    write_skill(
        &test_dir.path().join(format!("skills{MAIN_SEPARATOR}one")),
        "one",
        "One.",
    );
    write_skill(
        &test_dir.path().join(format!("skills{MAIN_SEPARATOR}two")),
        "two",
        "Two.",
    );
    let src = test_dir.path().to_string_lossy().into_owned();
    let result = run_cli(&["use", &src], Some(test_dir.path()), None, None, None);
    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(result.stdout, "");
    assert!(
        result
            .stderr
            .contains("This source contains multiple skills"),
        "stderr={}",
        result.stderr
    );
    assert!(result.stderr.contains("one"), "stderr={}", result.stderr);
    assert!(result.stderr.contains("two"), "stderr={}", result.stderr);
}

#[test]
fn cli_selects_local_skill_with_skill_flag() {
    let test_dir = tempfile::tempdir().unwrap();
    write_skill(
        &test_dir.path().join(format!("skills{MAIN_SEPARATOR}one")),
        "one",
        "One.",
    );
    write_skill(
        &test_dir.path().join(format!("skills{MAIN_SEPARATOR}two")),
        "two",
        "Two.",
    );
    let src = test_dir.path().to_string_lossy().into_owned();
    let result = run_cli(
        &["use", &src, "--skill", "two"],
        Some(test_dir.path()),
        None,
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(result.stdout.contains("Two."), "stdout={}", result.stdout);
    assert!(!result.stdout.contains("One."), "stdout={}", result.stdout);
}

#[test]
fn cli_fails_for_conflicting_at_skill_and_skill_selectors_before_downloading() {
    let test_dir = tempfile::tempdir().unwrap();
    let result = run_cli(
        &[
            "use",
            "vercel-labs/agent-skills@web-design-guidelines",
            "--skill",
            "react-best-practices",
        ],
        Some(test_dir.path()),
        None,
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result.stderr.contains("Conflicting skill selectors"),
        "stderr={}",
        result.stderr
    );
}

#[test]
fn cli_uses_full_depth_to_discover_nested_skills_skipped_by_normal_discovery() {
    let test_dir = tempfile::tempdir().unwrap();
    write_skill(test_dir.path(), "root-skill", "Root.");
    write_skill(
        &test_dir
            .path()
            .join(format!("nested{MAIN_SEPARATOR}target")),
        "target",
        "Nested target.",
    );
    let src = test_dir.path().to_string_lossy().into_owned();

    let shallow = run_cli(
        &["use", &src, "--skill", "target"],
        Some(test_dir.path()),
        None,
        None,
        None,
    );
    assert_eq!(
        shallow.exit_code, 1,
        "stdout={} stderr={}",
        shallow.stdout, shallow.stderr
    );
    assert!(
        shallow.stderr.contains("No matching skill found"),
        "stderr={}",
        shallow.stderr
    );

    let full_depth = run_cli(
        &["use", &src, "--skill", "target", "--full-depth"],
        Some(test_dir.path()),
        None,
        None,
        None,
    );
    assert_eq!(
        full_depth.exit_code, 0,
        "stdout={} stderr={}",
        full_depth.stdout, full_depth.stderr
    );
    assert!(
        full_depth.stdout.contains("Nested target."),
        "stdout={}",
        full_depth.stdout
    );
}

#[test]
fn cli_uses_local_dotted_git_repository_without_dot_slash() {
    let _env_guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let test_dir = tempfile::tempdir().unwrap();
    let repo_dir = test_dir.path().join("example.com");
    write_skill(
        &repo_dir.join("local-skill"),
        "local-skill",
        "Local dotted repo instructions.",
    );
    let git = |args: &[&str]| {
        let status = std::process::Command::new("git")
            .args(args)
            .current_dir(&repo_dir)
            .status()
            .unwrap();
        assert!(status.success(), "git {args:?} failed");
    };
    git(&["init", "-q"]);
    git(&["config", "user.email", "test@example.com"]);
    git(&["config", "user.name", "Test User"]);
    git(&["add", "."]);
    git(&["commit", "-q", "-m", "Add local skill"]);

    let result = run_cli(
        &["use", "example.com"],
        Some(test_dir.path()),
        None,
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert_eq!(result.stderr, "");
    assert!(
        result.stdout.contains("Local dotted repo instructions."),
        "stdout={}",
        result.stdout
    );
}

// ---------- CLI behavior: agent spawn through fake executable ----------

#[test]
fn cli_passes_exact_prompt_to_fake_claude_executable_on_path() {
    let test_dir = tempfile::tempdir().unwrap();
    write_skill(
        &test_dir.path().join("single"),
        "single-skill",
        "Single skill body.",
    );
    let bin = test_dir.path().join("bin");
    let log = test_dir.path().join("claude-argv1.log");
    write_fake_agent(&bin, "claude", 0);
    let env = fake_agent_env(&bin, &log);
    let src = test_dir.path().to_string_lossy().into_owned();
    let result = run_cli(
        &["use", &src, "--agent", "claude-code"],
        Some(test_dir.path()),
        Some(&env),
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 0,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    let passed = std::fs::read_to_string(&log).expect("fake claude must record argv[1]");
    assert!(
        passed.starts_with(
            "You are being given a Skill to execute for the user's next request.\n\n\
             Use the following SKILL.md as your instructions:\n\n<SKILL.md>\n"
        ),
        "passed prompt={passed:?}"
    );
    assert!(passed.contains("Single skill body."), "passed={passed:?}");
    assert!(passed.ends_with("</SKILL.md>\n"), "passed={passed:?}");
}

#[test]
fn cli_rejects_cursor_agent_without_spawning() {
    let test_dir = tempfile::tempdir().unwrap();
    write_skill(
        &test_dir.path().join("single"),
        "single-skill",
        "Single skill body.",
    );
    let bin = test_dir.path().join("bin");
    let log = test_dir.path().join("cursor-argv1.log");
    write_fake_agent(&bin, "cursor", 0);
    let env = fake_agent_env(&bin, &log);
    let src = test_dir.path().to_string_lossy().into_owned();
    let result = run_cli(
        &["use", &src, "--agent", "cursor"],
        Some(test_dir.path()),
        Some(&env),
        None,
        None,
    );
    assert_eq!(
        result.exit_code, 1,
        "stdout={} stderr={}",
        result.stdout, result.stderr
    );
    assert!(
        result
            .stderr
            .contains("Running Cursor is not supported yet."),
        "stderr={}",
        result.stderr
    );
    assert!(!log.exists(), "cursor must never be spawned");
}

// ---------- CLI aliases ----------

#[test]
fn cli_does_not_register_prompt_as_command_alias() {
    let test_dir = tempfile::tempdir().unwrap();
    let result = run_cli(&["prompt"], Some(test_dir.path()), None, None, None);
    assert!(
        result.stdout.contains("Unknown command: prompt"),
        "stdout={}",
        result.stdout
    );
}

#[test]
fn cli_does_not_register_run_as_command_alias() {
    let test_dir = tempfile::tempdir().unwrap();
    let src = test_dir.path().to_string_lossy().into_owned();
    let result = run_cli(&["run", &src], Some(test_dir.path()), None, None, None);
    assert!(
        result.stdout.contains("Unknown command: run"),
        "stdout={}",
        result.stdout
    );
}
