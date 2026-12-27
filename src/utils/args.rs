use crate::diagnostics::Diagnostic as Diag;
use crate::diagnostics::Result;
use serde_json::{json, Map, Value};
use std::collections::{HashMap, HashSet};

#[derive(Debug, Clone, PartialEq, Default)]
pub struct OptionSpec {
    pub name: String,
    /// "boolean" | "string" | "list"
    pub ty: String,
    pub short: Option<String>,
    pub value: Option<String>,
    pub single: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseCliArgsOptions {
    pub allow_unknown: bool,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParsedCliArgs {
    pub values: Value,
    pub positionals: Vec<String>,
    pub unknown: Vec<String>,
    pub errors: Vec<Diag>,
}

pub(crate) fn spec(
    name: &str,
    ty: &str,
    short: Option<&str>,
    value: Option<&str>,
    single: bool,
) -> OptionSpec {
    OptionSpec {
        name: name.to_string(),
        ty: ty.to_string(),
        short: short.map(str::to_string),
        value: value.map(str::to_string),
        single,
    }
}

pub(crate) fn bool_spec(name: &str, short: Option<&str>) -> OptionSpec {
    spec(name, "boolean", short, None, false)
}

pub(crate) fn value_bool(values: &Value, name: &str) -> bool {
    values.get(name).and_then(Value::as_bool).unwrap_or(false)
}

pub(crate) fn value_opt_bool(values: &Value, name: &str) -> Option<bool> {
    values.get(name).and_then(Value::as_bool)
}

pub(crate) fn value_list(values: &Value, name: &str) -> Option<Vec<String>> {
    values.get(name).and_then(Value::as_array).map(|arr| {
        arr.iter()
            .filter_map(Value::as_str)
            .map(str::to_string)
            .collect()
    })
}

pub(crate) fn value_string(values: &Value, name: &str) -> Option<String> {
    values.get(name).and_then(Value::as_str).map(str::to_string)
}

pub(crate) fn value_last(values: &Value, name: &str) -> Option<String> {
    values
        .get(name)
        .and_then(Value::as_array)
        .and_then(|arr| arr.last())
        .and_then(Value::as_str)
        .map(str::to_string)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EffType {
    Boolean,
    Str,
}

#[derive(Debug, Clone)]
enum Token {
    Terminator,
    Positional(String),
    Option {
        name: String,
        raw_name: String,
        value: Option<String>,
        inline: bool,
    },
}

fn tokenize(
    args: &[String],
    long_types: &HashMap<String, EffType>,
    short_map: &HashMap<String, (String, EffType)>,
) -> Vec<Token> {
    let mut tokens = Vec::new();
    let mut after_terminator = false;
    let mut i = 0;
    while i < args.len() {
        let arg = &args[i];
        i += 1;
        if after_terminator {
            tokens.push(Token::Positional(arg.clone()));
            continue;
        }
        if arg == "--" {
            tokens.push(Token::Terminator);
            after_terminator = true;
            continue;
        }
        if let Some(rest) = arg.strip_prefix("--") {
            // Upstream's parseArgs only treats `=` as inline separator when the
            // name before it is non-empty (`--=x` keeps name `=x`).
            let (name, value, inline, raw_name) = match rest.find('=') {
                Some(eq) if eq > 0 => (
                    rest[..eq].to_string(),
                    Some(rest[eq + 1..].to_string()),
                    true,
                    format!("--{}", &rest[..eq]),
                ),
                _ => (rest.to_string(), None, false, arg.clone()),
            };
            let value = match long_types.get(&name) {
                Some(EffType::Str) if !inline => {
                    if i < args.len() {
                        let v = args[i].clone();
                        i += 1;
                        Some(v)
                    } else {
                        None
                    }
                }
                _ => value,
            };
            tokens.push(Token::Option {
                name,
                raw_name,
                value,
                inline,
            });
            continue;
        }
        if arg.len() > 1 && arg.starts_with('-') {
            let cluster: Vec<(usize, char)> = arg.char_indices().skip(1).collect();
            let mut p = 0;
            while p < cluster.len() {
                let (byte_idx, ch) = cluster[p];
                let raw_name = format!("-{ch}");
                let key = ch.to_string();
                match short_map.get(&key) {
                    Some((long_name, EffType::Boolean)) => {
                        tokens.push(Token::Option {
                            name: long_name.clone(),
                            raw_name,
                            value: None,
                            inline: false,
                        });
                        p += 1;
                    }
                    Some((long_name, EffType::Str)) => {
                        let rest_start = byte_idx + ch.len_utf8();
                        let rest = &arg[rest_start..];
                        let (value, inline) = if !rest.is_empty() {
                            (Some(rest.to_string()), true)
                        } else if i < args.len() {
                            let v = args[i].clone();
                            i += 1;
                            (Some(v), false)
                        } else {
                            (None, false)
                        };
                        tokens.push(Token::Option {
                            name: long_name.clone(),
                            raw_name,
                            value,
                            inline,
                        });
                        break;
                    }
                    None => {
                        tokens.push(Token::Option {
                            name: key,
                            raw_name,
                            value: None,
                            inline: false,
                        });
                        p += 1;
                    }
                }
            }
            continue;
        }
        tokens.push(Token::Positional(arg.clone()));
    }
    tokens
}

pub fn parse_cli_args(
    args: &[String],
    specs: &[OptionSpec],
    options: &ParseCliArgsOptions,
) -> ParsedCliArgs {
    // Effective options handed to Upstream's parseArgs: global color switches,
    // overlaid by the command spec (list collapses to string).
    let mut long_types: HashMap<String, EffType> = HashMap::with_capacity(specs.len() + 2);
    long_types.insert("color".to_string(), EffType::Boolean);
    long_types.insert("no-color".to_string(), EffType::Boolean);
    let mut short_map: HashMap<String, (String, EffType)> = HashMap::with_capacity(specs.len());
    let mut spec_map: HashMap<String, OptionSpec> = HashMap::with_capacity(specs.len());
    for s in specs {
        let eff = if s.ty == "boolean" {
            EffType::Boolean
        } else {
            EffType::Str
        };
        long_types.insert(s.name.clone(), eff);
        if let Some(short) = &s.short {
            short_map.insert(short.clone(), (s.name.clone(), eff));
        }
        spec_map.insert(s.name.clone(), s.clone());
    }

    let tokens = tokenize(args, &long_types, &short_map);

    let mut values = Map::new();
    let mut positionals: Vec<String> = Vec::new();
    let mut unknown: Vec<String> = Vec::new();
    let mut errors: Vec<Diag> = Vec::new();
    let mut duplicate_reported: HashSet<String> = HashSet::new();

    let global_def = |name: &str| -> Option<OptionSpec> {
        if name == "color" || name == "no-color" {
            Some(bool_spec(name, None))
        } else {
            None
        }
    };

    let mut i = 0;
    while i < tokens.len() {
        let token = tokens[i].clone();
        i += 1;
        match token {
            Token::Terminator => continue,
            Token::Positional(v) => {
                if !v.is_empty() {
                    positionals.push(v);
                }
                continue;
            }
            Token::Option {
                name,
                raw_name,
                value,
                inline,
            } => {
                let is_command = spec_map.contains_key(&name);
                let def = if is_command {
                    spec_map.get(&name).cloned()
                } else {
                    global_def(&name)
                };
                let Some(def) = def else {
                    unknown.push(raw_name.clone());
                    if !options.allow_unknown {
                        errors.push(Diag::new(
                            "SKILLS_UNKNOWN_OPTION",
                            format!("Unknown option: {raw_name}"),
                        ));
                    }
                    continue;
                };

                if def.ty == "boolean" {
                    if value.is_some() {
                        errors.push(Diag::new(
                            "SKILLS_OPTION_TAKES_NO_VALUE",
                            format!("{raw_name} does not take a value"),
                        ));
                    } else if is_command {
                        values.insert(name.clone(), json!(true));
                    }
                    continue;
                }

                // Upstream reads `-s=foo` as value `=foo`; strip one `=` for shorts.
                let mut v = value;
                if inline && !raw_name.starts_with("--") {
                    if let Some(s) = &v {
                        if let Some(stripped) = s.strip_prefix('=') {
                            v = Some(stripped.to_string());
                        }
                    }
                }
                let missing = match &v {
                    None => true,
                    Some(s) => s.is_empty() || (!inline && s.starts_with('-')),
                };
                if missing {
                    errors.push(Diag::new(
                        "SKILLS_OPTION_REQUIRES_VALUE",
                        format!(
                            "{} requires {}",
                            raw_name,
                            def.value.as_deref().unwrap_or("a value")
                        ),
                    ));
                    continue;
                }
                let Some(v) = v else {
                    continue;
                };

                if def.ty == "string" && def.single {
                    match values.entry(name.clone()) {
                        serde_json::map::Entry::Vacant(entry) => {
                            entry.insert(json!(v));
                        }
                        serde_json::map::Entry::Occupied(_) => {
                            if duplicate_reported.insert(name.clone()) {
                                errors.push(Diag::new(
                                    "SKILLS_DUPLICATE_OPTION",
                                    format!("Only one --{name} value can be provided"),
                                ));
                            }
                        }
                    }
                    continue;
                }

                let entry = values.entry(name.clone()).or_insert_with(|| json!([]));
                if let Some(arr) = entry.as_array_mut() {
                    arr.push(json!(v));
                }
                if def.ty == "list" && !inline {
                    while i < tokens.len() {
                        if let Token::Positional(next) = &tokens[i] {
                            let next = next.clone();
                            i += 1;
                            if !next.is_empty() {
                                if let Some(arr) =
                                    values.get_mut(&name).and_then(Value::as_array_mut)
                                {
                                    arr.push(json!(next));
                                }
                            }
                        } else {
                            break;
                        }
                    }
                }
            }
        }
    }

    ParsedCliArgs {
        values: Value::Object(values),
        positionals,
        unknown,
        errors,
    }
}

pub(crate) fn throw_first_error(errors: &[Diag]) -> Result<()> {
    match errors.first() {
        Some(e) => Err(e.clone()),
        None => Ok(()),
    }
}

pub fn verify_cli_args(
    args: &[String],
    specs: &[OptionSpec],
    options: &ParseCliArgsOptions,
) -> Result<ParsedCliArgs> {
    let parsed = parse_cli_args(args, specs, options);
    throw_first_error(&parsed.errors)?;
    Ok(parsed)
}
