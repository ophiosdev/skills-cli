mod common;
use common::*;
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::Command;

fn file_url(path: &Path) -> String {
    format!("file://{}", path.display())
}

// Fixture attributes keep cloned text files as LF on every platform.
fn read_text(path: &Path) -> String {
    fs::read_to_string(path).unwrap()
}

const SKILL_MD: &str = "---\nname: alpha\ndescription: alpha\n---\n# alpha\n";
// Six levels down, past where discovery walks, as getsentry/toolkit keeps sentry-cli.
const REAL_DIR: &str = "packages/cli/plugins/x/skills/alpha";
// The folder discovery does find: every entry links into REAL_DIR.
const ALIAS_DIR: &str = "packages/cli/.cursor/skills/alpha";
const SOURCE: &str = "https://git.example.com/acme/skills.git";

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
        write_file(&repo.join(REAL_DIR).join("SKILL.md"), SKILL_MD);
        write_file(
            &repo
                .join(REAL_DIR)
                .join(format!("references{MAIN_SEPARATOR}a.md")),
            "a\n",
        );
        // Fixture Markdown uses LF on every platform.
        write_file(&repo.join(".gitattributes"), "*.md text eol=lf\n");
        fs::create_dir_all(repo.join(ALIAS_DIR)).unwrap();
        #[cfg(unix)]
        {
            symlink(
                format!("..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}plugins{MAIN_SEPARATOR}x{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"),
                repo.join(ALIAS_DIR).join("SKILL.md"),
            )
            .unwrap();
            symlink(
                format!("..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}plugins{MAIN_SEPARATOR}x{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}references"),
                repo.join(ALIAS_DIR).join("references"),
            )
            .unwrap();
        }
        let fx = Self {
            repo_url: file_url(&repo),
            _root: root,
            root_path,
            project,
            repo,
        };
        fx.git(&["init", "-q"]);
        fx.git(&["add", "."]);
        fx.git(&["commit", "-q", "-m", "skills"]);
        fs::create_dir_all(fx.project.join(".claude")).unwrap();
        fx
    }

    fn git(&self, args: &[&str]) {
        let out = Command::new("git")
            .args(["-c", "user.name=t", "-c", "user.email=t@t"])
            .args(args)
            .current_dir(&self.repo)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "git {args:?}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
    }

    fn installed(&self) -> PathBuf {
        self.project.join(format!(
            ".claude{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
        ))
    }

    fn lock_path(&self) -> PathBuf {
        self.project.join("skills-lock.json")
    }

    fn locked_skill_path(&self) -> String {
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(self.lock_path()).unwrap())
            .unwrap()["skills"]["alpha"]["skillPath"]
            .as_str()
            .unwrap()
            .to_string()
    }

    /// What `add` leaves behind when given the real folder's URL.
    fn install_from_real_folder(&self, computed_hash: &str, source: &str) {
        write_file(&self.installed().join("SKILL.md"), SKILL_MD);
        write_file(
            &self
                .installed()
                .join(format!("references{MAIN_SEPARATOR}a.md")),
            "a\n",
        );
        let entry = serde_json::json!({
            "source": source,
            "sourceUrl": source,
            "sourceType": "git",
            "skillPath": format!("{REAL_DIR}/SKILL.md"),
            "computedHash": computed_hash,
        });
        write_file(
            &self.lock_path(),
            &serde_json::json!({"version": 2, "skills": {"alpha": entry}}).to_string(),
        );
    }

    fn generic_env(&self) -> std::collections::HashMap<String, String> {
        env_of(&[
            ("GIT_CONFIG_COUNT", "1"),
            (
                "GIT_CONFIG_KEY_0",
                &format!("url.{}.insteadOf", self.repo_url),
            ),
            ("GIT_CONFIG_VALUE_0", SOURCE),
        ])
    }

    fn real_hash(&self) -> String {
        skills::lock::local::compute_skill_folder_hash(&self.repo.join(REAL_DIR)).unwrap()
    }
}

// A clone on Windows checks the links out as plain files, so there is no link folder to refuse.
#[cfg(unix)]
#[test]
fn add_installs_the_link_folder_with_the_files_it_links_to() {
    let fx = Fx::new();
    let result = run_cli(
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
    assert_eq!(result.exit_code, 0, "{}", result.stderr);
    assert_eq!(read_text(&fx.installed().join("SKILL.md")), SKILL_MD);
    assert_eq!(
        read_text(
            &fx.installed()
                .join(format!("references{MAIN_SEPARATOR}a.md"))
        ),
        "a\n"
    );
    assert_eq!(fx.locked_skill_path(), format!("{ALIAS_DIR}/SKILL.md"));
}

#[test]
fn update_leaves_an_unchanged_skill_at_its_locked_real_folder() {
    let fx = Fx::new();
    let hash = fx.real_hash();
    fx.install_from_real_folder(&hash, &fx.repo_url.clone());
    let result = run_cli(&["update", "-y"], Some(&fx.project), None, None, None);
    assert_eq!(result.exit_code, 0);
    assert!(result.stdout.contains("All project skills are up to date"));
    assert_eq!(fx.locked_skill_path(), format!("{REAL_DIR}/SKILL.md"));
    assert_eq!(
        read_text(
            &fx.installed()
                .join(format!("references{MAIN_SEPARATOR}a.md"))
        ),
        "a\n"
    );
}

#[test]
fn update_reinstalls_a_changed_skill_from_its_locked_real_folder() {
    let fx = Fx::new();
    let source = fx.repo_url.clone();
    fx.install_from_real_folder("stale", &source);
    let result = run_cli(&["update", "-y"], Some(&fx.project), None, None, None);
    assert_eq!(result.exit_code, 0);
    assert!(result.stdout.contains("Updated alpha"));
    assert_eq!(fx.locked_skill_path(), format!("{REAL_DIR}/SKILL.md"));
    assert_eq!(read_text(&fx.installed().join("SKILL.md")), SKILL_MD);
    assert_eq!(
        read_text(
            &fx.installed()
                .join(format!("references{MAIN_SEPARATOR}a.md"))
        ),
        "a\n"
    );
}

#[test]
fn generic_git_host_update_leaves_an_unchanged_skill_at_its_locked_real_folder() {
    let fx = Fx::new();
    let hash = fx.real_hash();
    fx.install_from_real_folder(&hash, SOURCE);
    let env = fx.generic_env();
    let result = run_cli(&["update", "-y"], Some(&fx.project), Some(&env), None, None);
    assert_eq!(result.exit_code, 0);
    assert_eq!(fx.locked_skill_path(), format!("{REAL_DIR}/SKILL.md"));
    assert_eq!(
        read_text(
            &fx.installed()
                .join(format!("references{MAIN_SEPARATOR}a.md"))
        ),
        "a\n"
    );
}

#[test]
fn generic_git_host_update_reinstalls_a_changed_skill_from_its_locked_real_folder() {
    let fx = Fx::new();
    fx.install_from_real_folder("stale", SOURCE);
    let env = fx.generic_env();
    let result = run_cli(&["update", "-y"], Some(&fx.project), Some(&env), None, None);
    assert_eq!(result.exit_code, 0);
    assert!(result.stdout.contains("Updated alpha"));
    assert_eq!(fx.locked_skill_path(), format!("{REAL_DIR}/SKILL.md"));
    assert_eq!(read_text(&fx.installed().join("SKILL.md")), SKILL_MD);
    assert_eq!(
        read_text(
            &fx.installed()
                .join(format!("references{MAIN_SEPARATOR}a.md"))
        ),
        "a\n"
    );
}

#[test]
fn global_update_leaves_an_unchanged_skill_at_its_locked_real_folder() {
    let fx = Fx::new();
    let home = fx.root_path.join("home");
    let global_installed = home.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    let global_lock_path = home.join(format!(
        ".local{MAIN_SEPARATOR}state{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.skill-lock.json"
    ));
    let hash = fx.real_hash();
    // What a global `add` leaves behind when given the real folder's URL.
    write_file(&global_installed.join("SKILL.md"), SKILL_MD);
    write_file(
        &global_installed.join(format!("references{MAIN_SEPARATOR}a.md")),
        "a\n",
    );
    let now = "2026-01-01T00:00:00.000Z";
    let entry = serde_json::json!({
        "source": fx.repo_url,
        "sourceType": "git",
        "sourceUrl": fx.repo_url,
        "skillPath": format!("{REAL_DIR}/SKILL.md"),
        "skillFolderHash": hash,
        "installedAt": now,
        "updatedAt": now,
    });
    write_file(
        &global_lock_path,
        &serde_json::json!({"version": 3, "skills": {"alpha": entry}}).to_string(),
    );

    let env = env_of(&[
        ("HOME", home.to_str().unwrap()),
        ("USERPROFILE", home.to_str().unwrap()),
    ]);
    let result = run_cli(
        &["update", "-g", "-y"],
        Some(&fx.project),
        Some(&env),
        None,
        None,
    );

    assert_eq!(result.exit_code, 0);
    assert!(result.stdout.contains("All global skills are up to date"));
    let global_locked_path =
        serde_json::from_str::<serde_json::Value>(&fs::read_to_string(&global_lock_path).unwrap())
            .unwrap()["skills"]["alpha"]["skillPath"]
            .as_str()
            .unwrap()
            .to_string();
    assert_eq!(global_locked_path, format!("{REAL_DIR}/SKILL.md"));
    assert_eq!(
        read_text(&global_installed.join(format!("references{MAIN_SEPARATOR}a.md"))),
        "a\n"
    );
}
