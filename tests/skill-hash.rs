use skills::skills::hash::{compute_skill_folder_hash, hash_skill_files, HashedFile};
use std::fs;
#[cfg(unix)]
use std::os::unix::fs::symlink;
use std::path::MAIN_SEPARATOR;
#[test]
fn sorts_file_paths_by_utf8_bytes() {
    let files = [
        HashedFile {
            path: "b.md".into(),
            content: b"1".to_vec(),
        },
        HashedFile {
            path: "B.md".into(),
            content: b"2".to_vec(),
        },
        HashedFile {
            path: "ä.md".into(),
            content: b"3".to_vec(),
        },
    ];
    let expected = hash_skill_files(&files).unwrap();
    assert_eq!(
        expected,
        hash_skill_files(&[files[1].clone(), files[0].clone(), files[2].clone()]).unwrap()
    );
    assert_eq!(
        expected,
        hash_skill_files(&[files[2].clone(), files[1].clone(), files[0].clone()]).unwrap()
    );
}
#[test]
fn hashes_symlinked_files_by_content() {
    let d = tempfile::tempdir().unwrap();
    let linked = d.path().join("linked");
    fs::create_dir_all(linked.join("docs")).unwrap();
    fs::write(linked.join("SKILL.md"), "a\n").unwrap();
    fs::write(linked.join("b-source.md"), "b\n").unwrap();
    #[cfg(unix)]
    symlink(
        format!("..{MAIN_SEPARATOR}b-source.md"),
        linked.join(format!("docs{MAIN_SEPARATOR}b.md")),
    )
    .unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(
        format!("..{MAIN_SEPARATOR}b-source.md"),
        linked.join(format!("docs{MAIN_SEPARATOR}b.md")),
    )
    .unwrap();
    let plain = d.path().join("plain");
    fs::create_dir_all(plain.join("docs")).unwrap();
    fs::write(plain.join("SKILL.md"), "a\n").unwrap();
    fs::write(plain.join(format!("docs{MAIN_SEPARATOR}b.md")), "b\n").unwrap();
    fs::write(plain.join("b-source.md"), "b\n").unwrap();
    assert_eq!(
        compute_skill_folder_hash(&linked).unwrap(),
        compute_skill_folder_hash(&plain).unwrap()
    );
}
#[test]
fn documented_hash_vectors() {
    assert_eq!(
        hash_skill_files(&[]).unwrap(),
        "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
    );
    assert_eq!(
        hash_skill_files(&[HashedFile {
            path: "SKILL.md".into(),
            content: b"# hi\n".to_vec()
        }])
        .unwrap(),
        "93c36952d8843b33e68ae970ebabcc03e1687c9bb0dd1ecaf357060318952f55"
    );
    assert_eq!(
        hash_skill_files(&[
            HashedFile {
                path: "docs/b.md".into(),
                content: b"b\n".to_vec()
            },
            HashedFile {
                path: "SKILL.md".into(),
                content: b"a\n".to_vec()
            }
        ])
        .unwrap(),
        "b22c4d22aa319d2924312fa18fcbfedc88fa89c74dbd8f298c683e1caf7b7f24"
    );
}
#[test]
fn sorts_paths_and_frames_files() {
    let files = [
        HashedFile {
            path: "b.md".into(),
            content: b"1".to_vec(),
        },
        HashedFile {
            path: "B.md".into(),
            content: b"2".to_vec(),
        },
        HashedFile {
            path: "ä.md".into(),
            content: b"3".to_vec(),
        },
    ];
    assert_eq!(
        hash_skill_files(&files).unwrap(),
        hash_skill_files(&[files[1].clone(), files[0].clone(), files[2].clone()]).unwrap()
    );
    assert_eq!(
        hash_skill_files(&files).unwrap(),
        hash_skill_files(&[files[2].clone(), files[1].clone(), files[0].clone()]).unwrap()
    );
    assert_ne!(
        hash_skill_files(&[HashedFile {
            path: "ab".into(),
            content: b"c".to_vec()
        }])
        .unwrap(),
        hash_skill_files(&[HashedFile {
            path: "a".into(),
            content: b"bc".to_vec()
        }])
        .unwrap()
    );
    assert_ne!(
        hash_skill_files(&[
            HashedFile {
                path: "a".into(),
                content: b"x".to_vec()
            },
            HashedFile {
                path: "b".into(),
                content: vec![]
            }
        ])
        .unwrap(),
        hash_skill_files(&[HashedFile {
            path: "a".into(),
            content: b"xb".to_vec()
        }])
        .unwrap()
    );
}
#[test]
fn text_normalization_binary_crlf_and_windows_separators() {
    assert_eq!(
        hash_skill_files(&[HashedFile {
            path: "SKILL.md".into(),
            content: b"# hi\r\nthere\r\n".to_vec()
        }])
        .unwrap(),
        hash_skill_files(&[HashedFile {
            path: "SKILL.md".into(),
            content: b"# hi\nthere\n".to_vec()
        }])
        .unwrap()
    );
    assert_ne!(
        hash_skill_files(&[HashedFile {
            path: "a.bin".into(),
            content: vec![0, 13, 10]
        }])
        .unwrap(),
        hash_skill_files(&[HashedFile {
            path: "a.bin".into(),
            content: vec![0, 10]
        }])
        .unwrap()
    );
    assert_eq!(
        hash_skill_files(&[HashedFile {
            path: "docs\\b.md".into(),
            content: b"b".to_vec()
        }])
        .unwrap(),
        hash_skill_files(&[HashedFile {
            path: "docs/b.md".into(),
            content: b"b".to_vec()
        }])
        .unwrap()
    );
}
#[test]
fn hashes_disk_folder_like_vectors() {
    let d = tempfile::tempdir().unwrap();
    let s = d.path().join("skill");
    fs::create_dir_all(s.join("docs")).unwrap();
    fs::write(s.join("SKILL.md"), "a\n").unwrap();
    fs::write(s.join(format!("docs{MAIN_SEPARATOR}b.md")), "b\n").unwrap();
    assert_eq!(
        compute_skill_folder_hash(&s).unwrap(),
        "b22c4d22aa319d2924312fa18fcbfedc88fa89c74dbd8f298c683e1caf7b7f24"
    );
}
#[test]
fn installed_copy_hash_matches_and_ignores_excluded_files() {
    let d = tempfile::tempdir().unwrap();
    let s = d.path().join("skill");
    fs::create_dir_all(s.join("docs")).unwrap();
    fs::write(s.join("SKILL.md"), "a\n").unwrap();
    fs::write(s.join(format!("docs{MAIN_SEPARATOR}b.md")), "b\n").unwrap();
    fs::write(s.join("metadata.json"), "{}").unwrap();
    fs::create_dir_all(s.join(".git")).unwrap();
    fs::write(s.join(format!(".git{MAIN_SEPARATOR}HEAD")), "ref").unwrap();
    fs::create_dir_all(s.join(format!("node_modules{MAIN_SEPARATOR}x"))).unwrap();
    fs::write(
        s.join(format!(
            "node_modules{MAIN_SEPARATOR}x{MAIN_SEPARATOR}index.js"
        )),
        "x",
    )
    .unwrap();
    let copied = d.path().join("installed");
    skills::agents::installer::copy_directory(&s, &copied, None).unwrap();
    assert_eq!(
        compute_skill_folder_hash(&copied).unwrap(),
        compute_skill_folder_hash(&s).unwrap()
    );
}
#[test]
fn hashes_symlinked_files_skips_escape_and_cycles() {
    let d = tempfile::tempdir().unwrap();
    let s = d.path().join("skill");
    fs::create_dir_all(s.join("docs")).unwrap();
    fs::write(s.join("SKILL.md"), "a\n").unwrap();
    fs::write(s.join(format!("docs{MAIN_SEPARATOR}b.md")), "b\n").unwrap();
    let before = compute_skill_folder_hash(&s).unwrap();
    fs::write(d.path().join("secret.txt"), "secret").unwrap();
    #[cfg(unix)]
    {
        symlink(d.path().join("secret.txt"), s.join("secret.txt")).unwrap();
        symlink(d.path(), s.join("parent")).unwrap();
        symlink("..", s.join(format!("docs{MAIN_SEPARATOR}loop"))).unwrap();
    }
    #[cfg(windows)]
    {
        std::os::windows::fs::symlink_file(d.path().join("secret.txt"), s.join("secret.txt"))
            .unwrap();
        std::os::windows::fs::symlink_dir(d.path(), s.join("parent")).unwrap();
    }
    #[cfg(unix)]
    symlink(d.path().join("nowhere"), s.join("broken")).unwrap();
    #[cfg(windows)]
    std::os::windows::fs::symlink_file(d.path().join("nowhere"), s.join("broken")).unwrap();
    assert_eq!(compute_skill_folder_hash(&s).unwrap(), before);
}
#[cfg(unix)]
#[test]
fn hashes_internal_symlinked_file_by_content() {
    let d = tempfile::tempdir().unwrap();
    let linked = d.path().join("linked");
    fs::create_dir_all(linked.join("docs")).unwrap();
    fs::write(linked.join("SKILL.md"), "a\n").unwrap();
    fs::write(linked.join("b-source.md"), "b\n").unwrap();
    symlink(
        format!("..{MAIN_SEPARATOR}b-source.md"),
        linked.join(format!("docs{MAIN_SEPARATOR}b.md")),
    )
    .unwrap();
    let plain = d.path().join("plain");
    fs::create_dir_all(plain.join("docs")).unwrap();
    fs::write(plain.join("SKILL.md"), "a\n").unwrap();
    fs::write(plain.join(format!("docs{MAIN_SEPARATOR}b.md")), "b\n").unwrap();
    fs::write(plain.join("b-source.md"), "b\n").unwrap();
    assert_eq!(
        compute_skill_folder_hash(&linked).unwrap(),
        compute_skill_folder_hash(&plain).unwrap()
    );
}
#[test]
fn migrates_v1_lock_in_memory_without_writing() {
    let d = tempfile::tempdir().unwrap();
    let alpha = d.path().join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    let gamma = d.path().join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gamma"
    ));
    fs::create_dir_all(&alpha).unwrap();
    fs::create_dir_all(&gamma).unwrap();
    fs::write(alpha.join("SKILL.md"), "a\n").unwrap();
    fs::write(gamma.join("SKILL.md"), "g\n").unwrap();
    let legacy = skills::lock::local::compute_legacy_skill_folder_hash(&alpha).unwrap();
    let json = serde_json::json!({"version":1,"skills":{"alpha":{"source":"owner/repo","sourceType":"github","computedHash":legacy},"beta":{"source":"owner/repo","sourceType":"github","computedHash":"v1-hash"},"gamma":{"source":"owner/repo","sourceType":"github","computedHash":"v1-hash"}}});
    fs::write(d.path().join("skills-lock.json"), json.to_string()).unwrap();
    let lock = skills::lock::local::read_local_lock(Some(d.path()), false).unwrap();
    assert_eq!(lock.version, 2);
    assert_eq!(
        lock.skills["alpha"].computed_hash,
        compute_skill_folder_hash(&alpha).unwrap()
    );
    assert_eq!(lock.skills["beta"].computed_hash, "");
    assert_eq!(lock.skills["gamma"].computed_hash, "");
    assert_eq!(
        serde_json::from_str::<serde_json::Value>(
            &fs::read_to_string(d.path().join("skills-lock.json")).unwrap()
        )
        .unwrap()["version"],
        1
    );
}
#[test]
fn migrates_only_matching_installed_skill_hash() {
    let d = tempfile::tempdir().unwrap();
    let alpha = d.path().join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    let gamma = d.path().join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gamma"
    ));
    fs::create_dir_all(&alpha).unwrap();
    fs::create_dir_all(&gamma).unwrap();
    fs::write(alpha.join("SKILL.md"), "a\n").unwrap();
    fs::write(gamma.join("SKILL.md"), "g\n").unwrap();
    let legacy = skills::lock::local::compute_legacy_skill_folder_hash(&alpha).unwrap();
    fs::write(d.path().join("skills-lock.json"),serde_json::json!({"version":1,"skills":{"alpha":{"source":"owner/repo","sourceType":"github","computedHash":legacy},"beta":{"source":"owner/repo","sourceType":"github","computedHash":"v1-hash"},"gamma":{"source":"owner/repo","sourceType":"github","computedHash":"v1-hash"}}}).to_string()).unwrap();
    let lock = skills::lock::local::read_local_lock(Some(d.path()), false).unwrap();
    assert_eq!(
        lock.skills["alpha"].computed_hash,
        compute_skill_folder_hash(&alpha).unwrap()
    );
    assert_eq!(lock.skills["beta"].computed_hash, "");
    assert_eq!(lock.skills["gamma"].computed_hash, "");
}
#[test]
fn persists_migrated_v1_lock_when_requested() {
    let d = tempfile::tempdir().unwrap();
    let alpha = d.path().join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    fs::create_dir_all(&alpha).unwrap();
    fs::write(alpha.join("SKILL.md"), "a\n").unwrap();
    let hash = skills::lock::local::compute_legacy_skill_folder_hash(&alpha).unwrap();
    fs::write(d.path().join("skills-lock.json"),serde_json::json!({"version":1,"skills":{"alpha":{"source":"owner/repo","sourceType":"github","computedHash":hash}}}).to_string()).unwrap();
    skills::lock::local::read_local_lock(Some(d.path()), true).unwrap();
    let written: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(d.path().join("skills-lock.json")).unwrap())
            .unwrap();
    assert_eq!(written["version"], 2);
    assert_eq!(written["skills"]["alpha"]["source"], "owner/repo");
    assert_eq!(
        written["skills"]["alpha"]["computedHash"],
        compute_skill_folder_hash(&alpha).unwrap()
    );
}
#[test]
fn reports_locked_skills_tracked_modified_or_missing() {
    let d = tempfile::tempdir().unwrap();
    let alpha = d.path().join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    ));
    let _beta = d
        .path()
        .join(format!(".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}beta"));
    let gamma = d.path().join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}gamma"
    ));
    fs::create_dir_all(&alpha).unwrap();
    fs::create_dir_all(&gamma).unwrap();
    fs::write(alpha.join("SKILL.md"), "a\n").unwrap();
    fs::write(gamma.join("SKILL.md"), "g\n").unwrap();
    let lock = skills::lock::local::LocalSkillLockFile {
        version: 2,
        skills: [
            (
                "alpha".into(),
                skills::lock::local::LocalSkillLockEntry {
                    source: "owner/repo".into(),
                    source_type: "github".into(),
                    computed_hash: compute_skill_folder_hash(&alpha).unwrap(),
                    ..Default::default()
                },
            ),
            (
                "beta".into(),
                skills::lock::local::LocalSkillLockEntry {
                    source: "owner/repo".into(),
                    source_type: "github".into(),
                    computed_hash: String::new(),
                    ..Default::default()
                },
            ),
            (
                "gamma".into(),
                skills::lock::local::LocalSkillLockEntry {
                    source: "owner/repo".into(),
                    source_type: "github".into(),
                    computed_hash: "v1-hash".into(),
                    ..Default::default()
                },
            ),
        ]
        .into(),
    };
    assert_eq!(
        skills::lock::local::get_locked_skill_state("alpha", &lock.skills["alpha"], Some(d.path()))
            .unwrap(),
        "tracked"
    );
    assert_eq!(
        skills::lock::local::get_locked_skill_state("beta", &lock.skills["beta"], Some(d.path()))
            .unwrap(),
        "missing"
    );
    assert_eq!(
        skills::lock::local::get_locked_skill_state("gamma", &lock.skills["gamma"], Some(d.path()))
            .unwrap(),
        "modified"
    );
    fs::write(alpha.join("SKILL.md"), "a\r\n").unwrap();
    assert_eq!(
        skills::lock::local::get_locked_skill_state("alpha", &lock.skills["alpha"], Some(d.path()))
            .unwrap(),
        "tracked"
    );
    fs::write(alpha.join("SKILL.md"), "edited\n").unwrap();
    assert_eq!(
        skills::lock::local::get_locked_skill_state("alpha", &lock.skills["alpha"], Some(d.path()))
            .unwrap(),
        "modified"
    );
}
