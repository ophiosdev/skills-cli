use crate::config::schema::{
    normalize_audit_opt, validate_raw_config, ConfigLayer, ValidateRawConfigOptions,
};
use crate::diagnostics::{Diagnostic, Result};
use crate::types::SkillsConfig;
use serde_json::{Map, Value};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedConfigFile {
    pub path: PathBuf,
    pub config: SkillsConfig,
    pub warnings: Vec<Diagnostic>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InternalLoadConfigOptions {
    pub cwd: Option<PathBuf>,
    pub process_env: Option<HashMap<String, String>>,
    /// `None` loads global -> local -> curated env (honoring
    /// `SKILLS_NO_CONFIG` / `SKILLS_CONFIG`). `Some("local")` /
    /// `Some("global")` load only that file layer, `Some("file")` only the
    /// explicit `SKILLS_CONFIG` file, and `Some("none")` loads no files
    /// (curated env overrides still apply).
    pub layer: Option<ConfigLayer>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LoadedConfigSources {
    pub local: Option<PathBuf>,
    pub global: Option<PathBuf>,
    pub file: Option<PathBuf>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LoadedConfigInternal {
    pub config: SkillsConfig,
    pub warnings: Vec<Diagnostic>,
    pub sources: LoadedConfigSources,
    pub origins: HashMap<String, String>,
}

const MAX_CONFIG_BYTES: u64 = 256 * 1024;
const MAX_YAML_ALIASES: usize = 50;

fn parse_error(path: &Path, detail: &str) -> Diagnostic {
    Diagnostic::new(
        "SKILLS_CONFIG_PARSE_ERROR",
        format!("Invalid YAML in {}: {}", path.display(), detail),
    )
}

fn parse_error_at(
    path: &Path,
    line: Option<usize>,
    col: Option<usize>,
    detail: &str,
) -> Diagnostic {
    let location = match (line, col) {
        (Some(line), Some(col)) => format!(":{}:{}", line, col),
        (Some(line), None) => format!(":{}", line),
        _ => String::new(),
    };
    Diagnostic::new(
        "SKILLS_CONFIG_PARSE_ERROR",
        format!("Invalid YAML in {}{}: {}", path.display(), location, detail),
    )
}

fn is_path_inside_dir(target: &Path, base: &Path) -> bool {
    // Both arguments are expected to be canonicalized by the caller.
    target == base || target.starts_with(base)
}

// --- YAML alias-bomb guard -------------------------------------------------
// serde_yaml resolves aliases transparently, so count expanded alias visits
// from the source text: each `*anchor` counts 1 plus the alias visits inside
// the anchored upstream (recursively). Mirrors the upstream `maxAliasCount` guard.

struct AnchorDef {
    name: String,
    start: usize,
    segment_end: usize,
}

fn scan_aliases(content: &str) -> (Vec<AnchorDef>, Vec<(String, usize)>) {
    let chars: Vec<(usize, char)> = content.char_indices().collect();
    let byte_at = |char_index: usize| {
        chars
            .get(char_index)
            .map(|(b, _)| *b)
            .unwrap_or(content.len())
    };
    let mut anchors: Vec<AnchorDef> = Vec::new();
    let mut aliases: Vec<(String, usize)> = Vec::new();
    let mut i = 0usize;
    let mut line_start = 0usize; // char index of current line start
    while i < chars.len() {
        let (_, c) = chars[i];
        if c == '\n' {
            line_start = i + 1;
            i += 1;
            continue;
        }
        if c == '#' && (i == line_start || chars[i - 1].1 == ' ' || chars[i - 1].1 == '\t') {
            while i < chars.len() && chars[i].1 != '\n' {
                i += 1;
            }
            continue;
        }
        if c == '\'' || c == '"' {
            let quote = c;
            i += 1;
            while i < chars.len() {
                if quote == '"' && chars[i].1 == '\\' {
                    i += 2;
                    continue;
                }
                if chars[i].1 == quote {
                    // '' escapes a single quote in YAML single-quoted style.
                    if quote == '\'' && i + 1 < chars.len() && chars[i + 1].1 == '\'' {
                        i += 2;
                        continue;
                    }
                    i += 1;
                    break;
                }
                if chars[i].1 == '\n' {
                    line_start = i + 1;
                }
                i += 1;
            }
            continue;
        }
        if (c == '&' || c == '*') && i + 1 < chars.len() {
            let mut j = i + 1;
            let mut name = String::new();
            while j < chars.len() {
                let nc = chars[j].1;
                if nc.is_ascii_alphanumeric() || nc == '_' || nc == '-' {
                    name.push(nc);
                    j += 1;
                } else {
                    break;
                }
            }
            if !name.is_empty() {
                if c == '&' {
                    anchors.push(AnchorDef {
                        name,
                        start: byte_at(i),
                        segment_end: content.len(),
                    });
                } else {
                    aliases.push((name, byte_at(i)));
                }
                i = j;
                continue;
            }
        }
        i += 1;
    }
    // Segment end for each anchor: following lines that are blank, flow
    // continuations, or indented deeper than the anchor's line.
    let lines: Vec<(usize, &str)> = content
        .split_inclusive('\n')
        .scan(0usize, |offset, line| {
            let start = *offset;
            *offset += line.len();
            Some((start, line))
        })
        .collect();
    for anchor in anchors.iter_mut() {
        let found = lines.iter().enumerate().find(|(_, (start, text))| {
            anchor.start >= *start && anchor.start < start + text.len() + 1
        });
        let Some((line_index, (_, line))) = found else {
            continue;
        };
        let line = *line;
        let indent = line.len() - line.trim_start_matches([' ', '\t']).len();
        let mut end = line_index_line_end(&lines, line_index, content.len());
        let mut flow_depth = 0i32;
        let mut flow_started = false;
        for ch in line.chars() {
            match ch {
                '[' | '{' => {
                    flow_depth += 1;
                    flow_started = true;
                }
                ']' | '}' => flow_depth -= 1,
                _ => {}
            }
        }
        let mut cursor = line_index + 1;
        while cursor < lines.len() {
            let (_, next_line) = lines[cursor];
            if flow_started && flow_depth > 0 {
                end = lines[cursor].0 + next_line.len();
                for ch in next_line.chars() {
                    match ch {
                        '[' | '{' => flow_depth += 1,
                        ']' | '}' => flow_depth -= 1,
                        _ => {}
                    }
                }
                cursor += 1;
                continue;
            }
            if next_line.trim().is_empty() {
                cursor += 1;
                continue;
            }
            let next_indent = next_line.len() - next_line.trim_start_matches([' ', '\t']).len();
            if next_indent > indent {
                end = lines[cursor].0 + next_line.len();
                cursor += 1;
                continue;
            }
            break;
        }
        anchor.segment_end = end;
    }
    (anchors, aliases)
}

fn line_index_line_end(lines: &[(usize, &str)], index: usize, fallback: usize) -> usize {
    lines
        .get(index)
        .map(|(start, line)| start + line.len())
        .unwrap_or(fallback)
}

fn expanded_alias_visits(content: &str) -> usize {
    let (anchors, aliases) = scan_aliases(content);
    if aliases.is_empty() {
        return 0;
    }
    let mut defs: HashMap<&str, &AnchorDef> = HashMap::new();
    for anchor in &anchors {
        defs.entry(anchor.name.as_str()).or_insert(anchor);
    }
    fn visits_inside(
        anchor: &AnchorDef,
        aliases: &[(String, usize)],
        defs: &HashMap<&str, &AnchorDef>,
        seen: &mut HashSet<String>,
        depth: usize,
    ) -> usize {
        if depth > 32 || !seen.insert(anchor.name.clone()) {
            return usize::MAX / 2;
        }
        let mut total = 0usize;
        for (name, pos) in aliases {
            if *pos > anchor.start && *pos < anchor.segment_end {
                total = total.saturating_add(1);
                if let Some(target) = defs.get(name.as_str()) {
                    total =
                        total.saturating_add(visits_inside(target, aliases, defs, seen, depth + 1));
                }
                if total > 1_000_000 {
                    break;
                }
            }
        }
        seen.remove(&anchor.name);
        total
    }
    let mut total = 0usize;
    // Aliases at the top level of the document (including those inside anchor
    // definitions, which are traversed once at their definition site).
    let mut seen: HashSet<String> = HashSet::new();
    for (name, _) in &aliases {
        total = total.saturating_add(1);
        if let Some(target) = defs.get(name.as_str()) {
            total = total.saturating_add(visits_inside(target, &aliases, &defs, &mut seen, 0));
        }
        if total > MAX_YAML_ALIASES {
            break;
        }
    }
    total
}

/// libyaml rejects raw C0 controls even inside double-quoted scalars,
/// where the upstream yaml parser keeps them as content. Escape them as `\xNN`
/// inside double quotes (and drop them elsewhere) so such files parse and
/// their values can later be sanitized for display.
pub(crate) fn escape_raw_controls_for_yaml(content: &str) -> String {
    fn is_control(c: char) -> bool {
        (c < '\u{20}' && c != '\t' && c != '\n' && c != '\r') || c == '\u{7f}'
    }
    let chars: Vec<char> = content.chars().collect();
    let mut out = String::with_capacity(content.len());
    let mut in_double = false;
    let mut in_single = false;
    let mut index = 0;
    while index < chars.len() {
        let c = chars[index];
        if in_double {
            if c == '\\' && index + 1 < chars.len() {
                out.push(c);
                out.push(chars[index + 1]);
                index += 2;
                continue;
            }
            if c == '"' {
                in_double = false;
                out.push(c);
                index += 1;
                continue;
            }
            if is_control(c) {
                out.push_str(&format!("\\x{:02X}", c as u32));
                index += 1;
                continue;
            }
            out.push(c);
            index += 1;
            continue;
        }
        if in_single {
            if c == '\'' && index + 1 < chars.len() && chars[index + 1] == '\'' {
                out.push('\'');
                out.push('\'');
                index += 2;
                continue;
            }
            if c == '\'' {
                in_single = false;
                out.push(c);
                index += 1;
                continue;
            }
            if is_control(c) {
                out.push(' ');
                index += 1;
                continue;
            }
            out.push(c);
            index += 1;
            continue;
        }
        // Not in a quoted scalar: a quote only opens one at a value position.
        let prev = if index == 0 {
            None
        } else {
            Some(chars[index - 1])
        };
        let at_value_position = matches!(
            prev,
            None | Some(' ' | '\t' | '\n' | '\r' | ':' | '-' | '[' | '{' | ',')
        );
        if c == '"' && at_value_position {
            in_double = true;
            out.push(c);
        } else if c == '\'' && at_value_position {
            in_single = true;
            out.push(c);
        } else if is_control(c) {
            out.push(' ');
        } else {
            out.push(c);
        }
        index += 1;
    }
    out
}

fn yaml_to_json(value: &serde_yaml::Value) -> Value {
    match value {
        serde_yaml::Value::Null => Value::Null,
        serde_yaml::Value::Bool(b) => Value::Bool(*b),
        serde_yaml::Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                Value::Number(int.into())
            } else if let Some(uint) = number.as_u64() {
                Value::Number(uint.into())
            } else if let Some(float) = number.as_f64() {
                serde_json::Number::from_f64(float)
                    .map(Value::Number)
                    .unwrap_or(Value::Null)
            } else {
                Value::Null
            }
        }
        serde_yaml::Value::String(text) => Value::String(text.clone()),
        serde_yaml::Value::Sequence(items) => {
            Value::Array(items.iter().map(yaml_to_json).collect())
        }
        serde_yaml::Value::Mapping(mapping) => {
            let mut out = Map::new();
            for (key, entry) in mapping {
                out.insert(yaml_key_to_string(key), yaml_to_json(entry));
            }
            Value::Object(out)
        }
        serde_yaml::Value::Tagged(tagged) => yaml_to_json(&tagged.value),
    }
}

fn yaml_key_to_string(key: &serde_yaml::Value) -> String {
    match key {
        serde_yaml::Value::String(text) => text.clone(),
        serde_yaml::Value::Bool(b) => b.to_string(),
        serde_yaml::Value::Number(number) => {
            if let Some(int) = number.as_i64() {
                int.to_string()
            } else if let Some(uint) = number.as_u64() {
                uint.to_string()
            } else if let Some(float) = number.as_f64() {
                float.to_string()
            } else {
                "null".to_string()
            }
        }
        serde_yaml::Value::Null => "null".to_string(),
        other => serde_json::to_string(&yaml_to_json(other)).unwrap_or_default(),
    }
}

pub fn read_config_file(
    file_path: &Path,
    layer: &ConfigLayer,
    cwd: Option<&Path>,
) -> Result<ParsedConfigFile> {
    if layer == "local" {
        let base_dir =
            std::fs::canonicalize(cwd.unwrap_or_else(|| Path::new("."))).unwrap_or_else(|_| {
                crate::utils::paths::resolve_path(
                    &std::env::current_dir().unwrap_or_default(),
                    cwd.unwrap_or_else(|| Path::new(".")),
                )
            });
        // When cwd is None, canonicalize(".") above already resolves cwd.
        let resolved_target = std::fs::canonicalize(file_path).ok();
        let inside = resolved_target
            .as_ref()
            .map(|target| is_path_inside_dir(target, &base_dir))
            .unwrap_or(false);
        if !inside {
            return Err(parse_error(
                file_path,
                "local config symlink points outside the project directory",
            ));
        }
    }

    let info = std::fs::metadata(file_path)
        .map_err(|error| parse_error(file_path, &strip_detail(&error.to_string())))?;
    if info.len() > MAX_CONFIG_BYTES {
        return Err(parse_error(
            file_path,
            &format!(
                "config file exceeds maximum size of {} bytes",
                MAX_CONFIG_BYTES
            ),
        ));
    }

    let content = std::fs::read_to_string(file_path)
        .map_err(|error| parse_error(file_path, &strip_detail(&error.to_string())))?;

    if expanded_alias_visits(&content) > MAX_YAML_ALIASES {
        return Err(parse_error(
            file_path,
            "alias count exceeds maximum (possible YAML alias bomb)",
        ));
    }

    let parse_content = escape_raw_controls_for_yaml(&content);
    let yaml_value: serde_yaml::Value = match serde_yaml::from_str(&parse_content) {
        Ok(value) => value,
        Err(error) => {
            let (line, col, detail) = describe_yaml_error(&parse_content, &error);
            return Err(parse_error_at(file_path, line, col, &detail));
        }
    };

    let mut yaml_value = yaml_value;
    if matches!(yaml_value, serde_yaml::Value::Mapping(_)) {
        // Best-effort merge expansion; on failure the unmerged mapping is
        // validated as-is, matching the previous observable behavior.
        let _ = yaml_value.apply_merge();
    }
    let raw = yaml_to_json(&yaml_value);
    let validated = validate_raw_config(
        &raw,
        &ValidateRawConfigOptions {
            path: file_path.display().to_string(),
            layer: layer.clone(),
        },
    )?;
    Ok(ParsedConfigFile {
        path: file_path.to_path_buf(),
        config: validated.config,
        warnings: validated.warnings,
    })
}

fn strip_detail(text: &str) -> String {
    crate::skills::sanitize::strip_terminal_escapes(text)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

fn is_truthy_env(value: Option<&str>) -> bool {
    match value {
        None => false,
        Some(raw) => {
            let normalized = raw.trim().to_lowercase();
            normalized == "1" || normalized == "true"
        }
    }
}

fn injected<'a>(config: &'a SkillsConfig, key: &str) -> Option<&'a Value> {
    config.extra.get(key)
}

fn merge_layer_into(
    target: &mut SkillsConfig,
    origins: &mut HashMap<String, String>,
    incoming: &SkillsConfig,
    source: &str,
) {
    for key in [
        "scope",
        "mode",
        "lockfile",
        "gitignore",
        "fullDepth",
        "includeInternal",
        "duplicates",
        "symlinks",
    ] {
        if let Some(value) = injected(incoming, key) {
            target.extra.insert(key.to_string(), value.clone());
            origins.insert(key.to_string(), source.to_string());
        }
    }

    if let Some(exclude) = injected(incoming, "exclude") {
        target.extra.insert("exclude".to_string(), exclude.clone());
        origins.insert("exclude".to_string(), source.to_string());
    }

    if let Some(audit) = injected(incoming, "audit") {
        let (next_enabled, next_exclude) = normalize_audit_opt(Some(audit));
        let (prev_enabled, prev_exclude) = normalize_audit_opt(injected(target, "audit"));
        let merged_enabled = next_enabled.or(prev_enabled);
        let merged_exclude = next_exclude.clone().or(prev_exclude);
        if next_enabled.is_some() {
            origins.insert("audit.enabled".to_string(), source.to_string());
            origins.insert("audit".to_string(), source.to_string());
        }
        if next_exclude.is_some() {
            origins.insert("audit.exclude".to_string(), source.to_string());
            origins.insert("audit".to_string(), source.to_string());
        }
        let merged_value = match (&merged_enabled, &merged_exclude) {
            (Some(enabled), None) => Value::Bool(*enabled),
            (enabled, exclude) => {
                let mut obj = Map::new();
                if let Some(enabled) = enabled {
                    obj.insert("enabled".to_string(), Value::Bool(*enabled));
                }
                if let Some(exclude) = exclude {
                    obj.insert(
                        "exclude".to_string(),
                        Value::Array(exclude.iter().cloned().map(Value::String).collect()),
                    );
                }
                Value::Object(obj)
            }
        };
        target.extra.insert("audit".to_string(), merged_value);
    }

    if let Some(agents) = injected(incoming, "agents").and_then(|v| v.as_object()) {
        let mut merged: Map<String, Value> = injected(target, "agents")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        for sub_key in ["include", "exclude", "default"] {
            if let Some(value) = agents.get(sub_key) {
                merged.insert(sub_key.to_string(), value.clone());
                origins.insert(format!("agents.{}", sub_key), source.to_string());
            }
        }
        target
            .extra
            .insert("agents".to_string(), Value::Object(merged));
    }

    if let Some(well_known) = injected(incoming, "wellKnown").and_then(|v| v.as_object()) {
        let mut merged: Map<String, Value> = injected(target, "wellKnown")
            .and_then(|v| v.as_object())
            .cloned()
            .unwrap_or_default();
        if let Some(value) = well_known.get("maxIndexSize") {
            merged.insert("maxIndexSize".to_string(), value.clone());
            origins.insert("wellKnown.maxIndexSize".to_string(), source.to_string());
        }
        target
            .extra
            .insert("wellKnown".to_string(), Value::Object(merged));
    }

    if source != "local" {
        if let Some(git) = injected(incoming, "git").and_then(|v| v.as_object()) {
            let mut merged: Map<String, Value> = injected(target, "git")
                .and_then(|v| v.as_object())
                .cloned()
                .unwrap_or_default();
            for key in crate::config::schema::GIT_SUBKEYS {
                if let Some(value) = git.get(*key) {
                    merged.insert(key.to_string(), value.clone());
                    origins.insert(format!("git.{key}"), source.to_string());
                }
            }
            target
                .extra
                .insert("git".to_string(), Value::Object(merged));
        }
    }
}

fn apply_curated_env_overrides(
    target: &mut SkillsConfig,
    origins: &mut HashMap<String, String>,
    env: &HashMap<String, String>,
) {
    if let Some(internal_env) = env.get("INSTALL_INTERNAL_SKILLS") {
        if !internal_env.trim().is_empty() {
            if internal_env == "1" || internal_env == "true" {
                target
                    .extra
                    .insert("includeInternal".to_string(), Value::Bool(true));
                origins.insert("includeInternal".to_string(), "env".to_string());
            } else if internal_env == "0" || internal_env == "false" {
                target
                    .extra
                    .insert("includeInternal".to_string(), Value::Bool(false));
                origins.insert("includeInternal".to_string(), "env".to_string());
            }
        }
    }
}

fn collect_process_env() -> HashMap<String, String> {
    std::env::vars_os()
        .map(|(key, value)| {
            (
                key.to_string_lossy().into_owned(),
                value.to_string_lossy().into_owned(),
            )
        })
        .collect()
}

fn default_origins() -> HashMap<String, String> {
    [
        "scope",
        "mode",
        "lockfile",
        "gitignore",
        "audit",
        "audit.enabled",
        "audit.exclude",
        "fullDepth",
        "includeInternal",
        "exclude",
        "duplicates",
        "symlinks",
        "agents.include",
        "agents.exclude",
        "agents.default",
        "wellKnown.maxIndexSize",
        "git.submodules",
        "git.minimumAge",
        "git.verifiedOnly",
    ]
    .iter()
    .map(|key| (key.to_string(), "default".to_string()))
    .collect()
}

fn apply_explicit_file_layer(
    cwd: &Path,
    explicit: &str,
    merged: &mut SkillsConfig,
    origins: &mut HashMap<String, String>,
    sources: &mut LoadedConfigSources,
    warnings: &mut Vec<Diagnostic>,
) -> Result<()> {
    let resolved = crate::utils::paths::resolve_path(cwd, Path::new(explicit));
    if !resolved.exists() {
        return Err(Diagnostic::new(
            "SKILLS_LOCAL_PATH_NOT_FOUND",
            format!("Local path does not exist: {}", resolved.display()),
        ));
    }
    let parsed = read_config_file(&resolved, &"file".to_string(), None)?;
    for warning in &parsed.warnings {
        warnings.push(warning.clone());
        crate::diagnostics::warn(warning);
    }
    merge_layer_into(merged, origins, &parsed.config, "file");
    sources.file = Some(parsed.path.clone());
    Ok(())
}

pub fn load_config_layers(options: &InternalLoadConfigOptions) -> Result<LoadedConfigInternal> {
    let env = options
        .process_env
        .clone()
        .unwrap_or_else(collect_process_env);
    let cwd = options
        .cwd
        .clone()
        .unwrap_or_else(|| std::env::current_dir().unwrap_or_default());
    let layer_filter = options.layer.as_deref().unwrap_or("");
    let restricted = matches!(layer_filter, "local" | "global" | "file");
    let use_env = layer_filter != "local" && layer_filter != "global" && layer_filter != "file";

    let mut warnings: Vec<Diagnostic> = Vec::new();
    let emit = |diagnostic: &Diagnostic, warnings: &mut Vec<Diagnostic>| {
        warnings.push(diagnostic.clone());
        crate::diagnostics::warn(diagnostic);
    };

    let mut merged = SkillsConfig::default();
    let mut origins = default_origins();
    let mut sources = LoadedConfigSources::default();

    if layer_filter == "none" {
        // Explicitly file-free load (e.g. `--no-config`): env overrides only.
    } else if restricted {
        match layer_filter {
            "local" => {
                let canonical = crate::config::paths::get_local_config_path(Some(&cwd));
                if let Some(discovered) = crate::config::paths::discover_config_file(&canonical) {
                    if let Some(warning) = &discovered.warning {
                        emit(warning, &mut warnings);
                    }
                    let parsed =
                        read_config_file(&discovered.path, &"local".to_string(), Some(&cwd))?;
                    for warning in &parsed.warnings {
                        emit(warning, &mut warnings);
                    }
                    merge_layer_into(&mut merged, &mut origins, &parsed.config, "local");
                    sources.local = Some(parsed.path.clone());
                }
            }
            "global" => {
                let canonical = crate::config::paths::get_global_config_path(Some(&env));
                if let Some(discovered) = crate::config::paths::discover_config_file(&canonical) {
                    if let Some(warning) = &discovered.warning {
                        emit(warning, &mut warnings);
                    }
                    let parsed = read_config_file(&discovered.path, &"global".to_string(), None)?;
                    for warning in &parsed.warnings {
                        emit(warning, &mut warnings);
                    }
                    merge_layer_into(&mut merged, &mut origins, &parsed.config, "global");
                    sources.global = Some(parsed.path.clone());
                }
            }
            "file" => {
                if let Some(explicit) = env
                    .get("SKILLS_CONFIG")
                    .map(|v| v.trim().to_string())
                    .filter(|v| !v.is_empty())
                {
                    apply_explicit_file_layer(
                        &cwd,
                        &explicit,
                        &mut merged,
                        &mut origins,
                        &mut sources,
                        &mut warnings,
                    )?;
                }
            }
            _ => {}
        }
    } else {
        let disable_files =
            use_env && is_truthy_env(env.get("SKILLS_NO_CONFIG").map(|v| v.as_str()));
        let explicit_path = if use_env {
            env.get("SKILLS_CONFIG")
                .map(|v| v.trim().to_string())
                .filter(|v| !v.is_empty())
        } else {
            None
        };

        if !disable_files {
            if let Some(explicit) = explicit_path {
                apply_explicit_file_layer(
                    &cwd,
                    &explicit,
                    &mut merged,
                    &mut origins,
                    &mut sources,
                    &mut warnings,
                )?;
            } else {
                let global_canonical = crate::config::paths::get_global_config_path(Some(&env));
                if let Some(discovered) =
                    crate::config::paths::discover_config_file(&global_canonical)
                {
                    if let Some(warning) = &discovered.warning {
                        emit(warning, &mut warnings);
                    }
                    let parsed = read_config_file(&discovered.path, &"global".to_string(), None)?;
                    for warning in &parsed.warnings {
                        emit(warning, &mut warnings);
                    }
                    merge_layer_into(&mut merged, &mut origins, &parsed.config, "global");
                    sources.global = Some(parsed.path.clone());
                }

                let local_canonical = crate::config::paths::get_local_config_path(Some(&cwd));
                if let Some(discovered) =
                    crate::config::paths::discover_config_file(&local_canonical)
                {
                    if let Some(warning) = &discovered.warning {
                        emit(warning, &mut warnings);
                    }
                    let parsed =
                        read_config_file(&discovered.path, &"local".to_string(), Some(&cwd))?;
                    for warning in &parsed.warnings {
                        emit(warning, &mut warnings);
                    }
                    merge_layer_into(&mut merged, &mut origins, &parsed.config, "local");
                    sources.local = Some(parsed.path.clone());
                }
            }
        }
    }

    if use_env {
        apply_curated_env_overrides(&mut merged, &mut origins, &env);
    }

    Ok(LoadedConfigInternal {
        config: merged,
        warnings,
        sources,
        origins,
    })
}

fn raw_value(config: &SkillsConfig, key: &str) -> Option<Value> {
    match key {
        "scope" | "mode" | "lockfile" | "fullDepth" | "includeInternal" | "exclude"
        | "duplicates" | "symlinks" | "audit" => config.extra.get(key).cloned(),
        "gitignore" => match config.extra.get("gitignore") {
            Some(Value::Bool(true)) => Some(Value::String("auto".to_string())),
            other => other.cloned(),
        },
        "audit.enabled" => {
            let (enabled, _) = normalize_audit_opt(config.extra.get("audit"));
            enabled.map(Value::Bool)
        }
        "audit.exclude" => {
            let (_, exclude) = normalize_audit_opt(config.extra.get("audit"));
            exclude.map(|items| Value::Array(items.into_iter().map(Value::String).collect()))
        }
        "agents.include" | "agents.exclude" | "agents.default" => {
            let sub_key = key.split('.').nth(1).unwrap_or("");
            config
                .extra
                .get("agents")
                .and_then(|v| v.as_object())
                .and_then(|obj| obj.get(sub_key))
                .cloned()
        }
        "wellKnown.maxIndexSize" => config
            .extra
            .get("wellKnown")
            .and_then(|v| v.as_object())
            .and_then(|obj| obj.get("maxIndexSize"))
            .cloned(),
        "git.submodules" | "git.minimumAge" | "git.verifiedOnly" => config
            .extra
            .get("git")
            .and_then(|value| value.as_object())
            .and_then(|object| object.get(&key["git.".len()..]))
            .cloned(),
        _ => None,
    }
}

pub fn get_effective_config_value(config: &SkillsConfig, key: &str) -> Option<Value> {
    match key {
        "scope" => {
            Some(raw_value(config, key).unwrap_or_else(|| Value::String("project".to_string())))
        }
        "mode" => Some(raw_value(config, key).unwrap_or_else(|| Value::String("auto".to_string()))),
        "lockfile" => Some(raw_value(config, key).unwrap_or(Value::Bool(true))),
        "gitignore" => {
            Some(
                raw_value(config, key).unwrap_or_else(|| match config.extra.get("gitignore") {
                    Some(Value::Bool(true)) => Value::String("auto".to_string()),
                    _ => Value::String("auto".to_string()),
                }),
            )
        }
        "audit" => {
            let (enabled, exclude) = normalize_audit_opt(config.extra.get("audit"));
            match &exclude {
                Some(items) if !items.is_empty() => {
                    let mut obj = Map::new();
                    obj.insert("enabled".to_string(), Value::Bool(enabled.unwrap_or(true)));
                    obj.insert(
                        "exclude".to_string(),
                        Value::Array(items.iter().cloned().map(Value::String).collect()),
                    );
                    Some(Value::Object(obj))
                }
                _ => Some(Value::Bool(enabled.unwrap_or(true))),
            }
        }
        "audit.enabled" => Some(Value::Bool(
            normalize_audit_opt(config.extra.get("audit"))
                .0
                .unwrap_or(true),
        )),
        "audit.exclude" => {
            let (_, exclude) = normalize_audit_opt(config.extra.get("audit"));
            Some(match exclude {
                Some(items) => Value::Array(items.into_iter().map(Value::String).collect()),
                None => Value::Array(vec![]),
            })
        }
        "fullDepth" | "includeInternal" => {
            Some(raw_value(config, key).unwrap_or(Value::Bool(false)))
        }
        "exclude" => Some(raw_value(config, key).unwrap_or(Value::Array(vec![]))),
        "duplicates" => {
            Some(raw_value(config, key).unwrap_or_else(|| Value::String("first".to_string())))
        }
        "symlinks" => {
            Some(raw_value(config, key).unwrap_or_else(|| Value::String("follow".to_string())))
        }
        "agents.include" | "agents.exclude" | "agents.default" => {
            Some(raw_value(config, key).unwrap_or(Value::Array(vec![])))
        }
        "wellKnown.maxIndexSize" => {
            Some(raw_value(config, key).unwrap_or_else(|| Value::String("1MiB".to_string())))
        }
        "git.minimumAge" => Some(raw_value(config, key).unwrap_or_else(|| Value::from(0))),
        "git.verifiedOnly" => Some(Value::Bool(
            commit_policy_from_config(config).requires_verified_commit(),
        )),
        "git.submodules" => Some(raw_value(config, key).unwrap_or_else(|| {
            Value::String(crate::sources::git::DEFAULT_SUBMODULES_POLICY.to_string())
        })),
        _ => None,
    }
}

/// The commit policy settings as configured, without defaults.
pub fn commit_policy_from_config(
    config: &SkillsConfig,
) -> crate::security::commit_policy::CommitPolicy {
    crate::security::commit_policy::CommitPolicy {
        minimum_age: raw_value(config, "git.minimumAge").and_then(|value| value.as_u64()),
        verified_only: raw_value(config, "git.verifiedOnly").and_then(|value| value.as_bool()),
    }
}

pub fn get_raw_config_value(config: &SkillsConfig, key: &str) -> Option<Value> {
    raw_value(config, key)
}

/// Line, column and message of a YAML syntax error.
pub(crate) fn describe_yaml_error(
    content: &str,
    error: &serde_yaml::Error,
) -> (Option<usize>, Option<usize>, String) {
    let message = strip_detail(&error.to_string())
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ");
    let detail = message
        .split(" at line ")
        .next()
        .unwrap_or(&message)
        .trim()
        .to_string();
    let Some(location) = error.location() else {
        return (None, None, detail);
    };
    let (line, column) = (location.line(), location.column());
    // serde_yaml places a duplicate key at the start of its mapping; point at
    // the repeated key instead.
    let line = if detail.contains("duplicate entry") {
        duplicate_key_line(content, line, column).unwrap_or(line)
    } else {
        line
    };
    (Some(line), Some(column), detail)
}

/// The 1-based line of the first repeated key in the block mapping that starts
/// at the given 1-based position.
fn duplicate_key_line(content: &str, start: usize, column: usize) -> Option<usize> {
    let mut seen = std::collections::HashSet::new();
    for (index, line) in content.lines().enumerate().skip(start.saturating_sub(1)) {
        let trimmed = line.trim_start();
        if trimmed.is_empty() || trimmed.starts_with('#') {
            continue;
        }
        let indent = line.chars().count() - trimmed.chars().count();
        if indent + 1 < column {
            return None;
        }
        if indent + 1 > column {
            continue;
        }
        if let Some((key, _)) = trimmed.split_once(':') {
            if !seen.insert(key.trim().trim_matches(['"', '\''])) {
                return Some(index + 1);
            }
        }
    }
    None
}
