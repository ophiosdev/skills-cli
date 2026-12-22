use crate::agents::definitions::{get_agent, get_agent_ids};
use crate::agents::installer::{list_installed_skills, InstalledSkill, ListInstalledOptions};
use crate::commands::args::{
    bool_spec, spec, value_bool, value_list, verify_cli_args, OptionSpec, ParseCliArgsOptions,
};
use crate::config::loader::{get_raw_config_value, load_config_layers, InternalLoadConfigOptions};
use crate::diagnostics::{format_error, Diagnostic, Result};
use crate::lock::local::{get_locked_skill_state, read_local_lock, LocalSkillLockEntry};
use crate::skills::list_state::ListLockEntry;
use crate::skills::sanitize::{sanitize_metadata, sanitize_name};
use crate::types::AgentType;
use crate::ui::color::{color_enabled, DIM, PC, RESET};
use crate::ui::format::{format_list, kebab_to_title, shorten_path};
use std::collections::{HashMap, HashSet};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ListOptions {
    pub global: Option<bool>,
    pub agent: Option<Vec<String>>,
    pub json: bool,
    pub no_config: bool,
}
pub(crate) fn list_specs() -> Vec<OptionSpec> {
    vec![
        bool_spec("global", Some("g")),
        bool_spec("project", Some("p")),
        bool_spec("json", None),
        bool_spec("no-config", None),
        spec("agent", "list", Some("a"), Some("an agent name"), false),
    ]
}

pub fn parse_list_options(args: &[String]) -> Result<ListOptions> {
    let specs = list_specs();
    let parsed = verify_cli_args(args, &specs, &ParseCliArgsOptions::default())?;
    let values = &parsed.values;
    Ok(ListOptions {
        global: if value_bool(values, "global") {
            Some(true)
        } else if value_bool(values, "project") {
            Some(false)
        } else {
            None
        },
        agent: value_list(values, "agent"),
        json: value_bool(values, "json"),
        no_config: value_bool(values, "no-config"),
    })
}

fn invalid_agents_diag(invalid: &[String], valid: &[String]) -> Diagnostic {
    let mut message = format!("Invalid agents: {}", invalid.join(", "));
    message.push_str(&format!("\n╰▶ fix: Valid agents: {}", valid.join(", ")));
    Diagnostic::new("SKILLS_INVALID_AGENTS", message)
}

fn read_lock_or_warn(is_global: bool, cwd: &Path) -> Result<HashMap<String, ListLockEntry>> {
    let result: Result<HashMap<String, ListLockEntry>> = (|| {
        if is_global {
            let lock = crate::lock::global::read_skill_lock()?;
            let mut out = HashMap::new();
            for (key, entry) in lock.skills {
                out.insert(
                    key,
                    ListLockEntry {
                        source: entry.source,
                        source_type: entry.source_type,
                        source_url: if entry.source_url.is_empty() {
                            None
                        } else {
                            Some(entry.source_url)
                        },
                        r#ref: entry.r#ref,
                        commit: entry.commit,
                        plugin_name: entry.plugin_name,
                        computed_hash: None,
                        skill_name: entry.skill_name,
                    },
                );
            }
            Ok(out)
        } else {
            let lock = read_local_lock(Some(cwd), false)?;
            let mut out = HashMap::new();
            for (key, entry) in lock.skills {
                out.insert(
                    key,
                    ListLockEntry {
                        source: entry.source.clone(),
                        source_type: entry.source_type,
                        source_url: entry.source_url,
                        r#ref: entry.r#ref,
                        commit: entry.commit,
                        plugin_name: None,
                        computed_hash: if entry.computed_hash.is_empty() {
                            None
                        } else {
                            Some(entry.computed_hash)
                        },
                        skill_name: entry.skill_name,
                    },
                );
            }
            Ok(out)
        }
    })();
    match result {
        Ok(map) => Ok(map),
        Err(error) => {
            if error.code == "SKILLS_INVALID_LOCAL_LOCK"
                || error.code == "SKILLS_INVALID_GLOBAL_LOCK"
            {
                eprintln!(
                    "{}",
                    PC.yellow(&format!("Warning: {}", format_error(&error)))
                );
                Ok(HashMap::new())
            } else {
                Err(error)
            }
        }
    }
}

fn char_len(s: &str) -> usize {
    s.chars().count()
}

fn pad_to(s: &str, width: usize) -> String {
    let len = char_len(s);
    if len >= width {
        s.to_string()
    } else {
        format!("{}{}", s, " ".repeat(width - len))
    }
}

pub fn run_list(args: &[String]) -> Result<i32> {
    let options = parse_list_options(args)?;
    let cwd = std::env::current_dir().unwrap_or_else(|_| Path::new(".").to_path_buf());

    // Config scope default (cli.rs already validated/loaded once; suppress
    // duplicate warnings here).
    let config_scope_global = if options.no_config {
        false
    } else {
        let loaded = crate::diagnostics::with_warnings(|| {
            load_config_layers(&InternalLoadConfigOptions {
                cwd: Some(cwd.clone()),
                ..Default::default()
            })
        });
        match loaded {
            Ok(loaded) => get_raw_config_value(&loaded.config, "scope")
                .and_then(|v| v.as_str().map(|s| s == "global"))
                .unwrap_or(false),
            Err(_) => false,
        }
    };

    let is_global = options.global.unwrap_or(config_scope_global);

    let mut agent_filter: Vec<AgentType> = Vec::new();
    let has_agent_filter = options
        .agent
        .as_ref()
        .map(|a| !a.is_empty())
        .unwrap_or(false);
    if has_agent_filter {
        let valid_ids: Vec<String> = get_agent_ids()
            .iter()
            .map(|a| a.as_str().to_string())
            .collect();
        let requested = options.agent.as_ref().expect("agent filter checked above");
        let invalid: Vec<String> = requested
            .iter()
            .filter(|a| AgentType::from_str_id(a).is_none() || !valid_ids.contains(a))
            .cloned()
            .collect();
        if !invalid.is_empty() {
            println!(
                "{}",
                format_error(&invalid_agents_diag(&invalid, &valid_ids))
            );
            return Ok(1);
        }
        agent_filter = requested
            .iter()
            .filter_map(|a| AgentType::from_str_id(a))
            .collect();
    }

    let installed_skills = list_installed_skills(&ListInstalledOptions {
        global: is_global,
        cwd: Some(cwd.clone()),
        agent_filter: agent_filter.clone(),
    });
    let locked = read_lock_or_warn(is_global, &cwd)?;

    // --- list-state (mirrors skills/list-state; landed helper only
    // reports locked flags, so missing/status are derived here) ---
    let by_sanitized: HashMap<String, ListLockEntry> = locked
        .iter()
        .map(|(k, v)| (sanitize_name(k), v.clone()))
        .collect();
    let get_lock_entry = |name: &str| -> Option<ListLockEntry> {
        locked
            .get(name)
            .or_else(|| by_sanitized.get(&sanitize_name(name)))
            .cloned()
    };
    let installed_names: HashSet<String> = installed_skills
        .iter()
        .map(|s| sanitize_name(&s.name))
        .collect();
    let mut missing: Vec<(String, ListLockEntry)> = Vec::new();
    if !has_agent_filter {
        for (name, entry) in &locked {
            if !installed_names.contains(&sanitize_name(name)) {
                missing.push((name.clone(), entry.clone()));
            }
        }
        missing.sort_by(|a, b| a.0.cmp(&b.0));
    }
    let status_of = |skill: &InstalledSkill| -> String {
        let Some(entry) = get_lock_entry(&skill.name) else {
            return "untracked".to_string();
        };
        if skill.scope == "project" {
            if let Some(hash) = &entry.computed_hash {
                let local_entry = LocalSkillLockEntry {
                    computed_hash: hash.clone(),
                    ..Default::default()
                };
                if let Ok(state) = get_locked_skill_state(&skill.name, &local_entry, Some(&cwd)) {
                    if state == "modified" {
                        return "modified".to_string();
                    }
                }
            }
        }
        "tracked".to_string()
    };

    if options.json {
        let scope_name = if is_global { "global" } else { "project" };
        let mut rows: Vec<serde_json::Value> = Vec::new();
        for skill in &installed_skills {
            let entry = get_lock_entry(&skill.name);
            let agents: Vec<String> = skill
                .agents
                .iter()
                .filter_map(|a| get_agent(*a).map(|c| c.display_name))
                .collect();
            rows.push(serde_json::json!({
                "name": skill.name,
                "path": skill.canonical_path,
                "scope": skill.scope,
                "agents": agents,
                "source": entry.as_ref().map(|e| e.source.clone()),
                "sourceUrl": entry.as_ref().and_then(|e| e.source_url.clone()),
                "sourceType": entry.as_ref().map(|e| e.source_type.clone()),
                "renamedFrom": entry.as_ref().and_then(|e| e.skill_name.clone()),
                "status": status_of(skill),
            }));
        }
        for (name, entry) in &missing {
            rows.push(serde_json::json!({
                "name": name,
                "path": serde_json::Value::Null,
                "scope": scope_name,
                "agents": serde_json::json!([]),
                "source": entry.source,
                "sourceUrl": entry.source_url,
                "sourceType": entry.source_type,
                "renamedFrom": entry.skill_name,
                "status": "missing",
            }));
        }
        println!(
            "{}",
            serde_json::to_string_pretty(&serde_json::Value::Array(rows))
                .unwrap_or_else(|_| "[]".to_string())
        );
        return Ok(0);
    }

    let scope_label = if is_global { "Global" } else { "Project" };
    if installed_skills.is_empty() && missing.is_empty() {
        let hint = if is_global {
            "project skills without -g"
        } else {
            "global skills with -g"
        };
        if color_enabled() {
            println!(
                "{DIM}No {} skills found.{RESET}\n{DIM}Try listing {hint}{RESET}",
                scope_label.to_lowercase()
            );
        } else {
            println!(
                "No {} skills found.\nTry listing {}",
                scope_label.to_lowercase(),
                hint
            );
        }
        return Ok(0);
    }

    let renamed_label = |entry: &Option<ListLockEntry>| -> String {
        match entry {
            Some(e) => match &e.skill_name {
                Some(name) if !name.is_empty() => {
                    format!(" (renamed from {})", sanitize_metadata(name))
                }
                _ => String::new(),
            },
            None => String::new(),
        }
    };

    let print_skills = |skills: &[InstalledSkill], indent: bool| {
        let prefix = if indent { "  " } else { "" };
        let max_name = skills
            .iter()
            .map(|s| char_len(&sanitize_metadata(&s.name)))
            .max()
            .unwrap_or(0);
        let max_path = skills
            .iter()
            .map(|s| char_len(&shorten_path(Path::new(&s.canonical_path), &cwd)))
            .max()
            .unwrap_or(0);
        for skill in skills {
            let lock_entry = get_lock_entry(&skill.name);
            let display_names: Vec<String> = skill
                .agents
                .iter()
                .filter_map(|a| get_agent(*a).map(|c| c.display_name))
                .collect();
            let agent_info = if display_names.is_empty() {
                "not linked".to_string()
            } else {
                format_list(&display_names, 5)
            };
            let source_label = match &lock_entry {
                Some(e) if !e.source.is_empty() => {
                    format!(
                        "{}{}",
                        sanitize_metadata(&e.source),
                        renamed_label(&lock_entry)
                    )
                }
                _ => "untracked".to_string(),
            };
            let modified_label = if status_of(skill) == "modified" {
                "  modified (differs from the lock)"
            } else {
                ""
            };
            let padded_name = pad_to(&sanitize_metadata(&skill.name), max_name);
            let padded_path = pad_to(
                &shorten_path(Path::new(&skill.canonical_path), &cwd),
                max_path,
            );
            println!(
                "{}{} {}\n{}  Agents: {}  Source: {}{}",
                prefix,
                PC.cyan(&padded_name),
                PC.dim(&padded_path),
                prefix,
                agent_info,
                source_label,
                modified_label
            );
        }
        println!();
    };

    println!("{} Skills\n", scope_label);

    let mut grouped: HashMap<String, Vec<InstalledSkill>> = HashMap::new();
    let mut ungrouped: Vec<InstalledSkill> = Vec::new();
    for skill in &installed_skills {
        let plugin = get_lock_entry(&skill.name).and_then(|e| e.plugin_name);
        match plugin {
            Some(p) if !p.is_empty() => grouped.entry(p).or_default().push(skill.clone()),
            _ => ungrouped.push(skill.clone()),
        }
    }
    let mut group_names: Vec<String> = grouped.keys().cloned().collect();
    group_names.sort();
    if group_names.is_empty() {
        print_skills(&installed_skills, false);
    } else {
        for group in &group_names {
            println!("{}", kebab_to_title(group));
            if let Some(skill_list) = grouped.get(group) {
                print_skills(skill_list, true);
            }
        }
        if !ungrouped.is_empty() {
            println!("General");
            print_skills(&ungrouped, true);
        }
    }

    if !missing.is_empty() {
        println!("Missing (in the lock file, not on disk)");
        for (name, entry) in &missing {
            println!(
                "  {}  Source: {}{}",
                PC.cyan(&sanitize_metadata(name)),
                sanitize_metadata(&entry.source),
                renamed_label(&Some(entry.clone()))
            );
        }
        println!();
    }

    Ok(0)
}
