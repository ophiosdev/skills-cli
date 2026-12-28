use skills::agents::definitions::*;
use skills::types::AgentType;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::sync::Mutex;

static ENV_LOCK: Mutex<()> = Mutex::new(());

#[test]
fn imports_registry_without_eager_filesystem_observable_contract() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let ids = get_agent_ids();
    assert_eq!(agents().len(), ids.len());
    assert!(ids.contains(&AgentType::Openclaw));
    let openclaw = get_agent(AgentType::Openclaw).unwrap();
    assert_eq!(openclaw.display_name, "OpenClaw");
    assert_eq!(openclaw.skills_dir, ".agents/skills");
    let home = tempfile::tempdir().unwrap();
    assert_eq!(
        get_openclaw_global_skills_dir(Some(home.path())),
        home.path().join(format!(".openclaw{MAIN_SEPARATOR}skills"))
    );
}

#[test]
fn supports_registry_lookup_contract() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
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
    // Windows default branch: LOCALAPPDATA (cleared by the guard) else
    // ~/AppData/Local; POSIX default branch: ~/.hermes.
    let default_hermes_home = if cfg!(windows) {
        home.join("AppData").join("Local").join("hermes")
    } else {
        home.join(".hermes")
    };
    let suffixed_hermes_home = if cfg!(windows) {
        home.join("AppData").join("Local").join("hermes-work")
    } else {
        home.join(".hermes-work")
    };
    type EnvCase = (Vec<(&'static str, Option<String>)>, PathBuf);
    let cases: Vec<EnvCase> = vec![
        (vec![], default_hermes_home),
        (
            vec![("HERMES_DATA_DIR_SUFFIX", Some("-work".into()))],
            suffixed_hermes_home,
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
            // Percent-var expansion is Windows-only (posix keeps it literal).
            if cfg!(windows) {
                PathBuf::from("other/work")
            } else {
                PathBuf::from("%P%/work")
            },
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
        get_agent(AgentType::Universal)
            .unwrap()
            .global_skills_dir
            .as_deref()
            .map(Path::new),
        Some(xdg.join(format!("agents{MAIN_SEPARATOR}skills"))).as_deref()
    );
    assert_eq!(
        get_agent_skills_dir_map(true, None)
            .get(&AgentType::Universal)
            .map(Path::new),
        Some(xdg.join(format!("agents{MAIN_SEPARATOR}skills"))).as_deref()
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

// upstream #3126/#3129: universal `.agents/skills` preference + legacy dirs.
#[test]
fn prefers_universal_skills_paths_and_keeps_legacy_dirs_discoverable() {
    let _guard = ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner());
    let temp = tempfile::tempdir().unwrap();
    let home = temp.path().join("home");
    std::fs::create_dir(&home).unwrap();
    let saved: Vec<(&str, Option<std::ffi::OsString>)> =
        ["HOME", "USERPROFILE", "GROK_HOME", "XDG_CONFIG_HOME"]
            .iter()
            .map(|k| (*k, std::env::var_os(k)))
            .collect();
    std::env::set_var("HOME", &home);
    std::env::set_var("USERPROFILE", &home);
    std::env::remove_var("GROK_HOME");
    std::env::remove_var("XDG_CONFIG_HOME");

    let global_of = |ty: AgentType| -> PathBuf {
        PathBuf::from(get_agent(ty).unwrap().global_skills_dir.unwrap())
    };
    let agents_dir = home.join(".agents/skills");

    let goose = get_agent(AgentType::Goose).unwrap();
    assert_eq!(goose.skills_dir, ".agents/skills");
    assert_eq!(PathBuf::from(goose.global_skills_dir.unwrap()), agents_dir);
    assert!(is_universal_agent(AgentType::Goose));
    assert!(reads_canonical_globally(AgentType::Goose));
    assert!(AGENT_PROJECT_SKILL_DIRS.contains(&".goose/skills"));

    assert_eq!(global_of(AgentType::Cursor), agents_dir);
    assert_eq!(global_of(AgentType::AntigravityCli), agents_dir);
    assert!(reads_canonical_globally(AgentType::AntigravityCli));
    assert_eq!(
        global_of(AgentType::Antigravity),
        home.join(".gemini/config/skills")
    );
    assert!(!reads_canonical_globally(AgentType::Antigravity));

    // XDG-backed universal fallback uses ~/.config across platforms.
    let universal_dir = global_of(AgentType::Universal);
    assert_eq!(universal_dir, home.join(".config/agents/skills"));
    // Compare relative to the fixture home: temp roots themselves sit
    // under ~/Library (macOS) or AppData (Windows).
    let universal_str = universal_dir
        .strip_prefix(&home)
        .unwrap_or(universal_dir.as_path())
        .to_string_lossy()
        .into_owned();
    assert!(!universal_str.contains("Library"));
    assert!(!universal_str.contains("Preferences"));
    assert!(!universal_str.contains("AppData"));

    // Global-only universal agents read ~/.agents/skills globally, native project paths locally.
    let cwd = temp.path().join("proj");
    for (ty, project_dir) in [
        (AgentType::Forgecode, ".forge/skills"),
        (AgentType::Jazz, ".jazz/skills"),
    ] {
        assert!(!is_universal_agent(ty));
        assert!(reads_canonical_globally(ty));
        assert_eq!(
            skills::agents::installer::get_agent_base_dir(ty, true, Some(&cwd), None),
            agents_dir
        );
        assert_eq!(
            skills::agents::installer::get_agent_base_dir(ty, false, Some(&cwd), None),
            cwd.join(project_dir)
        );
    }

    // Local-only universal agents: universal project dir, native global dir.
    for ty in [
        AgentType::Cortex,
        AgentType::HermesAgent,
        AgentType::Ona,
        AgentType::Openclaw,
    ] {
        assert!(is_universal_agent(ty), "{}", ty.as_str());
        assert!(!reads_canonical_globally(ty), "{}", ty.as_str());
    }

    // Replit has no filesystem global skills directory.
    assert!(!supports_global_install(AgentType::Replit));
    assert!(!reads_canonical_globally(AgentType::Replit));

    for legacy_dir in [
        ".augment/skills",
        ".autohand/skills",
        ".codestudio/skills",
        ".commandcode/skills",
        ".cortex/skills",
        ".crush/skills",
        ".devin/skills",
        ".grok/skills",
        ".hermes/skills",
        ".junie/skills",
        ".kimchi/skills",
        ".kiro/skills",
        ".mcpjam/skills",
        ".minimax/skills",
        ".mux/skills",
        ".ona/skills",
        ".openhands/skills",
        ".pochi/skills",
        ".posit/assistant/skills",
        ".qoder/skills",
        ".qwen/skills",
        ".reasonix/skills",
        ".roo/skills",
        ".rovodev/skills",
        ".tabnine/agent/skills",
        ".vibe/skills",
        ".windsurf/skills",
        ".zcode/skills",
    ] {
        assert!(
            AGENT_PROJECT_SKILL_DIRS.contains(&legacy_dir),
            "{legacy_dir}"
        );
    }

    for ty in [
        AgentType::Zcode,
        AgentType::Kimchi,
        AgentType::MinimaxCode,
        AgentType::PositAssistant,
    ] {
        let agent = get_agent(ty).unwrap();
        assert_eq!(agent.skills_dir, ".agents/skills", "{}", ty.as_str());
        assert_eq!(
            PathBuf::from(agent.global_skills_dir.unwrap()),
            agents_dir,
            "{}",
            ty.as_str()
        );
    }

    let grok = get_agent(AgentType::Grok).unwrap();
    assert_eq!(grok.skills_dir, ".agents/skills");
    assert_eq!(PathBuf::from(grok.global_skills_dir.unwrap()), agents_dir);

    // upstream #3129: Qoder CN moves to the universal directory.
    let qoder_cn = get_agent(AgentType::QoderCn).unwrap();
    assert_eq!(qoder_cn.skills_dir, ".agents/skills");
    assert_eq!(
        PathBuf::from(qoder_cn.global_skills_dir.unwrap()),
        agents_dir
    );
    assert!(is_universal_agent(AgentType::QoderCn));
    assert!(reads_canonical_globally(AgentType::QoderCn));
    assert!(!get_visible_universal_agents().contains(&AgentType::QoderCn));
    assert!(AGENT_PROJECT_SKILL_DIRS.contains(&".qoder/skills"));

    for (key, value) in saved {
        match value {
            Some(v) => std::env::set_var(key, v),
            None => std::env::remove_var(key),
        }
    }
}
