use skills::agents::definitions::*;
use skills::types::AgentType;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::sync::Mutex;

static ENV_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn imports_registry_without_eager_filesystem_observable_contract() {
    let ids = get_agent_ids();
    assert_eq!(agents().len(), ids.len());
    assert!(ids.contains(&AgentType::Openclaw));
    let openclaw = get_agent(AgentType::Openclaw).unwrap();
    assert_eq!(openclaw.display_name, "OpenClaw");
    assert_eq!(openclaw.skills_dir, "skills");
    let home = tempfile::tempdir().unwrap();
    assert_eq!(
        get_openclaw_global_skills_dir(Some(home.path())),
        home.path().join(format!(".openclaw{MAIN_SEPARATOR}skills"))
    );
}

#[test]
fn supports_registry_lookup_contract() {
    let ids = get_agent_ids();
    assert_eq!(
        agents()
            .iter()
            .map(|agent| AgentType::from_str_id(&agent.name).unwrap())
            .collect::<Vec<_>>(),
        ids
    );
    assert_eq!(
        agents()
            .iter()
            .map(|agent| agent.name.as_str())
            .collect::<Vec<_>>(),
        ids.iter().map(AgentType::as_str).collect::<Vec<_>>()
    );
    assert!(is_valid_agent_id("claude-code"));
    assert!(!is_valid_agent_id("nonexistent-agent"));
    assert_eq!(AgentType::from_str_id("nonexistent-agent"), None);
    assert_eq!(AgentType::from_str_id("iflow-cli"), None);
    assert!(get_agent(AgentType::ClaudeCode).is_some());
    assert_eq!(
        get_agent(AgentType::ClaudeCode),
        get_agent(AgentType::ClaudeCode)
    );
}

#[test]
fn detects_rovo_dev_from_rovo_or_rovodev_home() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let old_home = std::env::var_os("HOME");
    let old_profile = std::env::var_os("USERPROFILE");
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir(&home).unwrap();
    std::env::set_var("HOME", &home);
    std::env::set_var("USERPROFILE", &home);
    let cwd = temp.path().join("cwd");
    std::fs::create_dir(&cwd).unwrap();
    let detected = |dir: &Path| {
        detect_installed_agents(Some(dir))
            .unwrap()
            .contains(&AgentType::Rovodev)
    };
    assert!(!detected(&cwd));
    std::fs::create_dir(home.join(".rovo")).unwrap();
    assert!(detected(&cwd));
    std::fs::remove_dir(home.join(".rovo")).unwrap();
    std::fs::create_dir(home.join(".rovodev")).unwrap();
    assert!(detected(&cwd));
    match old_home {
        Some(v) => std::env::set_var("HOME", v),
        None => std::env::remove_var("HOME"),
    }
    match old_profile {
        Some(v) => std::env::set_var("USERPROFILE", v),
        None => std::env::remove_var("USERPROFILE"),
    }
}

struct ProfileEnvGuard {
    saved: Vec<(&'static str, Option<std::ffi::OsString>)>,
}

impl ProfileEnvGuard {
    fn set(pairs: &[(&'static str, Option<&str>)]) -> Self {
        const KEYS: &[&str] = &[
            "HOME",
            "USERPROFILE",
            "OPENCLAW_HOME",
            "OPENCLAW_STATE_DIR",
            "HERMES_HOME",
            "HERMES_DATA_DIR_SUFFIX",
            "QWEN_HOME",
            "LOCALAPPDATA",
            "ROOT",
            "P",
            "XDG_CONFIG_HOME",
        ];
        let saved = KEYS
            .iter()
            .map(|k| (*k, std::env::var_os(k)))
            .collect::<Vec<_>>();
        for k in KEYS {
            std::env::remove_var(k);
        }
        for (k, v) in pairs {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
        Self { saved }
    }
}

impl Drop for ProfileEnvGuard {
    fn drop(&mut self) {
        for (k, v) in &self.saved {
            match v {
                Some(v) => std::env::set_var(k, v),
                None => std::env::remove_var(k),
            }
        }
    }
}

#[test]
fn resolves_openclaw_state_and_home_overrides() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let state = home.join("work");
    let alt = home.join("alternate");
    let cwd = std::env::current_dir().unwrap();

    let g1 = ProfileEnvGuard::set(&[
        ("HOME", Some(home.to_str().unwrap())),
        ("OPENCLAW_STATE_DIR", Some(state.to_str().unwrap())),
    ]);
    assert_eq!(
        get_openclaw_global_skills_dir(Some(&home)),
        state.join("skills")
    );
    drop(g1);

    let g2 = ProfileEnvGuard::set(&[
        ("HOME", Some(home.to_str().unwrap())),
        ("OPENCLAW_HOME", Some(alt.to_str().unwrap())),
        ("OPENCLAW_STATE_DIR", Some(" ~/work ")),
    ]);
    assert_eq!(
        get_openclaw_global_skills_dir(Some(&home)),
        alt.join("work").join("skills")
    );
    drop(g2);

    let g3 = ProfileEnvGuard::set(&[
        ("HOME", Some(home.to_str().unwrap())),
        ("OPENCLAW_STATE_DIR", Some("./work")),
    ]);
    assert_eq!(
        get_openclaw_global_skills_dir(Some(&home)),
        cwd.join("work").join("skills")
    );
    drop(g3);

    for (key, value, expected) in [
        ("OPENCLAW_HOME", "~/alternate", alt.join(".openclaw/skills")),
        ("OPENCLAW_HOME", " ", home.join(".openclaw/skills")),
        ("OPENCLAW_HOME", "undefined", home.join(".openclaw/skills")),
        ("OPENCLAW_HOME", "null", home.join(".openclaw/skills")),
    ] {
        let g = ProfileEnvGuard::set(&[("HOME", Some(home.to_str().unwrap())), (key, Some(value))]);
        assert_eq!(
            get_openclaw_global_skills_dir(Some(&home)),
            expected,
            "{value:?}"
        );
        drop(g);
    }

    std::fs::create_dir(home.join(".openclaw")).unwrap();
    let g4 = ProfileEnvGuard::set(&[("HOME", Some(home.to_str().unwrap()))]);
    assert_eq!(
        get_openclaw_global_skills_dir(Some(&home)),
        home.join(".openclaw/skills")
    );
    drop(g4);
}

#[test]
fn resolves_hermes_home_posix_cases() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let strip_dot = |s: String| s.strip_prefix("./").map(str::to_string).unwrap_or(s);
    let cases: Vec<(Vec<(&'static str, Option<String>)>, PathBuf)> = vec![
        (vec![], home.join(".hermes")),
        (
            vec![("HERMES_DATA_DIR_SUFFIX", Some("-work".into()))],
            home.join(".hermes-work"),
        ),
        (
            vec![
                ("HERMES_HOME", Some("$ROOT/${P}".into())),
                ("ROOT", Some("~/profiles".into())),
                ("P", Some("work".into())),
            ],
            home.join("profiles").join("work"),
        ),
        (
            vec![("HERMES_HOME", Some("$UNSET_VAR_X/work".into()))],
            PathBuf::from("$UNSET_VAR_X/work"),
        ),
        (
            vec![("HERMES_HOME", Some("${toString}/work".into()))],
            PathBuf::from("${toString}/work"),
        ),
        (
            vec![("HERMES_HOME", Some("./work".into()))],
            PathBuf::from("./work"),
        ),
        (
            vec![
                ("HERMES_HOME", Some("%P%/work".into())),
                ("P", Some("other".into())),
            ],
            PathBuf::from("%P%/work"),
        ),
    ];
    for (pairs, expected_home) in cases {
        let mut full: Vec<(&'static str, Option<&str>)> =
            vec![("HOME", Some(home.to_str().unwrap()))];
        for (k, v) in &pairs {
            full.push((k, v.as_deref()));
        }
        let _g = ProfileEnvGuard::set(&full);
        let got = get_agent(AgentType::HermesAgent)
            .unwrap()
            .global_skills_dir
            .unwrap();
        assert_eq!(
            strip_dot(got),
            strip_dot(expected_home.join("skills").to_string_lossy().into_owned()),
            "{pairs:?}"
        );
    }
}

#[test]
fn detects_qwen_from_qwen_home_without_trim_or_expansion() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    let cwd = temp.path().join("cwd");
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(&cwd).unwrap();
    let active = home.join("work").join("qwen");
    let detected = |dir: &Path| {
        detect_installed_agents(Some(dir))
            .unwrap()
            .contains(&AgentType::QwenCode)
    };
    let _g = ProfileEnvGuard::set(&[
        ("HOME", Some(home.to_str().unwrap())),
        ("QWEN_HOME", Some(active.to_str().unwrap())),
    ]);
    assert!(!detected(&cwd));
    std::fs::create_dir_all(&active).unwrap();
    assert!(detected(&cwd));

    std::env::set_var("QWEN_HOME", "$P/work");
    std::env::set_var("P", "other");
    assert!(!detected(&cwd));

    std::env::set_var("QWEN_HOME", "~");
    std::fs::create_dir_all(home.join(".qwen")).unwrap();
    assert!(detected(&cwd));
}

#[test]
fn resolves_environment_dependent_global_directories() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let old_claude = std::env::var_os("CLAUDE_CONFIG_DIR");
    let old_xdg = std::env::var_os("XDG_CONFIG_HOME");
    let first = std::env::temp_dir().join("dynamic-claude-1");
    let second = std::env::temp_dir().join("dynamic-claude-2");
    std::env::set_var("CLAUDE_CONFIG_DIR", &first);
    assert_eq!(
        get_agent(AgentType::ClaudeCode)
            .unwrap()
            .global_skills_dir
            .as_deref(),
        Some(first.join("skills").to_str().unwrap())
    );
    assert_eq!(
        get_agent_skills_dir_map(true, None).get(&AgentType::ClaudeCode),
        Some(&first.join("skills").to_string_lossy().into_owned())
    );
    std::env::set_var("CLAUDE_CONFIG_DIR", &second);
    assert_eq!(
        get_agent(AgentType::ClaudeCode)
            .unwrap()
            .global_skills_dir
            .as_deref(),
        Some(second.join("skills").to_str().unwrap())
    );
    assert_eq!(
        get_agent_skills_dir_map(true, None).get(&AgentType::ClaudeCode),
        Some(&second.join("skills").to_string_lossy().into_owned())
    );
    let xdg = std::env::temp_dir().join("dynamic-xdg");
    std::env::set_var("XDG_CONFIG_HOME", &xdg);
    assert_eq!(
        get_agent(AgentType::Opencode)
            .unwrap()
            .global_skills_dir
            .as_deref()
            .map(Path::new),
        Some(xdg.join(format!("opencode{MAIN_SEPARATOR}skills"))).as_deref()
    );
    assert_eq!(
        get_agent_skills_dir_map(true, None)
            .get(&AgentType::Opencode)
            .map(Path::new),
        Some(xdg.join(format!("opencode{MAIN_SEPARATOR}skills"))).as_deref()
    );
    for (key, value) in [
        ("CLAUDE_CONFIG_DIR", old_claude),
        ("XDG_CONFIG_HOME", old_xdg),
    ] {
        if let Some(value) = value {
            std::env::set_var(key, value);
        } else {
            std::env::remove_var(key);
        }
    }
}

#[test]
fn exposes_agent_capability_helpers() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    assert!(supports_global_install(AgentType::ClaudeCode));
    assert!(!supports_global_install(AgentType::Eve));
    assert!(!supports_global_install(AgentType::Promptscript));
    let claude_global = get_agent(AgentType::ClaudeCode)
        .unwrap()
        .global_skills_dir
        .unwrap();
    assert_eq!(
        get_agent_skills_dir_map(true, None).get(&AgentType::ClaudeCode),
        Some(&claude_global)
    );
    assert_eq!(
        get_agent_skills_dir_map(true, None).get(&AgentType::Eve),
        None
    );
    assert!(get_subagent_agents().contains(&AgentType::Eve));
    assert!(get_own_canonical_agents().contains(&AgentType::Eve));
    assert_eq!(
        get_use_supported_agents(),
        vec![
            AgentType::ClaudeCode,
            AgentType::Codex,
            AgentType::SarvamCode
        ]
    );
    assert_eq!(
        get_agent(AgentType::ClaudeCode)
            .unwrap()
            .use_command
            .as_deref(),
        Some("claude")
    );
    assert_eq!(
        get_agent(AgentType::Replit)
            .unwrap()
            .exclude_from_find_skills,
        Some(true)
    );
    let project = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(project.path().join(format!(
        "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}helper"
    )))
    .unwrap();
    assert_eq!(
        get_all_subagent_skills_dirs(Some(project.path())),
        vec![(
            AgentType::Eve,
            project.path().join(format!(
                "agent{MAIN_SEPARATOR}subagents{MAIN_SEPARATOR}helper{MAIN_SEPARATOR}skills"
            ))
        )]
    );
}
