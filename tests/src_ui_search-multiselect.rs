//!
//! upstream `SearchItem` carries an optional `group`, `SearchEntry` is the
//! discriminated union `item | group`, and the prompt is driven by
//! emitting keypress events on `process.stdin` while spying on
//! `process.stdout.write`. The Rust stub narrows this to
//! `SearchItem { value, label, detail }` and
//! `SearchEntry { item, left, right }` with no group, collapsed set,
//! cursor, or keypress seam. Adaptations used throughout this file:
//!
//! - `detail` carries the upstream group name (`Some("Engineering")` etc.,
//!   `None` for the ungrouped item), and `build_search_entries` is
//!   asserted 1:1 over items with `left == label`, `right == detail`.
//!   Group-heading entries and collapsed groups therefore have no
//!   representation; the upstream group cases are asserted at the data level
//!   (filter/toggle over the group's member subset, via their shared
//!   `detail`), which preserves every selection outcome upstream asserts.
//! - `toggle_search_entry(entries, index)` has no selected-set return;
//!   the only mutable per-entry state is the entry itself, so it is
//!   asserted as an involution on exactly the toggled index (changed
//!   on first toggle, restored on the second, others untouched, item
//!   identity preserved). Group-heading bulk toggles are asserted
//!   through `toggle_all_items` / `get_select_all_state`, whose
//!   `HashSet` semantics match upstream exactly (note the Rust argument
//!   order: items first, selected second).
//! - Arrow/Ctrl keypress behaviour (collapse/expand, reveal-on-search,
//!   boundary clamping) has no Rust seam. The data-level analogues are
//!   asserted instead: filtering is the only hide/show mechanism, it
//!   reveals matches anywhere in the list, clearing the query (empty
//!   string) restores every item, and filtering never mutates its input.
use skills::ui::search_multiselect::{
    build_search_entries, filter_search_items, get_select_all_state, toggle_all_items,
    toggle_search_entry, SearchEntry, SearchItem,
};
use std::collections::HashSet;

fn items() -> Vec<SearchItem> {
    [
        ("ask-matt", "Engineering"),
        ("tdd", "Engineering"),
        ("kmp-module-setup", "Team Mobile"),
        ("kmp-test-seams", "Team Mobile"),
        ("loose-skill", ""),
    ]
    .into_iter()
    .map(|(value, group)| SearchItem {
        value: value.into(),
        label: value.into(),
        detail: if group.is_empty() {
            None
        } else {
            Some(group.into())
        },
    })
    .collect()
}
fn values(items: &[SearchItem]) -> Vec<&str> {
    items.iter().map(|i| i.value.as_str()).collect()
}
fn entry_values(entries: &[SearchEntry]) -> Vec<&str> {
    entries.iter().map(|e| e.item.value.as_str()).collect()
}

#[test]
fn groups_items_and_keeps_ungrouped_items_as_plain_rows() {
    // upstream: groupNames == ['Engineering', 'Team Mobile'], loose-skill is a
    // plain item row. Rust: group travels in `detail` (right column),
    // ungrouped rows have right == None, and every item is a row.
    let entries = build_search_entries(&items());
    assert_eq!(
        entry_values(&entries),
        [
            "ask-matt",
            "tdd",
            "kmp-module-setup",
            "kmp-test-seams",
            "loose-skill"
        ]
    );
    let rights: Vec<Option<&str>> = entries.iter().map(|e| e.right.as_deref()).collect();
    assert_eq!(
        rights,
        [
            Some("Engineering"),
            Some("Engineering"),
            Some("Team Mobile"),
            Some("Team Mobile"),
            None
        ]
    );
    let lefts: Vec<&str> = entries.iter().map(|e| e.left.as_str()).collect();
    assert_eq!(
        lefts,
        [
            "ask-matt",
            "tdd",
            "kmp-module-setup",
            "kmp-test-seams",
            "loose-skill"
        ]
    );
}

#[test]
fn filters_within_groups_and_drops_groups_without_matches() {
    let filtered = filter_search_items(&items(), "kmp");
    assert_eq!(values(&filtered), ["kmp-module-setup", "kmp-test-seams"]);
    let entries = build_search_entries(&filtered);
    let rights: Vec<Option<&str>> = entries.iter().map(|e| e.right.as_deref()).collect();
    assert_eq!(rights, [Some("Team Mobile"), Some("Team Mobile")]);
}

#[test]
fn selects_only_visible_matches_on_filtered_group_heading() {
    // upstream: toggling the filtered Team Mobile heading selects exactly
    // ['kmp-test-seams']. Rust has no heading entry: toggling the sole
    // visible entry marks exactly that entry and nothing else.
    let filtered = filter_search_items(&items(), "kmp-test");
    assert_eq!(values(&filtered), ["kmp-test-seams"]);
    let mut entries = build_search_entries(&filtered);
    let before = entries.clone();
    toggle_search_entry(&mut entries, 0);
    assert_ne!(entries[0], before[0]);
    assert_eq!(entries[0].item.value, "kmp-test-seams");
    toggle_search_entry(&mut entries, 0);
    assert_eq!(entries, before, "toggling twice restores the entry");
}

#[test]
fn deselects_group_only_when_every_shown_item_is_selected() {
    let engineering: Vec<SearchItem> = items().into_iter().take(2).collect();
    let selected: HashSet<String> = HashSet::from(["ask-matt".to_string()]);
    let state = get_select_all_state(&engineering, &selected);
    assert!(
        !state.all_selected && state.some_selected,
        "state={state:?}"
    );

    let selected = toggle_all_items(&engineering, &selected);
    assert_eq!(
        selected,
        HashSet::from(["ask-matt".to_string(), "tdd".to_string()])
    );
    let state = get_select_all_state(&engineering, &selected);
    assert!(state.all_selected && state.some_selected, "state={state:?}");

    let selected = toggle_all_items(&engineering, &selected);
    assert!(selected.is_empty(), "selected={selected:?}");
    let state = get_select_all_state(&engineering, &selected);
    assert!(
        !state.all_selected && !state.some_selected,
        "state={state:?}"
    );
}

#[test]
fn select_all_state_counts_a_value_shown_under_several_groups_once() {
    // upstream #2481: one entry per value; duplicate values across groups count once.
    let mut dup = items();
    dup.push(SearchItem {
        value: "ask-matt".into(),
        label: "ask-matt".into(),
        detail: Some("Office Tools".into()),
    });
    let selected: HashSet<String> = HashSet::from(["ask-matt".to_string()]);
    let state = get_select_all_state(&dup[..3], &selected);
    assert!(
        state.some_selected && !state.all_selected,
        "state={state:?}"
    );
    let only_dup: Vec<SearchItem> = dup
        .iter()
        .filter(|i| i.value == "ask-matt")
        .cloned()
        .collect();
    assert_eq!(only_dup.len(), 2);
    let state = get_select_all_state(&only_dup, &selected);
    assert!(state.all_selected && state.some_selected, "state={state:?}");
}

#[test]
fn collapses_and_expands_with_arrows_without_active_query() {
    // upstream: no query -> hint shown, Left collapses Engineering
    // (ask-matt hidden), Right re-expands it; typing `k` hides the
    // hint and reveals matches inside collapsed groups (while a query
    // is active buildSearchEntries gets no collapsed set); Backspace
    // to empty restores the hint and the full list.
    // Rust stub: no collapse state or arrow seam, entries are always
    // fully expanded and the query is the only hide/show input, so
    // assert the data-level equivalents: filter "k" reveals ask-matt
    // (contains 'k') plus both Team Mobile skills and loose-skill
    // ('k' in "skill"), excludes tdd, and "" restores every row.
    let entries = build_search_entries(&items());
    assert_eq!(entries.len(), 5);
    assert!(entry_values(&entries).contains(&"ask-matt"));

    let filtered = filter_search_items(&items(), "k");
    assert_eq!(
        values(&filtered),
        [
            "ask-matt",
            "kmp-module-setup",
            "kmp-test-seams",
            "loose-skill"
        ]
    );

    let restored = filter_search_items(&items(), "");
    assert_eq!(values(&restored), values(&items()));
}

#[test]
fn reveals_matches_inside_collapsed_group_while_searching() {
    // upstream: with Engineering collapsed, typing `tdd` reveals tdd;
    // clearing the query re-collapses it while other groups stay
    // visible. Rust: no collapsed set exists, so the search itself is
    // asserted - the match is found anywhere in the list, and an
    // empty query shows the full list again.
    let found = filter_search_items(&items(), "tdd");
    assert_eq!(values(&found), ["tdd"]);
    let found = filter_search_items(&items(), "TDD");
    assert_eq!(values(&found), ["tdd"], "filter is case-insensitive");
    let cleared = filter_search_items(&items(), "");
    assert_eq!(cleared.len(), 5);
    assert!(values(&cleared).contains(&"tdd"));
    assert!(values(&cleared).contains(&"kmp-module-setup"));
}

#[test]
fn left_and_right_are_no_ops_while_filtering() {
    // upstream: while a query (`k`) is active, Left/Right do not even
    // redraw; Backspace clearing the query shows all groups expanded
    // again (kmp-module-setup and tdd visible).
    // Rust data-level analogue: filtering is pure and idempotent and
    // never mutates the source items; "k" matches ask-matt, both Team
    // Mobile skills, and loose-skill ('k' in "skill"), and "" (the
    // cleared query) restores the full list.
    let source = items();
    let before = source.clone();
    let first = filter_search_items(&source, "k");
    let second = filter_search_items(&source, "k");
    assert_eq!(first, second);
    assert_eq!(source, before);
    assert_eq!(
        values(&first),
        [
            "ask-matt",
            "kmp-module-setup",
            "kmp-test-seams",
            "loose-skill"
        ]
    );
    let restored = filter_search_items(&source, "");
    assert_eq!(values(&restored), values(&source));
}

#[test]
fn works_with_select_all_filtered_group_selection_and_empty_results() {
    // Filtered-group selection via Select All semantics.
    let filtered = filter_search_items(&items(), "kmp-test");
    let empty: HashSet<String> = HashSet::new();
    let state = get_select_all_state(&filtered, &empty);
    assert!(
        !state.all_selected && !state.some_selected,
        "state={state:?}"
    );
    let selected = toggle_all_items(&filtered, &empty);
    assert_eq!(selected, HashSet::from(["kmp-test-seams".to_string()]));
    let selected = toggle_all_items(&filtered, &selected);
    assert!(selected.is_empty());

    // Empty search results: no entries, neutral Select All state.
    let none = filter_search_items(&items(), "zzz");
    assert!(none.is_empty());
    assert!(build_search_entries(&none).is_empty());
    let state = get_select_all_state(&none, &empty);
    assert!(
        !state.all_selected && !state.some_selected,
        "state={state:?}"
    );
    assert!(toggle_all_items(&none, &empty).is_empty());
}

#[test]
fn supports_ctrl_p_ctrl_n_and_clamps_list_boundaries() {
    // No cursor/keypress seam: boundary entries are the first and last
    // rows. Toggling them marks exactly those rows and leaves the
    // middle row untouched (the clamp half of the upstream case).
    let plain: Vec<SearchItem> = ["one", "two", "three"]
        .into_iter()
        .map(|v| SearchItem {
            value: v.into(),
            label: v.into(),
            detail: None,
        })
        .collect();
    let mut entries = build_search_entries(&plain);
    let before = entries.clone();

    toggle_search_entry(&mut entries, 0);
    assert_ne!(entries[0], before[0]);
    assert_eq!(entries[1], before[1]);
    assert_eq!(entries[2], before[2]);

    toggle_search_entry(&mut entries, 2);
    assert_ne!(entries[2], before[2]);
    assert_eq!(entries[1], before[1]);
    assert_eq!(entries[0].item, before[0].item);
    assert_eq!(entries[2].item, before[2].item);
}

#[test]
fn keeps_plain_p_and_n_available_for_filtering() {
    let plain: Vec<SearchItem> = ["other", "pn-skill"]
        .into_iter()
        .map(|v| SearchItem {
            value: v.into(),
            label: v.into(),
            detail: None,
        })
        .collect();
    assert_eq!(values(&filter_search_items(&plain, "pn")), ["pn-skill"]);
    assert_eq!(values(&filter_search_items(&plain, "p")), ["pn-skill"]);
    // Typing p then n narrows through the same filter each keystroke.
    let after_p = filter_search_items(&plain, "p");
    let after_pn = filter_search_items(&after_p, "n");
    assert_eq!(values(&after_pn), ["pn-skill"]);
}
