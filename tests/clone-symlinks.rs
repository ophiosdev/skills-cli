//!
//! 16 expanded cases: 7 symlink-clone/install cases (unix), 6
//! `findCloneRoot` cases, 3 `isAllowedLinkTarget` cases. The fixture is
//! the full upstream symlink repo (`docs`/`package.json`/`git-config` links,
//! outside-host secret, `up` root link, `mirror` SKILL.md link) committed
//! into a real local git repo; installs go through the CLI (`run_cli`).
use skills::agents::installer::copy_directory;
use skills::skills::hash::{compute_skill_folder_hash, is_allowed_link_target};
use skills::sources::clone_marker::{find_clone_root, mark_clone, unmark_clone};
use skills::sources::git::{cleanup_temp_dir, clone_repo, CloneOptions};
use std::path::{Path, PathBuf, MAIN_SEPARATOR};

mod common;
use common::run_cli;

const SECRET: &str = "PRIVATE-HOST-FILE";

#[cfg(unix)]
use std::os::unix::fs::symlink;

fn file_url(dir: &Path) -> String {
    format!("file://{}", dir.display())
}

fn git_ok(repo: &Path, args: &[&str]) {
    let output = std::process::Command::new("git")
        .args(args)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", repo.parent().unwrap_or(repo))
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .current_dir(repo)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

/// The upstream `beforeEach` fixture: root/{repo,project,outside} with the full
/// symlink web committed into `repo`.
#[cfg(unix)]
fn build_fixture() -> (tempfile::TempDir, PathBuf, PathBuf, String) {
    let root = tempfile::tempdir().expect("temp root");
    let root_path = root.path().to_path_buf();
    let repo = root_path.join("repo");
    let project = root_path.join("project");
    std::fs::create_dir_all(root_path.join("outside")).expect("mkdir outside");
    std::fs::write(
        root_path.join(format!("outside{MAIN_SEPARATOR}secret.txt")),
        SECRET,
    )
    .expect("write outside secret");

    let linked = repo.join(format!("skills{MAIN_SEPARATOR}linked"));
    std::fs::create_dir_all(&linked).expect("mkdir linked skill");
    std::fs::create_dir_all(repo.join(format!("website{MAIN_SEPARATOR}docs"))).expect("mkdir docs");
    std::fs::write(
        linked.join("SKILL.md"),
        "---\nname: linked\ndescription: Linked\n---\n",
    )
    .expect("write linked SKILL.md");
    std::fs::write(
        repo.join(format!(
            "website{MAIN_SEPARATOR}docs{MAIN_SEPARATOR}guide.md"
        )),
        "guide\n",
    )
    .expect("write guide");
    std::fs::write(repo.join("package.json"), "{ \"name\": \"repo\" }\n")
        .expect("write package.json");
    symlink(
        format!("..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}website{MAIN_SEPARATOR}docs"),
        linked.join("docs"),
    )
    .expect("symlink docs");
    symlink(
        format!("..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}package.json"),
        linked.join("package.json"),
    )
    .expect("symlink package.json");
    symlink(
        format!("..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}.git{MAIN_SEPARATOR}config"),
        linked.join("git-config"),
    )
    .expect("symlink git-config");
    symlink(
        root_path.join(format!("outside{MAIN_SEPARATOR}secret.txt")),
        linked.join("secret.txt"),
    )
    .expect("symlink secret");
    symlink(format!("..{MAIN_SEPARATOR}.."), linked.join("up")).expect("symlink up");

    let mirror = repo.join(format!("skills{MAIN_SEPARATOR}mirror"));
    std::fs::create_dir_all(&mirror).expect("mkdir mirror skill");
    std::fs::create_dir_all(repo.join(format!("packages{MAIN_SEPARATOR}mirror")))
        .expect("mkdir mirror target");
    std::fs::write(
        repo.join(format!(
            "packages{MAIN_SEPARATOR}mirror{MAIN_SEPARATOR}SKILL.md"
        )),
        "---\nname: mirror\ndescription: Mirror\n---\n",
    )
    .expect("write mirror SKILL.md");
    symlink(format!("..{MAIN_SEPARATOR}..{MAIN_SEPARATOR}packages{MAIN_SEPARATOR}mirror{MAIN_SEPARATOR}SKILL.md"), mirror.join("SKILL.md"))
        .expect("symlink mirror SKILL.md");

    git_ok(&repo, &["init", "-q"]);
    git_ok(&repo, &["add", "."]);
    git_ok(&repo, &["commit", "-q", "-m", "skills"]);
    let repo_url = file_url(&repo);
    std::fs::create_dir_all(&project).expect("mkdir project");
    (root, repo, project, repo_url)
}

#[cfg(unix)]
fn add(source: &str, skill: &str, project: &Path) -> common::CliResult {
    run_cli(
        &["add", source, "--skill", skill, "-a", "opencode", "-y"],
        Some(project),
        None,
        None,
        None,
    )
}

#[cfg(unix)]
fn installed(project: &Path, skill: &str, rest: &[&str]) -> PathBuf {
    let mut path = project
        .join(format!(".agents{MAIN_SEPARATOR}skills"))
        .join(skill);
    for part in rest {
        path = path.join(part);
    }
    path
}

#[cfg(unix)]
#[test]
fn copies_the_targets_of_links_to_other_files_in_the_repository() {
    let (_root, _repo, project, repo_url) = build_fixture();
    let result = add(&repo_url, "linked", &project);

    assert_eq!(result.exit_code, 0, "{}", result.stderr);
    assert_eq!(
        std::fs::read_to_string(installed(&project, "linked", &["docs", "guide.md"]))
            .expect("read docs/guide.md"),
        "guide\n"
    );
    assert_eq!(
        std::fs::read_to_string(installed(&project, "linked", &["package.json"]))
            .expect("read package.json"),
        "{ \"name\": \"repo\" }\n"
    );
    assert!(!installed(&project, "linked", &["git-config"]).exists());
    assert!(!installed(&project, "linked", &["secret.txt"]).exists());
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(
        combined.contains("SKILLS_SYMLINK_OUTSIDE_SKILL"),
        "{combined}"
    );
    assert!(
        combined.contains("Skipping symlink that points outside the skill directory:"),
        "{combined}"
    );
    assert!(
        !combined.contains(SECRET),
        "host secret must never be copied or printed"
    );
}

#[cfg(unix)]
#[test]
fn copies_a_link_to_the_repository_root_without_git_or_the_skill_itself() {
    let (_root, _repo, project, repo_url) = build_fixture();
    let result = add(&repo_url, "linked", &project);

    assert_eq!(result.exit_code, 0, "{}", result.stderr);
    assert_eq!(
        std::fs::read_to_string(installed(&project, "linked", &["up", "package.json"]))
            .expect("read up/package.json"),
        "{ \"name\": \"repo\" }\n"
    );
    assert!(installed(&project, "linked", &["up", "website", "docs", "guide.md"]).exists());
    assert!(!installed(&project, "linked", &["up", ".git"]).exists());
    assert!(!installed(&project, "linked", &["up", "skills", "linked"]).exists());
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert!(combined.contains("SKILLS_SYMLINK_CYCLE"), "{combined}");
    assert!(
        combined.contains("Skipping symlink that creates a directory cycle:"),
        "{combined}"
    );
}

#[cfg(unix)]
#[test]
fn records_the_hash_of_the_installed_files_so_update_finds_no_change() {
    let (_root, _repo, project, repo_url) = build_fixture();
    assert_eq!(add(&repo_url, "linked", &project).exit_code, 0);
    let lock: serde_json::Value = serde_json::from_str(
        &std::fs::read_to_string(project.join("skills-lock.json")).expect("read skills-lock.json"),
    )
    .expect("parse skills-lock.json");

    let installed_hash =
        compute_skill_folder_hash(&installed(&project, "linked", &[])).expect("hash installed");
    assert_eq!(
        lock["skills"]["linked"]["computedHash"].as_str(),
        Some(installed_hash.as_str())
    );
    let update = run_cli(&["update", "-p", "-y"], Some(&project), None, None, None);
    assert_eq!(update.exit_code, 0, "{}", update.stderr);
    assert!(
        update.stdout.contains("All project skills are up to date"),
        "{}",
        update.stdout
    );
}

#[cfg(unix)]
#[test]
fn installs_a_skill_folder_whose_skill_md_links_into_the_repository() {
    let (_root, _repo, project, repo_url) = build_fixture();
    let result = add(&repo_url, "mirror", &project);

    assert_eq!(result.exit_code, 0, "{}", result.stderr);
    let skill_md = std::fs::read_to_string(installed(&project, "mirror", &["SKILL.md"]))
        .expect("read mirror SKILL.md");
    assert!(skill_md.contains("name: mirror"), "{skill_md:?}");
}

#[cfg(unix)]
#[test]
fn keeps_the_skill_folder_as_the_limit_for_a_local_path() {
    let (_root, repo, project, _repo_url) = build_fixture();
    let result = add(&repo.to_string_lossy(), "linked", &project);

    assert_eq!(result.exit_code, 0, "{}", result.stderr);
    assert!(installed(&project, "linked", &["SKILL.md"]).exists());
    assert!(!installed(&project, "linked", &["docs"]).exists());
    assert!(!installed(&project, "linked", &["package.json"]).exists());
}

#[cfg(unix)]
#[test]
fn keeps_the_skill_folder_as_the_limit_for_a_local_path_with_a_forged_marker() {
    let (_root, repo, project, _repo_url) = build_fixture();
    // A forged on-disk marker must not turn a local path into a "clone":
    // clone provenance is recorded in memory by mark_clone only.
    std::fs::write(repo.join(format!(".git{MAIN_SEPARATOR}skills-clone")), "")
        .expect("write forged marker");

    let result = add(&repo.to_string_lossy(), "linked", &project);
    assert_eq!(result.exit_code, 0, "{}", result.stderr);
    assert!(installed(&project, "linked", &["SKILL.md"]).exists());
    assert!(!installed(&project, "linked", &["docs"]).exists());
    assert!(!installed(&project, "linked", &["package.json"]).exists());
    assert_eq!(
        compute_skill_folder_hash(&repo.join(format!("skills{MAIN_SEPARATOR}linked")))
            .expect("hash source skill"),
        compute_skill_folder_hash(&installed(&project, "linked", &[])).expect("hash installed")
    );
}

#[cfg(unix)]
#[test]
fn hashes_a_cloned_skill_like_the_copy_the_installer_writes() {
    let (root, repo, _project, repo_url) = build_fixture();
    let clone = clone_repo(&repo_url, None, &CloneOptions::default()).expect("cloneRepo");
    let skill_dir = clone.join(format!("skills{MAIN_SEPARATOR}linked"));
    let copy = root.path().join("copy");
    copy_directory(&skill_dir, &copy, None).expect("copyDirectory");

    assert_eq!(
        std::fs::read_to_string(copy.join(format!("docs{MAIN_SEPARATOR}guide.md")))
            .expect("read copied guide"),
        "guide\n"
    );
    assert!(!copy.join("git-config").exists());
    assert_eq!(
        compute_skill_folder_hash(&skill_dir).expect("hash clone skill"),
        compute_skill_folder_hash(&copy).expect("hash copy")
    );
    assert_ne!(
        compute_skill_folder_hash(&repo.join(format!("skills{MAIN_SEPARATOR}linked")))
            .expect("hash source repo skill"),
        compute_skill_folder_hash(&skill_dir).expect("hash clone skill")
    );
    cleanup_temp_dir(&clone).expect("cleanup clone");
}

// ---------------------------------------------------------------------
// findCloneRoot: real mark/unmark semantics (upstream marks in-memory only;
// a forged `.git/skills-clone` file on disk must be ignored).
// ---------------------------------------------------------------------

fn clone_root_fixture() -> (tempfile::TempDir, PathBuf) {
    let root = tempfile::tempdir().expect("temp root");
    let root_path = root.path().to_path_buf();
    std::fs::create_dir_all(root_path.join(".git")).expect("mkdir .git");
    (root, root_path)
}

fn realpath(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).expect("canonicalize")
}

#[test]
fn find_clone_root_finds_a_marked_clone_above_the_path() {
    let (_root, root_path) = clone_root_fixture();
    mark_clone(&root_path).expect("markClone");
    std::fs::create_dir_all(root_path.join(format!("skills{MAIN_SEPARATOR}a")))
        .expect("mkdir skills/a");

    assert_eq!(
        find_clone_root(&root_path.join(format!("skills{MAIN_SEPARATOR}a"))),
        Some(realpath(&root_path))
    );
    unmark_clone(&root_path).expect("unmarkClone");
}

#[test]
fn find_clone_root_returns_null_after_unmarking_a_clone_root() {
    let (_root, root_path) = clone_root_fixture();
    mark_clone(&root_path).expect("markClone");
    std::fs::create_dir_all(root_path.join(format!("skills{MAIN_SEPARATOR}a")))
        .expect("mkdir skills/a");
    unmark_clone(&root_path).expect("unmarkClone");

    assert_eq!(
        find_clone_root(&root_path.join(format!("skills{MAIN_SEPARATOR}a"))),
        None
    );
}

#[test]
fn find_clone_root_returns_null_for_a_repository_without_the_marker() {
    let (_root, root_path) = clone_root_fixture();
    std::fs::create_dir_all(root_path.join("skills")).expect("mkdir skills");

    assert_eq!(find_clone_root(&root_path.join("skills")), None);
}

#[test]
fn find_clone_root_stops_at_an_unmarked_repository_inside_a_marked_clone() {
    let (_root, root_path) = clone_root_fixture();
    mark_clone(&root_path).expect("markClone");
    std::fs::create_dir_all(root_path.join(format!("nested{MAIN_SEPARATOR}.git")))
        .expect("mkdir nested .git");
    std::fs::create_dir_all(root_path.join(format!("nested{MAIN_SEPARATOR}skills")))
        .expect("mkdir nested skills");

    assert_eq!(
        find_clone_root(&root_path.join(format!("nested{MAIN_SEPARATOR}skills"))),
        None
    );
    unmark_clone(&root_path).expect("unmarkClone");
}

#[test]
fn find_clone_root_walks_past_the_git_file_of_a_submodule() {
    let (_root, root_path) = clone_root_fixture();
    mark_clone(&root_path).expect("markClone");
    std::fs::create_dir_all(root_path.join(format!("vendor{MAIN_SEPARATOR}lib")))
        .expect("mkdir vendor/lib");
    std::fs::write(
        root_path.join(format!("vendor{MAIN_SEPARATOR}lib{MAIN_SEPARATOR}.git")),
        "gitdir: ../../.git/modules/lib\n",
    )
    .expect("write submodule .git file");

    assert_eq!(
        find_clone_root(&root_path.join(format!("vendor{MAIN_SEPARATOR}lib"))),
        Some(realpath(&root_path))
    );
    unmark_clone(&root_path).expect("unmarkClone");
}

#[test]
fn find_clone_root_ignores_a_forged_git_skills_clone_file_on_disk() {
    let (_root, root_path) = clone_root_fixture();
    let other = tempfile::tempdir().expect("temp other clone");
    mark_clone(other.path()).expect("markClone other");
    std::fs::write(
        root_path.join(format!(".git{MAIN_SEPARATOR}skills-clone")),
        "",
    )
    .expect("write forged marker");
    std::fs::create_dir_all(root_path.join("skills")).expect("mkdir skills");

    assert_eq!(find_clone_root(&root_path.join("skills")), None);
    unmark_clone(other.path()).expect("unmarkClone other");
}

// ---------------------------------------------------------------------
// isAllowedLinkTarget
// ---------------------------------------------------------------------

#[test]
fn is_allowed_link_target_allows_root_and_paths_inside_it() {
    let root_path = format!("{MAIN_SEPARATOR}clone");
    let root = Path::new(&root_path);
    assert!(is_allowed_link_target(root, root));
    assert!(is_allowed_link_target(
        root,
        &root.join(format!("website{MAIN_SEPARATOR}docs"))
    ));
    assert!(is_allowed_link_target(root, &root.join("docs.git")));
}

#[test]
fn is_allowed_link_target_refuses_paths_outside_the_root() {
    let root_path = format!("{MAIN_SEPARATOR}clone");
    let root = Path::new(&root_path);
    assert!(!is_allowed_link_target(
        root,
        Path::new(&format!("{MAIN_SEPARATOR}etc{MAIN_SEPARATOR}passwd"))
    ));
    assert!(!is_allowed_link_target(
        root,
        Path::new(&format!("{MAIN_SEPARATOR}clone-other{MAIN_SEPARATOR}file"))
    ));
}

#[test]
fn is_allowed_link_target_refuses_paths_in_a_dotgit_folder_any_case() {
    let root_path = format!("{MAIN_SEPARATOR}clone");
    let root = Path::new(&root_path);
    assert!(!is_allowed_link_target(
        root,
        &root.join(format!(".git{MAIN_SEPARATOR}config"))
    ));
    assert!(!is_allowed_link_target(
        root,
        &root.join(format!(".GIT{MAIN_SEPARATOR}config"))
    ));
    assert!(!is_allowed_link_target(
        root,
        &root.join(format!("vendor{MAIN_SEPARATOR}lib{MAIN_SEPARATOR}.Git"))
    ));
}
