//! Unix-only pty integration tests: real terminal session driving the
//! interactive prompts. Asserts terminal hygiene that pipe-mode tests
//! cannot see: raw mode during prompts, cooked mode + visible cursor
//! after Ctrl+C, queued stale Enter discarded at prompt entry (no
//! auto-cancel), and confirm toggle keys.
//!
//! Requires a Unix host with ptys (Linux/macOS). The binary under test
//! is spawned via CARGO_BIN_EXE_skills with agent-detection env scrubbed
//! and an isolated HOME.
#![cfg(unix)]

use std::ffi::CString;
use std::fs;
use std::io::Write as _;
use std::os::unix::io::RawFd;
use std::path::{Path, PathBuf, MAIN_SEPARATOR};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

const SHOW_CURSOR: &str = "\x1b[?25h";
const BIN: &str = env!("CARGO_BIN_EXE_skills");

fn scrub_env(home: &Path) -> Vec<(String, String)> {
    let blocked = [
        "OPENCODE", "AI_AGENT", "CURSOR", "CLAUDE", "CODEX", "WINDSURF", "CONTINUE", "AIDER",
    ];
    let mut env: Vec<(String, String)> = std::env::vars()
        .filter(|(k, _)| !blocked.iter().any(|b| k.to_uppercase().contains(b)))
        .collect();
    env.retain(|(k, _)| k != "HOME" && k != "XDG_CONFIG_HOME" && k != "XDG_STATE_HOME");
    env.push(("HOME".to_string(), home.to_string_lossy().into_owned()));
    env.push(("TERM".to_string(), "xterm-256color".to_string()));
    env
}

fn write_skill(dir: &Path, name: &str) {
    fs::create_dir_all(dir).unwrap();
    fs::write(
        dir.join("SKILL.md"),
        format!("---\nname: {name}\ndescription: {name} skill\n---\n# {name}\n"),
    )
    .unwrap();
}

fn make_fixture(root: &Path) -> PathBuf {
    let fixture = root.join("fixture");
    for name in ["alpha", "beta"] {
        write_skill(&fixture.join("skills").join(name), name);
    }
    fixture
}

fn run_prepare(bin: &str, args: &[&str], cwd: &Path, home: &Path) {
    let env = scrub_env(home);
    let status = Command::new(bin)
        .args(args)
        .current_dir(cwd)
        .env_clear()
        .envs(env.iter().map(|(k, v)| (k.as_str(), v.as_str())))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("spawn prepare");
    assert!(status.success(), "prepare {args:?} failed: {status}");
}

#[expect(
    unsafe_code,
    reason = "pty harness uses raw libc terminal/session calls"
)]
fn c_lflag(fd: RawFd) -> Option<libc::tcflag_t> {
    unsafe {
        let mut t: libc::termios = std::mem::zeroed();
        if libc::tcgetattr(fd, &mut t) != 0 {
            return None;
        }
        Some(t.c_lflag)
    }
}

fn cooked(fd: RawFd) -> bool {
    match c_lflag(fd) {
        Some(flags) => flags & libc::ICANON != 0 && flags & libc::ECHO != 0,
        None => false,
    }
}

struct PtyChild {
    // Direct child: the supervisor session leader (see spawn). The real
    // binary is its child; its exit code arrives over exit_pipe.
    pid: i32,
    master: RawFd,
    slave: RawFd,
    exit_pipe: RawFd,
    exit_code_buf: [u8; 4],
    exit_code_len: usize,
    exited: Option<i32>,
}

impl PtyChild {
    #[expect(
        unsafe_code,
        reason = "pty harness uses raw libc terminal/session calls"
    )]
    fn spawn(args: &[&str], cwd: &Path, home: &Path) -> Self {
        let argv: Vec<CString> = args.iter().map(|a| CString::new(*a).unwrap()).collect();
        let env = scrub_env(home);
        let envp: Vec<CString> = env
            .iter()
            .map(|(k, v)| CString::new(format!("{k}={v}")).unwrap())
            .collect();
        let cwd_c = CString::new(cwd.to_string_lossy().as_bytes()).unwrap();
        let mut argv_ptrs: Vec<*const libc::c_char> = argv.iter().map(|s| s.as_ptr()).collect();
        argv_ptrs.push(std::ptr::null());
        let mut env_ptrs: Vec<*const libc::c_char> = envp.iter().map(|s| s.as_ptr()).collect();
        env_ptrs.push(std::ptr::null());

        unsafe {
            let master = libc::posix_openpt(libc::O_RDWR | libc::O_NOCTTY);
            assert!(master >= 0, "posix_openpt failed");
            assert_eq!(libc::grantpt(master), 0, "grantpt failed");
            assert_eq!(libc::unlockpt(master), 0, "unlockpt failed");
            let name_ptr = libc::ptsname(master);
            assert!(!name_ptr.is_null(), "ptsname null");
            let slave_name = std::ffi::CStr::from_ptr(name_ptr);
            let slave_c = CString::new(slave_name.to_bytes()).unwrap();
            let slave = libc::open(slave_c.as_ptr(), libc::O_RDWR | libc::O_NOCTTY);
            assert!(slave >= 0, "open slave failed");
            let winsz = libc::winsize {
                ws_row: 30,
                ws_col: 100,
                ws_xpixel: 0,
                ws_ypixel: 0,
            };
            libc::ioctl(slave, libc::TIOCSWINSZ, &winsz as *const libc::winsize);

            let mut pipe_fds = [0; 2];
            assert_eq!(libc::pipe(pipe_fds.as_mut_ptr()), 0, "pipe failed");
            let (pipe_read, pipe_write) = (pipe_fds[0], pipe_fds[1]);
            let pipe_flags = libc::fcntl(pipe_read, libc::F_GETFL, 0);
            assert!(pipe_flags >= 0, "fcntl F_GETFL failed");
            assert_eq!(
                libc::fcntl(pipe_read, libc::F_SETFL, pipe_flags | libc::O_NONBLOCK),
                0,
                "fcntl F_SETFL failed"
            );

            let pid = libc::fork();
            assert!(pid >= 0, "fork failed");
            if pid == 0 {
                // Supervisor: async-signal-safe libc calls only. Becomes the
                // session leader holding the controlling terminal, forks the
                // real binary, reports its exit code over the pipe, then
                // stays alive (paused). If the binary itself ran as session
                // leader, its exit would hang up the tty; on macOS that makes
                // tcgetattr on the parent slave fd fail (EIO), hiding the
                // termios state the binary left behind. The parent kills the
                // process group in Drop.
                // The ioctl request type differs by platform.
                #[allow(clippy::unnecessary_cast, clippy::cast_lossless)]
                let request = libc::TIOCSCTTY as _;
                if libc::setsid() == -1 || libc::ioctl(slave, request, 0) == -1 {
                    libc::_exit(127);
                }
                let child_pid = libc::fork();
                if child_pid == 0 {
                    // Child: async-signal-safe libc calls only, then exec.
                    libc::dup2(slave, 0);
                    libc::dup2(slave, 1);
                    libc::dup2(slave, 2);
                    if master > 2 {
                        libc::close(master);
                    }
                    if slave > 2 {
                        libc::close(slave);
                    }
                    if pipe_read > 2 {
                        libc::close(pipe_read);
                    }
                    if pipe_write > 2 {
                        libc::close(pipe_write);
                    }
                    libc::chdir(cwd_c.as_ptr());
                    libc::execve(argv_ptrs[0], argv_ptrs.as_ptr(), env_ptrs.as_ptr());
                    libc::_exit(127);
                }
                if child_pid < 0 {
                    libc::_exit(127);
                }
                libc::close(pipe_read);
                let mut status: libc::c_int = 0;
                loop {
                    let waited = libc::waitpid(child_pid, &mut status, 0);
                    if waited == child_pid {
                        break;
                    }
                    if std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
                        break;
                    }
                }
                let code = if libc::WIFEXITED(status) {
                    libc::WEXITSTATUS(status)
                } else if libc::WIFSIGNALED(status) {
                    128 + libc::WTERMSIG(status)
                } else {
                    -1
                };
                let bytes = code.to_ne_bytes();
                let mut off = 0;
                while off < bytes.len() {
                    let n = libc::write(
                        pipe_write,
                        bytes[off..].as_ptr().cast::<libc::c_void>(),
                        bytes.len() - off,
                    );
                    if n <= 0 {
                        break;
                    }
                    off += n as usize;
                }
                loop {
                    let _ = libc::pause();
                }
            }
            libc::close(pipe_write);
            PtyChild {
                pid,
                master,
                slave,
                exit_pipe: pipe_read,
                exit_code_buf: [0; 4],
                exit_code_len: 0,
                exited: None,
            }
        }
    }

    #[expect(
        unsafe_code,
        reason = "pty harness uses raw libc terminal/session calls"
    )]
    fn poll_read(&mut self, timeout: Duration, buf: &mut Vec<u8>) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            let mut pfd = libc::pollfd {
                fd: self.master,
                events: libc::POLLIN,
                revents: 0,
            };
            let remaining = deadline.saturating_duration_since(Instant::now());
            let ms = remaining.as_millis().min(i32::MAX as u128) as i32;
            let r = unsafe { libc::poll(&mut pfd, 1, ms) };
            if r > 0 && pfd.revents & libc::POLLIN != 0 {
                let mut chunk = [0u8; 8192];
                let n = unsafe {
                    libc::read(
                        self.master,
                        chunk.as_mut_ptr().cast::<libc::c_void>(),
                        chunk.len(),
                    )
                };
                if n > 0 {
                    buf.extend_from_slice(&chunk[..n as usize]);
                    return true;
                }
                if n == 0 {
                    return false;
                }
            }
            if Instant::now() >= deadline {
                return false;
            }
            if self.reap() {
                return false;
            }
        }
    }

    #[expect(
        unsafe_code,
        reason = "pty harness uses raw libc terminal/session calls"
    )]
    fn reap(&mut self) -> bool {
        if self.exited.is_some() {
            return true;
        }
        // Nonblocking drain of the supervisor's exit-code report. EOF means
        // the supervisor died without reporting (killed on timeout).
        loop {
            let n = unsafe {
                libc::read(
                    self.exit_pipe,
                    self.exit_code_buf[self.exit_code_len..]
                        .as_mut_ptr()
                        .cast::<libc::c_void>(),
                    self.exit_code_buf.len() - self.exit_code_len,
                )
            };
            if n > 0 {
                self.exit_code_len += n as usize;
                if self.exit_code_len == self.exit_code_buf.len() {
                    self.exited = Some(i32::from_ne_bytes(self.exit_code_buf));
                    return true;
                }
                continue;
            }
            if n == 0 {
                self.exited = Some(-1);
                return true;
            }
            if std::io::Error::last_os_error().kind() == std::io::ErrorKind::Interrupted {
                continue;
            }
            break;
        }
        false
    }

    /// Read until `needle` appears in accumulated output or timeout.
    fn read_until(&mut self, acc: &mut Vec<u8>, needle: &str, timeout: Duration) -> bool {
        let deadline = Instant::now() + timeout;
        loop {
            if String::from_utf8_lossy(acc).contains(needle) {
                return true;
            }
            if self.exited.is_some() {
                return String::from_utf8_lossy(acc).contains(needle);
            }
            let remaining = deadline.saturating_duration_since(Instant::now());
            if remaining.is_zero() {
                return String::from_utf8_lossy(acc).contains(needle);
            }
            self.poll_read(remaining.min(Duration::from_millis(200)), acc);
        }
    }

    fn write(&mut self, bytes: &[u8]) {
        #[expect(
            unsafe_code,
            reason = "pty harness uses raw libc terminal/session calls"
        )]
        unsafe {
            let mut off = 0;
            while off < bytes.len() {
                let n = libc::write(
                    self.master,
                    bytes[off..].as_ptr().cast::<libc::c_void>(),
                    bytes.len() - off,
                );
                assert!(n > 0, "pty write failed");
                off += n as usize;
            }
        }
    }

    fn wait_exit(&mut self, acc: &mut Vec<u8>, timeout: Duration) -> i32 {
        let deadline = Instant::now() + timeout;
        loop {
            if let Some(code) = self.exited {
                return code;
            }
            self.poll_read(Duration::from_millis(200), acc);
            if Instant::now() >= deadline {
                break;
            }
        }
        #[expect(
            unsafe_code,
            reason = "pty harness uses raw libc terminal/session calls"
        )]
        unsafe {
            libc::kill(-self.pid, libc::SIGKILL);
        }
        for _ in 0..100 {
            if self.reap() {
                break;
            }
            std::thread::sleep(Duration::from_millis(10));
        }
        self.exited.unwrap_or(-1)
    }

    fn is_cooked(&self) -> bool {
        cooked(self.slave)
    }

    fn c_lflag(&self) -> Option<libc::tcflag_t> {
        c_lflag(self.slave)
    }
}

impl Drop for PtyChild {
    #[expect(
        unsafe_code,
        reason = "pty harness uses raw libc terminal/session calls"
    )]
    fn drop(&mut self) {
        // The supervisor stays paused after reporting the real child's
        // exit; kill the whole group (supervisor + real child) and reap
        // the supervisor (direct child) unconditionally.
        unsafe {
            libc::kill(-self.pid, libc::SIGKILL);
            let mut status: libc::c_int = 0;
            libc::waitpid(self.pid, &mut status, 0);
            libc::close(self.exit_pipe);
            libc::close(self.master);
            libc::close(self.slave);
        }
    }
}

fn text(acc: &[u8]) -> String {
    String::from_utf8_lossy(acc).into_owned()
}

#[test]
fn pty_add_multiselect_ctrl_c_restores_terminal() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&project).unwrap();
    let fixture = make_fixture(root.path());
    let fixture_s = fixture.to_string_lossy().into_owned();

    let mut child = PtyChild::spawn(&[BIN, "add", &fixture_s], &project, &home);
    let mut out: Vec<u8> = Vec::new();
    assert!(
        child.read_until(
            &mut out,
            "Select skills to install",
            Duration::from_secs(15)
        ),
        "multiselect never appeared:\n{}",
        text(&out)
    );
    assert!(!child.is_cooked(), "terminal must be raw during prompt");

    child.write(&[0x03]);
    assert!(
        child.read_until(&mut out, "Installation cancelled", Duration::from_secs(10)),
        "cancel message missing:\n{}",
        text(&out)
    );
    let code = child.wait_exit(&mut out, Duration::from_secs(10));
    assert_eq!(code, 0);
    assert!(text(&out).contains(SHOW_CURSOR), "cursor not re-shown");
    assert!(
        child.is_cooked(),
        "terminal not cooked after Ctrl+C: c_lflag={:?} ICANON={:#x} ECHO={:#x}",
        child.c_lflag(),
        libc::ICANON,
        libc::ECHO
    );
    assert!(
        !project
            .join(format!(
                ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
            ))
            .exists(),
        "nothing may be installed after cancel"
    );
}

#[test]
fn pty_remove_multiselect_ctrl_c_restores_terminal() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&project).unwrap();
    let fixture = make_fixture(root.path());
    run_prepare(
        BIN,
        &["add", &fixture.to_string_lossy(), "-y"],
        &project,
        &home,
    );
    assert!(project
        .join(format!(
            ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
        ))
        .exists());

    let mut child = PtyChild::spawn(&[BIN, "remove"], &project, &home);
    let mut out: Vec<u8> = Vec::new();
    assert!(
        child.read_until(&mut out, "Select skills to remove", Duration::from_secs(15)),
        "remove multiselect never appeared:\n{}",
        text(&out)
    );
    assert!(!child.is_cooked(), "terminal must be raw during prompt");

    child.write(&[0x03]);
    assert!(
        child.read_until(&mut out, "Removal cancelled", Duration::from_secs(10)),
        "cancel message missing:\n{}",
        text(&out)
    );
    let code = child.wait_exit(&mut out, Duration::from_secs(10));
    assert_eq!(code, 0);
    assert!(text(&out).contains(SHOW_CURSOR), "cursor not re-shown");
    assert!(
        child.is_cooked(),
        "terminal not cooked after Ctrl+C: c_lflag={:?} ICANON={:#x} ECHO={:#x}",
        child.c_lflag(),
        libc::ICANON,
        libc::ECHO
    );
    assert!(
        project
            .join(format!(
                ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
            ))
            .exists(),
        "skill must survive cancel"
    );
}

#[test]
fn pty_remove_queued_enter_does_not_autosubmit_confirm_and_toggle_works() {
    let root = tempfile::tempdir().unwrap();
    let home = root.path().join("home");
    let project = root.path().join("project");
    fs::create_dir_all(&home).unwrap();
    fs::create_dir_all(&project).unwrap();
    let fixture = make_fixture(root.path());
    run_prepare(
        BIN,
        &["add", &fixture.to_string_lossy(), "-y"],
        &project,
        &home,
    );

    let mut child = PtyChild::spawn(&[BIN, "remove"], &project, &home);
    let mut out: Vec<u8> = Vec::new();
    assert!(
        child.read_until(&mut out, "Select skills to remove", Duration::from_secs(15)),
        "remove multiselect never appeared:\n{}",
        text(&out)
    );
    child.write(b" ");
    assert!(
        child.read_until(&mut out, "◉", Duration::from_secs(10)),
        "toggle mark never appeared:\n{}",
        text(&out)
    );
    // Submit with a second Enter queued behind the first. Without the
    // stale-event drain, that queued Enter would submit the confirm's
    // default (Yes) the instant it appears.
    child.write(b"\r\r");
    assert!(
        child.read_until(&mut out, "Remove 1 skill?", Duration::from_secs(15)),
        "confirm never appeared:\n{}",
        text(&out)
    );
    // Give any leaked Enter time to (wrongly) submit; it must not.
    let mark = out.len();
    while child.poll_read(Duration::from_millis(200), &mut out) {}
    assert!(
        !text(&out[mark..]).contains("Removed"),
        "queued Enter auto-submitted the confirm:\n{}",
        text(&out)
    );
    assert!(
        project
            .join(format!(
                ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
            ))
            .exists(),
        "skill removed by queued Enter"
    );
    assert!(!child.is_cooked(), "confirm must still be live/raw");

    // Toggle Yes -> No with Right arrow, RETURN submits current value.
    child.write(b"\x1b[C");
    std::thread::sleep(Duration::from_millis(200));
    while child.poll_read(Duration::from_millis(300), &mut out) {}
    child.write(b"\r");
    assert!(
        child.read_until(&mut out, "Removal cancelled", Duration::from_secs(10)),
        "toggle+Enter did not cancel:\n{}",
        text(&out)
    );
    let code = child.wait_exit(&mut out, Duration::from_secs(10));
    assert_eq!(code, 0);
    assert!(text(&out).contains(SHOW_CURSOR), "cursor not re-shown");
    assert!(
        child.is_cooked(),
        "terminal not cooked after exit: c_lflag={:?} ICANON={:#x} ECHO={:#x}",
        child.c_lflag(),
        libc::ICANON,
        libc::ECHO
    );
    assert!(
        project
            .join(format!(
                ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
            ))
            .exists(),
        "skill must survive toggle-to-No cancel"
    );
    let _ = std::io::stdout().flush();
}
