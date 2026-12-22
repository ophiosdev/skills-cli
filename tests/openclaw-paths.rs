use skills::agents::definitions::get_openclaw_global_skills_dir;
use std::path::MAIN_SEPARATOR;

#[test]
fn prefers_openclaw_when_present() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".openclaw")).unwrap();
    std::fs::create_dir_all(home.path().join(".clawdbot")).unwrap();
    std::fs::create_dir_all(home.path().join(".moltbot")).unwrap();
    assert_eq!(
        get_openclaw_global_skills_dir(Some(home.path())),
        home.path().join(format!(".openclaw{MAIN_SEPARATOR}skills"))
    );
}

#[test]
fn falls_back_to_clawdbot_when_openclaw_missing() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".clawdbot")).unwrap();
    std::fs::create_dir_all(home.path().join(".moltbot")).unwrap();
    assert_eq!(
        get_openclaw_global_skills_dir(Some(home.path())),
        home.path().join(format!(".clawdbot{MAIN_SEPARATOR}skills"))
    );
}

#[test]
fn falls_back_to_moltbot_when_only_legacy_path_exists() {
    let home = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(home.path().join(".moltbot")).unwrap();
    assert_eq!(
        get_openclaw_global_skills_dir(Some(home.path())),
        home.path().join(format!(".moltbot{MAIN_SEPARATOR}skills"))
    );
}

#[test]
fn defaults_to_openclaw_when_no_known_path_exists() {
    let home = tempfile::tempdir().unwrap();
    assert_eq!(
        get_openclaw_global_skills_dir(Some(home.path())),
        home.path().join(format!(".openclaw{MAIN_SEPARATOR}skills"))
    );
}
