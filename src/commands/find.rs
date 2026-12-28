use crate::agents::detect::is_running_in_agent;
use crate::diagnostics::format_error;
use crate::diagnostics::Diagnostic as Diag;
use crate::diagnostics::Result;
use crate::sources::parser::{parse_source, ParseSourceOptions};
use crate::sources::search::{
    fetch_search_matches, get_search_api_base, search_ranked_with, SearchSkill,
};
use crate::types::SourceKind;
use crate::ui::color::{color_enabled, BOLD, CYAN, DIM, RESET, TEXT};
use crate::ui::prompts::{prompt_input_pending, prompt_read_key, Key};
use crate::utils::args::{parse_cli_args, value_last, ParseCliArgsOptions};
use crate::utils::url::encode_uri_component;
use std::io::IsTerminal;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FindOptions {
    pub owner: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ParseFindOptionsResult {
    pub query: String,
    pub options: FindOptions,
    pub errors: Vec<Diag>,
}
pub fn parse_find_options(args: &[String]) -> Result<ParseFindOptionsResult> {
    let specs = crate::commands::specs::find_specs();
    let parsed = parse_cli_args(args, &specs, &ParseCliArgsOptions::default());
    let mut errors = parsed.errors;
    let mut owner: Option<String> = None;
    if let Some(owner_value) = value_last(&parsed.values, "owner") {
        match crate::sources::search::normalize_search_owner(&owner_value) {
            Some(o) => owner = Some(o),
            None => errors.push(Diag::new(
                "SKILLS_INVALID_OPTION_VALUE",
                "--owner must be a valid GitHub owner",
            )),
        }
    }
    Ok(ParseFindOptionsResult {
        query: parsed.positionals.join(" "),
        options: FindOptions { owner },
        errors,
    })
}

// upstream `normalizeSearchOwner` (sources/search is a later batch's stub):
// trim, lowercase, ^[a-z0-9](?:[a-z0-9-]{0,38})$ case-insensitive.
pub fn search_skills_api(query: &str, owner: Option<&str>) -> Result<Vec<SearchSkill>> {
    fetch_search_matches(query, owner)
}
pub fn search_skills(query: &str, owner: Option<&str>) -> Result<Vec<SearchSkill>> {
    Ok(search_ranked_with(query, |term| search_skills_api(term, owner))?.skills)
}

fn dim(value: &str) -> String {
    if color_enabled() {
        format!("{DIM}{value}{RESET}")
    } else {
        value.to_string()
    }
}
fn text(value: &str) -> String {
    if color_enabled() {
        format!("{TEXT}{value}{RESET}")
    } else {
        value.to_string()
    }
}
fn cyan(value: &str) -> String {
    if color_enabled() {
        format!("{CYAN}{value}{RESET}")
    } else {
        value.to_string()
    }
}

/// The argument for `skills add` that installs this search result.
fn format_install_arg(skill: &SearchSkill) -> String {
    let pkg = if skill.source.is_empty() {
        skill.slug.as_str()
    } else {
        skill.source.as_str()
    };
    // A malformed search result should not prevent rendering the remaining rows.
    match parse_source(pkg, &ParseSourceOptions::default()) {
        Ok(source) if source.kind == SourceKind::WellKnown => {
            let base = source.url.split('#').next().unwrap_or_default();
            format!("{base}#@{}", encode_uri_component(&skill.name))
        }
        _ => format!("{pkg}@{}", skill.name),
    }
}

fn format_installs(count: u64) -> String {
    if count == 0 {
        return String::new();
    }
    if count >= 1_000_000 {
        return format_scaled_installs(count, 100_000, "M");
    }
    if count >= 1_000 {
        return format_scaled_installs(count, 100, "K");
    }
    format!("{count} install{}", if count == 1 { "" } else { "s" })
}

fn format_scaled_installs(count: u64, divisor: u64, suffix: &str) -> String {
    let tenths = (count + divisor / 2) / divisor;
    let whole = tenths / 10;
    let fraction = tenths % 10;
    if fraction == 0 {
        format!("{whole}{suffix} installs")
    } else {
        format!("{whole}.{fraction}{suffix} installs")
    }
}

fn parse_owner_repo_from_package(pkg: &str) -> Option<(String, String)> {
    let repo_path = match pkg.rfind('@') {
        Some(idx) if idx > 0 => &pkg[..idx],
        _ => pkg,
    };
    let (owner, repo) = repo_path.split_once('/')?;
    if owner.is_empty() || repo.is_empty() || owner.contains('/') || repo.contains('/') {
        return None;
    }
    Some((owner.to_string(), repo.to_string()))
}

/// Interactive search prompt (upstream `runSearchPrompt`): type to search,
/// arrows/Ctrl+P/Ctrl+N navigate, Enter selects, Esc/Ctrl+C cancels.
/// Searches run synchronously per query change (no debounce timer seam).
fn run_search_prompt(owner: Option<&str>) -> Option<SearchSkill> {
    let _raw_guard = crate::ui::prompts::RawModeGuard::new();
    crate::ui::prompts::discard_pending_terminal_events();
    let mut query: Vec<char> = Vec::new();
    let mut results: Vec<SearchSkill> = Vec::new();
    let mut selected_index: usize = 0;
    let mut loading = false;
    let mut failure: Option<String> = None;
    // Searches block, so keys typed during one are read after it finishes. An
    // Enter among them was pressed before the current results were visible.
    let mut typed_ahead = false;

    let render = |query: &[char],
                  results: &[SearchSkill],
                  selected_index: usize,
                  loading: bool,
                  failure: Option<&str>| {
        let query_str: String = query.iter().collect();
        let mut lines: Vec<String> = vec![
            format!(
                "{}Search skills:{} {}{}_ {}",
                TEXT, RESET, query_str, BOLD, RESET
            ),
            String::new(),
        ];
        if query.len() < 2 {
            lines.push(dim("Start typing to search (min 2 chars)"));
        } else if let Some(failure) = failure {
            lines.extend(failure.lines().map(str::to_string));
        } else if results.is_empty() {
            lines.push(dim(if loading {
                "Searching…"
            } else {
                "No skills found"
            }));
        } else {
            let max_rows = 8usize;
            let start = selected_index.saturating_sub(max_rows - 1);
            let visible = &results[start..results.len().min(start + max_rows)];
            let column = |value: fn(&SearchSkill) -> &str| {
                let widest = visible.iter().map(|s| value(s).chars().count()).max();
                widest.unwrap_or(0).min(32)
            };
            let pad =
                |value: &str, width: usize| " ".repeat(width.saturating_sub(value.chars().count()));
            let name_width = column(|s| &s.name);
            let source_width = column(|s| &s.source);
            for (offset, skill) in visible.iter().enumerate() {
                let is_selected = start + offset == selected_index;
                let arrow = if is_selected {
                    cyan("❯")
                } else {
                    " ".to_string()
                };
                let name = if is_selected {
                    format!("{BOLD}{}{RESET}", skill.name)
                } else {
                    format!("{TEXT}{}{RESET}", skill.name)
                };
                let name = format!("{name}{}", pad(&skill.name, name_width));
                let source = if source_width == 0 {
                    String::new()
                } else {
                    format!(
                        "  {}{}",
                        dim(&skill.source),
                        pad(&skill.source, source_width)
                    )
                };
                let installs = format_installs(skill.installs);
                let badge = if installs.is_empty() {
                    String::new()
                } else {
                    format!("  {}", cyan(&installs))
                };
                let loading_indicator = if loading && offset == 0 {
                    format!(" {}", dim("…"))
                } else {
                    String::new()
                };
                lines.push(format!(
                    "  {arrow} {name}{source}{badge}{loading_indicator}"
                ));
            }
            let hidden_after = results.len() - (start + visible.len());
            let mut hidden: Vec<String> = Vec::new();
            if start > 0 {
                hidden.push(format!("↑ {start} more"));
            }
            if hidden_after > 0 {
                hidden.push(format!("↓ {hidden_after} more"));
            }
            if !hidden.is_empty() {
                lines.push(format!("    {}", dim(&hidden.join("  "))));
            }
        }
        lines.push(String::new());
        lines.push(dim("↑↓ navigate · enter select · esc cancel"));
        crate::ui::prompts::print_frame_tty(&lines);
    };

    let trigger = |query: &[char],
                   results: &mut Vec<SearchSkill>,
                   selected: &mut usize,
                   loading: &mut bool,
                   failure: &mut Option<String>| {
        *failure = None;
        if query.len() < 2 {
            results.clear();
            *selected = 0;
            *loading = false;
        } else {
            *loading = true;
            render(query, results, *selected, *loading, None);
            let q: String = query.iter().collect();
            *results = search_skills(&q, owner).unwrap_or_else(|error| {
                *failure = Some(format_error(&error));
                Vec::new()
            });
            *selected = 0;
            *loading = false;
        }
        render(query, results, *selected, *loading, failure.as_deref());
    };

    render(&query, &results, selected_index, loading, None);
    loop {
        typed_ahead = typed_ahead && prompt_input_pending();
        match prompt_read_key() {
            Key::Escape | Key::CtrlC | Key::Eof => return None,
            Key::Enter if typed_ahead => {}
            Key::Enter => return results.get(selected_index).cloned(),
            Key::Up => {
                selected_index = selected_index.saturating_sub(1);
                render(
                    &query,
                    &results,
                    selected_index,
                    loading,
                    failure.as_deref(),
                );
            }
            Key::Down | Key::CtrlN => {
                let max = results.len().saturating_sub(1);
                selected_index = (selected_index + 1).min(max);
                render(
                    &query,
                    &results,
                    selected_index,
                    loading,
                    failure.as_deref(),
                );
            }
            Key::Backspace => {
                if query.pop().is_some() {
                    trigger(
                        &query,
                        &mut results,
                        &mut selected_index,
                        &mut loading,
                        &mut failure,
                    );
                    typed_ahead = true;
                }
            }
            Key::Space => {
                query.push(' ');
                trigger(
                    &query,
                    &mut results,
                    &mut selected_index,
                    &mut loading,
                    &mut failure,
                );
                typed_ahead = true;
            }
            Key::Char(c) if !c.is_control() && c != '\u{2028}' && c != '\u{2029}' => {
                query.push(c);
                trigger(
                    &query,
                    &mut results,
                    &mut selected_index,
                    &mut loading,
                    &mut failure,
                );
                typed_ahead = true;
            }
            _ => {}
        }
    }
}

pub fn run_find(args: &[String]) -> Result<i32> {
    let parsed = parse_find_options(args)?;
    if !parsed.errors.is_empty() {
        for error in &parsed.errors {
            eprintln!("{}", format_error(error));
        }
        eprintln!("Usage: skills find <query> [--owner <owner>]");
        return Ok(1);
    }

    let query = &parsed.query;
    let owner = parsed.options.owner.as_deref();
    if !query.is_empty() {
        let ranked = match search_ranked_with(query, |term| search_skills_api(term, owner)) {
            Ok(ranked) => ranked,
            Err(error) => {
                eprintln!("{}", format_error(&error));
                return Ok(1);
            }
        };
        let results = &ranked.skills;
        if results.is_empty() {
            let owner_suffix = owner
                .map(|owner| format!(" from owner \"{owner}\""))
                .unwrap_or_default();
            println!(
                "{}",
                dim(&format!("No skills found for \"{query}\"{owner_suffix}"))
            );
            return Ok(0);
        }

        let base = get_search_api_base();
        println!("{} skills add <source>\n", dim("Install with"));
        for (index, skill) in results.iter().enumerate() {
            if index == ranked.exact_count {
                let heading = if ranked.exact_count == 0 {
                    format!("No skills matched every term in \"{query}\". Partial matches:")
                } else {
                    format!("Partial matches (some terms of \"{query}\"):")
                };
                println!("{}\n", dim(&heading));
            }
            let installs = format_installs(skill.installs);
            let badge = if installs.is_empty() {
                String::new()
            } else {
                format!(" {}", cyan(&installs))
            };
            println!(
                "{}{}\n{}\n",
                text(&format_install_arg(skill)),
                badge,
                dim(&format!("└ {}/{}", base, skill.slug))
            );
        }
        return Ok(0);
    }

    if !std::io::stdin().is_terminal() || is_running_in_agent() {
        println!(
            "{}\n{}\n{}\n\n{}",
            dim("Tip: if running in a coding agent, follow these steps:"),
            dim("  1) skills find [query] [--owner <owner>]"),
            dim("  2) skills add <owner/repo@skill>"),
            dim("Usage: skills find <query> [--owner <owner>]")
        );
        return Ok(0);
    }

    let selected = run_search_prompt(owner);
    let Some(selected) = selected else {
        println!("{}\n", dim("Search cancelled"));
        return Ok(0);
    };

    let pkg = if selected.source.is_empty() {
        selected.slug.clone()
    } else {
        selected.source.clone()
    };
    println!(
        "\n{}Installing {}{}{} from {}…{}\n",
        TEXT,
        BOLD,
        selected.name,
        RESET,
        dim(&pkg),
        RESET
    );

    // Pass the resolved config through so the interactive install honors
    // configured agent limits (#3108).
    let config = load_find_config();
    let (source, mut add_options) = {
        let parsed_add = crate::commands::add::add::parse_add_options(&[
            pkg.clone(),
            "--skill".to_string(),
            selected.name.clone(),
        ]);
        (parsed_add.source, parsed_add.options)
    };
    if config.is_some() {
        add_options.config = config;
    }
    // The find install is implicit-yes for prompts but must not bypass the
    // critical-audit block (upstream promptForFindSkills explicitYes: false).
    add_options.explicit_yes = Some(false);
    let code = crate::commands::add::add::run_add(&source, &add_options)?;

    let base = get_search_api_base();
    let is_public = parse_owner_repo_from_package(&pkg)
        .map(|(owner, repo)| {
            crate::sources::parser::is_repo_private(&owner, &repo, false)
                .ok()
                .flatten()
                == Some(false)
        })
        .unwrap_or(false);
    if is_public {
        println!(
            "\n{}\n",
            dim(&format!("View the skill at {base}/{}", selected.slug))
        );
    } else {
        println!("\n{}\n", dim(&format!("Discover more skills at {base}")));
    }
    Ok(code)
}

fn load_find_config() -> Option<crate::types::SkillsConfig> {
    let cwd = std::env::current_dir().ok()?;
    let loaded = crate::diagnostics::with_warnings(|| {
        crate::config::loader::load_config_layers(
            &crate::config::loader::InternalLoadConfigOptions {
                cwd: Some(cwd),
                ..Default::default()
            },
        )
    });
    loaded.ok().map(|l| l.config)
}
