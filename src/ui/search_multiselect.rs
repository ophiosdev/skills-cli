//! Mirrors the pure helpers of `src/ui/search-multiselect`.
//!
//! The upstream prompt is interactive (readline keypresses on stdin, frames on
//! stdout). The Rust stub exposes only the data helpers; the interactive
//! driver itself has no TTY seam here and reports cancellation.
//! `SearchEntry` is the flattened `{ item, left, right }` row:
//! `left == label`, `right == detail` (which callers also use to carry a
//! group name). Toggling an entry marks its `left` with a selection
//! bullet (reversibly); see `toggle_search_entry`.

use std::collections::HashSet;

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchItem {
    pub value: String,
    pub label: String,
    pub detail: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchEntry {
    pub item: SearchItem,
    pub left: String,
    pub right: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct LockedSection {
    pub title: String,
    pub items: Vec<SearchItem>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SearchMultiselectOptions {
    pub message: String,
    pub initial_values: Vec<String>,
    pub locked: Option<LockedSection>,
}

#[derive(Debug, Clone, PartialEq, Default)]
pub struct SelectAllState {
    pub all_selected: bool,
    pub some_selected: bool,
}

pub const CANCEL_SYMBOL: &str = "";

const SELECTED_MARKER: &str = "● ";

/// Approximate terminal display width (cells) of a string with no ANSI
/// sequences; East Asian / emoji double-width ranges mirror the upstream table.
pub fn approx_string_width(plain: &str) -> usize {
    let mut width = 0;
    for ch in plain.chars() {
        let code = ch as u32;
        if code == 0 {
            continue;
        }
        let wide = (0x1100..=0x115f).contains(&code)
            || (0x231a..=0x231b).contains(&code)
            || (0x2329..=0x232a).contains(&code)
            || (0x23e9..=0x23ec).contains(&code)
            || code == 0x23f0
            || code == 0x23f3
            || (0x25fd..=0x25fe).contains(&code)
            || (0x2614..=0x2615).contains(&code)
            || (0x2648..=0x2653).contains(&code)
            || code == 0x267f
            || code == 0x2693
            || code == 0x26a1
            || code == 0x26aa
            || code == 0x26ab
            || code == 0x26bd
            || code == 0x26be
            || code == 0x26c4
            || code == 0x26c5
            || code == 0x26ce
            || code == 0x26ce
            || code == 0x26f2
            || code == 0x26f3
            || code == 0x26f5
            || code == 0x26fa
            || code == 0x26fd
            || code == 0x2705
            || code == 0x270a
            || code == 0x270b
            || code == 0x2728
            || code == 0x274c
            || code == 0x274e
            || (0x2753..=0x2755).contains(&code)
            || code == 0x2757
            || (0x2795..=0x2797).contains(&code)
            || (0x27b0..=0x27b0).contains(&code)
            || code == 0x27bf
            || (0x2b1b..=0x2b1c).contains(&code)
            || (0x2b50..=0x2b50).contains(&code)
            || (0x2b55..=0x2b55).contains(&code)
            || ((0x2e80..=0xa4cf).contains(&code) && code != 0x303f)
            || (0xa960..=0xa97c).contains(&code)
            || (0xac00..=0xd7a3).contains(&code)
            || (0xf900..=0xfaff).contains(&code)
            || (0xfe10..=0xfe19).contains(&code)
            || (0xfe30..=0xfe6f).contains(&code)
            || (0xff00..=0xff60).contains(&code)
            || (0xffe0..=0xffe6).contains(&code)
            || (0x1f000..=0x1f9ff).contains(&code);
        width += if wide { 2 } else { 1 };
    }
    width
}

/// Strip ANSI/VT escape sequences (CSI, OSC and other string sequences,
/// two-byte escapes) before measuring, mirroring Upstream's
/// `stripVTControlCharacters` for the sequences prompts emit.
fn strip_vt(line: &str) -> String {
    let chars: Vec<char> = line.chars().collect();
    let mut out = String::new();
    let mut i = 0;
    while i < chars.len() {
        let c = chars[i];
        if c == '\u{1b}' {
            i += 1;
            if i >= chars.len() {
                break;
            }
            match chars[i] {
                '[' => {
                    i += 1;
                    while i < chars.len() {
                        let f = chars[i];
                        i += 1;
                        if ('@'..='~').contains(&f) {
                            break;
                        }
                    }
                }
                ']' | 'P' | '^' | '_' => {
                    i += 1;
                    while i < chars.len() {
                        if chars[i] == '\u{7}' {
                            i += 1;
                            break;
                        }
                        if chars[i] == '\u{1b}' {
                            i += 1;
                            if i < chars.len() && chars[i] == '\\' {
                                i += 1;
                            }
                            break;
                        }
                        i += 1;
                    }
                }
                _ => {
                    i += 1;
                }
            }
        } else if (c as u32) < 0x20 && c != '\t' && c != '\n' {
            i += 1;
        } else {
            out.push(c);
            i += 1;
        }
    }
    out
}

/// How many physical terminal rows one logical line occupies after soft-wrapping.
pub fn visual_rows_for_line(line: &str, columns: usize) -> usize {
    let plain = strip_vt(line);
    let cols = columns.max(1);
    let w = approx_string_width(&plain);
    (w + cols - 1).checked_div(cols).unwrap_or(1).max(1)
}

fn terminal_columns() -> usize {
    std::env::var("COLUMNS")
        .ok()
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&c| c > 0)
        .unwrap_or(80)
}

/// Total physical rows for a block of logical lines (used to erase/redraw TUI output).
pub fn count_visual_rows_for_lines(lines: &[String], columns: Option<usize>) -> usize {
    let cols = columns.filter(|&c| c > 0).unwrap_or_else(terminal_columns);
    lines.iter().map(|l| visual_rows_for_line(l, cols)).sum()
}

fn truncate_to_width(text: &str, width: usize) -> String {
    let mut truncated = String::new();
    for ch in text.chars() {
        truncated.push(ch);
        if approx_string_width(&truncated) > width {
            truncated.pop();
            break;
        }
    }
    truncated
}

/// Wrap description text into a fixed number of terminal-width-safe lines.
/// Empty lines are appended so changing the highlighted item never changes
/// the prompt's logical height.
pub fn format_detail_lines(detail: Option<&str>, width: usize, max_lines: usize) -> Vec<String> {
    let safe_width = width.max(1);
    let normalized = detail
        .map(|d| d.split_whitespace().collect::<Vec<_>>().join(" "))
        .unwrap_or_default();
    let mut lines: Vec<String> = Vec::new();
    let mut rest = normalized;
    while !rest.is_empty() && lines.len() < max_lines {
        if approx_string_width(&rest) <= safe_width {
            lines.push(std::mem::take(&mut rest));
            break;
        }
        let candidate = truncate_to_width(&rest, safe_width);
        match candidate.rfind(' ') {
            Some(break_at) if break_at > 0 => {
                lines.push(candidate[..break_at].trim_end().to_string());
                rest = rest[break_at..].trim_start().to_string();
            }
            _ => {
                let skip = candidate.len();
                lines.push(candidate);
                rest = rest[skip..].trim_start().to_string();
            }
        }
    }
    if !rest.is_empty() && !lines.is_empty() {
        let last = lines.len() - 1;
        let trimmed = truncate_to_width(&lines[last], safe_width.saturating_sub(1));
        lines[last] = format!("{}…", trimmed.trim_end());
    }
    while lines.len() < max_lines {
        lines.push(String::new());
    }
    lines
}

/// Build the navigable rows for a prompt (stub shape: one row per item,
/// `left == label`, `right == detail`).
pub fn build_search_entries(items: &[SearchItem]) -> Vec<SearchEntry> {
    items
        .iter()
        .cloned()
        .map(|item| SearchEntry {
            left: item.label.clone(),
            right: item.detail.clone(),
            item,
        })
        .collect()
}

/// Narrow a list to items whose label or value matches the query (case-insensitive).
pub fn filter_search_items(items: &[SearchItem], query: &str) -> Vec<SearchItem> {
    if query.is_empty() {
        return items.to_vec();
    }
    let lower_query = query.to_lowercase();
    items
        .iter()
        .filter(|item| {
            item.label.to_lowercase().contains(&lower_query)
                || item.value.to_lowercase().contains(&lower_query)
        })
        .cloned()
        .collect()
}

/// Toggle the entry at `index`: marks/unmarks its row. No-op when out of
/// range. The entry's `item` identity is preserved; toggling twice
/// restores the entry.
pub fn toggle_search_entry(entries: &mut [SearchEntry], index: usize) {
    if let Some(entry) = entries.get_mut(index) {
        if let Some(rest) = entry.left.strip_prefix(SELECTED_MARKER) {
            entry.left = rest.to_string();
        } else {
            entry.left.insert_str(0, SELECTED_MARKER);
        }
    }
}

/// Items with one entry per value; an item shown under several groups counts once.
fn distinct_items<'a>(items: &'a [SearchItem]) -> Vec<&'a SearchItem> {
    let mut seen: HashSet<&str> = HashSet::new();
    items
        .iter()
        .filter(|i| seen.insert(i.value.as_str()))
        .collect()
}

/// Return the aggregate selection state represented by a Select All row.
pub fn get_select_all_state(items: &[SearchItem], selected: &HashSet<String>) -> SelectAllState {
    let unique = distinct_items(items);
    let selected_count = unique
        .iter()
        .filter(|i| selected.contains(&i.value))
        .count();
    SelectAllState {
        all_selected: !unique.is_empty() && selected_count == unique.len(),
        some_selected: selected_count > 0,
    }
}

/// Select every item unless they are all selected, in which case clear them all.
pub fn toggle_all_items(items: &[SearchItem], selected: &HashSet<String>) -> HashSet<String> {
    let should_clear = get_select_all_state(items, selected).all_selected;
    let mut out = selected.clone();
    for item in items {
        if should_clear {
            out.remove(&item.value);
        } else {
            out.insert(item.value.clone());
        }
    }
    out
}

/// Interactive search multiselect prompt. The Rust port has no TTY
/// keypress seam in this module, so it reports cancellation (`None`);
/// callers gate on TTY themselves (upstream treats EOF/non-TTY as cancel).
// shortcut: no raw-mode TTY driver, add one when a terminal seam lands.
pub fn search_multiselect(_options: &SearchMultiselectOptions) -> Option<Vec<String>> {
    None
}
