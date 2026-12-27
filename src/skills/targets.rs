//! Agent/scope/mode selection and prompts (shared install targets).
//!
//! Interactive prompts read raw keystrokes from stdin bytes (the test
//! harness drives them with piped keystrokes: search text + space toggle +
//! backspaces for multiselects, Enter/Ctrl+N for selects, `y` for confirms,
//! Ctrl+C/EOF cancels). A real TTY would need raw mode; the byte protocol is
//! the same either way, so no termios handling is needed for the port.

use crate::agents::definitions::{
    agent_display_name, detect_installed_agents, get_agent, get_agent_ids, get_subagent_agents,
    get_universal_agents, get_visible_universal_agents, is_universal_agent,
    reads_canonical_globally, supports_global_install,
};
use crate::agents::detect::detect_agent;
use crate::agents::installer::get_agent_base_dir;
use crate::diagnostics::{format_error, Diagnostic, Result};
use crate::lock::global::{get_last_selected_agents, save_selected_agents};
use crate::skills::discovery::get_skill_display_name;
use crate::skills::sanitize::strip_terminal_escapes;
use crate::types::{AgentType, InstallMode, Skill, SkillsConfig};
use crate::ui::color::PC;
use crate::ui::format::format_list;
use crate::ui::prompts::{prompt_pushback, prompt_read_byte, prompt_read_key, Key};
use std::cell::Cell;
use std::collections::HashSet;
use std::io::{IsTerminal, Write};
use std::path::Path;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct InstallTarget {
    pub agent: AgentType,
    pub subagent: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct TargetAgentSelection {
    pub agents: Vec<AgentType>,
    pub scope: Option<bool>,
    pub explicit: bool,
    pub automatic: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AgentChoice {
    pub value: AgentType,
    pub label: String,
    pub hint: Option<String>,
}

// ---------------------------------------------------------------------------
// Output routing (clack `p.log.*` stand-ins): informational lines go to
// stdout, errors/warnings to stdout normally and stderr when quiet.
// In --json mode stdout is reserved for the JSON array, so everything
// human-facing is redirected to stderr (mirrors the upstream stdout swap).
// ---------------------------------------------------------------------------

// Process-global (not thread-local): JSON runs span worker threads, and
// the upstream stdout→stderr swap is process-wide too.
static JSON_MODE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

pub(crate) fn set_json_mode(on: bool) {
    JSON_MODE.store(on, std::sync::atomic::Ordering::SeqCst);
}

pub(crate) fn is_json_mode() -> bool {
    JSON_MODE.load(std::sync::atomic::Ordering::SeqCst)
}

fn is_quiet() -> bool {
    crate::ui::prompts::is_quiet()
}

/// Informational output (suppressed when quiet; stderr in json mode).
pub(crate) fn out_line(message: &str) {
    if is_quiet() {
        return;
    }
    if is_json_mode() {
        eprintln!("{message}");
    } else {
        println!("{message}");
    }
}

/// Error/warning output: stdout normally, stderr when quiet or json mode.
pub(crate) fn err_line(message: &str) {
    if is_quiet() || is_json_mode() {
        eprintln!("{message}");
    } else {
        println!("{message}");
    }
}

// ---------------------------------------------------------------------------
// Clack pipe-mode rendering (`@clack/prompts` log/intro/outro/note/spinner
// with the guide on). In a pipe the spinner writes only its guide bar on
// start and `◇  <msg>` on stop (cursor hide/show escapes omitted: the
// harness strips ANSI). JSON mode keeps the old plain lines on stderr and
// quiet mode follows the upstream wrappers: info/message/step/intro/outro/note
// suppressed, warn/error/detail/cancel/error-outro to stderr.
// ---------------------------------------------------------------------------

fn visible_width(s: &str) -> usize {
    crate::ui::search_multiselect::approx_string_width(&strip_terminal_escapes(s))
}

fn note_columns() -> usize {
    if std::io::stdout().is_terminal() {
        std::env::var("COLUMNS")
            .ok()
            .and_then(|v| v.trim().parse::<usize>().ok())
            .filter(|&c| c > 0)
            .unwrap_or(80)
    } else {
        80
    }
}

fn wrap_word_into(rows: &mut Vec<String>, word: &str, columns: usize) {
    // Tokenize into escape sequences (zero width) and single chars.
    let mut tokens: Vec<(String, usize)> = Vec::new();
    let bytes = word.as_bytes();
    let mut i = 0;
    while i < word.len() {
        if bytes[i] == 0x1b {
            let start = i;
            i += 1;
            if i < word.len() && bytes[i] == b'[' {
                i += 1;
                while i < word.len() && !(0x40..=0x7e).contains(&bytes[i]) {
                    i += 1;
                }
                if i < word.len() {
                    i += 1;
                }
            } else if i < word.len() && bytes[i] == b']' {
                i += 1;
                while i < word.len() && bytes[i] != 0x07 && bytes[i] != 0x1b {
                    i += 1;
                }
                if i < word.len() && bytes[i] == 0x07 {
                    i += 1;
                } else if i + 1 < word.len() && bytes[i] == 0x1b && bytes[i + 1] == b'\\' {
                    i += 2;
                }
            } else if i < word.len() {
                let ch_len = word[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                i += ch_len;
                if start + 1 < word.len() && bytes.get(start + 1) == Some(&b'(') && i < word.len() {
                    let ch_len = word[i..].chars().next().map(|c| c.len_utf8()).unwrap_or(1);
                    i += ch_len;
                }
            }
            tokens.push((word[start..i].to_string(), 0));
        } else {
            let Some(ch) = word[i..].chars().next() else {
                break;
            };
            tokens.push((ch.to_string(), visible_width(&ch.to_string())));
            i += ch.len_utf8();
        }
    }
    let mut visible = rows.last().map(|r| visible_width(r)).unwrap_or(0);
    let mut iter = tokens.into_iter().peekable();
    while let Some((tok, width)) = iter.next() {
        if width == 0 {
            if let Some(last) = rows.last_mut() {
                last.push_str(&tok);
            }
            continue;
        }
        if visible + width <= columns {
            if let Some(last) = rows.last_mut() {
                last.push_str(&tok);
            }
        } else {
            rows.push(tok);
            visible = 0;
        }
        visible += width;
        if visible == columns && iter.peek().is_some() {
            rows.push(String::new());
            visible = 0;
        }
    }
    if visible == 0 && rows.len() > 1 && rows.last().is_some_and(|r| !r.is_empty()) {
        if let Some(popped) = rows.pop() {
            if let Some(last) = rows.last_mut() {
                last.push_str(&popped);
            }
        }
    }
}

/// One logical line through clack's `wrapAnsi` with `{hard: true, trim: false}`.
fn wrap_ansi_line(line: &str, columns: usize) -> Vec<String> {
    let columns = columns.max(1);
    let mut rows: Vec<String> = vec![String::new()];
    let mut row_len: usize = 0;
    for (index, word) in line.split(' ').enumerate() {
        if index > 0 {
            if row_len >= columns {
                rows.push(String::new());
                row_len = 0;
            }
            if let Some(last) = rows.last_mut() {
                last.push(' ');
            }
            row_len += 1;
        }
        let word_len = visible_width(word);
        if word_len > columns {
            let remaining = columns as i64 - row_len as i64;
            let breaks_starting = 1 + (word_len as i64 - remaining - 1).div_euclid(columns as i64);
            let breaks_formula = ((word_len - 1) / columns) as i64;
            if breaks_formula < breaks_starting {
                rows.push(String::new());
            }
            wrap_word_into(&mut rows, word, columns);
            row_len = rows.last().map(|r| visible_width(r)).unwrap_or(0);
            continue;
        }
        if row_len + word_len > columns && row_len > 0 && word_len > 0 {
            rows.push(String::new());
            row_len = 0;
        }
        if let Some(last) = rows.last_mut() {
            last.push_str(word);
        }
        row_len += word_len;
    }
    rows
}

/// Clack `note` box: width = max wrapped-line/title width + 2.
pub(crate) fn format_note(message: &str, title: &str) -> String {
    let wrap_width = note_columns().saturating_sub(6).max(1);
    let mut g: Vec<String> = vec![String::new()];
    for line in message.split('\n') {
        g.extend(wrap_ansi_line(line, wrap_width));
    }
    g.push(String::new());
    let title_w = visible_width(title);
    let t = g
        .iter()
        .map(|l| visible_width(l))
        .max()
        .unwrap_or(0)
        .max(title_w)
        + 2;
    let mut out = String::from("│");
    out.push_str(&format!(
        "\n◇  {} {}╮",
        title,
        "─".repeat((t as i64 - title_w as i64 - 1).max(1) as usize)
    ));
    for line in &g {
        out.push_str(&format!(
            "\n│  {}{}│",
            line,
            " ".repeat(t - visible_width(line))
        ));
    }
    out.push_str(&format!("\n├{}╯", "─".repeat(t + 2)));
    out
}

pub fn format_project_exclusive_prompt_message(agent: AgentType, skills: &[Skill]) -> String {
    let names: Vec<String> = skills
        .iter()
        .map(|s| PC.cyan(&get_skill_display_name(s)))
        .collect();
    let formatted = format_list(&names, 3);
    let subject = if strip_terminal_escapes(&formatted).chars().count() <= 80 {
        formatted
    } else {
        format!("{} selected skills", skills.len())
    };
    let display = agent_display_name(agent);
    if agent == AgentType::Eve {
        format!("Detected an eve project. Install {subject} for your eve agent to use?")
    } else {
        format!("Detected a {display} project. Install {subject} for {display}?")
    }
}

fn log_block(message: &str, symbol: &str) -> String {
    let mut lines: Vec<String> = vec!["│".to_string()];
    for (i, line) in message.split('\n').enumerate() {
        if i == 0 {
            if line.is_empty() {
                lines.push(symbol.to_string());
            } else {
                lines.push(format!("{symbol}  {line}"));
            }
        } else if line.is_empty() {
            lines.push("│".to_string());
        } else {
            lines.push(format!("│  {line}"));
        }
    }
    lines.join("\n")
}

fn emit_err_block(block: &str) {
    if is_quiet() || is_json_mode() {
        eprintln!("{block}");
    } else {
        println!("{block}");
    }
}

/// Clack `p.log.info` (●).
pub(crate) fn log_info(message: &str) {
    if is_json_mode() {
        out_line(message);
        return;
    }
    if is_quiet() {
        return;
    }
    println!("{}", log_block(message, "●"));
}

/// Clack `p.log.message` (guide symbol on every line).
pub(crate) fn log_message(message: &str) {
    if is_json_mode() {
        out_line(message);
        return;
    }
    if is_quiet() {
        return;
    }
    println!("{}", log_block(message, "│"));
}

/// Clack `p.log.step` (◇).
pub(crate) fn log_step(message: &str) {
    if is_json_mode() {
        out_line(message);
        return;
    }
    if is_quiet() {
        return;
    }
    println!("{}", log_block(message, "◇"));
}

/// Clack `p.log.warn` (▲): stderr when quiet, stdout otherwise.
pub(crate) fn log_warn(message: &str) {
    if is_json_mode() {
        err_line(message);
        return;
    }
    emit_err_block(&log_block(message, "▲"));
}

/// Clack `p.log.error` (■): stderr when quiet, stdout otherwise.
pub(crate) fn log_error(message: &str) {
    if is_json_mode() {
        err_line(message);
        return;
    }
    emit_err_block(&log_block(message, "■"));
}

/// Clack `diagnosticDetail` (log.message routed to stderr when quiet).
pub fn diagnostic_detail(message: &str) {
    if is_json_mode() {
        err_line(message);
        return;
    }
    emit_err_block(&log_block(message, "│"));
}

/// Clack `p.intro`: `┌  <title>`.
pub(crate) fn clack_intro(title: &str) {
    if is_json_mode() {
        out_line(title);
        return;
    }
    if is_quiet() {
        return;
    }
    println!("┌  {title}");
}

/// Clack `p.outro`: guide bar, `└  <message>`, blank line.
pub(crate) fn clack_outro(message: &str) {
    if is_json_mode() {
        out_line(message);
        return;
    }
    if is_quiet() {
        return;
    }
    println!("│\n└  {}\n", crate::ui::prompts::indent_outro(message));
}

/// upstream `errorOutro`: plain on stderr when quiet, outro box otherwise.
pub fn error_outro(message: &str) {
    if is_quiet() || is_json_mode() {
        eprintln!("{message}");
    } else {
        println!("│\n└  {}\n", crate::ui::prompts::indent_outro(message));
    }
}

/// Clack `p.cancel`: `└  <message>` plus a blank line.
pub(crate) fn clack_cancel(message: &str) {
    if is_quiet() || is_json_mode() {
        eprintln!("{message}");
    } else {
        println!("└  {message}\n");
    }
}

/// Clack `confirmationNote`: box unless quiet without `required`.
pub(crate) fn print_clack_note(message: &str, title: &str, required: bool) {
    if is_quiet() && !required {
        return;
    }
    if is_json_mode() {
        eprintln!("{title}\n{message}");
        return;
    }
    println!("{}", format_note(message, title));
}

/// upstream `securityNote` routing with the pre-existing plain quiet/json text.
pub(crate) fn print_security_note(message: &str, title: &str) {
    if is_quiet() || is_json_mode() {
        eprintln!("{title}\n{message}");
        return;
    }
    println!("{}", format_note(message, title));
}

thread_local! {
    static SPINNER_ACTIVE: Cell<bool> = const { Cell::new(false) };
}

thread_local! {
    static ANIM_SPINNER: std::cell::RefCell<Option<crate::ui::prompts::AnimSpinner>> =
        const { std::cell::RefCell::new(None) };
}

/// Clack spinner start: writes the guide bar once per activation.
/// On a TTY this runs the animated frame loop instead.
pub(crate) fn spinner_start(message: &str) {
    if is_quiet() || is_json_mode() {
        SPINNER_ACTIVE.with(|a| a.set(true));
        return;
    }
    if let Some(anim) = crate::ui::prompts::AnimSpinner::start(message) {
        ANIM_SPINNER.with(|a| *a.borrow_mut() = Some(anim));
        SPINNER_ACTIVE.with(|a| a.set(true));
        return;
    }
    let active = SPINNER_ACTIVE.with(|a| {
        let was = a.get();
        a.set(true);
        was
    });
    if !active {
        println!("│");
    }
}

/// Clack spinner stop: `◇  <message>`.
pub(crate) fn spinner_stop(message: &str) {
    SPINNER_ACTIVE.with(|a| a.set(false));
    if is_quiet() {
        ANIM_SPINNER.with(|a| *a.borrow_mut() = None);
        return;
    }
    if is_json_mode() {
        ANIM_SPINNER.with(|a| *a.borrow_mut() = None);
        eprintln!("{message}");
        return;
    }
    let anim = ANIM_SPINNER.with(|a| a.borrow_mut().take());
    match anim {
        Some(anim) => anim.stop(message),
        None => println!("◇  {message}"),
    }
}

/// Clack spinner clear: deactivate without output.
pub(crate) fn spinner_clear() {
    SPINNER_ACTIVE.with(|a| a.set(false));
    let anim = ANIM_SPINNER.with(|a| a.borrow_mut().take());
    if let Some(anim) = anim {
        anim.clear();
    }
}

/// Print a diagnostic the way clack's log.error + the nostics formatter do,
/// re-attaching the fix lines `format_error` cannot derive for
/// SKILLS_INVALID_AGENTS (closest-agent suggestion + valid list).
pub(crate) fn print_diagnostic(error: &Diagnostic) {
    let mut text = format_error(error);
    if error.code == "SKILLS_INVALID_AGENTS" {
        if let Some(invalid) = error.message.strip_prefix("Invalid agents: ") {
            let valid: Vec<String> = get_agent_ids()
                .iter()
                .map(|a| a.as_str().to_string())
                .collect();
            let mut closest: Vec<String> = Vec::new();
            for name in invalid.split(", ") {
                for cand in closest_agents(name, &valid) {
                    if !closest.contains(&cand) {
                        closest.push(cand);
                    }
                }
            }
            let hint = if closest.is_empty() {
                String::new()
            } else {
                format!("Did you mean {}?\n", closest.join(", "))
            };
            text.push_str(&format!(
                "\n╰▶ fix: {hint}Valid agents: {}",
                valid.join(", ")
            ));
        }
    }
    if error.code == "SKILLS_NO_MATCHING_SKILLS" {
        if let Some(pos) = text.find("\nAvailable skills:") {
            text.insert_str(pos + 1, "╰▶ fix: ");
        }
    }
    log_error(&text);
}

fn edit_distance(a: &str, b: &str) -> usize {
    let a: Vec<char> = a.chars().collect();
    let b: Vec<char> = b.chars().collect();
    let mut prev: Vec<usize> = (0..=b.len()).collect();
    for i in 1..=a.len() {
        let mut row = vec![i];
        for j in 1..=b.len() {
            let cost = if a[i - 1] == b[j - 1] { 0 } else { 1 };
            row.push((prev[j] + 1).min(row[j - 1] + 1).min(prev[j - 1] + cost));
        }
        prev = row;
    }
    prev[b.len()]
}

/// Closest agent ids for an unknown name (diagnostics `closestAgents`).
pub(crate) fn closest_agents(name: &str, valid: &[String]) -> Vec<String> {
    let key = |id: &str| -> String {
        id.to_lowercase()
            .chars()
            .filter(|c| c.is_ascii_alphanumeric())
            .collect()
    };
    let wanted = key(name);
    if wanted.len() <= 2 {
        return Vec::new();
    }
    let mut matches: Vec<String> = valid
        .iter()
        .filter(|id| {
            let known = key(id);
            known.contains(&wanted) || (known.len() > 2 && wanted.contains(&known))
        })
        .cloned()
        .collect();
    if matches.is_empty() && wanted.len() > 3 {
        matches = valid
            .iter()
            .filter(|id| edit_distance(&key(id), &wanted) <= 2)
            .cloned()
            .collect();
    }
    if matches.len() <= 3 {
        matches
    } else {
        Vec::new()
    }
}

// ---------------------------------------------------------------------------
// Config `agents` parsing (api/config isAgentAllowed, no api module here)
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Default)]
pub struct AgentsConfigParsed {
    pub include: Option<Vec<String>>,
    pub exclude: Vec<String>,
    pub default: Vec<String>,
}

fn config_string_list(config: &SkillsConfig, key: &str) -> Option<Vec<String>> {
    let agents = config.extra.get("agents")?.as_object()?;
    let value = agents.get(key)?;
    value.as_array().map(|items| {
        items
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect()
    })
}

pub(crate) fn parse_agents_config(config: Option<&SkillsConfig>) -> AgentsConfigParsed {
    let Some(config) = config else {
        return AgentsConfigParsed::default();
    };
    AgentsConfigParsed {
        include: config_string_list(config, "include"),
        exclude: config_string_list(config, "exclude").unwrap_or_default(),
        default: config_string_list(config, "default").unwrap_or_default(),
    }
}

pub(crate) fn is_agent_allowed_id(agent: &str, config: &AgentsConfigParsed) -> bool {
    if let Some(include) = &config.include {
        if !include.iter().any(|a| a == agent) {
            return false;
        }
    }
    !config.exclude.iter().any(|a| a == agent)
}

// ---------------------------------------------------------------------------
// Stdin keystroke reader (shared buffer across sequential prompts)
// ---------------------------------------------------------------------------

// Prompt item for the searchable multiselect (values are opaque strings).
#[derive(Debug, Clone, PartialEq, Default)]
pub struct PromptItem {
    pub value: String,
    pub label: String,
    pub hint: Option<String>,
    pub detail: Option<String>,
    pub group: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct PromptLockedSection {
    pub title: String,
    pub items: Vec<PromptItem>,
    pub hidden_count: usize,
}

fn filter_items<'a>(items: &'a [PromptItem], query: &str) -> Vec<&'a PromptItem> {
    if query.is_empty() {
        return items.iter().collect();
    }
    let lower = query.to_lowercase();
    items
        .iter()
        .filter(|item| {
            item.label.to_lowercase().contains(&lower) || item.value.to_lowercase().contains(&lower)
        })
        .collect()
}

/// Searchable multiselect: typing filters, space toggles the cursor item,
/// arrows/Ctrl+N/Ctrl+P move, Ctrl+A toggles all filtered, Enter submits,
/// Ctrl+C/Escape/EOF cancels (exits via exit_installation_cancelled).
/// Returns locked values followed by selected values (upstream ordering).
pub(crate) fn prompt_multiselect(
    message: &str,
    items: &[PromptItem],
    initial_selected: &[String],
    locked: Option<&PromptLockedSection>,
    required: bool,
) -> Vec<String> {
    multiselect_prompt(message, items, initial_selected, locked, required)
}

pub(crate) fn confirm_prompt_public(message: &str, initial: bool) -> bool {
    confirm_prompt(message, initial)
}

fn multiselect_prompt(
    message: &str,
    items: &[PromptItem],
    initial_selected: &[String],
    locked: Option<&PromptLockedSection>,
    required: bool,
) -> Vec<String> {
    let _raw_guard = crate::ui::prompts::RawModeGuard::new();
    crate::ui::prompts::discard_pending_terminal_events();
    let locked_values: Vec<String> = locked
        .map(|l| l.items.iter().map(|i| i.value.clone()).collect())
        .unwrap_or_default();
    let mut selected: Vec<String> = Vec::new();
    for value in initial_selected {
        if items.iter().any(|i| &i.value == value) && !selected.contains(value) {
            selected.push(value.clone());
        }
    }
    let mut query = String::new();
    let mut cursor: usize = 0;

    let tty_window_start = std::cell::Cell::new(0usize);
    let render = |selected: &[String], query: &str, cursor: usize| {
        let tty = crate::ui::prompts::stdout_is_tty();
        let mut lines: Vec<String> = Vec::new();
        if tty {
            lines.push(format!(
                "{}  {}",
                crate::ui::color::PC.cyan("◆"),
                crate::ui::color::PC.bold(message)
            ));
        } else {
            lines.push(format!("◇  {message}"));
        }
        if let Some(locked) = locked {
            if !locked.items.is_empty() {
                lines.push("│".to_string());
                lines.push(format!(
                    "│  ── {} ── always included ──────────────",
                    locked.title
                ));
                for item in &locked.items {
                    lines.push(format!("│    ● {}", item.label));
                }
                if locked.hidden_count > 0 {
                    lines.push(format!("│    …and {} more", locked.hidden_count));
                }
                lines.push("│".to_string());
                lines.push("│  ── Additional agents ─────────────────────────────".to_string());
            }
        }
        if !query.is_empty() || true {
            if tty {
                lines.push(format!(
                    "│  Search: {query}{}",
                    crate::ui::color::PC.inverse(" ")
                ));
            } else {
                lines.push(format!("│  Search: {query}"));
            }
            lines.push("│  ↑↓ move, space select, ctrl+a select all, enter confirm".to_string());
            lines.push("│".to_string());
        }
        let filtered = filter_items(items, query);
        if filtered.is_empty() {
            let locked_matches: Vec<&PromptItem> = locked
                .map(|l| filter_items(&l.items, query))
                .unwrap_or_default();
            if !query.is_empty() && !locked_matches.is_empty() {
                let labels: Vec<&str> = locked_matches.iter().map(|i| i.label.as_str()).collect();
                lines.push(format!("│  Already included: {}", labels.join(", ")));
            } else {
                lines.push("│  No matches found".to_string());
            }
        } else if tty && !filtered.iter().any(|i| i.group.is_some()) {
            // Clack TTY viewport: 7 rows with scroll indicators.
            const WINDOW: usize = 7;
            let total = filtered.len();
            let mut start = tty_window_start.get().min(total.saturating_sub(WINDOW));
            if cursor < start {
                start = cursor;
            } else if cursor >= start + WINDOW {
                start = cursor + 1 - WINDOW;
            }
            tty_window_start.set(start);
            if start > 0 {
                lines.push(format!("│  ↑ {start} more"));
            }
            let end = (start + WINDOW).min(total);
            for (index, item) in filtered.iter().enumerate().take(end).skip(start) {
                let is_cursor = index == cursor;
                let pointer = if is_cursor {
                    crate::ui::color::PC.cyan("❯")
                } else {
                    " ".to_string()
                };
                let marker = if selected.contains(&item.value) {
                    crate::ui::color::PC.green("●")
                } else {
                    crate::ui::color::PC.dim("○")
                };
                let label: std::borrow::Cow<str> = if is_cursor {
                    crate::ui::color::PC.underline(&item.label).into()
                } else {
                    item.label.as_str().into()
                };
                let mut line = format!("│ {pointer} {marker} {label}");
                if let Some(hint) = &item.hint {
                    line.push_str(&crate::ui::color::PC.dim(&format!(" ({hint})")));
                }
                lines.push(line);
            }
            if end < total {
                lines.push(format!("│  ↓ {} more", total - end));
            }
            lines.push("│".to_string());
        } else {
            // Group headings when any item carries a group.
            let mut last_group: Option<&str> = None;
            let has_groups = filtered.iter().any(|i| i.group.is_some());
            for (index, item) in filtered.iter().enumerate() {
                if has_groups {
                    let group = item.group.as_deref().unwrap_or("Other");
                    if last_group != Some(group) {
                        lines.push(format!("│  {group}"));
                        last_group = Some(group);
                    }
                }
                let marker = if selected.contains(&item.value) {
                    "●"
                } else {
                    "○"
                };
                let pointer = if index == cursor { "❯" } else { " " };
                let mut line = format!("│ {pointer} {marker} {}", item.label);
                if let Some(hint) = &item.hint {
                    line.push_str(&format!(" ({hint})"));
                }
                lines.push(line);
            }
        }
        // Selected summary footer.
        let mut summary_labels: Vec<&str> = Vec::new();
        if let Some(locked) = locked {
            summary_labels.extend(locked.items.iter().map(|i| i.label.as_str()));
        }
        for item in items {
            if selected.contains(&item.value) {
                summary_labels.push(item.label.as_str());
            }
        }
        if summary_labels.is_empty() {
            lines.push("│  Selected: (none)".to_string());
        } else if summary_labels.len() <= 3 {
            lines.push(format!("│  Selected: {}", summary_labels.join(", ")));
        } else {
            lines.push(format!(
                "│  Selected: {} +{} more",
                summary_labels[..3].join(", "),
                summary_labels.len() - 3
            ));
        }
        lines.push("└".to_string());
        if tty {
            for line in lines.iter_mut().skip(1) {
                if let Some(rest) = line.strip_prefix("│") {
                    *line = format!("{}{rest}", crate::ui::color::PC.gray("│"));
                } else if line == "└" {
                    *line = crate::ui::color::PC.dim("└");
                }
                if let Some(pos) = line.find("Selected:") {
                    *line = format!(
                        "{}  {}{}",
                        &line[..pos],
                        crate::ui::color::PC.green("Selected:"),
                        &line[pos + "Selected:".len()..]
                    );
                }
            }
        }
        crate::ui::prompts::print_frame_tty(&lines);
    };

    render(&selected, &query, cursor);
    loop {
        match prompt_read_key() {
            Key::Eof | Key::CtrlC | Key::Escape => exit_installation_cancelled(),
            Key::Enter => {
                if required && selected.is_empty() && locked_values.is_empty() {
                    render(&selected, &query, cursor);
                    continue;
                }
                let mut result = locked_values;
                result.extend(selected);
                if crate::ui::prompts::stdout_is_tty() {
                    let mut labels: Vec<&str> = Vec::new();
                    if let Some(l) = locked {
                        labels.extend(l.items.iter().map(|i| i.label.as_str()));
                    }
                    for item in items {
                        if result.contains(&item.value) && !labels.contains(&item.label.as_str()) {
                            labels.push(item.label.as_str());
                        }
                    }
                    crate::ui::prompts::finish_frame_tty(&[
                        format!(
                            "{}  {}",
                            crate::ui::color::PC.green("◇"),
                            crate::ui::color::PC.bold(message)
                        ),
                        format!(
                            "{}  {}",
                            crate::ui::color::PC.gray("│"),
                            crate::ui::color::PC.dim(&labels.join(", "))
                        ),
                    ]);
                }
                return result;
            }
            Key::Up => {
                cursor = cursor.saturating_sub(1);
            }
            Key::CtrlN => {
                // Ctrl+N followed by Enter submits here and leaves the pair
                // for the next prompt (piped chains encode prompt-to-prompt
                // transitions this way).
                match prompt_read_byte() {
                    Some(b) if b == b'\r' || b == b'\n' => {
                        if required && selected.is_empty() && locked_values.is_empty() {
                            prompt_pushback(&[b]);
                        } else {
                            prompt_pushback(&[0x0e, b]);
                            let mut result = locked_values;
                            result.extend(selected);
                            return result;
                        }
                    }
                    Some(b) => {
                        prompt_pushback(&[b]);
                        let len = filter_items(items, &query).len();
                        if len > 0 {
                            cursor = (cursor + 1).min(len - 1);
                        }
                    }
                    None => {
                        let len = filter_items(items, &query).len();
                        if len > 0 {
                            cursor = (cursor + 1).min(len - 1);
                        }
                    }
                }
            }
            Key::Down => {
                let len = filter_items(items, &query).len();
                if len > 0 {
                    cursor = (cursor + 1).min(len - 1);
                }
            }
            Key::Backspace => {
                query.pop();
                cursor = 0;
            }
            Key::CtrlA => {
                let filtered = filter_items(items, &query);
                let all_selected =
                    !filtered.is_empty() && filtered.iter().all(|i| selected.contains(&i.value));
                if all_selected {
                    let remove: HashSet<&str> = filtered.iter().map(|i| i.value.as_str()).collect();
                    selected.retain(|v| !remove.contains(v.as_str()));
                } else {
                    for item in filtered {
                        if !selected.contains(&item.value) {
                            selected.push(item.value.clone());
                        }
                    }
                }
            }
            Key::Space | Key::Char(' ') => {
                let filtered = filter_items(items, &query);
                if let Some(item) = filtered.get(cursor) {
                    if let Some(pos) = selected.iter().position(|v| v == &item.value) {
                        selected.remove(pos);
                    } else {
                        selected.push(item.value.clone());
                    }
                }
            }
            Key::Char(c) if !c.is_control() && c != '\u{2028}' && c != '\u{2029}' => {
                query.push(c);
                cursor = 0;
            }
            Key::Char(_) => {}
            Key::Left | Key::Right | Key::Tab | Key::Other => {}
        }
        render(&selected, &query, cursor);
    }
}

/// Single-choice select prompt (clack `p.select` stand-in).
fn select_prompt_with_initial(
    message: &str,
    options: &[(String, String, String)],
    initial: Option<usize>,
) -> String {
    let _raw_guard = crate::ui::prompts::RawModeGuard::new();
    crate::ui::prompts::discard_pending_terminal_events();
    let mut cursor: usize = initial.unwrap_or(0).min(options.len().saturating_sub(1));
    let render = |cursor: usize| {
        let tty = crate::ui::prompts::stdout_is_tty();
        let mut lines: Vec<String> = Vec::new();
        if tty {
            lines.push(format!(
                "{}  {}",
                crate::ui::color::PC.cyan("◆"),
                crate::ui::color::PC.bold(message)
            ));
            for (index, (_, label, hint)) in options.iter().enumerate() {
                let (marker, label_text): (String, std::borrow::Cow<str>) = if index == cursor {
                    (crate::ui::color::PC.green("●"), label.as_str().into())
                } else {
                    (
                        crate::ui::color::PC.dim("○"),
                        crate::ui::color::PC.dim(label).into(),
                    )
                };
                let mut line = format!("{} {marker} {label_text}", crate::ui::color::PC.gray("│"));
                if !hint.is_empty() {
                    line.push_str(&crate::ui::color::PC.dim(&format!(" ({hint})")));
                }
                lines.push(line);
            }
            lines.push(format!(
                "{}  {}",
                crate::ui::color::PC.gray("│"),
                crate::ui::color::PC.dim("↑/↓ to navigate • Enter: confirm")
            ));
            lines.push(crate::ui::color::PC.dim("└"));
        } else {
            lines.push(format!("◇  {message}"));
            for (index, (_, label, hint)) in options.iter().enumerate() {
                let pointer = if index == cursor { "❯" } else { " " };
                let mut line = format!("│ {pointer} {label}");
                if !hint.is_empty() {
                    line.push_str(&format!("  {hint}"));
                }
                lines.push(line);
            }
            lines.push("└".to_string());
        }
        crate::ui::prompts::print_frame_tty(&lines);
    };
    render(cursor);
    loop {
        match prompt_read_key() {
            Key::Eof | Key::CtrlC | Key::Escape => exit_installation_cancelled(),
            Key::Enter => {
                if crate::ui::prompts::stdout_is_tty() {
                    crate::ui::prompts::finish_frame_tty(&[
                        format!(
                            "{}  {}",
                            crate::ui::color::PC.green("◇"),
                            crate::ui::color::PC.bold(message)
                        ),
                        format!(
                            "{}  {}",
                            crate::ui::color::PC.gray("│"),
                            crate::ui::color::PC.dim(&options[cursor].1)
                        ),
                    ]);
                }
                return options[cursor].0.clone();
            }
            Key::Up => cursor = cursor.saturating_sub(1),
            Key::CtrlN => {
                if !options.is_empty() {
                    cursor = (cursor + 1).min(options.len() - 1);
                }
            }
            Key::Down => {
                if !options.is_empty() {
                    cursor = (cursor + 1).min(options.len() - 1);
                }
            }
            Key::Char('j') if false => {}
            _ => {}
        }
        render(cursor);
    }
}

/// Yes/no confirm prompt. Enter takes `initial`.
fn confirm_prompt(message: &str, initial: bool) -> bool {
    let _raw_guard = crate::ui::prompts::RawModeGuard::new();
    crate::ui::prompts::discard_pending_terminal_events();
    // Clack confirm semantics: arrows/tab/h/l/space toggle the current
    // value, Enter submits it, y/n answer directly.
    let mut value = initial;
    let render = |value: bool| {
        if crate::ui::prompts::stdout_is_tty() {
            crate::ui::prompts::print_frame_tty(&[
                format!(
                    "{}  {}",
                    crate::ui::color::PC.cyan("◆"),
                    crate::ui::color::PC.bold(message)
                ),
                format!(
                    "{}  {} / {}",
                    crate::ui::color::PC.gray("│"),
                    if value {
                        crate::ui::color::PC.green("● Yes")
                    } else {
                        crate::ui::color::PC.dim("○ yes")
                    },
                    if value {
                        crate::ui::color::PC.dim("○ No")
                    } else {
                        crate::ui::color::PC.green("● No")
                    }
                ),
                crate::ui::color::PC.dim("└"),
            ]);
        } else {
            crate::ui::prompts::print_frame_tty(&[
                format!("◇  {message}"),
                format!(
                    "│  {} / {}",
                    if value { "Yes" } else { "yes" },
                    if value { "no" } else { "No" }
                ),
                "└".to_string(),
            ]);
        }
    };
    let finish = |value: bool| {
        if crate::ui::prompts::stdout_is_tty() {
            crate::ui::prompts::finish_frame_tty(&[
                format!(
                    "{}  {}",
                    crate::ui::color::PC.green("◇"),
                    crate::ui::color::PC.bold(message)
                ),
                format!(
                    "{}  {}",
                    crate::ui::color::PC.gray("│"),
                    crate::ui::color::PC.dim(if value { "Yes" } else { "No" })
                ),
            ]);
        }
    };
    render(value);
    loop {
        match prompt_read_key() {
            Key::Eof | Key::CtrlC | Key::Escape => exit_installation_cancelled(),
            Key::Enter => {
                finish(value);
                return value;
            }
            Key::Char('y') | Key::Char('Y') => {
                finish(true);
                return true;
            }
            Key::Char('n') | Key::Char('N') => {
                finish(false);
                return false;
            }
            Key::Char('h')
            | Key::Char('l')
            | Key::Char(' ')
            | Key::Space
            | Key::Left
            | Key::Right
            | Key::Tab => {
                value = !value;
            }
            _ => {}
        }
        render(value);
    }
}

pub(crate) fn target_display_name(target: &InstallTarget) -> String {
    let display = get_agent(target.agent)
        .map(|a| a.display_name)
        .unwrap_or_else(|| target.agent.as_str().to_string());
    match &target.subagent {
        Some(sub) => format!("{} ({})", display, strip_terminal_escapes(sub)),
        None => display,
    }
}

/// Stable key used to deduplicate / index per-target state.
pub(crate) fn target_key(target: &InstallTarget) -> String {
    match &target.subagent {
        Some(sub) => format!("{}:{}", target.agent.as_str(), sub),
        None => target.agent.as_str().to_string(),
    }
}

pub(crate) fn build_install_targets(
    agent_list: &[AgentType],
    subagents: &[Option<String>],
) -> Vec<InstallTarget> {
    let subagent_agents = get_subagent_agents();
    let mut out = Vec::new();
    for agent in agent_list {
        if subagent_agents.contains(agent) {
            for sub in subagents {
                out.push(InstallTarget {
                    agent: *agent,
                    subagent: sub.clone(),
                });
            }
        } else {
            out.push(InstallTarget {
                agent: *agent,
                subagent: None,
            });
        }
    }
    out
}

pub(crate) fn ensure_universal_agents(agent_list: &[AgentType]) -> Vec<AgentType> {
    let mut out: Vec<AgentType> = Vec::new();
    for agent in agent_list.iter().copied().chain(
        get_universal_agents()
            .into_iter()
            .filter(|a| reads_canonical_globally(*a)),
    ) {
        if !out.contains(&agent) {
            out.push(agent);
        }
    }
    out
}

pub fn default_install_mode(targets: &[InstallTarget], global: bool) -> InstallMode {
    let mut bases: Vec<std::path::PathBuf> = Vec::new();
    for target in targets {
        let base = get_agent_base_dir(target.agent, global, None, target.subagent.as_deref());
        if !bases.contains(&base) {
            bases.push(base);
        }
    }
    let all_own = targets.iter().all(|t| {
        get_agent(t.agent)
            .and_then(|a| a.owns_canonical_dir)
            .unwrap_or(false)
    });
    if bases.len() <= 1 || all_own {
        InstallMode::Copy
    } else {
        InstallMode::Symlink
    }
}

fn is_project_exclusive(agent: AgentType) -> bool {
    // Eve is the only project-exclusive agent in the definitions port.
    agent == AgentType::Eve
}

/// Auto-select agents: host+universal, project-exclusive, detected+universal,
/// or all when none detected — filtered through config agent limits.
pub(crate) fn non_interactive_target_agents_filtered(
    cwd: &Path,
    prefer_project_exclusive: bool,
    is_allowed: &dyn Fn(AgentType) -> bool,
) -> Vec<AgentType> {
    if let Some(host) = detect_agent() {
        let targets: Vec<AgentType> = ensure_universal_agents(&[host])
            .into_iter()
            .filter(|a| is_allowed(*a))
            .collect();
        if !targets.is_empty() {
            return targets;
        }
    }
    let installed = detect_installed_agents(Some(cwd)).unwrap_or_default();
    if prefer_project_exclusive {
        if let Some(exclusive) = installed
            .iter()
            .copied()
            .find(|a| is_project_exclusive(*a) && is_allowed(*a))
        {
            return vec![exclusive];
        }
    }
    let detected: Vec<AgentType> = if !installed.is_empty() {
        ensure_universal_agents(&installed)
            .into_iter()
            .filter(|a| is_allowed(*a))
            .collect()
    } else {
        Vec::new()
    };
    if !detected.is_empty() {
        detected
    } else {
        get_agent_ids()
            .into_iter()
            .filter(|a| is_allowed(*a))
            .collect()
    }
}

/// Exit after an installation prompt was cancelled before installing.
pub(crate) fn exit_installation_cancelled() -> ! {
    // process::exit skips RawModeGuard::drop: restore cooked mode + cursor
    // explicitly first, so the shell keeps echo/canonical/cursor keys.
    crate::ui::prompts::restore_terminal();
    clack_cancel("Installation cancelled");
    let _ = std::io::stdout().flush();
    if !std::io::stdin().is_terminal() {
        eprintln!(
            "{}",
            format_error(&Diagnostic::new(
                "SKILLS_PROMPT_REQUIRES_TTY",
                "Interactive prompt required but stdin is not a TTY. Nothing was installed. Use --agent <name> (or --agent '*') and -y to run non-interactively."
            ))
        );
        let _ = std::io::stderr().flush();
        std::process::exit(1);
    }
    std::process::exit(0);
}

fn to_agent_choice(agent: AgentType) -> AgentChoice {
    AgentChoice {
        value: agent,
        label: agent_display_name(agent),
        hint: None,
    }
}

fn agent_choices_to_items(choices: &[AgentChoice]) -> Vec<PromptItem> {
    choices
        .iter()
        .map(|c| PromptItem {
            value: c.value.as_str().to_string(),
            label: c.label.clone(),
            hint: c.hint.clone(),
            detail: None,
            group: None,
        })
        .collect()
}

fn ignore_failure<T>(f: impl FnOnce() -> Result<T>) -> Option<T> {
    f().ok()
}

fn select_agents_with_history(
    message: &str,
    items: &[PromptItem],
    fallback_selected: &[AgentType],
    locked: Option<&PromptLockedSection>,
    fallback_when_history_empty: bool,
) -> Vec<AgentType> {
    let last_selected = ignore_failure(get_last_selected_agents).flatten();
    let valid_history: Option<Vec<AgentType>> = last_selected.map(|history| {
        history
            .iter()
            .filter_map(|id| {
                if items.iter().any(|i| &i.value == id) {
                    AgentType::from_str_id(id)
                } else {
                    None
                }
            })
            .collect()
    });
    let initial_selected: Vec<AgentType> = match valid_history {
        Some(history) if !fallback_when_history_empty || !history.is_empty() => history,
        _ => fallback_selected
            .iter()
            .copied()
            .filter(|a| items.iter().any(|i| i.value == a.as_str()))
            .collect(),
    };
    let initial_values: Vec<String> = initial_selected
        .iter()
        .map(|a| a.as_str().to_string())
        .collect();
    let selected = multiselect_prompt(message, items, &initial_values, locked, true);
    let _ = save_selected_agents(&selected);
    selected
        .iter()
        .filter_map(|id| AgentType::from_str_id(id))
        .collect()
}

pub fn prompt_for_agents(message: &str, items: &[AgentChoice]) -> Result<Vec<AgentType>> {
    let prompt_items = agent_choices_to_items(items);
    let valid_values: Vec<AgentType> = items.iter().map(|c| c.value).collect();
    let defaults: Vec<AgentType> = crate::agents::definitions::DEFAULT_SELECTED_AGENTS
        .iter()
        .copied()
        .filter(|a| valid_values.contains(a))
        .collect();
    Ok(select_agents_with_history(
        message,
        &prompt_items,
        &defaults,
        None,
        true,
    ))
}

fn skip_agents_without_global_dir_set(
    agent_list: &[AgentType],
    global: bool,
    explicitly_selected: &HashSet<AgentType>,
) -> Vec<AgentType> {
    if !global {
        return agent_list.to_vec();
    }
    let should_keep =
        |agent: AgentType| supports_global_install(agent) || explicitly_selected.contains(&agent);
    let skipped: Vec<AgentType> = agent_list
        .iter()
        .copied()
        .filter(|a| !should_keep(*a))
        .collect();
    if skipped.is_empty() || !agent_list.iter().any(|a| supports_global_install(*a)) {
        return agent_list.to_vec();
    }
    let names: Vec<String> = skipped.iter().map(|a| agent_display_name(*a)).collect();
    out_line(&format!(
        "Skipping {}: no global skills directory",
        names.join(", ")
    ));
    agent_list
        .iter()
        .copied()
        .filter(|a| should_keep(*a))
        .collect()
}

pub fn skip_agents_without_global_dir(
    agent_list: &[AgentType],
    global: bool,
    explicitly_selected: bool,
) -> Vec<AgentType> {
    // The bool stub shape cannot express the upstream explicit set. Only Eve and
    // PromptScript lack a global dir, and the ported unit cases encode
    // `true` as "PromptScript was explicitly selected".
    let mut explicit: HashSet<AgentType> = HashSet::new();
    if explicitly_selected {
        explicit.insert(AgentType::Promptscript);
    }
    skip_agents_without_global_dir_set(agent_list, global, &explicit)
}

pub(crate) fn validate_requested_agents(
    requested: &[String],
    agents_config: Option<&SkillsConfig>,
) -> Result<Vec<AgentType>> {
    let valid_ids = get_agent_ids();
    let invalid: Vec<String> = requested
        .iter()
        .filter(|a| !valid_ids.iter().any(|v| v.as_str() == a.as_str()))
        .cloned()
        .collect();
    if !invalid.is_empty() {
        return Err(Diagnostic::new(
            "SKILLS_INVALID_AGENTS",
            format!("Invalid agents: {}", invalid.join(", ")),
        ));
    }
    let parsed_config = parse_agents_config(agents_config);
    let disallowed: Vec<String> = requested
        .iter()
        .filter(|a| !is_agent_allowed_id(a, &parsed_config))
        .cloned()
        .collect();
    if !disallowed.is_empty() {
        return Err(Diagnostic::new(
            "SKILLS_AGENT_NOT_ALLOWED",
            format!("Not allowed by config.agents: {}", disallowed.join(", ")),
        ));
    }
    Ok(requested
        .iter()
        .filter_map(|a| AgentType::from_str_id(a))
        .collect())
}

const AGENT_SELECT_MESSAGE: &str = "Which agents do you want to install to?";

fn select_subagent_targets(
    agent: AgentType,
    subagent: Option<&[String]>,
    yes: bool,
    global: bool,
) -> Vec<Option<String>> {
    if let Some(list) = subagent {
        if !list.is_empty() {
            let mut out: Vec<Option<String>> = Vec::new();
            for s in list {
                let mapped = if s == "root" || s == "." {
                    None
                } else {
                    Some(strip_terminal_escapes(s))
                };
                if !out.contains(&mapped) {
                    out.push(mapped);
                }
            }
            return out;
        }
    }
    if global || yes || !get_subagent_agents().contains(&agent) {
        return vec![None];
    }
    let cwd = std::env::current_dir().unwrap_or_default();
    let available = crate::agents::definitions::get_eve_subagents(Some(&cwd));
    if available.is_empty() {
        return vec![None];
    }
    let mut items: Vec<PromptItem> = vec![PromptItem {
        value: String::new(),
        label: "Root agent".to_string(),
        hint: Some(
            get_agent(agent)
                .map(|a| a.skills_dir)
                .unwrap_or_else(|| agent.as_str().to_string()),
        ),
        detail: None,
        group: None,
    }];
    for name in &available {
        let safe = strip_terminal_escapes(name);
        let hint = format!("agent/subagents/{safe}/skills");
        items.push(PromptItem {
            value: name.clone(),
            label: safe,
            hint: Some(hint),
            detail: None,
            group: None,
        });
    }
    let selected = multiselect_prompt(
        "Where should Eve skills be installed?",
        &items,
        &["".to_string()],
        None,
        true,
    );
    selected
        .into_iter()
        .map(|s| if s.is_empty() { None } else { Some(s) })
        .collect()
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct FinalizedTargets {
    pub target_agents: Vec<AgentType>,
    pub install_targets: Vec<InstallTarget>,
    pub install_globally: bool,
}

pub(crate) fn finalize_target_agents(
    chosen: &TargetAgentSelection,
    yes: bool,
    subagent: &[String],
    explicitly_selected: &HashSet<AgentType>,
) -> FinalizedTargets {
    let subagent_agents = get_subagent_agents();
    let agents_with_subagent: Vec<AgentType> = if !subagent.is_empty() {
        let mut list = chosen.agents.clone();
        for agent in subagent_agents {
            if !list.contains(&agent) {
                list.push(agent);
            }
        }
        list
    } else {
        chosen.agents.clone()
    };
    let mut scope = chosen.scope;
    if scope.is_none()
        && !yes
        && agents_with_subagent
            .iter()
            .any(|a| supports_global_install(*a))
    {
        scope = Some(prompt_for_install_scope().unwrap_or(false));
    }
    let install_globally = scope.unwrap_or(false);
    let target_agents = if chosen.explicit {
        agents_with_subagent
    } else {
        skip_agents_without_global_dir_set(
            &agents_with_subagent,
            install_globally,
            explicitly_selected,
        )
    };
    match chosen.automatic.as_deref() {
        Some("all") => {
            log_info(&format!("Installing to all {} agents", target_agents.len()));
        }
        Some("detected") => {
            let names: Vec<String> = target_agents
                .iter()
                .map(|a| crate::ui::color::PC.cyan(&agent_display_name(*a)))
                .collect();
            log_info(&format!("Installing to: {}", names.join(", ")));
        }
        _ => {}
    }
    let subagent_owner = target_agents
        .iter()
        .copied()
        .find(|a| get_subagent_agents().contains(a));
    let subagent_targets = match subagent_owner {
        Some(owner) => select_subagent_targets(
            owner,
            if subagent.is_empty() {
                None
            } else {
                Some(subagent)
            },
            yes,
            install_globally,
        ),
        None => vec![None],
    };
    FinalizedTargets {
        install_targets: build_install_targets(&target_agents, &subagent_targets),
        target_agents,
        install_globally,
    }
}

const SCOPE_OPTIONS: &[(&str, &str, &str)] = &[
    (
        "false",
        "Project",
        "Install in current directory (committed with your project)",
    ),
    (
        "true",
        "Global",
        "Install in home directory (available across all projects)",
    ),
];

const INSTALL_MODE_OPTIONS: &[(&str, &str, &str)] = &[
    (
        "symlink",
        "Symlink (Recommended)",
        "Single source of truth, easy updates",
    ),
    (
        "copy",
        "Copy to all agents",
        "Independent copies for each agent",
    ),
];

fn select_prompt_option(message: &str, choices: &[(&str, &str, &str)]) -> String {
    select_prompt_option_with_initial(message, choices, None)
}

fn select_prompt_option_with_initial(
    message: &str,
    choices: &[(&str, &str, &str)],
    initial_value: Option<&str>,
) -> String {
    let options: Vec<(String, String, String)> = choices
        .iter()
        .map(|(v, l, h)| (v.to_string(), l.to_string(), h.to_string()))
        .collect();
    let initial =
        initial_value.and_then(|v| choices.iter().position(|(choice, _, _)| *choice == v));
    select_prompt_with_initial(message, &options, initial)
}

pub(crate) fn prompt_for_install_scope() -> Result<bool> {
    let remembered = crate::lock::global::get_last_selected_scope()
        .ok()
        .flatten();
    let initial = remembered
        .as_deref()
        .map(|s| if s == "global" { "true" } else { "false" });
    let scope =
        select_prompt_option_with_initial("Installation scope", SCOPE_OPTIONS, initial) == "true";
    let _ = crate::lock::global::save_selected_scope(if scope { "global" } else { "project" });
    Ok(scope)
}

pub(crate) fn prompt_for_install_mode() -> Result<InstallMode> {
    Ok(
        if select_prompt_option("Installation method", INSTALL_MODE_OPTIONS) == "copy" {
            InstallMode::Copy
        } else {
            InstallMode::Symlink
        },
    )
}

/// Returns (mode, locked copy-mode marker). The marker is Some("copy") only
/// when copy was explicitly chosen or overrides the inferred symlink mode.
pub(crate) fn resolve_install_mode(
    targets: &[InstallTarget],
    global: bool,
    copy: Option<bool>,
    symlink: Option<bool>,
    yes: bool,
    config_mode: Option<&str>,
) -> Result<(InstallMode, Option<String>)> {
    let configured: Option<InstallMode> = match config_mode {
        Some("copy") => Some(InstallMode::Copy),
        Some("symlink") => Some(InstallMode::Symlink),
        _ => None,
    };
    let explicit: Option<InstallMode> = if copy == Some(true) {
        Some(InstallMode::Copy)
    } else if symlink == Some(true) {
        Some(InstallMode::Symlink)
    } else {
        configured
    };
    let inferred = default_install_mode(targets, global);
    let mut mode = explicit.unwrap_or(inferred);
    if explicit.is_none() && !yes && mode == InstallMode::Symlink {
        mode = prompt_for_install_mode()?;
    }
    let locked = if mode == InstallMode::Copy
        && (explicit == Some(InstallMode::Copy) || inferred == InstallMode::Symlink)
    {
        Some("copy".to_string())
    } else {
        None
    };
    Ok((mode, locked))
}

pub(crate) fn confirm_proceed_with(yes: Option<bool>, initial_value: Option<bool>) -> Result<bool> {
    if yes == Some(true) {
        return Ok(true);
    }
    let confirmed = confirm_prompt("Proceed with installation?", initial_value.unwrap_or(true));
    if !confirmed {
        exit_installation_cancelled();
    }
    Ok(true)
}

pub(crate) fn prompt_with_universal_locked(
    selectable_agents: &[AgentType],
    global: bool,
    universal_agents: &[AgentType],
    visible_universal_agents: &[AgentType],
    fallback_selected: &[AgentType],
    fallback_when_history_empty: bool,
) -> Vec<AgentType> {
    let items: Vec<PromptItem> = selectable_agents
        .iter()
        .map(|agent| {
            let hint = if global {
                get_agent(*agent).and_then(|a| a.global_skills_dir)
            } else {
                get_agent(*agent).map(|a| a.skills_dir)
            };
            PromptItem {
                value: agent.as_str().to_string(),
                label: agent_display_name(*agent),
                hint,
                detail: None,
                group: None,
            }
        })
        .collect();
    let hidden_count = universal_agents
        .len()
        .saturating_sub(visible_universal_agents.len());
    let locked = PromptLockedSection {
        title: "Universal (.agents/skills)".to_string(),
        items: visible_universal_agents
            .iter()
            .map(|agent| PromptItem {
                value: agent.as_str().to_string(),
                label: agent_display_name(*agent),
                hint: None,
                detail: None,
                group: None,
            })
            .collect(),
        hidden_count,
    };
    select_agents_with_history(
        AGENT_SELECT_MESSAGE,
        &items,
        fallback_selected,
        Some(&locked),
        fallback_when_history_empty,
    )
}

pub fn select_agents_interactive(
    global: bool,
    installed_agents: &[AgentType],
    agents_config: Option<&SkillsConfig>,
) -> Vec<AgentType> {
    let parsed = parse_agents_config(agents_config);
    let is_available = |agent: AgentType| {
        is_agent_allowed_id(agent.as_str(), &parsed) && (!global || supports_global_install(agent))
    };
    let is_covered = |agent: AgentType| {
        if global {
            reads_canonical_globally(agent)
        } else {
            is_universal_agent(agent)
        }
    };
    let is_locked = |agent: AgentType| is_available(agent) && is_covered(agent);
    let other_agents: Vec<AgentType> = get_agent_ids()
        .into_iter()
        .filter(|agent| {
            !is_project_exclusive(*agent) && is_available(*agent) && !is_covered(*agent)
        })
        .collect();
    let universal_agents: Vec<AgentType> = get_universal_agents()
        .into_iter()
        .filter(|a| is_locked(*a))
        .collect();
    let visible_universal_agents: Vec<AgentType> = get_visible_universal_agents()
        .into_iter()
        .filter(|a| is_locked(*a))
        .collect();
    prompt_with_universal_locked(
        &other_agents,
        global,
        &universal_agents,
        &visible_universal_agents,
        installed_agents,
        false,
    )
}

pub(crate) fn detect_agents_with_spinner(
    _spinner: &mut crate::types::Spinner,
) -> Result<Vec<AgentType>> {
    spinner_start("Loading agents…");
    let installed = detect_installed_agents(None)?;
    let total = get_agent_ids().len();
    if installed.len() > 1 {
        let names: Vec<String> = installed.iter().map(|a| agent_display_name(*a)).collect();
        spinner_stop(&format!(
            "Detected {} of {} supported agents: {}",
            installed.len(),
            total,
            names.join(", ")
        ));
    } else {
        spinner_clear();
    }
    Ok(installed)
}

#[derive(Debug, Clone, Default)]
pub struct ChooseTargetAgentsOptions {
    pub agent: Option<Vec<String>>,
    pub yes: bool,
    pub global: Option<bool>,
    pub agents_config: Option<SkillsConfig>,
    /// Skills for the project-exclusive prompt message.
    pub exclusive_skills: Vec<Skill>,
    /// Whether the project-exclusive confirm may prompt (false inside an agent).
    pub exclusive_interactive: bool,
    pub has_exclusive_hook: bool,
}

pub fn choose_target_agents(options: &ChooseTargetAgentsOptions) -> Result<TargetAgentSelection> {
    let parsed_config = parse_agents_config(options.agents_config.as_ref());
    let filter_allowed = |list: Vec<AgentType>| -> Vec<AgentType> {
        list.into_iter()
            .filter(|a| is_agent_allowed_id(a.as_str(), &parsed_config))
            .collect()
    };
    let mut scope: Option<bool> = options.global;
    let all_allowed = filter_allowed(get_agent_ids());

    fn make_selection(
        agents: Vec<AgentType>,
        scope: Option<bool>,
        explicit: bool,
        automatic: Option<&str>,
    ) -> TargetAgentSelection {
        TargetAgentSelection {
            agents,
            scope,
            explicit,
            automatic: automatic.map(|s| s.to_string()),
        }
    }

    if let Some(agent) = &options.agent {
        if agent.iter().any(|a| a == "*") {
            return Ok(make_selection(all_allowed, scope, false, Some("all")));
        }
        if !agent.is_empty() {
            let named: Vec<AgentType> = agent
                .iter()
                .filter_map(|a| AgentType::from_str_id(a))
                .collect();
            return Ok(make_selection(named, scope, false, None));
        }
    }

    let mut spinner = crate::types::Spinner;
    let installed = filter_allowed(detect_agents_with_spinner(&mut spinner)?);

    let exclusive_agent = if options.has_exclusive_hook && options.global != Some(true) {
        installed.iter().copied().find(|a| is_project_exclusive(*a))
    } else {
        None
    };
    if let Some(exclusive) = exclusive_agent {
        if options.yes || options.exclusive_interactive {
            let install_to_exclusive = if options.yes {
                true
            } else {
                confirm_prompt(
                    &format_project_exclusive_prompt_message(exclusive, &options.exclusive_skills),
                    true,
                )
            };
            if !install_to_exclusive {
                scope = scope.or_else(|| prompt_for_install_scope().ok());
                let selected = select_agents_interactive(
                    scope.unwrap_or(false),
                    &installed,
                    options.agents_config.as_ref(),
                );
                return Ok(make_selection(selected, scope, true, None));
            }
            let label = if exclusive == AgentType::Eve {
                "eve agent".to_string()
            } else {
                agent_display_name(exclusive)
            };
            out_line(&format!(
                "Installing to: {}",
                crate::ui::color::PC.cyan(&label)
            ));
            let explicit = !options.yes;
            let _ = get_skill_display_name; // (display helper kept for parity)
            return Ok(make_selection(vec![exclusive], scope, explicit, None));
        }
    }

    if installed.is_empty() {
        if options.yes {
            return Ok(make_selection(all_allowed, scope, false, Some("all")));
        }
        log_info("Select agents to install skills to");
        let choices: Vec<AgentChoice> = all_allowed
            .iter()
            .copied()
            .filter(|agent| {
                (!options.has_exclusive_hook || !is_project_exclusive(*agent))
                    && (scope
                        .map(|g| !g || supports_global_install(*agent))
                        .unwrap_or(true))
            })
            .map(to_agent_choice)
            .collect();
        let selected = prompt_for_agents(AGENT_SELECT_MESSAGE, &choices)?;
        return Ok(make_selection(selected, scope, true, None));
    }

    if installed.len() == 1 || options.yes {
        return Ok(make_selection(
            filter_allowed(ensure_universal_agents(&installed)),
            scope,
            false,
            Some("detected"),
        ));
    }

    scope = scope.or_else(|| prompt_for_install_scope().ok());
    let selected = select_agents_interactive(
        scope.unwrap_or(false),
        &installed,
        options.agents_config.as_ref(),
    );
    Ok(make_selection(selected, scope, true, None))
}
