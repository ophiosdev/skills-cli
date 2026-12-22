mod common;
use common::*;
use std::fs;
use std::io::{Read, Write};
use std::net::TcpListener;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn file_url(path: &Path) -> String {
    format!("file://{}", path.display())
}

/// Minimal HTTP/1.1 server on a thread, mirroring the upstream `createServer` fixture.
struct WkServer {
    url: String,
    version: Arc<Mutex<String>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl WkServer {
    fn start(skill: &str, description: &str) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let version = Arc::new(Mutex::new("v1".to_string()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_version = version.clone();
        let thread_shutdown = shutdown.clone();
        let skill_name = skill.to_string();
        let index_body = serde_json::json!({
            "skills": [{"name": skill, "description": description, "files": ["SKILL.md"]}]
        })
        .to_string();
        let handle = std::thread::spawn(move || loop {
            if thread_shutdown.load(Ordering::Relaxed) {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut buf: Vec<u8> = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                buf.extend_from_slice(&chunk[..n]);
                                if buf.windows(4).any(|w| w == b"\r\n\r\n") {
                                    break;
                                }
                            }
                        }
                    }
                    let req = String::from_utf8_lossy(&buf);
                    let path = req.split_whitespace().nth(1).unwrap_or("").to_string();
                    let (status, ctype, body) = if path == "/.well-known/agent-skills/index.json" {
                        (200, "application/json", index_body.clone())
                    } else if path == format!("/.well-known/agent-skills/{skill_name}/SKILL.md") {
                        (
                            200,
                            "text/plain",
                            format!(
                                "---\nname: alpha\ndescription: alpha\n---\n{}\n",
                                thread_version
                                    .lock()
                                    .unwrap_or_else(|e| e.into_inner())
                                    .clone()
                            ),
                        )
                    } else {
                        (404, "text/plain", String::new())
                    };
                    let resp = format!(
                        "HTTP/1.1 {status} X\r\nContent-Type: {ctype}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                        body.len()
                    );
                    let _ = stream.write_all(resp.as_bytes());
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(10));
                }
                Err(_) => {
                    std::thread::sleep(Duration::from_millis(10));
                }
            }
        });
        Self {
            url: format!("http://127.0.0.1:{port}"),
            version,
            shutdown,
            handle: Some(handle),
        }
    }

    fn set_version(&self, v: &str) {
        *self.version.lock().unwrap_or_else(|e| e.into_inner()) = v.to_string();
    }
}

impl Drop for WkServer {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}

// #1718: update refreshes a skill where it is installed and adds no agent links.
struct Fx {
    _root: tempfile::TempDir,
    root_path: PathBuf,
    project: PathBuf,
    repo: PathBuf,
    repo_url: String,
}

impl Fx {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let root_path = root.path().to_path_buf();
        let project = root_path.join("project");
        let repo = root_path.join("repo");
        let fx = Self {
            repo_url: file_url(&repo),
            _root: root,
            root_path,
            project,
            repo,
        };
        fs::create_dir_all(fx.repo.join(format!("skills{MAIN_SEPARATOR}alpha"))).unwrap();
        let out = Command::new("git")
            .args(["init", "-q"])
            .current_dir(&fx.repo)
            .output()
            .unwrap();
        assert!(out.status.success());
        fx.publish("v1");
        fs::create_dir_all(fx.project.join(".claude")).unwrap();
        fx
    }

    fn publish(&self, body: &str) {
        write_file(
            &self.repo.join(format!(
                "skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
            )),
            &format!("---\nname: alpha\ndescription: alpha\n---\n{body}\n"),
        );
        for args in [&["add", "."][..], &["commit", "-q", "-m", body][..]] {
            let out = Command::new("git")
                .args(["-c", "user.name=t", "-c", "user.email=t@t"])
                .args(args)
                .current_dir(&self.repo)
                .output()
                .unwrap();
            assert!(
                out.status.success(),
                "{}",
                String::from_utf8_lossy(&out.stderr)
            );
        }
    }

    fn add(&self, flags: &[&str]) -> CliResult {
        let mut args = vec![
            "add",
            &self.repo_url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "universal",
            "-y",
        ];
        args.extend_from_slice(flags);
        run_cli(&args, Some(&self.project), None, None, None)
    }

    /// Install, let a new agent appear in the project, then update to v2.
    fn update_after_new_agent(&self) {
        fs::create_dir_all(self.project.join(".continue")).unwrap();
        self.publish("v2");
        assert_eq!(
            run_cli(&["update", "-y"], Some(&self.project), None, None, None).exit_code,
            0
        );
    }

    fn skill_md(&self, dir: &str) -> String {
        fs::read_to_string(self.project.join(dir).join("SKILL.md")).unwrap()
    }

    #[cfg(unix)]
    fn link_outside_skills_dir(&self, agent_dir: &str, with_skill_md: bool) -> (PathBuf, PathBuf) {
        let outside = self.root_path.join("outside");
        let external_skill = outside.join("alpha");
        write_file(&external_skill.join("sentinel.txt"), "keep me\n");
        if with_skill_md {
            write_file(
                &external_skill.join("SKILL.md"),
                "---\nname: alpha\ndescription: external\n---\nexternal sentinel\n",
            );
        }
        fs::create_dir_all(self.project.join(agent_dir)).unwrap();
        symlink(&outside, self.project.join(agent_dir).join("skills")).unwrap();
        (outside, external_skill)
    }
}

#[test]
fn refreshes_the_shared_copy_without_linking_newly_detected_agents() {
    let fx = Fx::new();
    assert_eq!(fx.add(&[]).exit_code, 0);
    fx.update_after_new_agent();
    assert!(!fx
        .project
        .join(format!(
            ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert!(fs::symlink_metadata(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )))
    .unwrap()
    .file_type()
    .is_symlink());
    assert!(fx
        .skill_md(&format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .contains("v2"));
}

#[test]
fn refreshes_only_the_agent_folders_that_hold_a_copy() {
    let fx = Fx::new();
    assert_eq!(fx.add(&["--copy"]).exit_code, 0);
    fx.update_after_new_agent();
    assert!(!fx
        .project
        .join(format!(
            ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert!(!fs::symlink_metadata(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )))
    .unwrap()
    .file_type()
    .is_symlink());
    assert!(fx
        .skill_md(&format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .contains("v2"));
    assert!(fx
        .skill_md(&format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .contains("v2"));
}

#[test]
fn finds_a_renamed_skill_under_its_installed_name() {
    let fx = Fx::new();
    assert_eq!(fx.add(&["--rename", "beta"]).exit_code, 0);
    fx.update_after_new_agent();
    assert!(!fx
        .project
        .join(format!(
            ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"
        ))
        .exists());
    assert!(fx
        .skill_md(&format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"
        ))
        .contains("v2"));
}

#[test]
fn refreshes_a_default_copy_single_agent_install_without_adding_newly_detected_agents() {
    let fx = Fx::new();
    let installed = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_eq!(installed.exit_code, 0, "{}", installed.stderr);
    fx.update_after_new_agent();
    assert!(!fx
        .project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert!(!fx
        .project
        .join(format!(
            ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert!(!fs::symlink_metadata(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )))
    .unwrap()
    .file_type()
    .is_symlink());
    assert!(fx
        .skill_md(&format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .contains("v2"));
}

#[test]
fn refreshes_a_subagent_only_eve_copy_install_without_adding_other_agents() {
    let fx = Fx::new();
    fs::create_dir_all(fx.project.join(format!(
        "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research"
    )))
    .unwrap();
    write_file(
        &fx.project.join("package.json"),
        &serde_json::json!({"dependencies": {"eve": "1"}}).to_string(),
    );
    let installed = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "eve",
            "--subagent",
            "research",
            "--copy",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_eq!(installed.exit_code, 0, "{}", installed.stderr);
    fx.update_after_new_agent();
    assert!(!fx
        .project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert!(!fx
        .project
        .join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert!(!fx
        .project
        .join(format!(
            ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert!(!fx
        .project
        .join(format!("agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"))
        .exists());
    assert!(fx
        .skill_md(&format!("agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}research{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"))
        .contains("v2"));
}

#[test]
fn refreshes_a_root_only_eve_install_alongside_universal_without_adding_other_agents() {
    let fx = Fx::new();
    fs::create_dir_all(fx.project.join("agent")).unwrap();
    write_file(
        &fx.project.join("package.json"),
        &serde_json::json!({"dependencies": {"eve": "1"}}).to_string(),
    );
    let installed = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "eve",
            "universal",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_eq!(installed.exit_code, 0, "{}", installed.stderr);
    fx.update_after_new_agent();
    assert!(!fx
        .project
        .join(format!(
            ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert!(fx
        .skill_md(&format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .contains("v2"));
    assert!(fx
        .skill_md(&format!("agent{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"))
        .contains("v2"));
}

#[test]
fn refreshes_independent_copies_for_well_known_copy_installs() {
    let fx = Fx::new();
    let server = WkServer::start("alpha", "alpha");
    let installed = run_cli_async(
        &[
            "add",
            &server.url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "universal",
            "--copy",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
    );
    assert_eq!(
        installed.exit_code, 0,
        "{}{}",
        installed.stdout, installed.stderr
    );

    fs::create_dir_all(fx.project.join(".continue")).unwrap();
    server.set_version("v2");
    let updated = run_cli_async(&["update", "-p", "-y"], Some(&fx.project), None, None);
    assert_eq!(updated.exit_code, 0, "{}{}", updated.stdout, updated.stderr);

    assert!(!fx
        .project
        .join(format!(
            ".continue{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .exists());
    assert!(!fs::symlink_metadata(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )))
    .unwrap()
    .file_type()
    .is_symlink());
    assert!(fx
        .skill_md(&format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .contains("v2"));
    assert!(fx
        .skill_md(&format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .contains("v2"));
}

#[cfg(unix)]
fn ignores_a_symlinked_undetected_agent_parent(with_skill_md: bool) {
    let fx = Fx::new();
    assert_eq!(fx.add(&["--copy"]).exit_code, 0);
    let (_outside, external_skill) = fx.link_outside_skills_dir(".aider-desk", with_skill_md);

    fx.publish("v2");
    let updated = run_cli(&["update", "-p", "-y"], Some(&fx.project), None, None, None);
    assert_eq!(updated.exit_code, 0, "{}{}", updated.stdout, updated.stderr);

    assert!(fx
        .skill_md(&format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .contains("v2"));
    assert!(fx
        .skill_md(&format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .contains("v2"));
    assert_eq!(
        fs::read_to_string(external_skill.join("sentinel.txt")).unwrap(),
        "keep me\n"
    );
    if with_skill_md {
        assert!(fs::read_to_string(external_skill.join("SKILL.md"))
            .unwrap()
            .contains("external sentinel"));
    } else {
        assert!(!external_skill.join("SKILL.md").exists());
    }
}

#[cfg(unix)]
#[test]
fn ignores_a_symlinked_undetected_agent_parent_pointing_outside_with_skill_md() {
    ignores_a_symlinked_undetected_agent_parent(true);
}

#[cfg(unix)]
#[test]
fn ignores_a_symlinked_undetected_agent_parent_pointing_outside_without_skill_md() {
    ignores_a_symlinked_undetected_agent_parent(false);
}

#[cfg(unix)]
#[test]
fn does_not_select_an_escaped_symlinked_agent_copy_even_when_no_other_copy_exists() {
    let fx = Fx::new();
    let installed = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "--copy",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_eq!(installed.exit_code, 0, "{}", installed.stderr);
    let _ = fs::remove_dir_all(fx.project.join(format!(
        ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )));
    let (_outside, external_skill) = fx.link_outside_skills_dir(".aider-desk", true);

    fx.publish("v2");
    let updated = run_cli(&["update", "-p", "-y"], Some(&fx.project), None, None, None);
    assert_eq!(updated.exit_code, 0, "{}{}", updated.stdout, updated.stderr);

    assert_eq!(
        fs::read_to_string(external_skill.join("sentinel.txt")).unwrap(),
        "keep me\n"
    );
    assert!(fs::read_to_string(external_skill.join("SKILL.md"))
        .unwrap()
        .contains("external sentinel"));
}

#[test]
fn does_not_overwrite_arbitrary_non_skill_files_or_directories_in_undetected_agent_paths() {
    let fx = Fx::new();
    assert_eq!(fx.add(&["--copy"]).exit_code, 0);

    let non_skill_dir = fx.project.join(format!(
        ".aider-desk{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    write_file(&non_skill_dir.join("notes.txt"), "not a skill\n");

    let regular_file = fx
        .project
        .join(format!(".goose{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"));
    write_file(&regular_file, "plain file\n");

    fx.publish("v2");
    let updated = run_cli(&["update", "-p", "-y"], Some(&fx.project), None, None, None);
    assert_eq!(updated.exit_code, 0, "{}{}", updated.stdout, updated.stderr);

    assert!(fx
        .skill_md(&format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .contains("v2"));
    assert_eq!(
        fs::read_to_string(non_skill_dir.join("notes.txt")).unwrap(),
        "not a skill\n"
    );
    assert!(!non_skill_dir.join("SKILL.md").exists());
    assert!(fs::symlink_metadata(&regular_file).unwrap().is_file());
    assert_eq!(fs::read_to_string(&regular_file).unwrap(), "plain file\n");
}

#[cfg(unix)]
#[test]
fn does_not_follow_a_symlinked_eve_skills_parent_outside_the_project() {
    let fx = Fx::new();
    assert_eq!(fx.add(&[]).exit_code, 0);
    let (outside, external_skill) = fx.link_outside_skills_dir("agent", true);
    write_file(&outside.join("alpha.md"), "external eve flat\n");

    fx.publish("v2");
    let updated = run_cli(&["update", "-p", "-y"], Some(&fx.project), None, None, None);
    assert_eq!(updated.exit_code, 0, "{}{}", updated.stdout, updated.stderr);

    assert!(fx
        .skill_md(&format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .contains("v2"));
    assert_eq!(
        fs::read_to_string(external_skill.join("sentinel.txt")).unwrap(),
        "keep me\n"
    );
    assert!(fs::read_to_string(external_skill.join("SKILL.md"))
        .unwrap()
        .contains("external sentinel"));
    assert_eq!(
        fs::read_to_string(outside.join("alpha.md")).unwrap(),
        "external eve flat\n"
    );
}

#[cfg(unix)]
#[test]
fn does_not_follow_a_symlinked_canonical_skills_parent_outside_the_project() {
    let fx = Fx::new();
    let installed = run_cli(
        &[
            "add",
            &fx.repo_url,
            "--skill",
            "alpha",
            "-a",
            "claude-code",
            "-y",
        ],
        Some(&fx.project),
        None,
        None,
        None,
    );
    assert_eq!(installed.exit_code, 0, "{}", installed.stderr);
    let (_outside, external_skill) = fx.link_outside_skills_dir(".agents", true);

    fx.publish("v2");
    let updated = run_cli(&["update", "-p", "-y"], Some(&fx.project), None, None, None);
    assert_eq!(updated.exit_code, 0, "{}{}", updated.stdout, updated.stderr);

    assert!(fx
        .skill_md(&format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
        .contains("v2"));
    assert_eq!(
        fs::read_to_string(external_skill.join("sentinel.txt")).unwrap(),
        "keep me\n"
    );
    assert!(fs::read_to_string(external_skill.join("SKILL.md"))
        .unwrap()
        .contains("external sentinel"));
}
