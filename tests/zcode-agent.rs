//! Ported from referenences/vendor/skills/tests/zcode-agent.test
use skills::agents::definitions::is_zcode_installed;

#[test]
fn uses_zcode_global_and_project_directories() {
    let agent = skills::agents::definitions::get_agent(skills::types::AgentType::Zcode).unwrap();
    let home = std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME set by test runner"));
    assert_eq!(agent.name, "zcode");
    assert_eq!(agent.display_name, "ZCode");
    assert_eq!(agent.skills_dir, ".zcode/skills");
    assert_eq!(
        agent.global_skills_dir.as_deref(),
        Some(home.join(".zcode").join("skills").to_str().unwrap())
    );
}

#[test]
fn detects_zcode_from_home_directory() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".zcode")).unwrap();
    assert!(is_zcode_installed(Some(home.path())));
}

#[test]
fn detects_zcode_from_macos_app_bundle() {
    // upstream arrangement: bundle path `/Applications/ZCode.app` is the only
    // signal. The Rust stub has no pathExists predicate, so the bundle is
    // created for real under the temp home (Applications/ZCode.app) with
    // no .zcode marker present.
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join("Applications").join("ZCode.app")).unwrap();
    assert!(!home.path().join(".zcode").exists());
    assert!(is_zcode_installed(Some(home.path())));
}

#[test]
fn returns_false_when_no_known_zcode_path_exists() {
    let home = tempfile::tempdir().unwrap();
    assert!(!is_zcode_installed(Some(home.path())));
}
