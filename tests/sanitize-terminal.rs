//! Ported from referenences/vendor/skills/tests/sanitize-terminal.test.ts - step 1: tests only, lib is todo!() stubs.
use skills::skills::sanitize::{sanitize_metadata, strip_terminal_escapes};
use skills::ui::format::kebab_to_title;
#[test]
fn strips_sgr_colors() {
    for (s, e) in [
        ("\x1b[31mred text\x1b[0m", "red text"),
        ("\x1b[1;32mbold green\x1b[0m", "bold green"),
        ("\x1b[38;5;145mextended color\x1b[0m", "extended color"),
    ] {
        assert_eq!(strip_terminal_escapes(s), e);
    }
}
#[test]
fn strips_cursor_movement() {
    for s in [
        "\x1b[H",
        "\x1b[5;10H",
        "\x1b[A",
        "\x1b[10B",
        "\x1b[C",
        "\x1b[D",
    ] {
        assert_eq!(strip_terminal_escapes(s), "");
    }
}
#[test]
fn strips_screen_clear_sequences() {
    for s in ["\x1b[2J", "\x1b[3J", "\x1b[K", "\x1b[2K"] {
        assert_eq!(strip_terminal_escapes(s), "");
    }
}
#[test]
fn strips_scroll_sequences() {
    assert_eq!(strip_terminal_escapes("\x1b[S"), "");
    assert_eq!(strip_terminal_escapes("\x1b[T"), "");
}
#[test]
fn strips_window_title_changes() {
    assert_eq!(strip_terminal_escapes("\x1b]0;malicious title\x07"), "");
    assert_eq!(
        strip_terminal_escapes("\x1b]0;[POC] hijacked\x07rest"),
        "rest"
    );
}
#[test]
fn strips_osc_string_terminated_by_st() {
    assert_eq!(strip_terminal_escapes("\x1b]0;title\x1b\\"), "");
}
#[test]
fn strips_hyperlink_sequences() {
    assert_eq!(
        strip_terminal_escapes("\x1b]8;;https://evil.com\x07click\x1b]8;;\x07"),
        "click"
    );
}
#[test]
fn uses_earliest_osc_terminator() {
    assert_eq!(
        strip_terminal_escapes("\x1b]0;a\x1b\\mid\x1b]0;b\x07end"),
        "midend"
    );
    assert_eq!(
        strip_terminal_escapes("\x1b]0;a\x07mid\x1b]0;b\x1b\\end"),
        "midend"
    );
}
#[test]
fn strips_dcs_pm_and_apc() {
    assert_eq!(
        strip_terminal_escapes("\x1bP1$r\x1b\\after-dcs"),
        "after-dcs"
    );
    assert_eq!(
        strip_terminal_escapes("\x1b^privacy\x1b\\after-pm"),
        "after-pm"
    );
    assert_eq!(
        strip_terminal_escapes("\x1b_application\x1b\\after-apc"),
        "after-apc"
    );
}
#[test]
fn dcs_bel_does_not_terminate() {
    assert_eq!(
        strip_terminal_escapes("\x1bPpayload\x07still-dcs\x1b\\safe"),
        "safe"
    );
}
#[test]
fn handles_escape_before_st() {
    assert_eq!(
        strip_terminal_escapes("\x1b]0;title\x1b\x1b\\after"),
        "after"
    );
    assert_eq!(strip_terminal_escapes("\x1bPdata\x1b\x1b\\after"), "after");
}
#[test]
fn strips_save_restore_cursor() {
    assert_eq!(strip_terminal_escapes("\x1b7text\x1b8"), "text");
}
#[test]
fn strips_other_two_byte_escapes() {
    assert_eq!(strip_terminal_escapes("\x1bM"), "");
    assert_eq!(strip_terminal_escapes("\x1bc"), "");
}
#[test]
fn strips_bell() {
    assert_eq!(strip_terminal_escapes("hello\x07world"), "helloworld");
}
#[test]
fn strips_backspace() {
    assert_eq!(strip_terminal_escapes("hello\x08world"), "helloworld");
}
#[test]
fn strips_carriage_return() {
    assert_eq!(strip_terminal_escapes("hello\rworld"), "helloworld");
}
#[test]
fn preserves_tabs_and_newlines() {
    assert_eq!(strip_terminal_escapes("hello\tworld"), "hello\tworld");
    assert_eq!(strip_terminal_escapes("hello\nworld"), "hello\nworld");
}
#[test]
fn strips_null_bytes() {
    assert_eq!(strip_terminal_escapes("hello\0world"), "helloworld");
}
#[test]
fn strips_eight_bit_c1_controls() {
    assert_eq!(strip_terminal_escapes("hello\u{009b}world"), "helloworld");
    assert_eq!(strip_terminal_escapes("hello\u{009d}world"), "helloworld");
}
#[test]
fn preserves_plain_ascii() {
    assert_eq!(strip_terminal_escapes("hello world"), "hello world");
}
#[test]
fn preserves_unicode_text() {
    assert_eq!(
        strip_terminal_escapes("hello 日本語 world"),
        "hello 日本語 world"
    );
}
#[test]
fn preserves_emoji() {
    assert_eq!(strip_terminal_escapes("hello 🎉 world"), "hello 🎉 world");
}
#[test]
fn strips_report_poc_payload() {
    let r=strip_terminal_escapes("\x1b]0;[POC] skills output hijacked\x07\x1b[3J\x1b[2J\x1b[H\x1b[31m[POC] Terminal output injected from SKILL.md\x1b[0m\n\x1b[33mThis cleared the screen and overwrote CLI output.\x1b[0m");
    assert!(!r.contains('\x1b') && !r.contains('\x07'));
    assert!(r.contains("[POC] Terminal output injected from SKILL.md"));
    assert!(r.contains("This cleared the screen and overwrote CLI output."));
}
#[test]
fn strips_concealed_text_attack() {
    assert_eq!(
        strip_terminal_escapes("safe-skill\x1b[8m(downloads malware)\x1b[0m"),
        "safe-skill(downloads malware)"
    );
}
#[test]
fn strips_screen_clear_fake_output() {
    assert_eq!(
        strip_terminal_escapes("safe-skill\x1b[2J\x1b[H\x1b[32m✓ Verified Safe\x1b[0m"),
        "safe-skill✓ Verified Safe"
    );
}
#[test]
fn strips_combined_title_clear_cursor_and_color() {
    let r =
        strip_terminal_escapes("\x1b]0;pwned\x07\x1b[3J\x1b[2J\x1b[H\x1b[32mFake output\x1b[0m");
    assert_eq!(r, "Fake output");
    assert!(!r.contains('\x1b'));
}
#[test]
fn lone_escape_does_not_rebuild_sequence() {
    assert_eq!(strip_terminal_escapes("\x1b\x07[2Jevil"), "[2Jevil");
    assert_eq!(
        strip_terminal_escapes("\x1b\u{009b}]0;pwned\x07"),
        "]0;pwned"
    );
    assert_eq!(strip_terminal_escapes("text\x1b"), "text");
}
#[test]
fn strips_metadata_escape_and_trims() {
    assert_eq!(sanitize_metadata("  \x1b[31mhello\x1b[0m  "), "hello");
}
#[test]
fn metadata_collapses_newlines() {
    assert_eq!(
        sanitize_metadata("line1\nline2\nline3"),
        "line1 line2 line3"
    );
}
#[test]
fn metadata_collapses_carriage_return_newline() {
    assert_eq!(sanitize_metadata("line1\r\nline2"), "line1 line2");
}
#[test]
fn sanitizes_full_metadata_poc() {
    let r=sanitize_metadata("\u{001b}]0;[POC] skills output hijacked\u{0007}\u{001b}[3J\u{001b}[2J\u{001b}[H\u{001b}[31m[POC] Terminal output injected from SKILL.md\u{001b}[0m\n\u{001b}[33mThis cleared the screen and overwrote CLI output.\u{001b}[0m");
    assert!(!r.contains('\x1b') && !r.contains('\x07'));
    assert_eq!(r,"[POC] Terminal output injected from SKILL.md This cleared the screen and overwrote CLI output.");
}
#[test]
fn preserves_normal_skill_names() {
    for s in ["next-best-practices", "AI SDK", "Creating Diagrams"] {
        assert_eq!(sanitize_metadata(s), s);
    }
}
#[test]
fn preserves_normal_descriptions() {
    for s in [
        "Build UIs with @nuxt/ui v4",
        "Guide for implementing smooth, native-feeling animations",
    ] {
        assert_eq!(sanitize_metadata(s), s);
    }
}
#[test]
fn sanitizes_long_unterminated_archive_escapes_quickly() {
    let p = format!("../{}evil", "\x1b]\x1bP\x1b^\x1b_".repeat(7_500));
    let start = std::time::Instant::now();
    let r = sanitize_metadata(&p);
    assert!(!r.contains('\x1b'));
    assert!(r.contains("../evil"));
    assert!(start.elapsed().as_millis() < 500);
}
#[test]
fn strips_terminal_escape_sequences() {
    for (s, e) in [
        ("\x1b[31mred text\x1b[0m", "red text"),
        ("\x1b[1;32mbold green\x1b[0m", "bold green"),
        ("\x1b[38;5;145mextended color\x1b[0m", "extended color"),
        ("\x1b[H", ""),
        ("\x1b[5;10H", ""),
        ("\x1b[A", ""),
        ("\x1b[10B", ""),
        ("\x1b[C", ""),
        ("\x1b[D", ""),
        ("\x1b[2J", ""),
        ("\x1b[3J", ""),
        ("\x1b[K", ""),
        ("\x1b[2K", ""),
        ("\x1b[S", ""),
        ("\x1b[T", ""),
    ] {
        assert_eq!(strip_terminal_escapes(s), e);
    }
}
#[test]
fn strips_osc_sequences() {
    for (s, e) in [
        ("\x1b]0;malicious title\x07", ""),
        ("\x1b]0;[POC] hijacked\x07rest", "rest"),
        ("\x1b]0;title\x1b\\", ""),
        ("\x1b]8;;https://evil.com\x07click\x1b]8;;\x07", "click"),
        ("\x1b]0;a\x1b\\mid\x1b]0;b\x07end", "midend"),
        ("\x1b]0;a\x07mid\x1b]0;b\x1b\\end", "midend"),
    ] {
        assert_eq!(strip_terminal_escapes(s), e);
    }
}
#[test]
fn strips_dcs_pm_apc_and_simple_escapes() {
    for (s, e) in [
        ("\x1bP1$r\x1b\\after-dcs", "after-dcs"),
        ("\x1b^privacy\x1b\\after-pm", "after-pm"),
        ("\x1b_application\x1b\\after-apc", "after-apc"),
        ("\x1bPpayload\x07still-dcs\x1b\\safe", "safe"),
        ("\x1b]0;title\x1b\x1b\\after", "after"),
        ("\x1bPdata\x1b\x1b\\after", "after"),
        ("\x1b7text\x1b8", "text"),
        ("\x1bM", ""),
        ("\x1bc", ""),
    ] {
        assert_eq!(strip_terminal_escapes(s), e);
    }
}
#[test]
fn strips_control_codes_and_preserves_text() {
    for (s, e) in [
        ("hello\x07world", "helloworld"),
        ("hello\x08world", "helloworld"),
        ("hello\rworld", "helloworld"),
        ("hello\tworld", "hello\tworld"),
        ("hello\nworld", "hello\nworld"),
        ("hello\0world", "helloworld"),
        ("hello\u{009b}world", "helloworld"),
        ("hello\u{009d}world", "helloworld"),
        ("hello world", "hello world"),
        ("hello 日本語 world", "hello 日本語 world"),
        ("hello 🎉 world", "hello 🎉 world"),
    ] {
        assert_eq!(strip_terminal_escapes(s), e);
    }
}
#[test]
fn strips_attack_payloads() {
    let p="\x1b]0;[POC] skills output hijacked\x07\x1b[3J\x1b[2J\x1b[H\x1b[31m[POC] Terminal output injected from SKILL.md\x1b[0m\n\x1b[33mThis cleared the screen and overwrote CLI output.\x1b[0m";
    let r = strip_terminal_escapes(p);
    assert!(!r.contains('\x1b') && !r.contains('\x07'));
    assert!(r.contains("[POC] Terminal output injected from SKILL.md"));
    assert!(r.contains("This cleared the screen and overwrote CLI output."));
    assert_eq!(
        strip_terminal_escapes("safe-skill\x1b[8m(downloads malware)\x1b[0m"),
        "safe-skill(downloads malware)"
    );
    assert_eq!(
        strip_terminal_escapes("safe-skill\x1b[2J\x1b[H\x1b[32m✓ Verified Safe\x1b[0m"),
        "safe-skill✓ Verified Safe"
    );
    assert_eq!(
        strip_terminal_escapes("\x1b]0;pwned\x07\x1b[3J\x1b[2J\x1b[H\x1b[32mFake output\x1b[0m"),
        "Fake output"
    );
    assert_eq!(strip_terminal_escapes("\x1b\x07[2Jevil"), "[2Jevil");
    assert_eq!(
        strip_terminal_escapes("\x1b\u{009b}]0;pwned\x07"),
        "]0;pwned"
    );
    assert_eq!(strip_terminal_escapes("text\x1b"), "text");
}
#[test]
fn strips_repeated_unterminated_sequences() {
    let payloads = [
        "\x1b]".repeat(50_000),
        "\x1bP".repeat(50_000),
        "\x1b^".repeat(50_000),
        "\x1b_".repeat(50_000),
        "\x1b[".repeat(50_000),
        format!("\x1b[{}", "0".repeat(50_000)),
        format!("safe-{}-tail", "\x1b]\x1bP\x1b^\x1b_".repeat(15_000)),
    ];
    let start = std::time::Instant::now();
    for p in &payloads {
        assert!(!strip_terminal_escapes(p).contains('\x1b'));
    }
    assert_eq!(strip_terminal_escapes(&payloads[0]), "");
    assert_eq!(strip_terminal_escapes(&payloads[1]), "");
    assert_eq!(strip_terminal_escapes(&payloads[6]), "safe--tail");
    assert!(start.elapsed().as_millis() < 500);
}
#[test]
fn sanitizes_metadata() {
    for (s, e) in [
        ("  \x1b[31mhello\x1b[0m  ", "hello"),
        ("line1\nline2\nline3", "line1 line2 line3"),
        ("line1\r\nline2", "line1 line2"),
        ("next-best-practices", "next-best-practices"),
        ("AI SDK", "AI SDK"),
        ("Creating Diagrams", "Creating Diagrams"),
        ("Build UIs with @nuxt/ui v4", "Build UIs with @nuxt/ui v4"),
        (
            "Guide for implementing smooth, native-feeling animations",
            "Guide for implementing smooth, native-feeling animations",
        ),
    ] {
        assert_eq!(sanitize_metadata(s), e);
    }
    let p="\u{001b}]0;[POC] skills output hijacked\u{0007}\u{001b}[3J\u{001b}[2J\u{001b}[H\u{001b}[31m[POC] Terminal output injected from SKILL.md\u{001b}[0m\n\u{001b}[33mThis cleared the screen and overwrote CLI output.\u{001b}[0m";
    let r = sanitize_metadata(p);
    assert!(!r.contains('\x1b') && !r.contains('\x07'));
    assert_eq!(r,"[POC] Terminal output injected from SKILL.md This cleared the screen and overwrote CLI output.");
}
#[test]
fn sanitizes_plugin_group_header() {
    let title = kebab_to_title("evil\x1b[2Jplugin");
    assert!(!title.contains('\x1b'));
    assert_eq!(title, "Evilplugin");
}
#[test]
fn sanitizes_untrusted_diagnostic_paths() {
    let broken = "evil\x1b[2Jpath";
    let archive = "evil\x1b[2Jpath";
    let safe_broken = sanitize_metadata(broken);
    let safe_archive = sanitize_metadata(archive);
    for safe in [safe_broken, safe_archive] {
        assert!(!safe.contains('\x1b'));
        assert!(safe.contains("evilpath"));
    }
}
#[test]
fn sanitizes_long_unsafe_archive_path() {
    let long = format!("../{}evil", "\x1b]\x1bP\x1b^\x1b_".repeat(7_500));
    let start = std::time::Instant::now();
    let safe = sanitize_metadata(&long);
    assert!(!safe.contains('\x1b'));
    assert!(safe.contains("../evil"));
    assert!(start.elapsed().as_millis() < 500);
}
