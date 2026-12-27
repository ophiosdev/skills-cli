//!
//! upstream drives clack `select`/`multiselect`/`confirm` with a fake
//! PassThrough stream and asserts the Ctrl+N/Ctrl+P/arrow keybinding
//! normalization performed by `configurePromptKeybindings`. The Rust
//! stub has no input/cleanup seam (`configure_prompt_keybindings()`
//! takes no stream and returns `()`), and clack prompts have no Rust
//! counterpart, so those two upstream cases have no expressible Rust analogue
//! and are dropped. What the stub does expose is the pure rendering
//! surface, asserted here against the upstream literals:
//! `confirmation_lines`, `security_note`, `agent_detected_note`,
//! `error_outro` (and their siblings `confirmation_note` /
//! `diagnostic_detail`, which share the same stub shape).
//!
//! upstream rendering facts asserted (color-independent substrings, because
//! the clack/pc styling around them is TTY/env dependent):
//! - `confirmationLines(title, lines)` prints the title then each line
//!   (`log.info(title)` + `log.message(line)`), or, in quiet mode,
//!   `[title, ...lines].join('\n')` to stderr. The Rust pure form
//!   returns the line vector verbatim, asserted exactly.
//! - `securityNote(message, title)` shows a note titled `title` with
//!   body `message` (stderr in quiet mode).
//! - `agentDetectedNote(name, action)` logs
//!   `` `${name}` Agent detected — ${action} non-interactively``
//!   (name wrapped in bgCyan/black/bold pc styling).
//! - `errorOutro(message)` renders the outro with `message`.
//! - `diagnosticDetail(message)` / `confirmationNote(message, title, required)`
//!   surface the message (and title) verbatim.
use skills::ui::prompts::{
    agent_detected_note, confirmation_lines, confirmation_note, diagnostic_detail, error_outro,
    is_in_clack_flow, security_note, with_clack_warnings,
};

#[test]
fn confirmation_lines_returns_title_then_each_line_verbatim() {
    // upstream non-quiet: log.info(title), then log.message for each line.
    // upstream quiet: console.error([title, ...lines].join('\n')).
    let lines = vec!["target-one".to_string(), "target-two".to_string()];
    assert_eq!(
        confirmation_lines("Installation Summary", &lines),
        ["Installation Summary", "target-one", "target-two"]
    );
}

#[test]
fn confirmation_lines_with_no_lines_is_the_title_only() {
    assert_eq!(
        confirmation_lines("Removal targets", &[]),
        ["Removal targets"]
    );
}

#[test]
fn security_note_surfaces_title_and_message() {
    let rendered = security_note(
        "2 skills were flagged by security audits.",
        "Security check",
    );
    assert!(rendered.contains("Security check"), "rendered={rendered:?}");
    assert!(
        rendered.contains("2 skills were flagged by security audits."),
        "rendered={rendered:?}"
    );
}

#[test]
fn agent_detected_note_installing_literal() {
    for name in ["Claude Code", "Cursor"] {
        let rendered = agent_detected_note(name, "installing");
        assert!(rendered.contains(name), "name={name} rendered={rendered:?}");
        assert!(
            rendered.contains("Agent detected — installing non-interactively"),
            "name={name} rendered={rendered:?}"
        );
    }
}

#[test]
fn agent_detected_note_removing_literal() {
    let rendered = agent_detected_note("Codex", "removing");
    assert!(rendered.contains("Codex"), "rendered={rendered:?}");
    assert!(
        rendered.contains("Agent detected — removing non-interactively"),
        "rendered={rendered:?}"
    );
}

#[test]
fn error_outro_surfaces_the_message_verbatim() {
    let rendered = error_outro("Installation failed");
    assert!(
        rendered.contains("Installation failed"),
        "rendered={rendered:?}"
    );
    // The message is the whole payload: no decoration beyond it is
    // required for the upstream `prompts.outro(message)` observable.
    assert!(
        rendered.ends_with("Installation failed"),
        "rendered={rendered:?}"
    );
}

#[test]
fn diagnostic_detail_and_confirmation_note_surface_message_and_title() {
    let detail = diagnostic_detail("details about the failure");
    assert!(
        detail.contains("details about the failure"),
        "detail={detail:?}"
    );

    let note = confirmation_note("These targets will be removed.", "Confirm removal", true);
    assert!(note.contains("Confirm removal"), "note={note:?}");
    assert!(
        note.contains("These targets will be removed."),
        "note={note:?}"
    );
}

#[test]
fn with_clack_warnings_sets_flow_scope_and_restores_after() {
    assert!(!is_in_clack_flow());
    let inside = with_clack_warnings(is_in_clack_flow);
    assert!(inside);
    assert!(!is_in_clack_flow());
    // Nested calls keep the flow without disturbing the outer scope.
    let nested = with_clack_warnings(|| {
        let inner = with_clack_warnings(is_in_clack_flow);
        (inner, is_in_clack_flow())
    });
    assert_eq!(nested, (true, true));
    assert!(!is_in_clack_flow());
}

#[test]
fn error_outro_indents_multiline_continuation_lines() {
    let rendered = error_outro("first line\nsecond line\n\nfourth");
    assert!(rendered.contains("first line"), "{rendered:?}");
    assert!(rendered.contains("\n   second line"), "{rendered:?}");
    assert!(
        rendered.contains("\n\nfourth") || rendered.contains("\n   fourth"),
        "{rendered:?}"
    );
}
