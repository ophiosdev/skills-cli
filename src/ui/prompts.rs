//! Mirrors `src/ui/prompts`.
//!
//! upstream drives clack prompts and uses `AsyncLocalStorage` for quiet mode.
//! The Rust stub exposes the pure rendering surface returning strings
//! (callers print them); quiet mode is a thread-local flag. Interactive
//! clack prompts have no counterpart here — `configure_prompt_keybindings`
//! is a no-op (no input stream seam on the stub signature).
//!
//! Rendering matches @clack/prompts pipe-mode output: `log.info` is
//! `│` + `●  {msg}`, `log.message` is `│` + `│  {msg}`, `note` draws the
//! `◇ Title ─╮ … ├─╯` box, `outro` is `│` + `└  {msg}`. Symbols go
//! through `PC`, so pipes stay plain unless color is forced.

use crate::types::Spinner;
use std::cell::Cell;

// Process-global (not thread-local): quiet runs span worker threads, and
// the upstream stdout→stderr swap is process-wide too.
static QUIET: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Informational output is suppressed in quiet mode; prompts and
/// diagnostics remain visible.
pub fn is_quiet() -> bool {
    QUIET.load(std::sync::atomic::Ordering::SeqCst)
}

thread_local! {
    static CLACK_FLOW: Cell<bool> = const { Cell::new(false) };
}

pub fn is_in_clack_flow() -> bool {
    CLACK_FLOW.with(|c| c.get())
}

struct ClackFlowGuard(bool);
impl Drop for ClackFlowGuard {
    fn drop(&mut self) {
        CLACK_FLOW.with(|c| c.set(self.0));
    }
}

fn eprint_clack_log(symbol: &str, message: &str) {
    use crate::ui::color::PC;
    let mut lines = message.lines();
    let first = lines.next().unwrap_or("");
    eprintln!("{}\n{}  {first}", PC.gray("│"), symbol);
    for line in lines {
        eprintln!("{}  {line}", PC.gray("│"));
    }
}

/// Route `warn()` diagnostics into Clack's `│` rail on stderr (upstream
/// `withClackWarnings`).
pub fn with_clack_warnings<T>(f: impl FnOnce() -> T) -> T {
    if is_in_clack_flow() {
        return f();
    }
    let previous = CLACK_FLOW.with(|c| {
        let prev = c.get();
        c.set(true);
        prev
    });
    let _guard = ClackFlowGuard(previous);
    let result = crate::diagnostics::with_warning_handler(
        |warning| {
            eprint_clack_log(
                &crate::ui::color::PC.yellow("▲"),
                &crate::diagnostics::format_error(warning),
            )
        },
        || Ok(f()),
    );
    match result {
        Ok(v) => v,
        Err(_) => unreachable!("clack warnings closure always returns Ok"),
    }
}

/// Multiline detail inside Clack's `│` rail on stderr (`p.log.message`).
pub fn clack_warn_detail(message: &str) {
    use crate::ui::color::PC;
    eprint_clack_log(&PC.gray("│"), message);
}

pub(crate) fn indent_outro(message: &str) -> String {
    if !message.contains('\n') {
        return message.to_string();
    }
    message
        .split('\n')
        .enumerate()
        .map(|(index, line)| {
            if index == 0 || line.is_empty() {
                line.to_string()
            } else {
                format!("   {line}")
            }
        })
        .collect::<Vec<_>>()
        .join("\n")
}

struct QuietGuard(bool);
impl Drop for QuietGuard {
    fn drop(&mut self) {
        QUIET.store(self.0, std::sync::atomic::Ordering::SeqCst);
    }
}

/// Run one CLI command with informational output disabled, without
/// changing API calls.
pub fn with_quiet_output<T>(f: impl FnOnce() -> T) -> T {
    let previous = QUIET.swap(true, std::sync::atomic::Ordering::SeqCst);
    let _guard = QuietGuard(previous);
    f()
}

pub fn silent_spinner() -> Spinner {
    Spinner
}

pub fn log_info(message: &str) {
    if !is_quiet() {
        println!("{message}");
    }
}

/// clack `log.info`: guide line, then `●  {message}` (continuation
/// lines get the guide treatment). No trailing newline; callers add it.
/// clack `log.message`: guide line, then `│  {message}`.
fn clack_message(message: &str) -> String {
    use crate::ui::color::PC;
    use std::fmt::Write as _;
    let mut lines = message.lines();
    let first = lines.next().unwrap_or("");
    let mut out = format!("{}\n{}  {first}", PC.gray("│"), PC.gray("│"));
    for line in lines {
        // Writing to a String is infallible.
        let _ = write!(out, "\n{}  {line}", PC.gray("│"));
    }
    out
}

pub fn error_outro(message: &str) -> String {
    use crate::ui::color::PC;
    format!(
        "{}\n{}  {}",
        PC.gray("│"),
        PC.gray("└"),
        indent_outro(message)
    )
}

pub fn diagnostic_detail(message: &str) -> String {
    clack_message(message)
}

fn note(message: &str, title: &str) -> String {
    use crate::ui::color::PC;
    use std::fmt::Write as _;
    let body: Vec<&str> = if message.is_empty() {
        vec![""]
    } else {
        message.lines().collect()
    };
    let title_w = title.chars().count();
    let body_w = body.iter().map(|l| l.chars().count()).max().unwrap_or(0);
    let total = title_w.max(body_w) + 6;
    let bar = PC.gray("│");
    let dashes = total.saturating_sub(title_w + 5);
    let mut out = format!(
        "{bar}\n{}  {title} {}",
        PC.green("◇"),
        PC.gray(&format!("{}╮", "─".repeat(dashes)))
    );
    let blank = format!(
        "{bar}{}{}",
        " ".repeat(total.saturating_sub(2)),
        PC.gray("│")
    );
    // Writing to a String is infallible.
    let _ = write!(out, "\n{blank}");
    for line in &body {
        let pad = total.saturating_sub(line.chars().count() + 4);
        let _ = write!(out, "\n{bar}  {line}{}{}", " ".repeat(pad), PC.gray("│"));
    }
    let _ = write!(
        out,
        "\n{blank}\n{}",
        PC.gray(&format!("├{}╯", "─".repeat(total.saturating_sub(2))))
    );
    out
}

/// Show safety-relevant context when quiet mode still requires confirmation.
pub fn confirmation_note(message: &str, title: &str, required: bool) -> String {
    if is_quiet() && !required {
        return String::new();
    }
    note(message, title)
}

/// Audit results remain visible in quiet mode because they may include risks.
pub fn security_note(message: &str, title: &str) -> String {
    note(message, title)
}

/// Preserve removal targets before asking for confirmation in quiet mode.
pub fn confirmation_lines(title: &str, lines: &[String]) -> Vec<String> {
    let mut out = Vec::with_capacity(lines.len() + 1);
    out.push(title.to_string());
    out.extend(lines.iter().cloned());
    out
}

/// Tell the user an AI agent was detected, so the command runs without prompts.
/// Plain message only: callers render it via `clack_log_info` (upstream `p.log.info`).
pub fn agent_detected_note(agent_name: &str, action: &str) -> String {
    use crate::ui::color::PC;
    format!(
        "{} Agent detected — {action} non-interactively",
        PC.bg_cyan(&PC.black(&PC.bold(&format!(" {agent_name} "))))
    )
}

/// clack `log.*` printing helpers (pipe shapes from @clack/prompts):
/// info `●`, success `◆`, warn `▲`, error `■`, each led by a `│` line.
fn print_clack_log(symbol: &str, message: &str) {
    use crate::ui::color::PC;
    let mut lines = message.lines();
    let first = lines.next().unwrap_or("");
    println!("{}\n{}  {first}", PC.gray("│"), symbol);
    for line in lines {
        println!("{}  {line}", PC.gray("│"));
    }
}

pub fn clack_log_info(message: &str) {
    use crate::ui::color::PC;
    if !is_quiet() {
        print_clack_log(&PC.blue("●"), message);
    }
}

pub fn clack_log_message(message: &str) {
    use crate::ui::color::PC;
    if !is_quiet() {
        print_clack_log(&PC.gray("│"), message);
    }
}

pub fn clack_log_success(message: &str) {
    use crate::ui::color::PC;
    if !is_quiet() {
        print_clack_log(&PC.green("◆"), message);
    }
}

pub fn clack_log_warn(message: &str) {
    use crate::ui::color::PC;
    if is_quiet() {
        eprintln!("{}\n{}  {message}", PC.gray("│"), PC.yellow("▲"));
    } else {
        print_clack_log(&PC.yellow("▲"), message);
    }
}

pub fn clack_log_error(message: &str) {
    use crate::ui::color::PC;
    if is_quiet() {
        eprintln!("{}\n{}  {message}", PC.gray("│"), PC.red("■"));
    } else {
        print_clack_log(&PC.red("■"), message);
    }
}

/// upstream `logInfo()` blank line: plain empty line, suppressed in quiet mode.
pub fn clack_blank_line() {
    if !is_quiet() {
        println!();
    }
}

pub fn clack_intro(title: &str) {
    use crate::ui::color::PC;
    if !is_quiet() {
        println!("{}  {title}", PC.gray("┌"));
    }
}

pub fn clack_outro(message: &str) {
    use crate::ui::color::PC;
    if !is_quiet() {
        println!(
            "{}\n{}  {}\n",
            PC.gray("│"),
            PC.gray("└"),
            indent_outro(message)
        );
    }
}

pub fn clack_cancel(message: &str) {
    use crate::ui::color::PC;
    let text = format!("{}  {}", PC.gray("└"), PC.red(message));
    if is_quiet() {
        eprintln!("{text}\n");
    } else {
        println!("{text}\n");
    }
}

pub fn clack_note(message: &str, title: &str) {
    if !is_quiet() {
        println!("{}", note(message, title));
    }
}

/// upstream `diagnosticDetail`: `log.message` on stdout, stderr in quiet mode.
pub fn clack_diagnostic_detail(message: &str) {
    if is_quiet() {
        eprintln!("{}", clack_message(message));
    } else {
        println!("{}", clack_message(message));
    }
}

/// Pipe-mode clack spinner: `start` hides the cursor, `stop` prints
/// `│` + `◇  {msg}` and restores it (matches live upstream byte output).
#[derive(Default)]
pub struct ClackSpinner {
    active: bool,
    anim: Option<AnimSpinner>,
}

impl ClackSpinner {
    pub fn new() -> Self {
        Self::default()
    }
    pub fn start(&mut self) {
        self.start_with("");
    }
    /// Start with a spinner label (upstream `spinner.start(msg)`). On a TTY this
    /// runs the animated frame loop; off-TTY pipe behavior is unchanged.
    pub fn start_with(&mut self, message: &str) {
        use std::io::Write;
        if self.active || is_quiet() {
            return;
        }
        self.active = true;
        if let Some(anim) = AnimSpinner::start(message) {
            self.anim = Some(anim);
            return;
        }
        print!("{}", crate::ui::color::HIDE_CURSOR);
        // Best-effort flush: a broken pipe must not fail prompt startup.
        let _ = std::io::stdout().flush();
    }
    /// End without a result line (upstream `spinner.clear()`).
    pub fn clear(&mut self) {
        use std::io::Write;
        if !std::mem::take(&mut self.active) || is_quiet() {
            self.anim = None;
            return;
        }
        if let Some(anim) = self.anim.take() {
            anim.clear();
            return;
        }
        println!("{}", crate::ui::color::PC.gray("│"));
        print!("{}", crate::ui::color::SHOW_CURSOR);
        // Best-effort flush, as in `stop`.
        let _ = std::io::stdout().flush();
    }
    pub fn stop(&mut self, message: &str) {
        use crate::ui::color::PC;
        use std::io::Write;
        if !self.active {
            return;
        }
        self.active = false;
        if is_quiet() {
            self.anim = None;
            return;
        }
        if let Some(anim) = self.anim.take() {
            anim.stop(message);
            return;
        }
        print!(
            "{}\n{}  {message}\n{}",
            PC.gray("│"),
            PC.green("◇"),
            crate::ui::color::SHOW_CURSOR
        );
        // Best-effort flush: the final line was already handed to stdout.
        let _ = std::io::stdout().flush();
    }
}

/// upstream normalizes Ctrl+P/Ctrl+N keypresses on a readline input stream.
/// The stub signature carries no stream, so there is nothing to hook.
pub fn configure_prompt_keybindings() {}

// ---------------------------------------------------------------------------
// TTY support: raw mode, unified prompt byte reader, frame redraw, spinner
// animation. Crossterm supplies raw mode + key events on Linux/macOS/Windows;
// rendering stays hand-rolled ANSI (clack frame shapes). Pipe mode (tests,
// scripts) is untouched: guards and redraws are no-ops when not a TTY.
// ---------------------------------------------------------------------------

use std::collections::VecDeque;
use std::io::{BufReader, BufWriter, IsTerminal, Read, Write};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

pub fn stdin_is_tty() -> bool {
    std::io::stdin().is_terminal()
}

pub fn stdout_is_tty() -> bool {
    std::io::stdout().is_terminal()
}

thread_local! {
    static RAW_COUNT: Cell<u32> = const { Cell::new(0) };
    static PROMPT_QUEUE: std::cell::RefCell<VecDeque<u8>> = const { std::cell::RefCell::new(VecDeque::new()) };
    static LAST_FRAME_LINES: Cell<usize> = const { Cell::new(0) };
}

/// Enables crossterm raw mode while alive (refcounted, nestable).
/// No-op when stdin is not a TTY.
pub struct RawModeGuard {
    active: bool,
}

impl RawModeGuard {
    pub fn new() -> Self {
        if !stdin_is_tty() {
            return Self { active: false };
        }
        let count = RAW_COUNT.with(|c| {
            let n = c.get() + 1;
            c.set(n);
            n
        });
        if count == 1 {
            #[cfg(unix)]
            snapshot_termios_if_unset();
            // Best-effort: on failure, reads fall back to cooked stdin.
            let _ = crossterm::terminal::enable_raw_mode();
        }
        Self { active: true }
    }
    pub fn is_active(&self) -> bool {
        self.active
    }
}

/// Restore cooked mode + visible cursor now, without unwinding. For exit
/// paths that bypass destructors (`process::exit` on prompt cancel).
/// Idempotent and panic-free; safe to call from signal-adjacent cleanup.
pub fn restore_terminal() {
    let count = RAW_COUNT.with(|c| {
        let n = c.get();
        c.set(0);
        n
    });
    if count > 0 {
        let _ = crossterm::terminal::disable_raw_mode();
    }
    #[cfg(unix)]
    restore_saved_termios();
    if stdout_is_tty() {
        let _ = write!(std::io::stdout(), "{}", crate::ui::color::SHOW_CURSOR);
        let _ = std::io::stdout().flush();
    }
}

/// Termios snapshot taken at install time (cooked shell state), restored
/// by the signal handler so an external SIGINT mid-prompt cannot strand
/// raw mode either. `OnceLock::get` is a plain atomic load.
#[cfg(unix)]
static SAVED_TERMIOS: std::sync::OnceLock<libc::termios> = std::sync::OnceLock::new();

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "reading the cooked termios snapshot via libc tcgetattr"
)]
fn snapshot_termios_if_unset() {
    if SAVED_TERMIOS.get().is_none() {
        unsafe {
            let mut saved: libc::termios = std::mem::zeroed();
            if libc::tcgetattr(0, &mut saved) == 0 {
                let _ = SAVED_TERMIOS.set(saved);
            }
        }
    }
}

/// Re-apply the saved cooked termios after crossterm's restore. Crossterm's
/// disable is best-effort and its saved mode is not restored on macOS, which
/// strands the terminal in raw mode after prompt exit; the libc snapshot
/// taken before raw mode was enabled restores ICANON/ECHO deterministically.
#[cfg(unix)]
#[expect(unsafe_code, reason = "restoring the saved termios via libc tcsetattr")]
fn restore_saved_termios() {
    if let Some(saved) = SAVED_TERMIOS.get() {
        let mut restored = *saved;
        restored.c_lflag |= libc::ICANON | libc::ECHO;
        unsafe {
            libc::tcsetattr(0, libc::TCSANOW, &restored);
        }
    }
}

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "signal handler must use raw fd writes and _exit, never unwind"
)]
extern "C" fn restore_cursor_and_exit(sig: i32) -> ! {
    // Async-signal-safe only: tcsetattr/write/_exit. No allocation, no locks.
    // tcsetattr and write are async-signal-safe in POSIX; SHOW is static.
    const SHOW: &[u8] = b"\x1b[?25h";
    unsafe {
        if let Some(saved) = SAVED_TERMIOS.get() {
            libc::tcsetattr(0, libc::TCSANOW, saved);
        }
        libc::write(1, SHOW.as_ptr().cast::<libc::c_void>(), SHOW.len());
    }
    let code = if sig == libc::SIGINT { 130 } else { 143 };
    unsafe { libc::_exit(code) }
}

#[cfg(unix)]
#[expect(
    unsafe_code,
    reason = "installing a C signal handler is inherently unsafe"
)]
unsafe fn install_sigint_restore_inner() {
    // SAFETY: handler is a plain extern fn with async-signal-safe body;
    // signal() registration itself has no preconditions.
    snapshot_termios_if_unset();
    unsafe {
        libc::signal(libc::SIGINT, restore_cursor_and_exit as *const () as usize);
        libc::signal(libc::SIGTERM, restore_cursor_and_exit as *const () as usize);
    }
}

/// Install the Ctrl+C/SIGTERM cursor restore (Unix). While a prompt holds
/// raw mode the terminal ISIG is off, so ^C arrives as a byte and the
/// prompt loops handle it; this covers cooked phases (spinners, clones)
/// where SIGINT would otherwise kill the process with the cursor hidden.
/// Windows: default termination applies (no handler installed).
pub fn install_sigint_restore() {
    #[cfg(unix)]
    #[expect(unsafe_code, reason = "signal registration is unsafe C API")]
    unsafe {
        install_sigint_restore_inner()
    }
}

impl Default for RawModeGuard {
    fn default() -> Self {
        Self::new()
    }
}

impl Drop for RawModeGuard {
    fn drop(&mut self) {
        if !self.active {
            return;
        }
        let count = RAW_COUNT.with(|c| {
            let n = c.get().saturating_sub(1);
            c.set(n);
            n
        });
        if count == 0 {
            // Best-effort restore in Drop: must never panic, even unwinding.
            let _ = crossterm::terminal::disable_raw_mode();
            #[cfg(unix)]
            restore_saved_termios();
            // Prompts that hid the cursor (confirm) rely on this restore;
            // showing an already-visible cursor is a harmless no-op escape.
            if stdout_is_tty() {
                let _ = write!(std::io::stdout(), "{}", crate::ui::color::SHOW_CURSOR);
                let _ = std::io::stdout().flush();
            }
        }
    }
}

pub fn raw_mode_active() -> bool {
    RAW_COUNT.with(|c| c.get() > 0)
}

fn stdin_reader() -> &'static Mutex<BufReader<std::io::Stdin>> {
    static READER: OnceLock<Mutex<BufReader<std::io::Stdin>>> = OnceLock::new();
    READER.get_or_init(|| Mutex::new(BufReader::new(std::io::stdin())))
}

/// Translate one crossterm key event into the byte stream the existing
/// prompt parsers already consume (pipe-mode compatibility).
fn key_event_bytes(event: crossterm::event::KeyEvent) -> Vec<u8> {
    use crossterm::event::{KeyCode, KeyEventKind, KeyModifiers};
    // Release and held-key Repeat events carry no new intent; submitting
    // on Repeat lets a held Enter leak into the next prompt.
    if event.kind == KeyEventKind::Release || event.kind == KeyEventKind::Repeat {
        return Vec::new();
    }
    match event.code {
        KeyCode::Char(c) => {
            if event.modifiers.contains(KeyModifiers::CONTROL) {
                let b = (c.to_ascii_lowercase() as u32 & 0x1f) as u8;
                vec![b]
            } else {
                let mut buf = [0u8; 4];
                c.encode_utf8(&mut buf).as_bytes().to_vec()
            }
        }
        KeyCode::Enter => vec![b'\r'],
        KeyCode::Backspace => vec![0x7f],
        KeyCode::Delete => vec![0x1b, b'[', b'3', b'~'],
        KeyCode::Up => vec![0x1b, b'[', b'A'],
        KeyCode::Down => vec![0x1b, b'[', b'B'],
        KeyCode::Right => vec![0x1b, b'[', b'C'],
        KeyCode::Left => vec![0x1b, b'[', b'D'],
        KeyCode::Home => vec![0x1b, b'[', b'H'],
        KeyCode::End => vec![0x1b, b'[', b'F'],
        KeyCode::PageUp => vec![0x1b, b'[', b'5', b'~'],
        KeyCode::PageDown => vec![0x1b, b'[', b'6', b'~'],
        KeyCode::Tab => vec![b'\t'],
        KeyCode::BackTab => vec![0x1b, b'[', b'Z'],
        KeyCode::Esc => vec![0x1b],
        _ => Vec::new(),
    }
}

/// Read one prompt byte. In raw TTY mode this consumes crossterm key
/// events (queued bytes from one event are returned across calls);
/// otherwise it reads stdin directly (pipe mode, identical to before).
pub fn prompt_read_byte() -> Option<u8> {
    if let Some(b) = PROMPT_QUEUE.with(|q| q.borrow_mut().pop_front()) {
        return Some(b);
    }
    if raw_mode_active() {
        loop {
            match crossterm::event::read() {
                Ok(crossterm::event::Event::Key(key)) => {
                    let bytes = key_event_bytes(key);
                    if bytes.is_empty() {
                        continue;
                    }
                    PROMPT_QUEUE.with(|q| q.borrow_mut().extend(bytes));
                    return PROMPT_QUEUE.with(|q| q.borrow_mut().pop_front());
                }
                Ok(_) => continue,
                Err(_) => return None,
            }
        }
    }
    let mut guard = stdin_reader().lock().unwrap_or_else(|e| e.into_inner());
    let mut buf = [0u8; 1];
    match guard.read(&mut buf) {
        Ok(1) => Some(buf[0]),
        _ => None,
    }
}

/// Discard terminal key events already queued (e.g. repeats that landed
/// during a cooked phase such as an audit fetch) so a stale Enter cannot
/// submit the next prompt unseen. Intentional `prompt_pushback` bytes in
/// the prompt queue are untouched. No-op when raw mode is inactive (pipes).
pub fn discard_pending_terminal_events() {
    if !raw_mode_active() {
        return;
    }
    // Idle-grace polling: queued events may sit in the tty buffer while
    // raw mode was off (e.g. during an audit fetch); crossterm surfaces
    // them once polling resumes. Poll until quiet so a stale Enter cannot
    // submit the next prompt unseen. Prompt-queue pushback stays untouched.
    for _ in 0..1024 {
        match crossterm::event::poll(std::time::Duration::from_millis(100)) {
            Ok(true) => {
                if crossterm::event::read().is_err() {
                    break;
                }
            }
            _ => break,
        }
    }
}

/// Whether input is already waiting, so the next read would not block.
pub fn prompt_input_pending() -> bool {
    PROMPT_QUEUE.with(|q| !q.borrow().is_empty())
        || (raw_mode_active() && crossterm::event::poll(std::time::Duration::ZERO).unwrap_or(false))
}

pub fn prompt_unread_byte(b: u8) {
    PROMPT_QUEUE.with(|q| q.borrow_mut().push_front(b));
}

pub fn prompt_pushback(bytes: &[u8]) {
    for b in bytes.iter().rev() {
        prompt_unread_byte(*b);
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Key {
    Char(char),
    Enter,
    Space,
    Backspace,
    Up,
    Down,
    CtrlN,
    Left,
    Right,
    Tab,
    CtrlA,
    CtrlC,
    Escape,
    Eof,
    Other,
}

pub fn prompt_confirm(message: &str, initial: bool) -> Option<bool> {
    let _raw_guard = crate::ui::prompts::RawModeGuard::new();
    crate::ui::prompts::discard_pending_terminal_events();
    let tty = crate::ui::prompts::stdout_is_tty();
    let mut value = initial;
    // TTY: frame-managed render so toggles redraw in place instead of
    // changing state invisibly. Pipe: single static frame (unchanged bytes).
    let frame = |value: bool| -> Vec<String> {
        vec![
            format!("{}│", crate::ui::color::HIDE_CURSOR),
            format!("◆  {message}"),
            format!(
                "│  {} Yes / {} No",
                if value { "●" } else { "○" },
                if value { "○" } else { "●" }
            ),
            "└".to_string(),
        ]
    };
    if tty {
        crate::ui::prompts::print_frame_tty(&frame(value));
    } else {
        print!(
            "{}│\n◆  {}\n│  {} Yes / {} No\n└\n",
            crate::ui::color::HIDE_CURSOR,
            message,
            if value { "●" } else { "○" },
            if value { "○" } else { "●" }
        );
        let _ = std::io::stdout().flush();
    }
    let finish = |value: bool| {
        if tty {
            crate::ui::prompts::finish_frame_tty(&[
                format!("◇  {message}"),
                format!("│  {}", if value { "Yes" } else { "No" }),
            ]);
        }
    };
    loop {
        match prompt_read_key() {
            Key::CtrlC | Key::Eof | Key::Escape => {
                if tty {
                    crate::ui::prompts::finish_frame_tty(&[]);
                }
                return None;
            }
            Key::Char('y') | Key::Char('Y') => {
                finish(true);
                return Some(true);
            }
            Key::Char('n') | Key::Char('N') => {
                finish(false);
                return Some(false);
            }
            Key::Char('h') | Key::Char('l') | Key::Left | Key::Right | Key::Tab | Key::Space => {
                value = !value;
                if tty {
                    crate::ui::prompts::print_frame_tty(&frame(value));
                }
            }
            Key::Enter => {
                finish(value);
                return Some(value);
            }
            _ => {}
        }
    }
}

pub fn prompt_read_key() -> Key {
    let Some(b) = prompt_read_byte() else {
        return Key::Eof;
    };
    match b {
        0x03 => Key::CtrlC,
        0x01 => Key::CtrlA,
        0x09 => Key::Tab,
        b'\r' | b'\n' => Key::Enter,
        b' ' => Key::Space,
        0x7f | 0x08 => Key::Backspace,
        0x0e => Key::CtrlN,
        0x10 => Key::Up,
        0x1b => {
            let Some(b2) = prompt_read_byte() else {
                return Key::Escape;
            };
            match b2 {
                b'[' => {
                    let mut final_byte = 0u8;
                    for _ in 0..16 {
                        match prompt_read_byte() {
                            Some(c) => {
                                final_byte = c;
                                if (0x40..=0x7e).contains(&c) {
                                    break;
                                }
                            }
                            None => return Key::Eof,
                        }
                    }
                    match final_byte {
                        b'A' | b'Z' => Key::Up,
                        b'B' => Key::Down,
                        b'C' => Key::Right,
                        b'D' => Key::Left,
                        _ => Key::Other,
                    }
                }
                b'O' => match prompt_read_byte() {
                    Some(b'A') => Key::Up,
                    Some(b'B') => Key::Down,
                    Some(b'C') => Key::Right,
                    Some(b'D') => Key::Left,
                    _ => Key::Other,
                },
                0x03 => Key::CtrlC,
                other => {
                    prompt_unread_byte(other);
                    Key::Other
                }
            }
        }
        _ if b < 0x80 => {
            if b >= 0x20 {
                Key::Char(b as char)
            } else {
                Key::Other
            }
        }
        _ => {
            // UTF-8 lead byte: gather continuation bytes.
            let extra = if b >= 0xf0 {
                3
            } else if b >= 0xe0 {
                2
            } else {
                1
            };
            let mut bytes = vec![b];
            for _ in 0..extra {
                match prompt_read_byte() {
                    Some(c) => bytes.push(c),
                    None => break,
                }
            }
            match std::str::from_utf8(&bytes)
                .ok()
                .and_then(|s| s.chars().next())
            {
                Some(c) => Key::Char(c),
                None => Key::Other,
            }
        }
    }
}

/// TTY frame redraw: move cursor to the first line of the previous frame
/// and clear below, then print the new frame. No-op off-TTY.
pub fn print_frame_tty(lines: &[String]) {
    // BufWriter keeps the single explicit flush below: frame bytes reach
    // stdout before this returns, exactly as the unbuffered version did.
    let mut out = BufWriter::new(std::io::stdout());
    // Best-effort TTY rendering: write/flush errors are ignored, never fatal.
    if stdout_is_tty() {
        let prev = LAST_FRAME_LINES.with(|n| n.get());
        if prev > 0 {
            let _ = write!(out, "\x1b[{prev}A\x1b[J");
        }
    }
    // TTY frames go out under raw mode, where the driver does not translate
    // \n to \r\n (ONLCR off): bare \n staircases right. Pipe parity keeps \n.
    let eol = if stdout_is_tty() { "\r\n" } else { "\n" };
    for line in lines {
        let _ = write!(out, "{line}{eol}");
    }
    let _ = out.flush();
    // Long lines wrap, so count terminal rows rather than lines.
    let columns = crossterm::terminal::size()
        .ok()
        .map(|(columns, _)| usize::from(columns));
    let rows = crate::ui::search_multiselect::count_visual_rows_for_lines(lines, columns);
    LAST_FRAME_LINES.with(|n| n.set(rows));
}

/// Replace the current TTY frame with final answered lines. No-op off-TTY.
pub fn finish_frame_tty(lines: &[String]) {
    if !stdout_is_tty() {
        LAST_FRAME_LINES.with(|n| n.set(0));
        return;
    }
    let prev = LAST_FRAME_LINES.with(|n| {
        let p = n.get();
        n.set(0);
        p
    });
    // BufWriter keeps the single explicit flush below (see print_frame_tty).
    let mut out = BufWriter::new(std::io::stdout());
    // Best-effort TTY rendering: write/flush errors are ignored, never fatal.
    if prev > 0 {
        let _ = write!(out, "\x1b[{prev}A\x1b[J");
    }
    // TTY-only path (see print_frame_tty): raw mode needs explicit CRLF.
    for line in lines {
        let _ = write!(out, "{line}\r\n");
    }
    let _ = out.flush();
}

const SPINNER_FRAMES: [char; 4] = ['◒', '◐', '◓', '◑'];

/// TTY animated spinner core (clack shapes): guide bar line, then rotating
/// quarter-circle frames rewriting one line (`ESC[1G ESC[J` after each),
/// trailing dots cycle. Pipe mode never constructs this.
pub struct AnimSpinner {
    handle: Option<std::thread::JoinHandle<()>>,
    // `stop`/`wrote` guard no other data; Release store / Acquire load
    // publishes each flag, so SeqCst's full barrier would buy nothing.
    stop: Arc<AtomicBool>,
    wrote: Arc<AtomicBool>,
}

impl AnimSpinner {
    pub fn start(message: &str) -> Option<Self> {
        if !stdout_is_tty() || is_quiet() {
            return None;
        }
        println!(
            "{}{}│{}",
            crate::ui::color::HIDE_CURSOR,
            if crate::ui::color::color_enabled() {
                "\x1b[90m"
            } else {
                ""
            },
            if crate::ui::color::color_enabled() {
                "\x1b[39m"
            } else {
                ""
            }
        );
        // Best-effort flush: a broken pipe must not fail spinner startup.
        let _ = std::io::stdout().flush();
        let stop = Arc::new(AtomicBool::new(false));
        let wrote = Arc::new(AtomicBool::new(false));
        let stop2 = Arc::clone(&stop);
        let wrote2 = Arc::clone(&wrote);
        let msg = message.to_string();
        let handle = std::thread::spawn(move || {
            let started = std::time::Instant::now();
            let mut i = 0usize;
            loop {
                if stop2.load(Ordering::Acquire) {
                    break;
                }
                let frame = SPINNER_FRAMES[i % SPINNER_FRAMES.len()];
                let dots = ".".repeat(((started.elapsed().as_millis() / 800) % 4) as usize);
                let mut out = std::io::stdout();
                // Best-effort frame output: a failed write must not kill the thread.
                if crate::ui::color::color_enabled() {
                    let _ = write!(out, "\x1b[35m{frame}\x1b[39m  {msg}{dots}\x1b[1G\x1b[J");
                } else {
                    let _ = write!(out, "{frame}  {msg}{dots}\x1b[1G\x1b[J");
                }
                let _ = out.flush();
                wrote2.store(true, Ordering::Release);
                i += 1;
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
        });
        Some(Self {
            handle: Some(handle),
            stop,
            wrote,
        })
    }

    /// Stop and print the final `◇  {message}` line (green when colored).
    pub fn stop(mut self, message: &str) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            // Join result carries no data; thread exit is what matters.
            let _ = h.join();
        }
        let mut out = std::io::stdout();
        // Best-effort TTY rendering: write/flush errors are ignored, never fatal.
        if !self.wrote.load(Ordering::Acquire) {
            let _ = write!(out, "\x1b[1G\x1b[J");
        }
        let diamond = crate::ui::color::PC.green("◇");
        let _ = writeln!(out, "{diamond}  {message}");
        let _ = write!(out, "{}", crate::ui::color::SHOW_CURSOR);
        let _ = out.flush();
    }

    /// Stop without a final line (restore cursor, clear spinner line).
    pub fn clear(mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            // Join result carries no data; thread exit is what matters.
            let _ = h.join();
        }
        let mut out = std::io::stdout();
        // Best-effort TTY rendering: write/flush errors are ignored, never fatal.
        if self.wrote.load(Ordering::Acquire) {
            let _ = write!(out, "\x1b[1G\x1b[J");
        }
        let _ = write!(out, "{}", crate::ui::color::SHOW_CURSOR);
        let _ = out.flush();
    }
}

impl Drop for AnimSpinner {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Release);
        if let Some(h) = self.handle.take() {
            // Join result carries no data; Drop must never panic.
            let _ = h.join();
        }
    }
}
