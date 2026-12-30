use crate::config::editor::{
    assert_valid_config_key, init_config_file, parse_config_set_value, set_config_value,
    unset_config_value, ConfigScope,
};
use crate::config::loader::{
    commit_policy_from_config, get_effective_config_value, get_raw_config_value,
    load_config_layers, read_config_file, InternalLoadConfigOptions, LoadedConfigInternal,
};
use crate::config::paths::{discover_config_file, get_global_config_path, get_local_config_path};
use crate::config::schema::CONFIG_KEY_PATHS;
use crate::diagnostics::{format_error, Diagnostic, Result};
use crate::security::commit_policy::unverified_commit_age_warning;
use crate::skills::sanitize::{sanitize_metadata, strip_terminal_escapes};
use crate::ui::color::PC;
use crate::utils::args::{parse_cli_args, throw_first_error, value_bool, ParseCliArgsOptions};
use serde_json::{Map, Value};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ConfigCommandOptions {
    pub cwd: Option<PathBuf>,
}

const DISPLAY_KEYS: &[&str] = &[
    "scope",
    "telemetry",
    "mode",
    "lockfile",
    "gitignore",
    "audit.enabled",
    "audit.exclude",
    "fullDepth",
    "includeInternal",
    "exclude",
    "duplicates",
    "symlinks",
    "git.submodules",
    "git.minimumAge",
    "git.verifiedOnly",
    "agents.include",
    "agents.exclude",
    "agents.default",
    "wellKnown.maxIndexSize",
];

fn value_to_display(value: &Value) -> String {
    match value {
        Value::Null => "(unset)".to_string(),
        Value::Array(items) => {
            if items.is_empty() {
                "[]".to_string()
            } else {
                items
                    .iter()
                    .map(|v| sanitize_metadata(&format_value_string(v)))
                    .collect::<Vec<_>>()
                    .join(", ")
            }
        }
        Value::Object(_) => sanitize_metadata(&value.to_string()),
        other => sanitize_metadata(&format_value_string(other)),
    }
}

fn format_value_string(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => n.to_string(),
        Value::Null => "(unset)".to_string(),
        other => other.to_string(),
    }
}

fn format_origin(origin: &str) -> String {
    match origin {
        "local" | "file" => PC.cyan(origin),
        "global" => PC.green(origin),
        "env" => PC.yellow(origin),
        _ => PC.dim("default"),
    }
}

fn invalid_scope_diag() -> Diagnostic {
    Diagnostic::new(
        "SKILLS_INVALID_OPTION_VALUE",
        "--local / --global must be only one of --local or --global",
    )
}

#[derive(Clone, Copy, PartialEq)]
enum Scope {
    Local,
    Global,
}

impl Scope {
    fn as_str(&self) -> &'static str {
        match self {
            Scope::Local => "local",
            Scope::Global => "global",
        }
    }
    fn editor_scope(&self) -> ConfigScope {
        match self {
            Scope::Local => ConfigScope::Local,
            Scope::Global => ConfigScope::Global,
        }
    }
}

fn resolve_scope(local: bool, global: bool) -> Result<Scope> {
    if local && global {
        return Err(invalid_scope_diag());
    }
    Ok(if global { Scope::Global } else { Scope::Local })
}

fn canonical_for(scope: Scope, cwd: &Path) -> PathBuf {
    match scope {
        Scope::Global => get_global_config_path(None),
        Scope::Local => get_local_config_path(Some(cwd)),
    }
}

fn resolve_write_path(scope: Scope, cwd: &Path) -> PathBuf {
    let canonical = canonical_for(scope, cwd);
    match discover_config_file(&canonical) {
        Some(discovered) => discovered.path,
        None => canonical,
    }
}

fn json_pretty(value: &Value) -> String {
    serde_json::to_string_pretty(value).unwrap_or_else(|_| "{}".to_string())
}

fn config_to_value(config: &crate::types::SkillsConfig) -> Value {
    serde_json::to_value(config).unwrap_or(Value::Object(Map::new()))
}

/// Strip terminal escapes from every string leaf (ported harness strips
/// ANSI from CLI stdout, so `--json` values compare stripped).
fn sanitize_json_strings(value: &mut Value) {
    match value {
        Value::String(s) => *s = strip_terminal_escapes(s),
        Value::Array(items) => items.iter_mut().for_each(sanitize_json_strings),
        Value::Object(map) => map.values_mut().for_each(sanitize_json_strings),
        _ => {}
    }
}

struct Flags {
    local: bool,
    global: bool,
    json: bool,
    force: bool,
}

fn load_config_with_warnings(flags: &Flags, cwd: &Path) -> Result<LoadedConfigInternal> {
    if flags.json {
        crate::diagnostics::with_warnings(|| {
            load_config_layers(&InternalLoadConfigOptions {
                cwd: Some(cwd.to_path_buf()),
                ..Default::default()
            })
        })
    } else {
        load_config_layers(&InternalLoadConfigOptions {
            cwd: Some(cwd.to_path_buf()),
            ..Default::default()
        })
    }
}

fn handle_list(flags: &Flags, cwd: &Path) -> Result<i32> {
    if flags.local && flags.global {
        return Err(invalid_scope_diag());
    }
    if flags.local || flags.global {
        let scope = if flags.global {
            Scope::Global
        } else {
            Scope::Local
        };
        let canonical = canonical_for(scope, cwd);
        let Some(discovered) = discover_config_file(&canonical) else {
            if flags.json {
                println!(
                    "{}",
                    json_pretty(&serde_json::json!({
                        "scope": scope.as_str(),
                        "path": canonical.display().to_string(),
                        "exists": false,
                        "config": {},
                    }))
                );
            } else {
                println!(
                    "No {} config file found at {}",
                    scope.as_str(),
                    canonical.display()
                );
            }
            return Ok(0);
        };
        if let Some(warning) = &discovered.warning {
            if !flags.json {
                eprintln!("{}", format_error(warning));
            }
        }
        let layer = scope.as_str().to_string();
        let parsed = read_config_file(&discovered.path, &layer, Some(cwd))?;
        if !flags.json {
            for warning in &parsed.warnings {
                eprintln!("{}", format_error(warning));
            }
        }
        if flags.json {
            println!(
                "{}",
                json_pretty(&serde_json::json!({
                    "scope": scope.as_str(),
                    "path": parsed.path.display().to_string(),
                    "exists": true,
                    "config": config_to_value(&parsed.config),
                }))
            );
            return Ok(0);
        }
        println!(
            "{} config ({})",
            PC.bold(scope.as_str()),
            PC.dim(&parsed.path.display().to_string())
        );
        let width = DISPLAY_KEYS.iter().map(|k| k.len()).max().unwrap_or(0);
        let mut shown = 0;
        for key in DISPLAY_KEYS {
            if let Some(value) = get_raw_config_value(&parsed.config, key) {
                shown += 1;
                println!(
                    "  {:<width$}  {}",
                    key,
                    value_to_display(&value),
                    width = width
                );
            }
        }
        if shown == 0 {
            println!("  (empty)");
        }
        return Ok(0);
    }

    let loaded = load_config_with_warnings(flags, cwd)?;

    if flags.json {
        let mut effective = Map::new();
        for key in DISPLAY_KEYS {
            let value = get_effective_config_value(&loaded.config, key).unwrap_or(Value::Null);
            let source = loaded
                .origins
                .get(*key)
                .cloned()
                .unwrap_or_else(|| "default".to_string());
            effective.insert(
                key.to_string(),
                serde_json::json!({ "value": value, "source": source }),
            );
        }
        let sources = serde_json::json!({
            "file": loaded.sources.file.as_ref().map(|p| p.display().to_string()),
            "local": loaded.sources.local.as_ref().map(|p| p.display().to_string()),
            "global": loaded.sources.global.as_ref().map(|p| p.display().to_string()),
        });
        println!(
            "{}",
            json_pretty(&serde_json::json!({
                "sources": sources,
                "config": config_to_value(&loaded.config),
                "effective": Value::Object(effective),
            }))
        );
        return Ok(0);
    }

    let mut source_list: Vec<String> = Vec::new();
    if let Some(p) = &loaded.sources.file {
        source_list.push(format!("file: {}", p.display()));
    }
    if let Some(p) = &loaded.sources.local {
        source_list.push(format!("local: {}", p.display()));
    }
    if let Some(p) = &loaded.sources.global {
        source_list.push(format!("global: {}", p.display()));
    }
    println!("{}", PC.bold("Effective config"));
    if source_list.is_empty() {
        source_list.push("(defaults)".to_string());
    }
    for source in &source_list {
        println!("  {}", PC.dim(source));
    }
    println!();

    let rows: Vec<(&str, String, String)> = DISPLAY_KEYS
        .iter()
        .map(|key| {
            let value = get_effective_config_value(&loaded.config, key).unwrap_or(Value::Null);
            let origin = loaded
                .origins
                .get(*key)
                .cloned()
                .unwrap_or_else(|| "default".to_string());
            (*key, value_to_display(&value), origin)
        })
        .collect();
    let key_width = rows.iter().map(|(key, _, _)| key.len()).max().unwrap_or(0);
    let value_width = rows
        .iter()
        .map(|(_, value, _)| value.chars().count())
        .max()
        .unwrap_or(0)
        .min(32);
    for (key, value, origin) in &rows {
        let key = format!("{key:<key_width$}");
        let gap = (value_width + 2).saturating_sub(value.chars().count());
        let pad = " ".repeat(gap.max(2));
        let (key, value) = if origin == "default" {
            (PC.dim(&key), PC.dim(value))
        } else {
            (PC.bold(&key), value.clone())
        };
        println!("  {key}  {value}{pad}{}", format_origin(origin));
    }
    Ok(0)
}

fn handle_get(key: Option<&str>, flags: &Flags, cwd: &Path) -> Result<i32> {
    let Some(key) = key else {
        return Err(Diagnostic::new(
            "SKILLS_OPTION_REQUIRES_VALUE",
            "config get requires a key name",
        ));
    };
    assert_valid_config_key(key)?;
    if flags.local && flags.global {
        return Err(invalid_scope_diag());
    }
    if flags.local || flags.global {
        let scope = if flags.global {
            Scope::Global
        } else {
            Scope::Local
        };
        let canonical = canonical_for(scope, cwd);
        let discovered = discover_config_file(&canonical);
        let value = match &discovered {
            Some(d) => {
                let parsed = read_config_file(&d.path, &scope.as_str().to_string(), Some(cwd))?;
                get_raw_config_value(&parsed.config, key)
            }
            None => None,
        };
        if flags.json {
            let mut out_value = value.clone().unwrap_or(Value::Null);
            sanitize_json_strings(&mut out_value);
            println!(
                "{}",
                serde_json::json!({
                    "key": key,
                    "value": out_value,
                    "source": if value.is_some() { Value::String(scope.as_str().to_string()) } else { Value::Null },
                })
            );
        } else if let Some(value) = &value {
            match value {
                Value::Array(items) => {
                    for item in items {
                        println!("{}", sanitize_metadata(&format_value_string(item)));
                    }
                }
                Value::Object(_) => println!("{}", sanitize_metadata(&value.to_string())),
                other => println!("{}", sanitize_metadata(&format_value_string(other))),
            }
        } else {
            return Ok(1);
        }
        return Ok(0);
    }

    let loaded = load_config_with_warnings(flags, cwd)?;
    let value = get_effective_config_value(&loaded.config, key);
    let source = loaded
        .origins
        .get(key)
        .cloned()
        .unwrap_or_else(|| "default".to_string());
    if flags.json {
        let mut out_value = value.unwrap_or(Value::Null);
        sanitize_json_strings(&mut out_value);
        println!(
            "{}",
            serde_json::json!({
                "key": key,
                "value": out_value,
                "source": source,
            })
        );
    } else {
        match &value {
            Some(Value::Array(items)) => {
                for item in items {
                    println!("{}", sanitize_metadata(&format_value_string(item)));
                }
            }
            Some(Value::Object(obj)) => {
                let pretty = serde_json::to_string_pretty(obj).unwrap_or_default();
                println!("{}", strip_terminal_escapes(&pretty));
            }
            Some(other) => println!("{}", sanitize_metadata(&format_value_string(other))),
            None => println!("{}", sanitize_metadata("undefined")),
        }
    }
    Ok(0)
}

fn handle_set(positionals: &[String], flags: &Flags, cwd: &Path) -> Result<i32> {
    let Some(key) = positionals.first() else {
        return Err(Diagnostic::new(
            "SKILLS_OPTION_REQUIRES_VALUE",
            "config set requires <key> <value>",
        ));
    };
    let scope = resolve_scope(flags.local, flags.global)?;
    let target = resolve_write_path(scope, cwd);
    let raw_values: Vec<String> = positionals[1..].to_vec();
    set_config_value(&target, key, &raw_values, scope.editor_scope())?;
    let display_value =
        parse_config_set_value(&key.to_string(), &raw_values).unwrap_or(Value::Null);
    println!(
        "Set {} = {} ({})",
        PC.bold(key),
        value_to_display(&display_value),
        target.display()
    );
    if key == "git.minimumAge" || key == "git.verifiedOnly" {
        let parsed = read_config_file(&target, &scope.as_str().to_string(), Some(cwd))?;
        let policy = commit_policy_from_config(&parsed.config);
        if policy.minimum_age.unwrap_or(0) > 0 {
            if policy.verified_only == Some(false) {
                eprintln!("{}", format_error(&unverified_commit_age_warning()));
            } else {
                println!("GitHub verification is required because commit dates can be backdated. Check with `skills config get git.verifiedOnly`.");
            }
        }
    }
    Ok(0)
}

fn handle_unset(key: Option<&str>, flags: &Flags, cwd: &Path) -> Result<i32> {
    let Some(key) = key else {
        return Err(Diagnostic::new(
            "SKILLS_OPTION_REQUIRES_VALUE",
            "config unset requires a key name",
        ));
    };
    let scope = resolve_scope(flags.local, flags.global)?;
    let target = resolve_write_path(scope, cwd);
    // Determine prior presence for the upstream-style message (editor returns ()).
    let was_present = {
        let parsed = read_config_file(&target, &scope.as_str().to_string(), Some(cwd));
        match parsed {
            Ok(parsed) => get_raw_config_value(&parsed.config, key).is_some(),
            Err(_) => false,
        }
    };
    unset_config_value(&target, key, scope.editor_scope())?;
    if was_present {
        println!("Unset {} ({})", PC.bold(key), target.display());
    } else {
        println!("{} is not set in {}", key, target.display());
    }
    Ok(0)
}

fn handle_path(flags: &Flags, cwd: &Path) -> Result<i32> {
    if flags.local && flags.global {
        return Err(invalid_scope_diag());
    }
    let local_canonical = get_local_config_path(Some(cwd));
    let global_canonical = get_global_config_path(None);
    let local_path = discover_config_file(&local_canonical)
        .map(|d| d.path)
        .unwrap_or(local_canonical);
    let global_path = discover_config_file(&global_canonical)
        .map(|d| d.path)
        .unwrap_or(global_canonical);
    if flags.local {
        if flags.json {
            println!(
                "{}",
                serde_json::json!({"path": local_path.display().to_string(), "exists": local_path.exists()})
            );
        } else {
            println!("{}", local_path.display());
        }
        return Ok(0);
    }
    if flags.global {
        if flags.json {
            println!(
                "{}",
                serde_json::json!({"path": global_path.display().to_string(), "exists": global_path.exists()})
            );
        } else {
            println!("{}", global_path.display());
        }
        return Ok(0);
    }
    if flags.json {
        println!(
            "{}",
            json_pretty(&serde_json::json!({
                "local": {"path": local_path.display().to_string(), "exists": local_path.exists()},
                "global": {"path": global_path.display().to_string(), "exists": global_path.exists()},
            }))
        );
        return Ok(0);
    }
    println!(
        "local:  {} {}",
        local_path.display(),
        if local_path.exists() {
            "(exists)".to_string()
        } else {
            "(not created)".to_string()
        }
    );
    println!(
        "global: {} {}",
        global_path.display(),
        if global_path.exists() {
            "(exists)".to_string()
        } else {
            "(not created)".to_string()
        }
    );
    Ok(0)
}

fn handle_init(flags: &Flags, cwd: &Path) -> Result<i32> {
    let scope = resolve_scope(flags.local, flags.global)?;
    let target = resolve_write_path(scope, cwd);
    init_config_file(&target, scope.editor_scope(), flags.force)?;
    println!(
        "Created {} config at {}",
        scope.as_str(),
        PC.cyan(&target.display().to_string())
    );
    Ok(0)
}

fn handle_validate(flags: &Flags, cwd: &Path) -> Result<i32> {
    if flags.local && flags.global {
        return Err(invalid_scope_diag());
    }
    let mut targets: Vec<(Scope, PathBuf)> = Vec::new();
    if flags.local {
        targets.push((Scope::Local, get_local_config_path(Some(cwd))));
    } else if flags.global {
        targets.push((Scope::Global, get_global_config_path(None)));
    } else {
        targets.push((Scope::Local, get_local_config_path(Some(cwd))));
        targets.push((Scope::Global, get_global_config_path(None)));
    }
    let mut issues: Vec<Value> = Vec::new();
    let mut checked: Vec<String> = Vec::new();
    for (scope, canonical) in &targets {
        let Some(discovered) = discover_config_file(canonical) else {
            continue;
        };
        checked.push(discovered.path.display().to_string());
        if let Some(warning) = &discovered.warning {
            issues.push(serde_json::json!({
                "scope": scope.as_str(),
                "path": discovered.path.display().to_string(),
                "code": warning.code,
                "message": warning.message,
            }));
        }
        match read_config_file(&discovered.path, &scope.as_str().to_string(), Some(cwd)) {
            Ok(parsed) => {
                for warning in &parsed.warnings {
                    issues.push(serde_json::json!({
                        "scope": scope.as_str(),
                        "path": discovered.path.display().to_string(),
                        "code": warning.code,
                        "message": warning.message,
                    }));
                }
            }
            Err(error) => {
                issues.push(serde_json::json!({
                    "scope": scope.as_str(),
                    "path": discovered.path.display().to_string(),
                    "code": error.code,
                    "message": error.message,
                }));
            }
        }
    }
    if flags.json {
        println!(
            "{}",
            json_pretty(&serde_json::json!({
                "valid": issues.is_empty(),
                "checked": checked,
                "issues": issues,
            }))
        );
    } else if checked.is_empty() {
        println!("No config files found to validate.");
    } else if issues.is_empty() {
        println!("Valid ({})", checked.join(", "));
    } else {
        for issue in &issues {
            eprintln!(
                "{}: {}",
                issue["code"].as_str().unwrap_or(""),
                issue["message"].as_str().unwrap_or("")
            );
        }
    }
    Ok(if issues.is_empty() { 0 } else { 1 })
}

/// Run the editor through the shell like git does, so quoted editor paths and
/// Windows `.cmd` launchers work. The target path travels outside the script
/// (an argument on POSIX, an environment variable on Windows), so shell
/// metacharacters in it are never expanded.
#[cfg(not(windows))]
fn editor_command(editor: &str, target: &Path) -> std::process::Command {
    let mut command = std::process::Command::new("sh");
    command
        .arg("-c")
        .arg(format!("{editor} \"$@\""))
        .arg(editor)
        .arg(target);
    command
}

#[cfg(windows)]
fn editor_command(editor: &str, target: &Path) -> std::process::Command {
    use std::os::windows::process::CommandExt;
    let shell = std::env::var_os("ComSpec").unwrap_or_else(|| "cmd.exe".into());
    let mut command = std::process::Command::new(shell);
    command
        .raw_arg(format!(
            "/d /s /c \"{editor} \"%SKILLS_CONFIG_EDIT_PATH%\"\""
        ))
        .env("SKILLS_CONFIG_EDIT_PATH", target);
    command
}

fn handle_edit(flags: &Flags, cwd: &Path) -> Result<i32> {
    let scope = resolve_scope(flags.local, flags.global)?;
    let target = resolve_write_path(scope, cwd);
    if !target.exists() {
        init_config_file(&target, scope.editor_scope(), false)?;
    }
    let editor = std::env::var("VISUAL")
        .ok()
        .filter(|v| !v.trim().is_empty())
        .or_else(|| {
            std::env::var("EDITOR")
                .ok()
                .filter(|v| !v.trim().is_empty())
        })
        .unwrap_or_else(|| {
            if cfg!(windows) {
                "notepad".to_string()
            } else {
                "vi".to_string()
            }
        });
    let status = editor_command(editor.trim(), &target)
        .stdin(std::process::Stdio::inherit())
        .stdout(std::process::Stdio::inherit())
        .stderr(std::process::Stdio::inherit())
        .status()
        .map_err(|e| Diagnostic::new("SKILLS_IO_ERROR", e.to_string()))?;
    if let Some(code) = status.code() {
        if code != 0 {
            return Ok(code);
        }
    } else {
        return Ok(1);
    }
    let validate_flags = Flags {
        local: scope == Scope::Local,
        global: scope == Scope::Global,
        json: false,
        force: false,
    };
    handle_validate(&validate_flags, cwd)
}

fn show_config_help() {
    println!(
        "\n{} skills config [subcommand] [options]\n\nDescription:\n  View, edit, and validate skills CLI YAML configuration.\n  Write commands target local ({}) by default; pass {}, --global\n  to target global config ({}), mirroring {}.\n\nSubcommands:\n  list (default)            Show effective merged config with source origin\n  get <key>                 Print a single config value (dot-notation, e.g. agents.default)\n  set <key> <value...>      Set a config key (preserves YAML comments)\n  unset <key>               Remove a config key (preserves YAML comments)\n  edit                      Open config in $VISUAL / $EDITOR and validate on close\n  path                      Print resolved config file path(s)\n  init                      Create a commented starter config file\n  validate                  Validate config file(s) strictly (exits 1 on any warning or error)\n\nOptions:\n  -l, --local               Target local project config (./skills.config.yaml)\n  -g, --global              Target global user config (~/.config/skills/config.yaml)\n  --json                    Output as JSON (for list / get / path / validate)\n  --force                   Overwrite existing file (for init)\n  -h, --help                Show this help message\n\nKeys:\n  scope                     'project' | 'global' (global only)\n  telemetry                 true | false (global only)\n  mode                      'auto' | 'symlink' | 'copy'\n  lockfile                  true | false\n  gitignore                 'auto' | 'always' | false (true aliases 'auto')\n  audit                     true | false (global only)\n  audit.enabled             true | false (global only)\n  audit.exclude             <owner/repo | owner/repo@skill>... (global only)\n  fullDepth                 true | false\n  includeInternal           true | false\n  exclude                   <skill | glob>...\n  duplicates                'first' | 'error'\n  symlinks                  'follow' | 'reject'\n  git.submodules            'same-host' | 'all' (global only)\n  git.minimumAge            Whole minutes, enables verification when positive (global only)\n  git.verifiedOnly          Require GitHub-verified commits (global only)\n  agents.include            <agent>...\n  agents.exclude            <agent>...\n  agents.default            <agent>...\n  wellKnown.maxIndexSize    <size> (e.g. '8MiB', '512KiB', or bytes; max 64MiB)\n\nExamples:\n  $ skills config\n  $ skills config set mode copy\n  $ skills config set -g scope global\n  $ skills config set agents.default claude-code codex\n  $ skills config set audit.exclude acme-org/internal-skills\n  $ skills config get agents.default\n  $ skills config edit\n  $ skills config validate\n",
        PC.bold("Usage:"),
        PC.cyan("./skills.config.yaml"),
        PC.cyan("-g"),
        PC.cyan("~/.config/skills/config.yaml"),
        PC.cyan("git config"),
    );
}

pub fn run_config(args: &[String], cwd: &Path) -> Result<i32> {
    let specs = crate::commands::specs::config_specs();
    let parsed = parse_cli_args(args, &specs, &ParseCliArgsOptions::default());
    if value_bool(&parsed.values, "help") {
        show_config_help();
        return Ok(0);
    }
    throw_first_error(&parsed.errors)?;
    let flags = Flags {
        local: value_bool(&parsed.values, "local"),
        global: value_bool(&parsed.values, "global"),
        json: value_bool(&parsed.values, "json"),
        force: value_bool(&parsed.values, "force"),
    };
    let (subcommand, rest): (Option<String>, Vec<String>) = match parsed.positionals.split_first() {
        Some((first, rest)) => (Some(first.clone()), rest.to_vec()),
        None => (None, Vec::new()),
    };
    match subcommand.as_deref() {
        None | Some("list") | Some("ls") => handle_list(&flags, cwd),
        Some("get") => handle_get(rest.first().map(|s| s.as_str()), &flags, cwd),
        Some("set") => handle_set(&rest, &flags, cwd),
        Some("unset") | Some("rm") | Some("delete") => {
            handle_unset(rest.first().map(|s| s.as_str()), &flags, cwd)
        }
        Some("edit") => handle_edit(&flags, cwd),
        Some("path") => handle_path(&flags, cwd),
        Some("init") => handle_init(&flags, cwd),
        Some("validate") | Some("check") => handle_validate(&flags, cwd),
        Some(other) => Err(Diagnostic::new(
            "SKILLS_INVALID_OPTION_VALUE",
            format!(
                "config {} must be one of: list, get, set, unset, edit, path, init, validate (or a valid key with get/set: {})",
                other,
                CONFIG_KEY_PATHS.join(", ")
            ),
        )),
    }
}
