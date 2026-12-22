mod common;
use common::create_test_home_environment;
use skills::agents::installer::{
    install_blob_skill_for_agent, install_skill_for_agent, install_well_known_skill_for_agent,
    InstallOptions,
};
use skills::diagnostics::Diagnostic;
use skills::sources::blob::{BlobSkill, SkillSnapshotFile};
use skills::sources::wellknown::{WellKnownFileContent, WellKnownSkill, WellKnownSkillEntry};
use skills::types::{AgentType, InstallMode, Skill};
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::sync::{Mutex, MutexGuard};

const NESTED: [&str; 3] = ["arxiv", "polymarket", "duckduckgo-search"];

fn skill_md(name: &str) -> String {
    format!("---\nname: {name}\ndescription: test\n---\n")
}

fn write_skill(dir: &Path, name: &str) {
    fs::create_dir_all(dir).expect("mkdir skill dir");
    fs::write(dir.join("SKILL.md"), skill_md(name)).expect("write SKILL.md");
}

fn make_category(dir: &Path) {
    for name in NESTED {
        write_skill(&dir.join(name), name);
    }
}

fn expect_nested_kept(dir: &Path) {
    for name in NESTED {
        assert!(dir.join(name).join("SKILL.md").exists(), "lost {name}");
    }
}

/// upstream stubs the whole test-home environment and re-imports the installer per
/// test; Rust reads HOME at call time, so set the same vars in-process,
/// serialised across this binary's tests.
static ENV_LOCK: Mutex<()> = Mutex::new(());

struct EnvGuard {
    _lock: MutexGuard<'static, ()>,
    saved: Vec<(String, Option<String>)>,
}

impl EnvGuard {
    fn set(vars: &HashMap<String, String>) -> Self {
        let lock = ENV_LOCK.lock().unwrap_or_else(|p| p.into_inner());
        let mut saved = Vec::new();
        for (key, value) in vars {
            saved.push((key.clone(), std::env::var(key).ok()));
            std::env::set_var(key, value);
        }
        Self { _lock: lock, saved }
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (key, value) in &self.saved {
            match value {
                Some(v) => std::env::set_var(key, v),
                None => std::env::remove_var(key),
            }
        }
    }
}

struct Fixture {
    _env: EnvGuard,
    _home: tempfile::TempDir,
    _root: tempfile::TempDir,
    home: PathBuf,
    root: PathBuf,
}

fn fixture() -> Fixture {
    let home = tempfile::tempdir().expect("temp home");
    let root = tempfile::tempdir().expect("temp root");
    let env = EnvGuard::set(&create_test_home_environment(home.path()));
    Fixture {
        home: home.path().to_path_buf(),
        root: root.path().to_path_buf(),
        _env: env,
        _home: home,
        _root: root,
    }
}

fn options(fx: &Fixture, global: bool, mode: InstallMode) -> InstallOptions {
    InstallOptions {
        global,
        cwd: Some(fx.root.clone()),
        mode: Some(mode),
        ..InstallOptions::default()
    }
}

// One installer per install path; each installs a skill named `name` with an
// optional bundled `helper/SKILL.md` (mirrors upstream `installPaths`).
fn install_local(
    fx: &Fixture,
    name: &str,
    global: bool,
    mode: InstallMode,
    helper: bool,
) -> Result<PathBuf, Diagnostic> {
    let src = fx.root.join("src").join(name);
    write_skill(&src, name);
    if helper {
        write_skill(&src.join("helper"), "helper");
    }
    install_skill_for_agent(
        &Skill {
            name: name.into(),
            description: "test".into(),
            path: src.to_string_lossy().into_owned(),
            ..Skill::default()
        },
        AgentType::HermesAgent,
        &options(fx, global, mode),
    )
}

fn install_well_known(
    fx: &Fixture,
    name: &str,
    global: bool,
    mode: InstallMode,
) -> Result<PathBuf, Diagnostic> {
    let mut files = HashMap::new();
    files.insert(
        "SKILL.md".to_string(),
        WellKnownFileContent {
            content: skill_md(name),
            executable: false,
        },
    );
    install_well_known_skill_for_agent(
        &WellKnownSkill {
            files,
            index_entry: WellKnownSkillEntry {
                name: name.into(),
                description: "test".into(),
                url: Some("https://example.com/.well-known/skills".into()),
                ..WellKnownSkillEntry::default()
            },
            name: name.into(),
            ..WellKnownSkill::default()
        },
        AgentType::HermesAgent,
        &options(fx, global, mode),
    )
}

fn install_blob(
    fx: &Fixture,
    name: &str,
    global: bool,
    mode: InstallMode,
    helper: bool,
) -> Result<PathBuf, Diagnostic> {
    let mut files = vec![SkillSnapshotFile {
        path: "SKILL.md".into(),
        contents: skill_md(name),
    }];
    if helper {
        files.push(SkillSnapshotFile {
            path: "helper/SKILL.md".into(),
            contents: skill_md("helper"),
        });
    }
    install_blob_skill_for_agent(
        &BlobSkill {
            files,
            ..BlobSkill::default()
        },
        AgentType::HermesAgent,
        &options(fx, global, mode),
    )
}

type InstallFn = fn(&Fixture, &str, bool, InstallMode, bool) -> Result<PathBuf, Diagnostic>;

fn refuses_global_install_over_hermes_category(install: InstallFn, mode: InstallMode) {
    let fx = fixture();
    let category = fx.home.join(format!(
        ".hermes{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}research"
    ));
    make_category(&category);

    let err = install(&fx, "research", true, mode, false).expect_err("install must be refused");

    assert!(err.message.contains("category directory"), "{err:?}");
    assert!(err.message.contains("arxiv"), "{err:?}");
    expect_nested_kept(&category);
    assert!(!category.join("SKILL.md").exists());
}

#[test]
fn local_refuses_a_global_copy_install_over_a_hermes_category() {
    refuses_global_install_over_hermes_category(install_local, InstallMode::Copy);
}

#[test]
fn local_refuses_a_global_symlink_install_over_a_hermes_category() {
    refuses_global_install_over_hermes_category(install_local, InstallMode::Symlink);
}

#[test]
fn well_known_refuses_a_global_copy_install_over_a_hermes_category() {
    refuses_global_install_over_hermes_category(
        |fx, name, global, mode, _helper| install_well_known(fx, name, global, mode),
        InstallMode::Copy,
    );
}

#[test]
fn well_known_refuses_a_global_symlink_install_over_a_hermes_category() {
    refuses_global_install_over_hermes_category(
        |fx, name, global, mode, _helper| install_well_known(fx, name, global, mode),
        InstallMode::Symlink,
    );
}

#[test]
fn blob_refuses_a_global_copy_install_over_a_hermes_category() {
    refuses_global_install_over_hermes_category(install_blob, InstallMode::Copy);
}

#[test]
fn blob_refuses_a_global_symlink_install_over_a_hermes_category() {
    refuses_global_install_over_hermes_category(install_blob, InstallMode::Symlink);
}

fn refused_symlink_install_writes_no_canonical_copy(install: InstallFn) {
    let fx = fixture();
    let category = fx.home.join(format!(
        ".hermes{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}research"
    ));
    make_category(&category);
    let canonical = fx.home.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}research"
    ));

    let err = install(&fx, "research", true, InstallMode::Symlink, false)
        .expect_err("install must be refused");

    assert!(err.message.contains("category directory"), "{err:?}");
    assert!(!canonical.exists());
    expect_nested_kept(&category);
}

#[test]
fn local_refused_symlink_install_writes_no_canonical_copy() {
    refused_symlink_install_writes_no_canonical_copy(install_local);
}

#[test]
fn well_known_refused_symlink_install_writes_no_canonical_copy() {
    refused_symlink_install_writes_no_canonical_copy(|fx, name, global, mode, _helper| {
        install_well_known(fx, name, global, mode)
    });
}

#[test]
fn blob_refused_symlink_install_writes_no_canonical_copy() {
    refused_symlink_install_writes_no_canonical_copy(install_blob);
}

#[test]
fn refuses_a_project_copy_install_over_a_category() {
    let fx = fixture();
    let category = fx.root.join(format!(
        ".hermes{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}research"
    ));
    make_category(&category);

    install_local(&fx, "research", false, InstallMode::Copy, false)
        .expect_err("install must be refused");

    expect_nested_kept(&category);
}

#[test]
fn refuses_when_the_category_sits_at_the_canonical_path() {
    let fx = fixture();
    let category = fx.home.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}research"
    ));
    make_category(&category);

    install_local(&fx, "research", true, InstallMode::Symlink, false)
        .expect_err("install must be refused");

    expect_nested_kept(&category);
}

#[test]
fn reinstalls_a_flat_skill_in_copy_mode() {
    let fx = fixture();
    let opts = (true, InstallMode::Copy);
    install_local(&fx, "flat", opts.0, opts.1, false).expect("first install succeeds");
    install_local(&fx, "flat", opts.0, opts.1, false).expect("second install succeeds");
}

#[test]
fn reinstalls_a_flat_skill_in_symlink_mode() {
    let fx = fixture();
    let opts = (true, InstallMode::Symlink);
    install_local(&fx, "flat", opts.0, opts.1, false).expect("first install succeeds");
    install_local(&fx, "flat", opts.0, opts.1, false).expect("second install succeeds");
}

fn reinstalls_skill_bundling_helper(install: InstallFn, mode: InstallMode, fx: &Fixture) {
    install(fx, "bundle", true, mode, true).expect("first install succeeds");
    let second = install(fx, "bundle", true, mode, true).expect("second install succeeds");
    assert!(second.exists());

    let dir = fx.home.join(format!(
        ".hermes{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}bundle"
    ));
    let content = fs::read_to_string(dir.join(format!("helper{MAIN_SEPARATOR}SKILL.md")))
        .expect("read helper SKILL.md");
    assert!(content.contains("name: helper"));
}

#[test]
fn local_reinstalls_a_skill_that_bundles_helper_skill_md_in_copy_mode() {
    let fx = fixture();
    reinstalls_skill_bundling_helper(install_local, InstallMode::Copy, &fx);
}

#[test]
fn local_reinstalls_a_skill_that_bundles_helper_skill_md_in_symlink_mode() {
    let fx = fixture();
    reinstalls_skill_bundling_helper(install_local, InstallMode::Symlink, &fx);
}

#[test]
fn blob_reinstalls_a_skill_that_bundles_helper_skill_md_in_copy_mode() {
    let fx = fixture();
    reinstalls_skill_bundling_helper(install_blob, InstallMode::Copy, &fx);
}

#[test]
fn blob_reinstalls_a_skill_that_bundles_helper_skill_md_in_symlink_mode() {
    let fx = fixture();
    reinstalls_skill_bundling_helper(install_blob, InstallMode::Symlink, &fx);
}
