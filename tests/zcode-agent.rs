use skills::agents::definitions::is_zcode_installed;
use std::path::{Path, MAIN_SEPARATOR};

#[test]
fn uses_zcode_global_and_project_directories() {
    let agent = skills::agents::definitions::get_agent(skills::types::AgentType::Zcode).unwrap();
    let home = std::path::PathBuf::from(std::env::var_os("HOME").expect("HOME set by test runner"));
    assert_eq!(agent.name, "zcode");
    assert_eq!(agent.display_name, "ZCode");
    assert_eq!(
        Path::new(&agent.skills_dir),
        Path::new(&format!(".agents{MAIN_SEPARATOR}skills"))
    );
    assert_eq!(
        agent.global_skills_dir.as_deref().map(Path::new),
        Some(home.join(".agents").join("skills")).as_deref()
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
