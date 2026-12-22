use skills::agents::installer::{
    install_blob_skill_for_agent, install_skill_for_agent, InstallOptions,
};
use skills::sources::blob::{BlobSkill, SkillSnapshotFile};
use skills::types::{AgentType, InstallMode, Skill};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};

#[cfg(unix)]
use std::os::unix::fs::PermissionsExt;

// upstream fixture: the same skill as a repo folder (clone path) and as a skills.sh
// snapshot (blob path). Both installers must drop the same files:
// metadata.json anywhere, and anything under .git/, __pycache__/, __pypackages__/.
const FILES: &[(&str, &str)] = &[
    (
        "SKILL.md",
        "---\nname: parity-skill\ndescription: Install parity\n---\n# Parity\n",
    ),
    ("metadata.json", "{\"version\":\"1.0.0\"}\n"),
    ("AGENTS.md", "# Agents\n"),
    ("rules/a.md", "# Rule A\n"),
    ("rules/metadata.json", "{}\n"),
    ("scripts/run.py", "print(\"hi\")\n"),
    ("scripts/__pycache__/run.cpython-312.pyc", "bytecode"),
    ("__pypackages__/lib/x.py", "x = 1\n"),
    (".git/HEAD", "ref: refs/heads/main\n"),
];
const EXECUTABLE: &str = "scripts/run.py";

fn expected_files() -> [String; 4] {
    [
        "AGENTS.md".to_string(),
        "SKILL.md".to_string(),
        format!("rules{MAIN_SEPARATOR}a.md"),
        format!("scripts{MAIN_SEPARATOR}run.py"),
    ]
}

fn list_files(dir: &Path) -> Vec<String> {
    fn walk(base: &Path, dir: &Path, out: &mut Vec<String>) {
        let mut paths: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap_or_else(|e| panic!("readdir {}: {e}", dir.display()))
            .map(|e| e.expect("dir entry").path())
            .collect();
        paths.sort();
        for path in paths {
            if path.is_dir() {
                walk(base, &path, out);
            } else if path.is_file() {
                out.push(
                    path.strip_prefix(base)
                        .expect("under dir")
                        .to_string_lossy()
                        .into_owned(),
                );
            }
        }
    }
    let mut out = Vec::new();
    walk(dir, dir, &mut out);
    out.sort();
    out
}

#[cfg(unix)]
fn list_modes(dir: &Path) -> BTreeMap<String, u32> {
    list_files(dir)
        .into_iter()
        .map(|rel| {
            let mode = std::fs::metadata(dir.join(&rel))
                .expect("stat installed file")
                .permissions()
                .mode()
                & 0o777;
            (rel, mode)
        })
        .collect()
}

#[cfg(unix)]
fn current_umask() -> u32 {
    let out = std::process::Command::new("sh")
        .args(["-c", "umask"])
        .output()
        .expect("run umask");
    let text = String::from_utf8_lossy(&out.stdout);
    u32::from_str_radix(text.trim(), 8).expect("parse umask")
}

fn install_both(
    mode: InstallMode,
) -> (
    tempfile::TempDir,
    Vec<String>,
    Vec<String>,
    PathBuf,
    PathBuf,
) {
    let root = tempfile::tempdir().expect("temp root");
    let source_dir = root
        .path()
        .join(format!("source{MAIN_SEPARATOR}parity-skill"));
    for (path, contents) in FILES {
        let full = source_dir.join(path);
        if let Some(parent) = full.parent() {
            std::fs::create_dir_all(parent).expect("mkdir source parent");
        }
        std::fs::write(&full, contents).expect("write source file");
        if *path == EXECUTABLE {
            #[cfg(unix)]
            std::fs::set_permissions(&full, std::fs::Permissions::from_mode(0o755))
                .expect("chmod executable source file");
        }
    }

    let clone_project = root.path().join("clone");
    let blob_project = root.path().join("blob");
    std::fs::create_dir_all(&clone_project).expect("mkdir clone project");
    std::fs::create_dir_all(&blob_project).expect("mkdir blob project");

    let skill = Skill {
        name: "parity-skill".to_string(),
        description: "Install parity".to_string(),
        path: source_dir.to_string_lossy().into_owned(),
        ..Skill::default()
    };
    let clone_options = InstallOptions {
        global: false,
        cwd: Some(clone_project.clone()),
        mode: Some(mode),
        ..InstallOptions::default()
    };
    // upstream: expect(clone.success).toBe(true) — Rust installer returns Result<PathBuf>.
    let clone = install_skill_for_agent(&skill, AgentType::Codex, &clone_options);
    assert!(clone.is_ok(), "clone install failed: {:?}", clone.err());

    // upstream passes installName 'parity-skill'; Rust BlobSkill has no install-name
    // field, so the name must be recovered from the SKILL.md frontmatter (or
    // repo_path below). Frontmatter already names it `parity-skill`.
    let blob = BlobSkill {
        files: FILES
            .iter()
            .map(|(path, contents)| SkillSnapshotFile {
                path: (*path).to_string(),
                contents: (*contents).to_string(),
            })
            .collect(),
        executables: HashSet::from([EXECUTABLE.to_string()]),
        repo_path: "parity-skill".to_string(),
        ..BlobSkill::default()
    };
    let blob_options = InstallOptions {
        global: false,
        cwd: Some(blob_project.clone()),
        mode: Some(mode),
        ..InstallOptions::default()
    };
    let blob_result = install_blob_skill_for_agent(&blob, AgentType::Codex, &blob_options);
    assert!(
        blob_result.is_ok(),
        "blob install failed: {:?}",
        blob_result.err()
    );

    let clone_dir = clone_project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}parity-skill"
    ));
    let blob_dir = blob_project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}parity-skill"
    ));
    let clone_files = list_files(&clone_dir);
    let blob_files = list_files(&blob_dir);
    (root, clone_files, blob_files, clone_dir, blob_dir)
}

// upstream: it.each(['copy', 'symlink']) "writes the same files as a clone install"
#[test]
fn copy_install_writes_the_same_files_as_a_clone_install() {
    let (_root, clone, blob, clone_dir, blob_dir) = install_both(InstallMode::Copy);
    assert_eq!(clone, expected_files());
    assert_eq!(blob, expected_files());
    assert_eq!(
        blob, clone,
        "blob and clone installs must keep the same files"
    );
    check_modes(&clone_dir, &blob_dir);
}

#[test]
fn symlink_install_writes_the_same_files_as_a_clone_install() {
    let (_root, clone, blob, clone_dir, blob_dir) = install_both(InstallMode::Symlink);
    assert_eq!(clone, expected_files());
    assert_eq!(blob, expected_files());
    assert_eq!(
        blob, clone,
        "blob and clone installs must keep the same files"
    );
    check_modes(&clone_dir, &blob_dir);
}

#[cfg(unix)]
fn check_modes(clone_dir: &Path, blob_dir: &Path) {
    let clone_modes = list_modes(clone_dir);
    let blob_modes = list_modes(blob_dir);
    // upstream (non-win32): blobModes['scripts/run.py'] === 0o755 & ~umask, and
    // blobModes deep-equal cloneModes.
    assert_eq!(
        blob_modes.get(EXECUTABLE).copied(),
        Some(0o755 & !current_umask()),
        "blob executable mode must be 0o755 & ~umask; blob_modes={blob_modes:?}"
    );
    assert_eq!(
        blob_modes, clone_modes,
        "file modes must match clone install"
    );
}

#[cfg(not(unix))]
fn check_modes(_clone_dir: &Path, _blob_dir: &Path) {
    // upstream skips mode checks on win32 (no POSIX executable bit).
}
