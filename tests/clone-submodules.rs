//! Port of upstream `tests/clone-submodules.test.ts` (#2935 lazy submodule
//! fetching), minus the library-API duplicate-name half of one case (the
//! Rust port is CLI-only).
mod common;

use common::*;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};

fn git(dir: &Path, home: &Path, args: &[&str]) -> String {
    let output = std::process::Command::new("git")
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@t",
            "-c",
            "protocol.file.allow=always",
        ])
        .args(args)
        .env_clear()
        .env("PATH", std::env::var("PATH").unwrap_or_default())
        .env("HOME", home)
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .current_dir(dir)
        .output()
        .expect("spawn git");
    assert!(
        output.status.success(),
        "git {args:?} failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn skill_md(name: &str) -> String {
    format!("---\nname: {name}\ndescription: {name}\n---\n")
}

fn skill_md_desc(name: &str, description: &str) -> String {
    format!("---\nname: {name}\ndescription: {description}\n---\n")
}

struct Fixture {
    _root: tempfile::TempDir,
    root: PathBuf,
    home: PathBuf,
    project: PathBuf,
    trace: PathBuf,
    repo: Option<PathBuf>,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("temp root");
        let root_path = root.path().to_path_buf();
        let home = root_path.join("home");
        let project = root_path.join("project");
        fs::create_dir_all(&home).unwrap();
        fs::create_dir_all(&project).unwrap();
        Fixture {
            trace: root_path.join("git-trace.log"),
            root: root_path,
            home,
            project,
            repo: None,
            _root: root,
        }
    }

    fn git(&self, dir: &Path, args: &[&str]) -> String {
        git(dir, &self.home, args)
    }

    fn make_repo(&self, name: &str, files: &[(&str, &str)]) -> PathBuf {
        let dir = self.root.join(name);
        fs::create_dir_all(&dir).unwrap();
        self.git(&dir, &["init", "-q", "-b", "main"]);
        for (path, content) in files {
            let file_path = dir.join(path);
            if let Some(parent) = file_path.parent() {
                fs::create_dir_all(parent).unwrap();
            }
            fs::write(&file_path, content).unwrap();
        }
        self.git(&dir, &["add", "."]);
        self.git(&dir, &["commit", "-q", "-m", name]);
        dir
    }

    fn add_submodule(&self, dir: &Path, submodule: &Path, path: &str) {
        self.git(dir, &["submodule", "add", "-q", &file_url(submodule), path]);
    }

    fn base_repo(&mut self) -> PathBuf {
        if let Some(repo) = &self.repo {
            return repo.clone();
        }
        let lib = self.make_repo("lib", &[("helper.sh", "echo helper\n")]);
        let team = self.make_repo("team", &[("SKILL.md", &skill_md("team-skill"))]);
        let big = self.make_repo("big", &[("README.md", "no skills here\n")]);
        let hidden = self.make_repo("hidden", &[("SKILL.md", &skill_md("hidden-skill"))]);

        let repo = self.make_repo("repo", &[("skills/alpha/SKILL.md", &skill_md("alpha"))]);
        self.add_submodule(&repo, &lib, "skills/alpha/lib");
        self.add_submodule(&repo, &team, "skills/team");
        self.add_submodule(&repo, &big, "vendor/big");
        self.add_submodule(&repo, &hidden, "extra/hidden");
        self.git(&repo, &["commit", "-q", "-m", "submodules"]);
        self.repo = Some(repo.clone());
        repo
    }

    fn env(&self) -> HashMap<String, String> {
        env_of(&[
            ("GIT_CONFIG_COUNT", "1"),
            ("GIT_CONFIG_KEY_0", "protocol.file.allow"),
            ("GIT_CONFIG_VALUE_0", "always"),
            ("GIT_TRACE", self.trace.to_str().unwrap()),
            ("HOME", self.home.to_str().unwrap()),
            ("USERPROFILE", self.home.to_str().unwrap()),
            ("GIT_CONFIG_NOSYSTEM", "1"),
        ])
    }

    fn add_from(&self, source: &Path, extra: &[&str]) -> CliResult {
        let url = file_url(source);
        let mut args: Vec<&str> = vec!["add", &url, "-a", "universal", "-y"];
        args.extend_from_slice(extra);
        run_cli(&args, Some(&self.project), Some(&self.env()), None, None)
    }

    fn installed(&self, rel: &str) -> PathBuf {
        self.project.join(".agents/skills").join(rel)
    }

    fn read_installed(&self, rel: &str) -> String {
        fs::read_to_string(self.installed(rel))
            .unwrap()
            .replace("\r\n", "\n")
    }

    fn fetched(&self, path: &str) -> bool {
        fs::read_to_string(&self.trace)
            .map(|text| text.contains(&format!("--path {path} ")))
            .unwrap_or(false)
    }
}

#[test]
fn fetches_only_searched_submodules_for_named_skill() {
    let mut fx = Fixture::new();
    let repo = fx.base_repo();
    let result = fx.add_from(&repo, &["--skill", "alpha"]);
    assert_ok(&result);
    assert!(
        fx.fetched("skills/team"),
        "trace: {}",
        fs::read_to_string(&fx.trace).unwrap_or_default()
    );
    assert!(!fx.fetched("vendor/big"));
    assert!(!fx.fetched("extra/hidden"));
    assert_eq!(fx.read_installed("alpha/lib/helper.sh"), "echo helper\n");
}

#[test]
fn finds_named_skill_in_searched_submodule() {
    let mut fx = Fixture::new();
    let repo = fx.base_repo();
    let result = fx.add_from(&repo, &["--skill", "team-skill"]);
    assert_ok(&result);
    assert!(fx.fetched("skills/team"));
    assert!(!fx.fetched("vendor/big"));
    assert!(!fx.fetched("extra/hidden"));
    assert!(fx.installed("team-skill/SKILL.md").exists());
}

#[test]
fn no_skill_named_list_fetches_searched_submodules() {
    let mut fx = Fixture::new();
    let repo = fx.base_repo();
    let result = fx.add_from(&repo, &["--list"]);
    assert!(fx.fetched("skills/team"));
    assert!(!fx.fetched("vendor/big"));
    assert!(!fx.fetched("extra/hidden"));
    assert_stdout_contains(&result, "alpha");
    assert_stdout_contains(&result, "team-skill");
}

#[test]
fn glob_fetches_searched_submodules() {
    let mut fx = Fixture::new();
    let repo = fx.base_repo();
    let result = fx.add_from(&repo, &["--skill", "team-*"]);
    assert_ok(&result);
    assert!(fx.fetched("skills/team"));
    assert!(!fx.fetched("vendor/big"));
    assert!(!fx.fetched("extra/hidden"));
    assert!(fx.installed("team-skill/SKILL.md").exists());
}

#[test]
fn fetches_searched_submodules_only_as_deep_as_discovery_walks() {
    let fx = Fixture::new();
    let third = fx.make_repo("third", &[("README.md", "third\n")]);
    let fourth = fx.make_repo("fourth", &[("README.md", "fourth\n")]);
    let deep = fx.make_repo("deep", &[("skills/local/SKILL.md", &skill_md("local"))]);
    fx.add_submodule(&deep, &third, "skills/x/y/third");
    fx.add_submodule(&deep, &fourth, "skills/p/q/r/fourth");
    fx.git(&deep, &["commit", "-q", "-m", "submodules"]);

    let result = fx.add_from(&deep, &["--list"]);
    assert_stdout_contains(&result, "local");
    assert!(fx.fetched("skills/x/y/third"));
    assert!(!fx.fetched("skills/p/q/r/fourth"));
}

#[test]
fn full_depth_fetches_every_submodule() {
    let mut fx = Fixture::new();
    let repo = fx.base_repo();
    let result = fx.add_from(&repo, &["--skill", "alpha", "--full-depth"]);
    assert_ok(&result);
    assert!(fx.fetched("vendor/big"));
    assert_eq!(fx.read_installed("alpha/lib/helper.sh"), "echo helper\n");
}

#[cfg(unix)]
#[test]
fn fetches_submodules_inside_skill_reached_through_symlinked_folder() {
    let fx = Fixture::new();
    let lib = fx.make_repo("linked-lib", &[("helper.sh", "echo linked\n")]);
    let linked = fx.make_repo(
        "linked",
        &[("agent-skills/beta/SKILL.md", &skill_md("beta"))],
    );
    fx.add_submodule(&linked, &lib, "agent-skills/beta/lib");
    fs::create_dir_all(linked.join(".claude")).unwrap();
    std::os::unix::fs::symlink("../agent-skills", linked.join(".claude/skills")).unwrap();
    fx.git(&linked, &["add", "-A"]);
    fx.git(&linked, &["commit", "-q", "-m", "link"]);

    let result = fx.add_from(&linked, &["--skill", "beta"]);
    assert_ok(&result);
    assert_eq!(fx.read_installed("beta/lib/helper.sh"), "echo linked\n");
}

#[test]
fn prefers_named_skill_in_searched_submodule_over_deeper_copy() {
    let fx = Fixture::new();
    let from_submodule = fx.make_repo(
        "foo",
        &[("SKILL.md", &skill_md_desc("foo", "from-submodule"))],
    );
    let shadowed = fx.make_repo(
        "shadowed",
        &[(
            "examples/x/foo/SKILL.md",
            &skill_md_desc("foo", "from-example"),
        )],
    );
    fx.add_submodule(&shadowed, &from_submodule, "skills/foo");
    fx.git(&shadowed, &["commit", "-q", "-m", "submodule"]);

    let result = fx.add_from(&shadowed, &["--skill", "foo"]);
    assert_ok(&result);
    assert!(fs::read_to_string(fx.installed("foo/SKILL.md"))
        .unwrap()
        .contains("from-submodule"));
}

#[test]
fn fetches_submodules_anywhere_in_root_level_skill() {
    let fx = Fixture::new();
    let lib = fx.make_repo("root-lib", &[("helper.sh", "echo root\n")]);
    let root_skill = fx.make_repo("root-skill", &[("SKILL.md", &skill_md("root-skill"))]);
    fx.add_submodule(&root_skill, &lib, "vendor/deep/lib");
    fx.git(&root_skill, &["commit", "-q", "-m", "submodule"]);

    let result = fx.add_from(&root_skill, &["--skill", "root-skill"]);
    assert_ok(&result);
    assert_eq!(
        fx.read_installed("root-skill/vendor/deep/lib/helper.sh"),
        "echo root\n"
    );
}

#[test]
fn update_keeps_submodule_files_of_installed_skill() {
    let mut fx = Fixture::new();
    let repo = fx.base_repo();
    let added = fx.add_from(&repo, &["--skill", "alpha"]);
    assert_ok(&added);
    fs::write(
        repo.join("skills/alpha/SKILL.md"),
        skill_md_desc("alpha", "alpha v2"),
    )
    .unwrap();
    fx.git(&repo, &["commit", "-q", "-am", "v2"]);

    let result = run_cli(
        &["update", "-y"],
        Some(&fx.project),
        Some(&fx.env()),
        None,
        None,
    );
    assert_ok(&result);
    assert!(fs::read_to_string(fx.installed("alpha/SKILL.md"))
        .unwrap()
        .contains("alpha v2"));
    assert_eq!(fx.read_installed("alpha/lib/helper.sh"), "echo helper\n");
}

#[test]
fn named_skill_outside_searched_fetches_every_submodule() {
    let mut fx = Fixture::new();
    let repo = fx.base_repo();
    let result = fx.add_from(&repo, &["--skill", "hidden-skill"]);
    assert_ok(&result);
    assert!(fx.fetched("vendor/big"));
    assert!(fx.fetched("extra/hidden"));
    assert!(fx.installed("hidden-skill/SKILL.md").exists());
}

#[test]
fn only_full_search_finds_skills_fetches_every_submodule() {
    let fx = Fixture::new();
    let pkg_b = fx.make_repo("pkg-b", &[("SKILL.md", &skill_md("pkg-b"))]);
    let packages = fx.make_repo("packages", &[("packages/a/SKILL.md", &skill_md("pkg-a"))]);
    fx.add_submodule(&packages, &pkg_b, "packages/b");
    fx.git(&packages, &["commit", "-q", "-m", "submodule"]);

    let result = fx.add_from(&packages, &["--list"]);
    assert_stdout_contains(&result, "pkg-a");
    assert_stdout_contains(&result, "pkg-b");
}

#[cfg(unix)]
#[test]
fn searched_folder_linking_into_submodule_fetches_every_submodule() {
    let fx = Fixture::new();
    let hub = fx.make_repo(
        "hub",
        &[("skills/hub-skill/SKILL.md", &skill_md("hub-skill"))],
    );
    let linking = fx.make_repo("linking", &[("skills/local/SKILL.md", &skill_md("local"))]);
    fx.add_submodule(&linking, &hub, "vendor/hub");
    fs::create_dir_all(linking.join(".claude")).unwrap();
    std::os::unix::fs::symlink("../vendor/hub/skills", linking.join(".claude/skills")).unwrap();
    fx.git(&linking, &["add", "-A"]);
    fx.git(&linking, &["commit", "-q", "-m", "link"]);

    let result = fx.add_from(&linking, &["--list"]);
    assert_stdout_contains(&result, "local");
    assert_stdout_contains(&result, "hub-skill");
}

// NOTE: upstream's same-named-skill-in-submodule-first case is not ported:
// it depends on readdir order (submodule dir created before the competing
// copy at checkout time). On filesystems with hash-ordered readdir the
// main-repo copy registers first in both implementations.

#[cfg(unix)]
#[test]
fn skill_md_linking_into_submodule_fetches_every_submodule() {
    let fx = Fixture::new();
    let upstream_skill = fx.make_repo(
        "upstream-skill",
        &[
            ("SKILL.md", &skill_md("wrapped")),
            ("ref.md", "reference\n"),
        ],
    );
    let wrapping = fx.make_repo("wrapping", &[("plain/SKILL.md", &skill_md("plain"))]);
    fx.add_submodule(&wrapping, &upstream_skill, "wrapped/upstream");
    std::os::unix::fs::symlink("upstream/SKILL.md", wrapping.join("wrapped/SKILL.md")).unwrap();
    fx.git(&wrapping, &["add", "-A"]);
    fx.git(&wrapping, &["commit", "-q", "-m", "link"]);

    let result = fx.add_from(&wrapping, &["--list"]);
    assert_stdout_contains(&result, "plain");
    assert_stdout_contains(&result, "wrapped");
}

#[test]
fn failing_submodule_warns_and_others_are_checked_out() {
    let fx = Fixture::new();
    let pub_repo = fx.make_repo("pub", &[("x/pubskill/SKILL.md", &skill_md("pubskill"))]);
    let gone = fx.make_repo("gone", &[("README.md", "v1\n")]);
    fs::write(gone.join("README.md"), "v2\n").unwrap();
    fx.git(&gone, &["commit", "-q", "-am", "v2"]);
    let failing = fx.make_repo("failing", &[("README.md", "failing\n")]);
    fx.add_submodule(&failing, &pub_repo, "aaa/pub");
    fx.add_submodule(&failing, &gone, "skills/bad");
    fx.git(&failing, &["commit", "-q", "-m", "submodules"]);
    fx.git(&gone, &["reset", "-q", "--hard", "HEAD~1"]);
    fx.git(&gone, &["reflog", "expire", "--expire=now", "--all"]);
    fx.git(&gone, &["gc", "-q", "--prune=now"]);

    let result = fx.add_from(&failing, &["--list"]);
    assert_output_contains(&result, "failed to initialize Git submodules");
    assert_stdout_contains(&result, "pubskill");
}

#[test]
fn gitlink_without_gitmodules_entry_warns_and_skips() {
    let fx = Fixture::new();
    let lib = fx.make_repo("orphan-lib", &[("helper.sh", "echo orphan\n")]);
    let orphaned = fx.make_repo("orphaned", &[("skills/alpha/SKILL.md", &skill_md("alpha"))]);
    fx.add_submodule(&orphaned, &lib, "skills/alpha/lib");
    fx.make_repo("orphaned/vendor/orphan", &[("README.md", "embedded\n")]);
    fx.git(&orphaned, &["add", "vendor/orphan"]);
    fx.git(&orphaned, &["commit", "-q", "-m", "embedded repository"]);

    let result = fx.add_from(&orphaned, &["--skill", "alpha"]);
    assert_ok(&result);
    assert_output_contains(&result, "failed to initialize Git submodules");
    assert!(!fx.installed("alpha/lib/helper.sh").exists());
}

#[test]
fn skipped_skill_reported_once() {
    let fx = Fixture::new();
    let hidden_skill = fx.make_repo("hidden-only", &[("SKILL.md", &skill_md("hidden-skill"))]);
    let broken = fx.make_repo(
        "broken",
        &[("skills/broken/SKILL.md", "# no frontmatter\n")],
    );
    fx.add_submodule(&broken, &hidden_skill, "extra/hidden");
    fx.git(&broken, &["commit", "-q", "-m", "submodule"]);

    let result = fx.add_from(&broken, &["--skill", "hidden-skill"]);
    assert_ok(&result);
    let combined = format!("{}{}", result.stdout, result.stderr);
    assert_eq!(
        combined.matches("SKILLS_SKILL_SKIPPED").count(),
        1,
        "{combined}"
    );
}

#[cfg(unix)]
#[test]
fn external_symlink_existence_does_not_trigger_unused_fetch() {
    let fx = Fixture::new();
    let existing_host_file = fx.root.join("existing-host-file");
    fs::write(&existing_host_file, "secret\n").unwrap();
    let missing_host_file = fx.root.join("missing-host-file");

    for (name, target) in [
        ("existing", &existing_host_file),
        ("missing", &missing_host_file),
    ] {
        let unused = fx.make_repo(&format!("unused-{name}"), &[("README.md", "unused\n")]);
        let probing = fx.make_repo(
            &format!("probing-{name}"),
            &[("skills/alpha/SKILL.md", &skill_md("alpha"))],
        );
        fx.add_submodule(&probing, &unused, "vendor/unused");
        std::os::unix::fs::symlink(target, probing.join("probe-link")).unwrap();
        fs::create_dir_all(probing.join(".claude")).unwrap();
        std::os::unix::fs::symlink(target, probing.join(".claude/skills")).unwrap();
        fx.git(&probing, &["add", "-A"]);
        fx.git(&probing, &["commit", "-q", "-m", "external symlink"]);

        let result = fx.add_from(&probing, &["--skill", "alpha"]);
        assert_ok(&result);
        assert!(!fx.fetched("vendor/unused"), "{name}");
    }
}

#[cfg(unix)]
#[test]
fn external_skill_md_symlink_above_nested_ignored_for_discovery_and_fetch() {
    let fx = Fixture::new();
    let existing_host_file = fx.root.join("existing-host-skill.md");
    fs::write(&existing_host_file, skill_md("host-secret")).unwrap();
    let missing_host_file = fx.root.join("missing-host-skill.md");

    let mut outcomes: Vec<(String, Vec<String>)> = Vec::new();
    for (name, target) in [
        ("existing", &existing_host_file),
        ("missing", &missing_host_file),
    ] {
        let unused = fx.make_repo(
            &format!("unused-nested-{name}"),
            &[("README.md", "unused\n")],
        );
        let probing = fx.make_repo(
            &format!("probing-nested-{name}"),
            &[("skills/category/nested/SKILL.md", &skill_md("nested"))],
        );
        fx.add_submodule(&probing, &unused, "vendor/unused");
        std::os::unix::fs::symlink(target, probing.join("skills/category/SKILL.md")).unwrap();
        fx.git(&probing, &["add", "-A"]);
        fx.git(
            &probing,
            &["commit", "-q", "-m", "external SKILL.md symlink"],
        );

        let result = fx.add_from(&probing, &["--list"]);
        assert_ok(&result);
        assert_stdout_contains(&result, "nested");
        assert!(!result.stdout.contains("host-secret"), "{name}");
        assert!(!fx.fetched("vendor/unused"), "{name}");

        let trace_log = fs::read_to_string(&fx.trace).unwrap_or_default();
        let fetched_submodules: Vec<String> = trace_log
            .split("--path ")
            .skip(1)
            .filter_map(|rest| rest.split(' ').next().map(|s| s.to_string()))
            .collect();
        let normalized_stdout = result
            .stdout
            .replace(&file_url(&probing), "<source>")
            .replace(&*probing.to_string_lossy(), "<source>");
        outcomes.push((normalized_stdout, fetched_submodules));
    }
    assert_eq!(outcomes[0], outcomes[1]);
}
