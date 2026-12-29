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
mod common;
use skills::commands::use_::{
    build_use_prompt, launch_agent_interactively, materialize_use_skill, parse_use_options,
    BuildUsePromptInput, UseSkill,
};
use skills::types::AgentType;
use std::collections::HashMap;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::sync::{Arc, Mutex};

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

fn old_path() -> String {
    std::env::var("PATH").unwrap_or_default()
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
        ("PATH", &path_prepended(bin, &old_path())),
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
    capture_server_paths(move |req| {
        let path = req.path.split('?').next().unwrap_or("").to_string();
        let hit = routes.iter().find(|r| {
            if let Some(prefix) = r.key.strip_suffix('*') {
                path.starts_with(prefix)
            } else {
                r.key == path
            }
        });
        match hit {
            Some(r) => {
                Resp::bytes(r.status, r.body.clone()).with_header("content-type", r.content_type)
            }
            None => Resp::text(404, "not found").with_header("content-type", "text/plain"),
        }
    })
}

fn request_paths(requests: &Arc<Mutex<Vec<String>>>) -> Vec<String> {
    requests
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .iter()
        .map(|t| t.split('?').next().unwrap_or("").to_string())
        .collect()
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
    let root = tempfile::tempdir().unwrap();
    let support_dir = root.path().join("my-skill");
    let support_path = support_dir.to_string_lossy();
    let prompt = build_use_prompt(&BuildUsePromptInput {
        skill_md: "# Skill".into(),
        support_dir: Some(support_dir.clone()),
        has_supporting_files: true,
    });
    assert_eq!(
        prompt,
        format!(
            "You are being given a Skill to execute for the user's next request.\n\n\
         Use the following SKILL.md as your instructions:\n\n\
         <SKILL.md>\n# Skill\n</SKILL.md>\n\n\
         Supporting files for this skill were downloaded to:\n\
         {support_path}\n\n\
         When the SKILL.md references relative paths, read them from that directory.\n"
        )
    );
    assert!(prompt.contains(support_path.as_ref()));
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

#[cfg(unix)]
#[test]
fn starts_claude_code_interactively_with_prompt_argument() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    let log = root.path().join("agent.log");
    write_fake_agent(&bin, "claude", 0);
    let _env = EnvOverride::new(&[
        ("PATH", path_prepended(&bin, &old_path())),
        ("FAKE_AGENT_LOG", log.to_string_lossy().into_owned()),
    ]);
    let code = launch_agent_interactively(AgentType::ClaudeCode, "prompt body").expect("launch");
    assert_eq!(code, 0);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "prompt body");
}

#[cfg(unix)]
#[test]
fn starts_codex_interactively_with_prompt_argument() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    let log = root.path().join("agent.log");
    write_fake_agent(&bin, "codex", 0);
    let _env = EnvOverride::new(&[
        ("PATH", path_prepended(&bin, &old_path())),
        ("FAKE_AGENT_LOG", log.to_string_lossy().into_owned()),
    ]);
    let code = launch_agent_interactively(AgentType::Codex, "prompt body").expect("launch");
    assert_eq!(code, 0);
    assert_eq!(std::fs::read_to_string(&log).unwrap(), "prompt body");
}

#[cfg(unix)]
#[test]
fn returns_nonzero_agent_exit_codes() {
    let root = tempfile::tempdir().unwrap();
    let bin = root.path().join("bin");
    let log = root.path().join("agent.log");
    write_fake_agent(&bin, "codex", 37);
    let _env = EnvOverride::new(&[
        ("PATH", path_prepended(&bin, &old_path())),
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
        ("PATH", path_prepended(&bin, &old_path())),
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
    assert_stdout_contains(&result, "# healthy");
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
fn cli_honors_at_skill_fragment_selector_on_well_known_url() {
    let (base, requests) = spawn_recording_server(wellknown_routes());
    let project = tempfile::tempdir().unwrap();
    let result = run_cli(
        &["use", &format!("{base}#@he%61lthy")],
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
    assert_stdout_contains(&result, "# healthy");
    let support_dir = extract_support_dir(&result.stdout).expect("support dir printed");
    std::fs::remove_dir_all(Path::new(&support_dir).parent().unwrap()).ok();
    let paths = request_paths(&requests);
    assert!(
        !paths
            .iter()
            .any(|p| p == "/.well-known/agent-skills/broken/reference.txt"),
        "broken reference must not be fetched: {paths:?}"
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
    assert_stdout_contains(&result, "Direct archive body.");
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
    assert_stderr_contains(&result, "HTTP 429");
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
    assert_stdout_contains(&result, "You are being given a Skill");
    assert_stdout_contains(&result, "Single skill body.");
    assert!(
        !result.stdout.contains('\u{2588}'),
        "no logo block: {}",
        result.stdout
    );
    assert_stdout_not_contains(&result, "skills add");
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
    assert_stderr_contains(&result, "one");
    assert_stderr_contains(&result, "two");
    assert_stderr_contains(&result, "--skill one");

    // Values a shell could act on are left out of the example commands.
    let odd = test_dir.path().join("my $(id) skills");
    write_skill(&odd.join("skills").join("one"), "one", "One.");
    write_skill(&odd.join("skills").join("two"), "two", "Two.");
    let odd = odd.to_string_lossy().into_owned();
    let result = run_cli(&["use", &odd], Some(test_dir.path()), None, None, None);
    assert_stderr_contains(&result, "skills use <source> --skill one");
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
    assert_stdout_contains(&result, "Two.");
    assert_stdout_not_contains(&result, "One.");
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
    assert_stderr_contains(&result, "Conflicting skill selectors");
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
    assert_stderr_contains(&shallow, "No matching skill found");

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
    assert_stdout_contains(&full_depth, "Nested target.");
}

#[test]
fn cli_uses_local_dotted_git_repository_without_dot_slash() {
    let _env_guard = env_lock();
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
    assert_stdout_contains(&result, "Local dotted repo instructions.");
}

// ---------- CLI behavior: agent spawn through fake executable ----------

#[cfg(unix)]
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
    assert_stdout_contains(&result, "Unknown command: prompt");
}

#[test]
fn cli_does_not_register_run_as_command_alias() {
    let test_dir = tempfile::tempdir().unwrap();
    let src = test_dir.path().to_string_lossy().into_owned();
    let result = run_cli(&["run", &src], Some(test_dir.path()), None, None, None);
    assert_stdout_contains(&result, "Unknown command: run");
}

#[test]
fn finds_the_program_behind_a_windows_cmd_shim() {
    use skills::commands::use_::resolve_command_shim;
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    // npm's shim for a script, and pnpm's for an .exe such as Claude Code's.
    write_file(
        &dir.join("codex.cmd"),
        r#"IF EXIST "%dp0%\node.exe" (
  SET "_prog=%dp0%\node.exe"
) ELSE (
  SET "_prog=node"
)
endLocal & goto #_undefined_# 2>NUL || title %COMSPEC% & "%_prog%"  "%dp0%\node_modules\agent\cli.js" %*"#,
    );
    write_file(
        &dir.join("claude.cmd"),
        r#"@"%~dp0\node_modules\agent\claude.exe"   %*"#,
    );
    write_file(&dir.join("other.cmd"), "@echo off");
    let package = dir.join("node_modules").join("agent");
    let quoted = format!("\"{}\"", dir.display());
    for path in [dir.as_os_str(), quoted.as_ref()] {
        assert_eq!(
            resolve_command_shim("codex", path),
            (PathBuf::from("node"), vec![package.join("cli.js")])
        );
        assert_eq!(
            resolve_command_shim("claude", path),
            (package.join("claude.exe"), vec![])
        );
    }
    let path = dir.as_os_str();
    for command in ["other", "absent"] {
        assert_eq!(
            resolve_command_shim(command, path),
            (PathBuf::from(command), vec![])
        );
    }
    write_file(&dir.join("node.exe"), "");
    assert_eq!(resolve_command_shim("codex", path).0, dir.join("node.exe"));
    write_file(&dir.join("claude.exe"), "");
    assert_eq!(
        resolve_command_shim("claude", path),
        (PathBuf::from("claude"), vec![])
    );
}
