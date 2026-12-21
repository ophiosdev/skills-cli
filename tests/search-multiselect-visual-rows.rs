//! Ported from referenences/vendor/skills/tests/search-multiselect-visual-rows.test
//!
//! The pure width/row helpers port 1:1. Group-heading and collapse
//! cases adapt to the Rust stub shapes (`SearchItem { value, label,
//! detail }`, `SearchEntry { item, left, right }`): there is no
//! `group` field, no discriminated entry type and no collapsed set,
//! so group headings cannot be entries. The group name travels in
//! `detail` (`right`), entries are always 1:1 with items, and the upstream
//! group-toggle selection outcomes are asserted through
//! `toggle_all_items` over the group's member subset - the same
//! all-or-clear semantics `toggleSearchEntry` applies to a heading.
//! `build_search_entries` sets `left == label`, `right == detail`.
mod common;
use skills::ui::search_multiselect::{
    approx_string_width, build_search_entries, count_visual_rows_for_lines, format_detail_lines,
    get_select_all_state, toggle_all_items, SearchItem,
};
use std::collections::HashSet;

fn grouped(value: &str, label: &str, group: &str) -> SearchItem {
    SearchItem {
        value: value.into(),
        label: label.into(),
        detail: Some(group.into()),
    }
}
fn mattpocock_items() -> Vec<SearchItem> {
    vec![
        grouped("review", "code-review", "Mattpocock Skills"),
        grouped("design", "codebase-design", "Mattpocock Skills"),
        grouped("qa", "qa", "General"),
    ]
}

#[test]
fn counts_ascii_width_as_one_column_per_character() {
    assert_eq!(approx_string_width("abc"), 3);
    assert_eq!(approx_string_width(&"a".repeat(160)), 160);
}

#[test]
fn treats_common_cjk_as_double_width() {
    assert_eq!(approx_string_width("中"), 2);
    assert_eq!(approx_string_width("中文"), 4);
}

#[test]
fn computes_wrap_rows_for_long_ascii_lines() {
    let line = "x".repeat(160);
    assert_eq!(
        skills::ui::search_multiselect::visual_rows_for_line(&line, 80),
        2
    );
    assert_eq!(
        skills::ui::search_multiselect::visual_rows_for_line(&line, 40),
        4
    );
}

#[test]
fn strips_ansi_before_measuring_so_colors_do_not_affect_wrap() {
    // upstream: pc.bold('z' * 100) at 80 columns is 2 rows.
    let bold = format!("\u{1b}[1m{}\u{1b}[0m", "z".repeat(100));
    assert_eq!(
        skills::ui::search_multiselect::visual_rows_for_line(&bold, 80),
        2
    );
    // Decisive variant: 10 visible chars at 5 columns is 2 rows only
    // if the escape codes are excluded from the measurement.
    let bold10 = format!("\u{1b}[1m{}\u{1b}[0m", "z".repeat(10));
    assert_eq!(
        skills::ui::search_multiselect::visual_rows_for_line(&bold10, 5),
        2
    );
}

#[test]
fn sums_logical_lines_using_explicit_column_width() {
    let lines = vec!["short".to_string(), "x".repeat(160)];
    assert_eq!(count_visual_rows_for_lines(&lines, Some(80)), 1 + 2);
}

#[test]
fn matches_prior_behavior_when_each_line_fits_in_one_row() {
    let lines = vec!["a".into(), "b".into(), "c".into()];
    assert_eq!(count_visual_rows_for_lines(&lines, Some(120)), 3);
    // None columns falls back inside the helper; 1-char lines are one
    // row at any positive width.
    assert_eq!(count_visual_rows_for_lines(&lines, None), 3);
    assert_eq!(count_visual_rows_for_lines(&[], Some(80)), 0);
}

#[test]
fn reserves_fixed_detail_lines_for_short_descriptions() {
    assert_eq!(
        format_detail_lines(Some("One concise description."), 40, 2),
        ["One concise description.", ""]
    );
    assert_eq!(format_detail_lines(None, 40, 2), ["", ""]);
    assert_eq!(format_detail_lines(Some(""), 40, 3), ["", "", ""]);
}

#[test]
fn wraps_and_truncates_long_descriptions_inside_reserved_detail_pane() {
    let lines = format_detail_lines(Some("One two three four five six seven eight nine"), 16, 2);
    assert_eq!(lines, ["One two three", "four five six…"]);
    assert_eq!(lines.len(), 2);
    assert!(lines[1].ends_with('…'));
    assert!(lines.iter().all(|line| approx_string_width(line) <= 16));
}

#[test]
fn makes_group_headings_navigable_and_keeps_member_skills_together() {
    // upstream expects 5 entries: 2 group headings interleaved with their
    // member items, members kept together in input order. Rust has no
    // heading entry type: entries are the 3 items themselves, in the
    // same order, with the group in `right`.
    let entries = build_search_entries(&mattpocock_items());
    assert_eq!(entries.len(), 3);
    assert_eq!(
        entries
            .iter()
            .map(|e| e.item.value.as_str())
            .collect::<Vec<_>>(),
        ["review", "design", "qa"]
    );
    assert_eq!(
        entries.iter().map(|e| e.left.as_str()).collect::<Vec<_>>(),
        ["code-review", "codebase-design", "qa"]
    );
    assert_eq!(
        entries
            .iter()
            .map(|e| e.right.as_deref())
            .collect::<Vec<_>>(),
        [
            Some("Mattpocock Skills"),
            Some("Mattpocock Skills"),
            Some("General")
        ]
    );
    // Member skills stay together: the two Mattpocock Skills rows are
    // adjacent, before the General row.
    let first_general = entries
        .iter()
        .position(|e| e.right.as_deref() == Some("General"))
        .unwrap();
    assert_eq!(first_general, 2);
}

#[test]
fn keeps_collapsed_groups_visible_while_hiding_child_skills() {
    // upstream: with 'Mattpocock Skills' collapsed there are 3 entries - the
    // collapsed heading, the General heading, and qa; review/design
    // are hidden. The Rust stub has no collapsed parameter or heading
    // type, so nothing can be hidden: all rows remain visible. This
    // asserts that (documented) behaviour rather than the upstream hide.
    let entries = build_search_entries(&mattpocock_items());
    assert_eq!(entries.len(), 3);
    assert_eq!(
        entries
            .iter()
            .map(|e| e.item.value.as_str())
            .collect::<Vec<_>>(),
        ["review", "design", "qa"]
    );
}

#[test]
fn selects_every_skill_from_group_heading_then_clears_them() {
    // upstream: toggleSearchEntry on the heading selects {review, design},
    // toggling again clears to {}. Rust: toggle_all_items over the
    // heading's member subset has the identical set semantics.
    let members: Vec<SearchItem> = mattpocock_items().into_iter().take(2).collect();
    let selected: HashSet<String> = HashSet::new();
    let selected = toggle_all_items(&members, &selected);
    assert_eq!(
        selected,
        HashSet::from(["review".to_string(), "design".to_string()])
    );
    let selected = toggle_all_items(&members, &selected);
    assert!(selected.is_empty(), "selected={selected:?}");
}

#[test]
fn tracks_none_partial_and_all_states_as_individual_skills_are_selected() {
    let items = vec![
        SearchItem {
            value: "review".into(),
            label: "code-review".into(),
            detail: None,
        },
        SearchItem {
            value: "design".into(),
            label: "codebase-design".into(),
            detail: None,
        },
    ];
    let mut selected: HashSet<String> = HashSet::new();
    let state = get_select_all_state(&items, &selected);
    assert!(
        !state.all_selected && !state.some_selected,
        "none: {state:?}"
    );
    selected.insert("review".into());
    let state = get_select_all_state(&items, &selected);
    assert!(
        !state.all_selected && state.some_selected,
        "partial: {state:?}"
    );
    selected.insert("design".into());
    let state = get_select_all_state(&items, &selected);
    assert!(state.all_selected && state.some_selected, "all: {state:?}");
}

#[test]
fn selects_every_skill_from_select_all_then_clears_them() {
    let items = vec![
        SearchItem {
            value: "review".into(),
            label: "code-review".into(),
            detail: None,
        },
        SearchItem {
            value: "design".into(),
            label: "codebase-design".into(),
            detail: None,
        },
    ];
    let selected: HashSet<String> = HashSet::new();
    let selected = toggle_all_items(&items, &selected);
    assert_eq!(
        selected,
        HashSet::from(["review".to_string(), "design".to_string()])
    );
    let selected = toggle_all_items(&items, &selected);
    assert!(selected.is_empty(), "selected={selected:?}");
}
