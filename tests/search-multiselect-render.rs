//!
//! upstream spies on `process.stdout.write` and emits keypresses on
//! `process.stdin` to assert frame behaviour: one write per redraw,
//! locked-section "Already included" text, the separate Select All
//! row and its `(n/total)` counter, and fitting the frame into a
//! 12-row viewport. The Rust stub (`src/ui/search_multiselect.rs`)
//! exposes only the pure data helpers - there is no stdout-write,
//! keypress, terminal-size or frame-fitting seam - so the cases are
//! asserted at the data level that decides those frames:
//!
//! - Locked-section matching is plain `filter_search_items` over the
//!   locked items (upstream renders `Already included: <labels>` when the
//!   locked matches are non-empty and no selectable item matches,
//!   else `No matches found`).
//! - Select All rendering/state is `get_select_all_state` +
//!   `toggle_all_items`; "rendered separately" is asserted as the
//!   entries list carrying exactly the selectable items (no pseudo
//!   Select All entry), and the upstream counters `(0/2)`, `(2/2)`, `(1/2)`
//!   are asserted as selected∩items counts driving the same states.
//! - Viewport fitting (`fitFrame`/detail-pane dropping) has no Rust
//!   function; the row arithmetic it consumes is
//!   `count_visual_rows_for_lines`, asserted with the upstream dimensions.
//! - One-write redraw counting is not expressible without a write
//!   seam; determinism/stability of the rebuilt entries and their
//!   visual row count is asserted instead, and documented here.
mod common;
use skills::ui::search_multiselect::{
    build_search_entries, count_visual_rows_for_lines, filter_search_items, format_detail_lines,
    get_select_all_state, toggle_all_items, SearchItem,
};
use std::collections::HashSet;

fn plain(value: &str) -> SearchItem {
    SearchItem {
        value: value.into(),
        label: value.into(),
        detail: None,
    }
}
fn labels(items: &[SearchItem]) -> Vec<&str> {
    items.iter().map(|i| i.label.as_str()).collect()
}

#[test]
fn redraws_the_prompt_in_one_terminal_write_after_navigation() {
    // upstream: after `down`, stdout.write is called exactly once (clear +
    // frame in a single write). Rust has no write/cursor seam; the
    // data-level invariants behind that write are asserted: rebuilding
    // entries for the next frame is deterministic, and the frame's
    // visual row count is stable across rebuilds.
    let items = vec![plain("one"), plain("two")];
    let first = build_search_entries(&items);
    let second = build_search_entries(&items);
    assert_eq!(first, second);
    let frame_lines: Vec<String> = first.iter().map(|e| e.left.clone()).collect();
    assert_eq!(frame_lines, ["one", "two"]);
    assert_eq!(count_visual_rows_for_lines(&frame_lines, Some(80)), 2);
    // Row count is stable across rebuilds (second frame, independently built).
    let second_lines: Vec<String> = second.iter().map(|e| e.left.clone()).collect();
    assert_eq!(count_visual_rows_for_lines(&second_lines, Some(80)), 2);
}

#[test]
fn reports_a_matching_locked_agent_as_already_included() {
    let locked = vec![
        SearchItem {
            value: "codex".into(),
            label: "Codex".into(),
            detail: None,
        },
        SearchItem {
            value: "opencode".into(),
            label: "OpenCode".into(),
            detail: None,
        },
    ];
    let selectable = vec![SearchItem {
        value: "cursor".into(),
        label: "Cursor".into(),
        detail: None,
    }];

    // upstream typing `codex`: frame contains `Already included: Codex` and
    // not `No matches found`.
    assert!(filter_search_items(&selectable, "codex").is_empty());
    assert_eq!(labels(&filter_search_items(&locked, "codex")), ["Codex"]);

    // upstream typing `codexzz`: frame contains `No matches found`.
    assert!(filter_search_items(&locked, "codexzz").is_empty());
    assert!(filter_search_items(&selectable, "codexzz").is_empty());

    // upstream submits and resolves to locked values + selection.
    let locked_values: Vec<&str> = locked.iter().map(|i| i.value.as_str()).collect();
    assert_eq!(locked_values, ["codex", "opencode"]);
}

#[test]
fn renders_select_all_separately_and_updates_it_as_skill_selection_changes() {
    let items = vec![plain("one"), plain("two")];
    // upstream initial frame: `Select All (0/2)` as its own row, followed by
    // a `─` separator line. Rust entries carry only selectable items.
    let entries = build_search_entries(&items);
    assert_eq!(entries.len(), 2);
    assert_eq!(
        entries
            .iter()
            .map(|e| e.item.value.as_str())
            .collect::<Vec<_>>(),
        ["one", "two"]
    );

    let selected: HashSet<String> = HashSet::new();
    let count = items.iter().filter(|i| selected.contains(&i.value)).count();
    assert_eq!(count, 0);
    let state = get_select_all_state(&items, &selected);
    assert!(
        !state.all_selected && !state.some_selected,
        "state={state:?}"
    );

    // upstream after space on Select All: `Select All (2/2)`.
    let selected = toggle_all_items(&items, &selected);
    assert_eq!(
        selected,
        HashSet::from(["one".to_string(), "two".to_string()])
    );
    assert_eq!(
        items.iter().filter(|i| selected.contains(&i.value)).count(),
        2
    );
    let state = get_select_all_state(&items, &selected);
    assert!(state.all_selected && state.some_selected, "state={state:?}");

    // upstream after down + space on `one`: `Select All (1/2)`.
    let mut selected = selected;
    selected.remove("one");
    assert_eq!(selected, HashSet::from(["two".to_string()]));
    assert_eq!(
        items.iter().filter(|i| selected.contains(&i.value)).count(),
        1
    );
    let state = get_select_all_state(&items, &selected);
    assert!(
        !state.all_selected && state.some_selected,
        "state={state:?}"
    );
}

#[test]
fn keeps_the_full_prompt_inside_a_short_terminal_viewport() {
    // upstream: rows=12, columns=80, 20 grouped skills, showDetail on: the
    // initial frame is 11 lines, contains `Select All (0/20)` and the
    // `↓` overflow hint, and drops the Description pane entirely.
    // Rust has no fitFrame/terminal-size seam; the row arithmetic the
    // frame fitter consumes is asserted directly at the upstream dimensions:
    // 20 short labels are 20 visual rows at 80 columns, a label twice
    // the width wraps to 2 rows, and format_detail_lines always
    // reserves exactly the requested pane height.
    let items: Vec<SearchItem> = (1..=20)
        .map(|i| SearchItem {
            value: format!("skill-{i}"),
            label: format!("skill-{i}"),
            detail: Some(format!("Description for skill {i}")),
        })
        .collect();
    let lines: Vec<String> = items.iter().map(|i| i.label.clone()).collect();
    assert_eq!(count_visual_rows_for_lines(&lines, Some(80)), 20);
    assert_eq!(count_visual_rows_for_lines(&["x".repeat(160)], Some(80)), 2);

    // The detail pane the upstream frame drops: format_detail_lines at the
    // upstream detail width (columns - 5 = 75) still reserves 2 lines.
    let detail = items[0].detail.as_deref();
    let pane = format_detail_lines(detail, 75, 2);
    assert_eq!(pane, ["Description for skill 1", ""]);

    // Select All counter data for the upstream `(0/20)` frame text.
    let state = get_select_all_state(&items, &HashSet::new());
    assert!(
        !state.all_selected && !state.some_selected,
        "state={state:?}"
    );
    assert_eq!(items.len(), 20);
}

// The rendered frame itself (#3262), against upstream's
// cli-preview/__snapshots__/prompt__search-multiselect-*.txt.
mod frame {
    use super::common::strip_ansi;
    use skills::skills::targets::{
        multiselect_answer, multiselect_frame, MultiselectFrame, PromptItem, PromptLockedSection,
    };

    const FOOTER: &str = "└  ↑↓ move · space toggle · ctrl+a all · enter confirm";

    fn item(value: &str, label: &str, hint: Option<&str>) -> PromptItem {
        PromptItem {
            value: value.into(),
            label: label.into(),
            hint: hint.map(str::to_string),
            ..Default::default()
        }
    }

    fn universal() -> PromptLockedSection {
        PromptLockedSection {
            title: "Universal (.agents/skills)".into(),
            items: vec![item("codex", "Codex", None), item("cursor", "Cursor", None)],
            hidden_count: 5,
        }
    }

    fn agents() -> Vec<PromptItem> {
        vec![
            item("claude-code", "Claude Code", Some(".claude/skills")),
            item("cline", "Cline", Some(".cline/skills")),
        ]
    }

    #[test]
    fn locked_agents_take_one_line_and_hints_are_aligned() {
        let items = agents();
        let locked = universal();
        let is_selected = |value: &str| value == "claude-code";
        let mut frame = MultiselectFrame {
            message: "Which agents do you want to install to?",
            items: &items,
            locked: Some(&locked),
            is_selected: &is_selected,
            query: "cl",
            cursor: 0,
            error: None,
            window: None,
        };
        assert_eq!(
            strip_ansi(&multiselect_frame(&frame).join("\n")),
            format!(
                "\
◆  Which agents do you want to install to?
│  ● Universal (.agents/skills) · Codex, Cursor +5 more
│  Search: cl{}
│
│ ❯ ● Claude Code  .claude/skills
│   ○ Cline        .cline/skills
│
│  7 universal + 1 selected
{FOOTER}",
                ' '
            )
        );
        frame.query = "";
        frame.window = Some(1..2);
        let text = strip_ansi(&multiselect_frame(&frame).join("\n"));
        assert!(text.contains("│  Search: Type to filter…\n"), "{text}");
        assert!(
            text.contains("│   ○ Cline  .cline/skills\n│  ↑ 1 more\n"),
            "{text}"
        );
        frame.query = "codex";
        frame.window = None;
        let text = strip_ansi(&multiselect_frame(&frame).join("\n"));
        assert!(text.contains("│  Already included: Codex\n"), "{text}");
    }

    #[test]
    fn a_required_prompt_explains_why_enter_did_nothing() {
        let items = [item("a", "alpha", None)];
        let frame = |error, selected: bool| {
            let is_selected = |_: &str| selected;
            strip_ansi(
                &multiselect_frame(&MultiselectFrame {
                    message: "Select skills",
                    items: &items,
                    locked: None,
                    is_selected: &is_selected,
                    query: "",
                    cursor: 0,
                    error,
                    window: None,
                })
                .join("\n"),
            )
        };
        let text = frame(Some("Select at least one option"), false);
        assert!(text.starts_with("▲  Select skills\n"), "{text}");
        assert!(
            text.ends_with("○ alpha\n└  Select at least one option"),
            "{text}"
        );
        let text = frame(None, true);
        assert!(text.starts_with("◆  Select skills\n"), "{text}");
        assert!(
            text.ends_with(&format!("│\n│  Selected: alpha\n{FOOTER}")),
            "{text}"
        );
    }

    #[test]
    fn the_answer_counts_locked_agents_instead_of_listing_them() {
        let items = agents();
        let mut locked = universal();
        let answer = |locked: Option<&PromptLockedSection>, value: &'static str| {
            let lines =
                multiselect_answer("Agents", &items, locked, &|candidate| candidate == value);
            strip_ansi(&lines.join("\n"))
        };
        assert_eq!(
            answer(Some(&locked), "claude-code"),
            "◇  Agents\n│  Universal (7) + Claude Code"
        );
        assert_eq!(answer(Some(&locked), ""), "◇  Agents\n│  Universal (7)");
        assert_eq!(answer(None, "cline"), "◇  Agents\n│  Cline");
        locked.hidden_count = 0;
        assert_eq!(answer(Some(&locked), ""), "◇  Agents\n│  Codex, Cursor");
    }
}
