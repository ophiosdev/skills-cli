//! Mirrors `src/ui/color`: the single place deciding whether the CLI
//! emits terminal escape codes.
//!
//! The upstream constants are computed once from `colorEnabled` at import time.
//! Rust `const &str` cannot re-read the environment, so the palette
//! constants hold the enabled codes; gated output must go through [`Pc`]
//! (or check [`color_enabled`]) — see `src/ui/color.test`.
//! Cursor/line control (`CLEAR_LINE`) stays empty outside the palette:
//! it only makes sense on a real TTY and interactive prompts emit their
//! own cursor sequences.

use std::fmt;
use std::io::IsTerminal;

fn env_nonempty(name: &str) -> bool {
    std::env::var_os(name).is_some_and(|v| !v.is_empty())
}

fn argv_contains(flag: &str) -> bool {
    std::env::args().any(|arg| arg == flag)
}

/// picocolors' rule minus its "always on for win32" shortcut:
/// `NO_COLOR`/`--no-color` disable; `FORCE_COLOR`/`--color`/`CI` enable;
/// otherwise stdout must be a TTY with `TERM != dumb`.
/// Evaluated per call (upstream evaluates once at import; the Rust tests mutate
/// the process environment between calls).
pub fn color_enabled() -> bool {
    if env_nonempty("NO_COLOR") || argv_contains("--no-color") {
        return false;
    }
    if env_nonempty("FORCE_COLOR") || argv_contains("--color") || env_nonempty("CI") {
        return true;
    }
    std::io::stdout().is_terminal() && std::env::var("TERM").ok().as_deref() != Some("dumb")
}

fn wrap(code: &str, s: &str) -> String {
    if color_enabled() {
        format!("\u{1b}[{code}m{s}\u{1b}[0m")
    } else {
        s.to_string()
    }
}

/// The gated picocolors surface (`pc` in upstream).
#[derive(Debug, Clone, Copy, Default)]
pub struct Pc;

impl Pc {
    pub fn reset(&self, s: &str) -> String {
        wrap("0", s)
    }
    pub fn bold(&self, s: &str) -> String {
        wrap("1", s)
    }
    pub fn dim(&self, s: &str) -> String {
        wrap("2", s)
    }
    pub fn italic(&self, s: &str) -> String {
        wrap("3", s)
    }
    pub fn underline(&self, s: &str) -> String {
        wrap("4", s)
    }
    pub fn inverse(&self, s: &str) -> String {
        wrap("7", s)
    }
    pub fn strikethrough(&self, s: &str) -> String {
        wrap("9", s)
    }
    pub fn black(&self, s: &str) -> String {
        wrap("30", s)
    }
    pub fn red(&self, s: &str) -> String {
        wrap("31", s)
    }
    pub fn green(&self, s: &str) -> String {
        wrap("32", s)
    }
    pub fn yellow(&self, s: &str) -> String {
        wrap("33", s)
    }
    pub fn blue(&self, s: &str) -> String {
        wrap("34", s)
    }
    pub fn magenta(&self, s: &str) -> String {
        wrap("35", s)
    }
    pub fn cyan(&self, s: &str) -> String {
        wrap("36", s)
    }
    pub fn white(&self, s: &str) -> String {
        wrap("37", s)
    }
    pub fn gray(&self, s: &str) -> String {
        wrap("90", s)
    }
    pub fn bg_black(&self, s: &str) -> String {
        wrap("40", s)
    }
    pub fn bg_red(&self, s: &str) -> String {
        wrap("41", s)
    }
    pub fn bg_green(&self, s: &str) -> String {
        wrap("42", s)
    }
    pub fn bg_yellow(&self, s: &str) -> String {
        wrap("43", s)
    }
    pub fn bg_blue(&self, s: &str) -> String {
        wrap("44", s)
    }
    pub fn bg_magenta(&self, s: &str) -> String {
        wrap("45", s)
    }
    pub fn bg_cyan(&self, s: &str) -> String {
        wrap("46", s)
    }
    pub fn bg_white(&self, s: &str) -> String {
        wrap("47", s)
    }
}

pub const PC: Pc = Pc;

// Enabled-palette constants (upstream `sgr(...)` values when color is on).
// Prefer `PC` for pipe-safe styled output. These types also implement
// `Display` gated on `color_enabled()` at print time, matching upstream
// (pipe output carries no escapes unless color is forced/has CI set).
#[derive(Debug, Clone, Copy)]
pub struct Code(pub &'static str);
impl fmt::Display for Code {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if color_enabled() {
            f.write_str(self.0)
        } else {
            Ok(())
        }
    }
}
pub const RESET: Code = Code("\u{1b}[0m");
pub const BOLD: Code = Code("\u{1b}[1m");
/// 256-color gray for secondary text (upstream `DIM`, not picocolors dim `2`).
pub const DIM: Code = Code("\u{1b}[38;5;102m");
/// 256-color lighter gray for primary text.
pub const TEXT: Code = Code("\u{1b}[38;5;145m");
pub const CYAN: Code = Code("\u{1b}[36m");
pub const YELLOW: Code = Code("\u{1b}[33m");
/// 256-color middle grays (lighter -> darker) for the logo gradient.
pub const GRAYS: &[Code] = &[
    Code("\u{1b}[38;5;250m"),
    Code("\u{1b}[38;5;248m"),
    Code("\u{1b}[38;5;245m"),
    Code("\u{1b}[38;5;243m"),
    Code("\u{1b}[38;5;240m"),
    Code("\u{1b}[38;5;238m"),
];
/// Returns the cursor to column 0 and erases the line; empty when not a
/// TTY in upstream (even when color is forced). Display-gated on stdout TTY.
#[derive(Debug, Clone, Copy)]
pub struct ClearLine;
impl fmt::Display for ClearLine {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        if std::io::stdout().is_terminal() {
            f.write_str("\r\u{1b}[K")
        } else {
            Ok(())
        }
    }
}
pub const CLEAR_LINE: ClearLine = ClearLine;
/// Spinner cursor hide/show (clack emits these even in pipes).
pub const HIDE_CURSOR: &str = "\u{1b}[?25l";
pub const SHOW_CURSOR: &str = "\u{1b}[?25h";
