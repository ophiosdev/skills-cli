use skills::sources::update_source::{
    build_github_compare_url, build_local_clone_source, build_local_update_source,
    build_reinstall_commands, build_update_install_source, format_source_input,
    locked_subpath_for_update, matches_update_source, shell_quote,
    should_use_full_depth_for_update, LocalUpdateSourceEntry, ReinstallSkill, UpdateSourceEntry,
};

fn entry(
    source: &str,
    source_type: Option<&str>,
    source_url: Option<&str>,
    r#ref: Option<&str>,
    skill_path: Option<&str>,
) -> UpdateSourceEntry {
    UpdateSourceEntry {
        source: source.into(),
        source_type: source_type.map(str::to_owned),
        source_url: source_url.map(str::to_owned),
        r#ref: r#ref.map(str::to_owned),
        skill_path: skill_path.map(str::to_owned),
        ..Default::default()
    }
}

fn local(
    source: &str,
    source_type: Option<&str>,
    source_url: Option<&str>,
    r#ref: Option<&str>,
    skill_path: Option<&str>,
) -> LocalUpdateSourceEntry {
    LocalUpdateSourceEntry {
        source: source.into(),
        source_type: source_type.map(str::to_owned),
        source_url: source_url.map(str::to_owned),
        r#ref: r#ref.map(str::to_owned),
        skill_path: skill_path.map(str::to_owned),
        ..Default::default()
    }
}

#[test]
fn matches_public_github_source_by_shorthand_or_repository_url() {
    let e = entry("Owner/Repo", Some("github"), None, None, None);
    assert!(matches_update_source(&e, Some("owner/repo")));
    assert!(matches_update_source(
        &e,
        Some("https://github.com/owner/repo.git")
    ));
    assert!(matches_update_source(
        &e,
        Some("https://github.com:443/owner/repo")
    ));
    assert!(!matches_update_source(
        &e,
        Some("https://git.example.test/owner/repo.git")
    ));
}

#[test]
fn matches_legacy_non_github_shorthand_only_by_full_url() {
    let url = "https://gitlab.example.test/owner/repo.git";
    let e = entry("owner/repo", Some("git"), Some(url), None, None);
    assert!(!matches_update_source(&e, Some("owner/repo")));
    assert!(matches_update_source(&e, Some(url)));
}

#[test]
fn requires_host_for_legacy_gitlab_subgroup() {
    for host in ["gitlab.com", "git.example.test"] {
        let source = "some_team/subgroup/repo";
        let url = format!("https://{host}/{source}.git");
        let e = entry(source, Some("gitlab"), Some(&url), None, None);
        assert!(!matches_update_source(&e, Some(source)));
        assert!(matches_update_source(&e, Some(&url)));
    }
}

#[test]
fn matches_github_ssh_scp_source_across_transports() {
    let url = "git@github.com:Owner/Repo.git";
    let e = entry("Owner/Repo", Some("git"), Some(url), None, None);
    assert!(matches_update_source(&e, Some("owner/repo")));
    assert!(matches_update_source(
        &e,
        Some("https://github.com/owner/repo")
    ));
    assert!(matches_update_source(
        &entry("owner/repo", Some("github"), None, None, None),
        Some(url)
    ));
    assert!(!matches_update_source(
        &e,
        Some("git@gitlab.com:Owner/Repo.git")
    ));
    assert!(!matches_update_source(
        &e,
        Some("ssh://git@ssh.github.com:22/Owner/Repo.git")
    ));
}

#[test]
fn matches_github_ssh_url_source_across_transports() {
    let url = "ssh://git@github.com/Owner/Repo.git";
    let e = entry("Owner/Repo", Some("git"), Some(url), None, None);
    assert!(matches_update_source(&e, Some("owner/repo")));
    assert!(matches_update_source(
        &e,
        Some("https://github.com/owner/repo")
    ));
    assert!(matches_update_source(
        &entry("owner/repo", Some("github"), None, None, None),
        Some(url)
    ));
    assert!(!matches_update_source(
        &e,
        Some("git@gitlab.com:Owner/Repo.git")
    ));
    assert!(!matches_update_source(
        &e,
        Some("ssh://git@ssh.github.com:22/Owner/Repo.git")
    ));
}

#[test]
fn matches_github_ssh_over_https_source_across_transports() {
    let url = "ssh://git@ssh.github.com:443/Owner/Repo.git";
    let e = entry("Owner/Repo", Some("git"), Some(url), None, None);
    assert!(matches_update_source(&e, Some("owner/repo")));
    assert!(matches_update_source(
        &e,
        Some("https://github.com/owner/repo")
    ));
    assert!(matches_update_source(
        &entry("owner/repo", Some("github"), None, None, None),
        Some(url)
    ));
    assert!(!matches_update_source(
        &e,
        Some("git@gitlab.com:Owner/Repo.git")
    ));
    assert!(!matches_update_source(
        &e,
        Some("ssh://git@ssh.github.com:22/Owner/Repo.git")
    ));
}

#[test]
fn matches_gitlab_web_install_url() {
    let url = "https://gitlab.com/group/team/repo.git";
    let e = entry(url, Some("gitlab"), Some(url), None, None);
    assert!(matches_update_source(
        &e,
        Some("https://gitlab.com/group/team/repo")
    ));
    assert!(!matches_update_source(
        &e,
        Some("https://other.example/group/team/repo")
    ));
    assert!(!matches_update_source(
        &e,
        Some("https://gitlab.com/group/team/repo/-/tree/other")
    ));
}

#[test]
fn expands_github_shorthand_to_cloneable_url() {
    assert_eq!(
        build_local_clone_source(&local("owner/repo", Some("github"), None, None, None)).as_deref(),
        Some("https://github.com/owner/repo.git")
    );
}

#[test]
fn preserves_explicit_clone_source_url() {
    assert_eq!(
        build_local_clone_source(&local(
            "owner/repo",
            Some("github"),
            Some("https://github.com/owner/repo.git"),
            None,
            None
        ))
        .as_deref(),
        Some("https://github.com/owner/repo.git")
    );
}

#[test]
fn preserves_non_github_clone_url() {
    assert_eq!(
        build_local_clone_source(&local(
            "acme/skills",
            Some("git"),
            Some("https://gitlab.example.com/acme/skills.git"),
            None,
            None
        ))
        .as_deref(),
        Some("https://gitlab.example.com/acme/skills.git")
    );
}

#[test]
fn generic_git_shorthand_without_url_fails_closed() {
    assert_eq!(
        build_local_clone_source(&local("acme/skills", Some("git"), None, None, None)),
        None
    );
}

#[test]
fn appends_ref_fragment_when_present() {
    assert_eq!(
        format_source_input("https://github.com/owner/repo.git", Some("feature/install")),
        "https://github.com/owner/repo.git#feature%2Finstall"
    );
}

#[test]
fn preserves_locked_ref_containing_at_without_skill_filter() {
    let source = build_update_install_source(&entry(
        "owner/repo",
        Some("github"),
        None,
        Some("release/team@v2"),
        None,
    ))
    .unwrap();
    let parsed = skills::sources::parser::parse_source(&source, &Default::default()).unwrap();
    assert_eq!(parsed.r#ref.as_deref(), Some("release/team@v2"), "{source}");
    assert_eq!(parsed.skill_filter, None, "{source}");
}

#[test]
fn leaves_source_unchanged_when_ref_missing() {
    assert_eq!(
        format_source_input("https://github.com/owner/repo.git", None),
        "https://github.com/owner/repo.git"
    );
}

#[test]
fn builds_root_install_source_without_trailing_slash() {
    assert_eq!(
        build_update_install_source(&entry(
            "owner/repo",
            None,
            Some("https://github.com/owner/repo.git"),
            Some("feature/install"),
            Some("SKILL.md")
        ))
        .as_deref(),
        Some("owner/repo#feature%2Finstall")
    );
}

#[test]
fn builds_nested_install_source_with_ref() {
    assert_eq!(
        build_update_install_source(&entry(
            "owner/repo",
            Some("github"),
            Some("https://github.com/owner/repo.git"),
            Some("feature/install"),
            Some("skills/my-skill/SKILL.md")
        ))
        .as_deref(),
        Some("owner/repo/skills/my-skill#feature%2Finstall")
    );
}

#[test]
fn uses_non_github_source_url_for_host_stripped_source() {
    assert_eq!(
        build_update_install_source(&entry(
            "acme/skills",
            Some("git"),
            Some("https://gitlab.example.com/acme/skills.git"),
            Some("main"),
            Some("skills/my-skill/SKILL.md")
        ))
        .as_deref(),
        Some("https://gitlab.example.com/acme/skills.git#main")
    );
}

#[test]
fn non_github_install_source_without_url_fails_closed() {
    assert_eq!(
        build_update_install_source(&entry(
            "acme/skills",
            Some("git"),
            None,
            None,
            Some("skills/my-skill/SKILL.md")
        )),
        None
    );
}

#[test]
fn falls_back_to_source_url_when_skill_path_missing() {
    assert_eq!(
        build_update_install_source(&entry(
            "owner/repo",
            None,
            Some("https://github.com/owner/repo.git"),
            Some("feature/install"),
            None
        ))
        .as_deref(),
        Some("https://github.com/owner/repo.git#feature%2Finstall")
    );
}

#[test]
fn appends_locked_skill_folder_with_ref() {
    assert_eq!(
        build_local_update_source(&local(
            "owner/repo",
            Some("github"),
            None,
            Some("main"),
            Some("skills/my-skill/SKILL.md")
        ))
        .as_deref(),
        Some("owner/repo/skills/my-skill#main")
    );
}

#[test]
fn appends_locked_skill_folder_without_ref() {
    assert_eq!(
        build_local_update_source(&local(
            "owner/repo",
            Some("github"),
            None,
            None,
            Some("skills/my-skill/SKILL.md")
        ))
        .as_deref(),
        Some("owner/repo/skills/my-skill")
    );
}

#[test]
fn root_skill_path_does_not_add_trailing_slash() {
    assert_eq!(
        build_local_update_source(&local(
            "owner/repo",
            Some("github"),
            None,
            None,
            Some("SKILL.md")
        ))
        .as_deref(),
        Some("owner/repo")
    );
}

#[test]
fn uses_bare_source_when_skill_path_missing() {
    assert_eq!(
        build_local_update_source(&local(
            "owner/repo",
            Some("github"),
            None,
            Some("main"),
            None
        ))
        .as_deref(),
        Some("owner/repo#main")
    );
}

#[test]
fn does_not_append_folder_to_scp_style_ssh_source() {
    assert_eq!(
        build_local_update_source(&local(
            "git@gitea.example.com:owner/repo.git",
            None,
            None,
            None,
            Some("skills/my-skill/SKILL.md")
        ))
        .as_deref(),
        Some("git@gitea.example.com:owner/repo.git")
    );
}

#[test]
fn keeps_ref_on_ssh_source_when_dropping_folder() {
    assert_eq!(
        build_local_update_source(&local(
            "git@gitea.example.com:owner/repo.git",
            None,
            None,
            Some("main"),
            Some("skills/my-skill/SKILL.md")
        ))
        .as_deref(),
        Some("git@gitea.example.com:owner/repo.git#main")
    );
}

#[test]
fn does_not_append_folder_to_ssh_url_without_git_suffix() {
    assert_eq!(
        build_local_update_source(&local(
            "ssh://git@gitea.example.com/owner/repo",
            None,
            None,
            None,
            Some("skills/my-skill/SKILL.md")
        ))
        .as_deref(),
        Some("ssh://git@gitea.example.com/owner/repo")
    );
}

#[test]
fn does_not_append_folder_to_self_hosted_https_git_url() {
    assert_eq!(
        build_local_update_source(&local(
            "https://gitea.example.com/owner/repo.git",
            None,
            None,
            None,
            Some("skills/my-skill/SKILL.md")
        ))
        .as_deref(),
        Some("https://gitea.example.com/owner/repo.git")
    );
}

#[test]
fn uses_source_url_for_self_hosted_gitlab_lock_entry() {
    assert_eq!(
        build_local_update_source(&local(
            "acme/skills",
            Some("git"),
            Some("https://gitlab.example.com/acme/skills.git"),
            Some("main"),
            Some("skills/my-skill/SKILL.md")
        ))
        .as_deref(),
        Some("https://gitlab.example.com/acme/skills.git#main")
    );
}

#[test]
fn generic_git_shorthand_without_source_url_fails_closed() {
    assert_eq!(
        build_local_update_source(&local(
            "acme/skills",
            Some("git"),
            None,
            None,
            Some("skills/my-skill/SKILL.md")
        )),
        None
    );
}

#[test]
fn legacy_gitlab_shorthand_without_source_url_fails_closed() {
    assert_eq!(
        build_local_update_source(&local(
            "acme/skills",
            Some("gitlab"),
            None,
            None,
            Some("skills/my-skill/SKILL.md")
        )),
        None
    );
}

#[test]
fn uses_full_depth_for_ssh_source_that_cannot_append_locked_path() {
    assert!(should_use_full_depth_for_update(&local(
        "git@gitea.example.com:owner/repo.git",
        Some("git"),
        None,
        None,
        Some("plugins/example/skills/deep-skill/SKILL.md")
    )));
}

#[test]
fn uses_full_depth_for_ssh_source_without_git_suffix() {
    assert!(should_use_full_depth_for_update(&local(
        "ssh://git@gitea.example.com/owner/repo",
        Some("git"),
        None,
        None,
        Some("plugins/example/skills/deep-skill/SKILL.md")
    )));
}

#[test]
fn uses_full_depth_for_self_hosted_git_url() {
    assert!(should_use_full_depth_for_update(&local(
        "owner/repo",
        Some("git"),
        Some("https://gitea.example.com/owner/repo.git"),
        None,
        Some("plugins/example/skills/deep-skill/SKILL.md")
    )));
}

#[test]
fn avoids_full_depth_for_github_source() {
    assert!(!should_use_full_depth_for_update(&local(
        "owner/repo",
        Some("github"),
        None,
        None,
        Some("plugins/example/skills/deep-skill/SKILL.md")
    )));
}

#[test]
fn avoids_full_depth_when_skill_path_is_missing() {
    assert!(!should_use_full_depth_for_update(&local(
        "git@gitea.example.com:owner/repo.git",
        Some("git"),
        None,
        None,
        None
    )));
}

#[test]
fn returns_locked_folder_for_generic_git_source() {
    assert_eq!(
        locked_subpath_for_update(&local(
            "owner/repo",
            Some("git"),
            Some("https://gitea.example.com/owner/repo.git"),
            None,
            Some("skills/skill-a/SKILL.md")
        ))
        .as_deref(),
        Some("skills/skill-a")
    );
}

#[test]
fn strips_lowercase_and_mixed_case_skill_md_names() {
    assert_eq!(
        build_update_install_source(&entry(
            "owner/repo",
            Some("github"),
            None,
            None,
            Some("logs-support/skill.md")
        ))
        .as_deref(),
        Some("owner/repo/logs-support")
    );
    assert_eq!(
        build_update_install_source(&entry(
            "owner/repo",
            Some("github"),
            None,
            None,
            Some("skill.md")
        ))
        .as_deref(),
        Some("owner/repo")
    );
    assert_eq!(
        locked_subpath_for_update(&local(
            "owner/repo",
            Some("git"),
            Some("https://gitea.example.com/owner/repo.git"),
            None,
            Some("skills/skill-a/Skill.md")
        ))
        .as_deref(),
        Some("skills/skill-a")
    );
}

#[test]
fn root_skill_has_no_locked_subpath() {
    assert_eq!(
        locked_subpath_for_update(&local(
            "git@gitea.example.com:owner/repo.git",
            Some("git"),
            None,
            None,
            Some("SKILL.md")
        )),
        None
    );
}

#[test]
fn github_source_has_no_locked_subpath() {
    assert_eq!(
        locked_subpath_for_update(&local(
            "owner/repo",
            Some("github"),
            None,
            None,
            Some("skills/skill-a/SKILL.md")
        )),
        None
    );
}

#[test]
fn builds_github_compare_url_for_distinct_commits() {
    let old = "a".repeat(40);
    let new = "b".repeat(40);
    assert_eq!(
        build_github_compare_url(
            "https://github.com/example/skills.git",
            Some(&old),
            Some(&new)
        )
        .as_deref(),
        Some(format!("https://github.com/example/skills/compare/{old}..{new}").as_str())
    );
}

#[test]
fn builds_compare_url_for_github_scp_source() {
    let old = "a".repeat(40);
    let new = "b".repeat(40);
    assert_eq!(
        build_github_compare_url("git@github.com:example/skills.git", Some(&old), Some(&new))
            .as_deref(),
        Some(format!("https://github.com/example/skills/compare/{old}..{new}").as_str())
    );
}

#[test]
fn builds_compare_url_for_github_ssh_url_source() {
    let old = "a".repeat(40);
    let new = "b".repeat(40);
    assert_eq!(
        build_github_compare_url(
            "ssh://git@github.com/example/skills.git",
            Some(&old),
            Some(&new)
        )
        .as_deref(),
        Some(format!("https://github.com/example/skills/compare/{old}..{new}").as_str())
    );
}

#[test]
fn builds_compare_url_for_github_ssh_port22_source() {
    let old = "a".repeat(40);
    let new = "b".repeat(40);
    assert_eq!(
        build_github_compare_url(
            "ssh://git@github.com:22/example/skills.git",
            Some(&old),
            Some(&new)
        )
        .as_deref(),
        Some(format!("https://github.com/example/skills/compare/{old}..{new}").as_str())
    );
}

#[test]
fn builds_compare_url_for_ssh_github_https_port_source() {
    let old = "a".repeat(40);
    let new = "b".repeat(40);
    assert_eq!(
        build_github_compare_url(
            "ssh://git@ssh.github.com:443/example/skills.git",
            Some(&old),
            Some(&new)
        )
        .as_deref(),
        Some(format!("https://github.com/example/skills/compare/{old}..{new}").as_str())
    );
}

#[test]
fn does_not_invent_github_link_for_gitlab_scp_source() {
    let old = "a".repeat(40);
    let new = "b".repeat(40);
    assert_eq!(
        build_github_compare_url("git@gitlab.com:example/skills.git", Some(&old), Some(&new)),
        None
    );
}

#[test]
fn does_not_invent_github_link_for_lookalike_ssh_host() {
    let old = "a".repeat(40);
    let new = "b".repeat(40);
    assert_eq!(
        build_github_compare_url(
            "ssh://git@github.example.com/example/skills.git",
            Some(&old),
            Some(&new)
        ),
        None
    );
}

#[test]
fn does_not_invent_github_link_for_nonstandard_port() {
    let old = "a".repeat(40);
    let new = "b".repeat(40);
    assert_eq!(
        build_github_compare_url(
            "ssh://git@github.com:2222/example/skills.git",
            Some(&old),
            Some(&new)
        ),
        None
    );
}

#[test]
fn does_not_invent_github_link_for_url_with_query() {
    let old = "a".repeat(40);
    let new = "b".repeat(40);
    assert_eq!(
        build_github_compare_url(
            "https://github.com/example/skills.git?token=secret",
            Some(&old),
            Some(&new)
        ),
        None
    );
}

#[test]
fn does_not_invent_github_link_for_url_with_fragment() {
    let old = "a".repeat(40);
    let new = "b".repeat(40);
    assert_eq!(
        build_github_compare_url(
            "https://github.com/example/skills.git#main",
            Some(&old),
            Some(&new)
        ),
        None
    );
}

#[test]
fn does_not_invent_github_link_for_bare_shorthand() {
    let old = "a".repeat(40);
    let new = "b".repeat(40);
    assert_eq!(
        build_github_compare_url("example/skills", Some(&old), Some(&new)),
        None
    );
}

#[test]
fn omits_compare_links_without_distinct_commits_or_github_url() {
    let old = "a".repeat(40);
    let new = "b".repeat(40);
    assert_eq!(
        build_github_compare_url("https://github.com/example/skills.git", None, Some(&new)),
        None
    );
    assert_eq!(
        build_github_compare_url(
            "https://github.com/example/skills.git",
            Some(&old),
            Some("main")
        ),
        None
    );
    assert_eq!(
        build_github_compare_url(
            "https://github.com/example/skills.git",
            Some(&new),
            Some(&new)
        ),
        None
    );
    assert_eq!(
        build_github_compare_url("https://gitlab.com/org/repo", Some(&old), Some(&new)),
        None
    );
}

#[test]
fn keeps_ambiguous_folders_out_of_the_clone_url_and_ref() {
    use skills::sources::parser::{parse_source, ParseSourceOptions};
    let parse = |source: &str| parse_source(source, &ParseSourceOptions::default()).unwrap();
    for (source_type, source, folder) in [
        (
            "gitlab",
            "https://gitlab.com/group/team/repo",
            "skills/review",
        ),
        ("github", "owner/repo", "skills/c#"),
        ("github", "https://github.com/owner/repo", "skills/my-skill"),
        ("github", "https://github.com/owner/repo", "tree/docs"),
        ("github", "github.com/owner/repo", "tree/docs"),
        ("github", "owner/repo", "skills/review:code"),
        ("github", "owner/repo", "skills/line\nbreak"),
    ] {
        let path = format!("{folder}/SKILL.md");
        let locked = local(
            source,
            Some(source_type),
            None,
            Some("release"),
            Some(&path),
        );
        let tracked = entry(
            source,
            Some(source_type),
            None,
            Some("release"),
            Some(&path),
        );
        for built in [
            build_local_update_source(&locked).unwrap(),
            build_update_install_source(&tracked).unwrap(),
        ] {
            let parsed = parse(&built);
            assert_eq!(parsed.url, parse(source).url, "{built}");
            assert_eq!(parsed.r#ref.as_deref(), Some("release"), "{built}");
        }
        assert_eq!(locked_subpath_for_update(&locked).as_deref(), Some(folder));
    }
}

#[cfg(unix)]
#[test]
fn quotes_values_that_a_posix_shell_reads_back() {
    let pasted = [
        "owner/repo",
        "https://example.com/a.git#feature%2Fx",
        "/tmp/my team's skills",
        "$(echo pwned) `id` \"x\" & ; | * ~ !",
        "~/skills",
        "代码审查",
    ];
    let quoted: Vec<String> = pasted
        .iter()
        .map(|value| shell_quote(value, false).unwrap())
        .collect();
    let output = std::process::Command::new("sh")
        .args(["-c", &format!("printf '%s\\n' {}", quoted.join(" "))])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8(output.stdout).unwrap(),
        format!("{}\n", pasted.join("\n"))
    );
}

#[test]
fn quotes_safe_windows_values_and_rejects_unsafe_cross_shell_values() {
    for (value, expected) in [
        ("owner/repo", "owner/repo"),
        ("C:\\my skills", "\"C:\\my skills\""),
        ("/tmp/my team's skills", "\"/tmp/my team's skills\""),
        ("代码审查", "\"代码审查\""),
        ("\x1b[2Jalpha", "alpha"),
    ] {
        assert_eq!(shell_quote(value, true).as_deref(), Some(expected));
    }
    for value in [
        "it's $(whoami)",
        "skill$x&calc",
        "a&calc",
        "a|calc",
        "%COMSPEC%",
        "!PATH!",
        "a^&calc",
        "a\" & calc",
        "a`n calc",
        "a;calc",
        "a<in>out",
        "a\u{201d};calc",
        "C:\\skills\\",
        "a\ncalc",
        "a\rcalc",
        "\x1b[2J",
    ] {
        assert_eq!(shell_quote(value, true), None, "{value:?}");
    }
    assert_eq!(shell_quote("a\ncalc", false), None);
    assert_eq!(shell_quote("a\rcalc", false), None);
}

fn reinstall(name: &str, skill_name: Option<&str>) -> ReinstallSkill {
    ReinstallSkill {
        name: name.into(),
        skill_name: skill_name.map(str::to_owned),
        install_mode: None,
    }
}

#[test]
fn omits_reinstall_commands_with_unsafe_sources_names_or_renames() {
    let alpha = reinstall("alpha", None);
    for (source, windows) in [("owner/repo$x&calc", true), ("--no-config", false)] {
        let hints = build_reinstall_commands(source, std::slice::from_ref(&alpha), false, windows);
        assert!(hints.commands.is_empty());
        assert_eq!(hints.omitted, std::slice::from_ref(&alpha));
    }

    let unsafe_windows = [
        reinstall("evil$x&calc", None),
        reinstall("safe-local", Some("evil%COMSPEC%")),
        reinstall("evil\" & calc", Some("upstream")),
        reinstall("evil`id`", Some("upstream")),
    ];
    // Option-shaped and wildcard arguments are rejected on every platform.
    let unsafe_anywhere = [
        reinstall("--no-config", None),
        reinstall("\x1b[31m--all", None),
        reinstall("*", None),
        reinstall("safe-local", Some("--all")),
        reinstall("--no-config", Some("upstream")),
    ];
    for (rejected, windows) in [(&unsafe_windows[..], true), (&unsafe_anywhere[..], false)] {
        let mut skills = vec![alpha.clone()];
        skills.extend_from_slice(rejected);
        let hints = build_reinstall_commands("owner/repo", &skills, true, windows);
        assert_eq!(
            hints.commands,
            ["skills add owner/repo --skill alpha -g -y"]
        );
        assert_eq!(hints.omitted, rejected);
    }
}

#[test]
fn does_not_append_the_skill_folder_to_scp_style_sources_with_any_ssh_user() {
    let entry = local(
        "deploy@git.example.com:team/skills",
        Some("git"),
        None,
        Some("release"),
        Some("skills/review/SKILL.md"),
    );
    assert!(should_use_full_depth_for_update(&entry));
    assert_eq!(
        build_local_update_source(&entry).as_deref(),
        Some("deploy@git.example.com:team/skills#release")
    );
}
