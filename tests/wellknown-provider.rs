//! Ported from referenences/vendor/skills/tests/wellknown-provider.test.ts
//!
//! TS stubs global `fetch` and a global AbortSignal timeout. Rust has no
//! fetch or signal seam (`src/sources/wellknown.rs` is a stub set), so HTTP
//! cases run against a recording `TcpListener` server below keyed by exact
//! request path, and cases that need a header assert on the recorded
//! request. JS `sha256:` digests are precomputed literals for the exact
//! fixture bytes (python3 `hashlib.sha256`); tar.gz/zip fixture bytes are
//! python3-generated literals (USTAR tar + gzip, stored zip) with provenance
//! in the comments at each constant.
//!
//! Seam adaptations forced by the current Rust stub shapes:
//! - `RemoteSkill` has no `files` map (TS `skills[0].files.has(...)`), so
//!   supporting-file and archive-content asserts go through
//!   `fetch_skill_by_entry -> WellKnownSkill.files` / `extract_tar_gz`, and
//!   `fetch_all_skills` asserts are limited to name/install_name/source_url/
//!   content/description.
//! - `NormalizedWellKnownEntry` / `WellKnownSkillEntry` have no version,
//!   `files[]`, baseUrl or wellKnownPath fields. `source_url` carries the
//!   TS `artifactUrl` (v2) or legacy SKILL.md URL (v1) - the same value
//!   `well_known_entry_source_url` records. Legacy supporting-file tests
//!   therefore also serve the index at the base URL, so an implementation
//!   that recovers `files[]` from the index (the only place it exists in
//!   the stub world) can load them; no test encodes `files[]` in a struct
//!   field that does not exist.
//! - `DiscoveredWellKnownSkill` has only `file_paths` (no name/content, no
//!   TS `load()`), so the discover-then-load test asserts the recorded
//!   request counts per call and loads supporting files via
//!   `fetch_skill_by_entry`. The TS "SKILL.md fetched exactly once across
//!   discover+load" reuse invariant is not expressible without `load()`.
//! - `source_identifier(url) -> Option<String>` wraps the TS unconditional
//!   string: invalid URLs map to `Some("unknown")` (the TS literal), and
//!   `matches()` carries `Some("wellknown/<hostname>")` only when it matches.
//! - `to_raw_url(base, path)`: `path` is joined onto `base` first (empty
//!   path = base alone), then the TS `toRawUrl` logic applies to the joined
//!   URL. All TS single-argument cases are asserted with `path == ""`.
//! - Timeout cases: TS mocks `AbortSignal.timeout` to fire instantly.
//!   Against a real stalled server these run the implementation's real
//!   timeouts (10s discovery / 30s file in TS) inside a worker thread with
//!   a 45s ceiling, mirroring TS `settlesQuickly`.
//! - The TS unsafe-artifact-URL table's `http://` entry is dropped: it is
//!   only forbidden on an *https* index, and every Rust fixture server is
//!   plain http (where TS allows http artifacts). `data:`/`file:` kept.
//! - `provider.id` / `displayName` TS asserts have no fields on the Rust
//!   `WellKnownProvider` stub struct; dropped.
//! - Executable-bit-on-install is asserted on the fetched
//!   `WellKnownSkill.executables` / per-file flags plus the installed file
//!   modes via `install_well_known_skill_for_agent` (agent `amp`, copy),
//!   which is the Rust seam for TS `installWellKnownSkillForAgent`.
mod common;
use common::*;
use serde_json::{json, Value};
use skills::diagnostics::Diagnostic;
use skills::sources::parser::parse_source;
use skills::sources::wellknown::{
    parse_well_known_max_index_bytes, set_well_known_max_index_bytes, WellKnownProvider,
    WellKnownSkillEntry, DEFAULT_MAX_INDEX_BYTES, MAX_WELLKNOWN_INDEX_BYTES,
    WELLKNOWN_MAX_INDEX_EXPECTED, WELL_KNOWN_PROVIDER,
};
use skills::types::{AgentType, InstallMode, SourceKind};
use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

const PROVIDER: WellKnownProvider = WELL_KNOWN_PROVIDER;
const SCHEMA_V2: &str = "https://schemas.agentskills.io/discovery/0.2.0/schema.json";
const INDEXED_SKILL_MD: &str =
    "---\nname: code-review\ndescription: Review code.\n---\n# Code Review";
// sha256(INDEXED_SKILL_MD), python3 hashlib.
const CODE_REVIEW_DIGEST: &str =
    "sha256:d95e96e40c8c727fedd083f9cb95d7f1fff8bbc90b0f3771da52e7953163f27b";
const LEGACY_SKILL_MD: &str = "---\nname: legacy-skill\ndescription: Legacy skill.\n---\n# Legacy";

// python3-generated: USTAR tar (mtime=0) + gzip(mtime=0) of
// SKILL.md='---\nname: archive-skill\ndescription: Archive skill.\n---\n# Archive'
// and references/README.md='Reference'.
const ARCHIVE_TAR_GZ: &[u8] = &[
    31, 139, 8, 0, 0, 0, 0, 0, 0, 3, 237, 212, 65, 11, 130, 48, 20, 192, 113, 207, 126, 138, 65,
    231, 217, 70, 86, 224, 45, 200, 67, 100, 23, 251, 4, 162, 139, 164, 180, 152, 213, 231, 207,
    10, 59, 120, 9, 10, 181, 195, 255, 119, 121, 227, 61, 198, 222, 24, 111, 219, 245, 42, 138,
    188, 34, 115, 58, 164, 106, 51, 223, 127, 198, 90, 59, 42, 173, 244, 123, 253, 202, 207, 245,
    100, 234, 8, 213, 101, 83, 141, 107, 117, 73, 108, 125, 100, 31, 103, 253, 33, 41, 165, 91, 38,
    133, 9, 68, 98, 211, 125, 126, 51, 178, 58, 228, 199, 163, 155, 153, 42, 181, 249, 249, 146,
    159, 202, 64, 44, 94, 37, 241, 44, 121, 238, 99, 207, 168, 73, 14, 125, 1, 252, 196, 154, 157,
    177, 166, 76, 77, 53, 142, 195, 197, 114, 19, 118, 240, 23, 124, 154, 127, 165, 91, 243, 175,
    245, 132, 249, 239, 71, 220, 188, 255, 208, 141, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 224, 43,
    119, 199, 45, 241, 135, 0, 40, 0, 0,
];
const ARCHIVE_TAR_GZ_DIGEST: &str =
    "sha256:e3e711fa8394e88a125cb8ce069bc2996c6cb6a0ad9b7727fc376bc86f0f1263";
// python3-generated USTAR+gzip of './SKILL.md' (dot-skill) and './scripts/run.sh'.
const DOT_TAR_GZ: &[u8] = &[
    31, 139, 8, 0, 0, 0, 0, 0, 0, 3, 237, 211, 205, 10, 130, 64, 20, 134, 97, 215, 94, 133, 225,
    218, 153, 241, 167, 4, 215, 109, 34, 119, 93, 129, 165, 160, 148, 26, 142, 222, 127, 106, 11,
    169, 77, 16, 169, 45, 222, 103, 115, 134, 51, 3, 231, 131, 225, 8, 121, 58, 30, 226, 88, 148,
    169, 49, 27, 213, 219, 5, 193, 88, 123, 239, 181, 191, 220, 78, 231, 177, 31, 250, 202, 55, 44,
    53, 95, 164, 73, 167, 219, 164, 233, 71, 46, 49, 235, 15, 57, 142, 99, 86, 73, 153, 69, 86, 90,
    183, 142, 190, 22, 183, 155, 153, 102, 250, 210, 20, 247, 182, 168, 171, 200, 218, 215, 173,
    53, 182, 133, 57, 188, 181, 135, 198, 218, 161, 241, 51, 66, 62, 255, 90, 203, 166, 171, 132,
    206, 231, 152, 241, 113, 255, 93, 239, 117, 255, 93, 21, 122, 30, 251, 191, 4, 123, 35, 207,
    69, 37, 117, 110, 174, 157, 4, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 223, 120, 0, 197, 84, 146,
    78, 0, 40, 0, 0,
];
// python3-generated: USTAR tar of SKILL.md='x'*2000, truncated to 612 bytes, re-gzipped.
const TRUNC_TAR_GZ: &[u8] = &[
    31, 139, 8, 0, 0, 0, 0, 0, 2, 3, 11, 246, 246, 244, 241, 209, 203, 77, 97, 160, 33, 48, 0, 2,
    51, 19, 19, 48, 13, 4, 232, 180, 177, 185, 17, 156, 13, 21, 55, 55, 52, 49, 103, 80, 48, 96,
    160, 3, 40, 45, 46, 73, 44, 2, 90, 201, 48, 50, 65, 5, 29, 0, 0, 20, 89, 225, 0, 100, 2, 0, 0,
];
// python3-generated stored zip (create_system=3) of zip-skill SKILL.md + references/README.md.
const ZIP_SKILL: &[u8] = &[
    80, 75, 3, 4, 20, 0, 0, 0, 0, 0, 0, 0, 33, 0, 220, 246, 68, 93, 53, 0, 0, 0, 53, 0, 0, 0, 8, 0,
    0, 0, 83, 75, 73, 76, 76, 46, 109, 100, 45, 45, 45, 10, 110, 97, 109, 101, 58, 32, 122, 105,
    112, 45, 115, 107, 105, 108, 108, 10, 100, 101, 115, 99, 114, 105, 112, 116, 105, 111, 110, 58,
    32, 90, 105, 112, 32, 115, 107, 105, 108, 108, 46, 10, 45, 45, 45, 10, 35, 32, 90, 105, 112,
    80, 75, 3, 4, 20, 0, 0, 0, 0, 0, 0, 0, 33, 0, 176, 203, 82, 44, 9, 0, 0, 0, 9, 0, 0, 0, 20, 0,
    0, 0, 114, 101, 102, 101, 114, 101, 110, 99, 101, 115, 47, 82, 69, 65, 68, 77, 69, 46, 109,
    100, 82, 101, 102, 101, 114, 101, 110, 99, 101, 80, 75, 1, 2, 20, 3, 20, 0, 0, 0, 0, 0, 0, 0,
    33, 0, 220, 246, 68, 93, 53, 0, 0, 0, 53, 0, 0, 0, 8, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 164,
    129, 0, 0, 0, 0, 83, 75, 73, 76, 76, 46, 109, 100, 80, 75, 1, 2, 20, 3, 20, 0, 0, 0, 0, 0, 0,
    0, 33, 0, 176, 203, 82, 44, 9, 0, 0, 0, 9, 0, 0, 0, 20, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 164,
    129, 91, 0, 0, 0, 114, 101, 102, 101, 114, 101, 110, 99, 101, 115, 47, 82, 69, 65, 68, 77, 69,
    46, 109, 100, 80, 75, 5, 6, 0, 0, 0, 0, 2, 0, 2, 0, 120, 0, 0, 0, 150, 0, 0, 0, 0, 0,
];
const ZIP_SKILL_DIGEST: &str =
    "sha256:bca5d6f7671138e00367da8ba792c52000166f3c856dfa7fe1171ef7b53e2840";
// python3-generated USTAR+gzip exec fixture: run.sh mode 0o4755, others 0o644.
const TAR_EXEC: &[u8] = &[
    31, 139, 8, 0, 0, 0, 0, 0, 0, 3, 237, 213, 177, 10, 194, 48, 16, 198, 113, 231, 62, 69, 197,
    185, 109, 90, 91, 11, 238, 14, 162, 155, 79, 160, 54, 96, 209, 70, 105, 34, 248, 248, 198, 136,
    162, 130, 56, 104, 91, 135, 255, 111, 73, 56, 2, 119, 112, 124, 100, 49, 155, 206, 231, 97, 85,
    244, 26, 36, 172, 81, 154, 186, 211, 122, 61, 133, 200, 31, 238, 174, 158, 199, 105, 210, 243,
    69, 147, 67, 221, 28, 181, 89, 214, 182, 101, 27, 189, 254, 80, 16, 4, 158, 90, 86, 114, 236,
    203, 147, 92, 7, 122, 91, 238, 118, 94, 33, 245, 186, 46, 15, 166, 220, 171, 177, 63, 177, 117,
    223, 213, 67, 239, 242, 122, 224, 42, 93, 207, 141, 223, 184, 46, 90, 71, 74, 106, 35, 139,
    168, 62, 170, 80, 111, 126, 220, 195, 102, 58, 205, 179, 236, 125, 254, 227, 228, 57, 255, 113,
    34, 178, 17, 249, 111, 195, 160, 31, 173, 74, 21, 233, 141, 215, 245, 36, 232, 194, 61, 255,
    123, 35, 117, 104, 78, 166, 129, 30, 31, 255, 127, 145, 189, 228, 63, 30, 38, 130, 252, 183,
    193, 237, 189, 235, 33, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 95, 59, 3, 252, 25, 11, 127, 0, 40, 0,
    0,
];
const TAR_EXEC_DIGEST: &str =
    "sha256:b63bd8625bb9c5e63ceb8bf3fb7e0f2cd43a53004dc049a41435dadbfb423af9";
// python3-generated stored zip exec fixture: run.sh external mode 0o104755.
const ZIP_EXEC: &[u8] = &[
    80, 75, 3, 4, 20, 0, 0, 0, 0, 0, 0, 0, 33, 0, 165, 49, 117, 31, 56, 0, 0, 0, 56, 0, 0, 0, 8, 0,
    0, 0, 83, 75, 73, 76, 76, 46, 109, 100, 45, 45, 45, 10, 110, 97, 109, 101, 58, 32, 101, 120,
    101, 99, 45, 115, 107, 105, 108, 108, 10, 100, 101, 115, 99, 114, 105, 112, 116, 105, 111, 110,
    58, 32, 69, 120, 101, 99, 32, 115, 107, 105, 108, 108, 46, 10, 45, 45, 45, 10, 35, 32, 69, 120,
    101, 99, 80, 75, 3, 4, 20, 0, 0, 0, 0, 0, 0, 0, 33, 0, 29, 157, 251, 4, 10, 0, 0, 0, 10, 0, 0,
    0, 21, 0, 0, 0, 115, 99, 114, 105, 112, 116, 115, 47, 110, 101, 115, 116, 101, 100, 47, 114,
    117, 110, 46, 115, 104, 35, 33, 47, 98, 105, 110, 47, 115, 104, 10, 80, 75, 3, 4, 20, 0, 0, 0,
    0, 0, 0, 0, 33, 0, 140, 166, 27, 1, 5, 0, 0, 0, 5, 0, 0, 0, 17, 0, 0, 0, 115, 99, 114, 105,
    112, 116, 115, 47, 110, 111, 116, 101, 115, 46, 116, 120, 116, 110, 111, 116, 101, 115, 80, 75,
    1, 2, 20, 3, 20, 0, 0, 0, 0, 0, 0, 0, 33, 0, 165, 49, 117, 31, 56, 0, 0, 0, 56, 0, 0, 0, 8, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 164, 129, 0, 0, 0, 0, 83, 75, 73, 76, 76, 46, 109, 100, 80, 75,
    1, 2, 20, 3, 20, 0, 0, 0, 0, 0, 0, 0, 33, 0, 29, 157, 251, 4, 10, 0, 0, 0, 10, 0, 0, 0, 21, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 237, 137, 94, 0, 0, 0, 115, 99, 114, 105, 112, 116, 115, 47, 110,
    101, 115, 116, 101, 100, 47, 114, 117, 110, 46, 115, 104, 80, 75, 1, 2, 20, 3, 20, 0, 0, 0, 0,
    0, 0, 0, 33, 0, 140, 166, 27, 1, 5, 0, 0, 0, 5, 0, 0, 0, 17, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    164, 129, 155, 0, 0, 0, 115, 99, 114, 105, 112, 116, 115, 47, 110, 111, 116, 101, 115, 46, 116,
    120, 116, 80, 75, 5, 6, 0, 0, 0, 0, 3, 0, 3, 0, 184, 0, 0, 0, 207, 0, 0, 0, 0, 0,
];
const ZIP_EXEC_DIGEST: &str =
    "sha256:d72c0a37daaca4625ced5b9ace9bf9e06d7b9445927d3a8bf86bb21bed957234";

fn zero_digest() -> String {
    format!("sha256:{}", "0".repeat(64))
}
fn err_text(e: &Diagnostic) -> String {
    format!("{}: {}", e.code, e.message)
}

// ---------- env / runtime-max guard ----------

static ENV_LOCK: Mutex<()> = Mutex::new(());
fn lock_env() -> MutexGuard<'static, ()> {
    ENV_LOCK.lock().unwrap_or_else(|e| e.into_inner())
}
struct EnvGuard {
    saved: Vec<(String, Option<OsString>)>,
}
impl EnvGuard {
    fn set(pairs: &[(&str, &str)]) -> Self {
        let mut saved = Vec::new();
        for (k, v) in pairs {
            saved.push(((*k).to_string(), std::env::var_os(k)));
            std::env::set_var(k, v);
        }
        Self { saved }
    }
}
/// Restores the runtime index-size limit on drop (incl. unwind).
/// Armed only after a successful setter call; drop uses catch_unwind so a
/// panicking setter can never abort the test binary (review-001 #2).
struct RuntimeLimitGuard;
impl Drop for RuntimeLimitGuard {
    fn drop(&mut self) {
        let _ = std::panic::catch_unwind(|| set_well_known_max_index_bytes(None));
    }
}

impl Drop for EnvGuard {
    fn drop(&mut self) {
        for (k, v) in self.saved.drain(..) {
            match v {
                Some(v) => std::env::set_var(&k, v),
                None => std::env::remove_var(&k),
            }
        }
        // No runtime-max reset here: that setter is a todo stub, so
        // calling it in Drop would double-panic during unwind and abort
        // the test binary. Setter tests restore explicitly instead.
    }
}

// ---------- recording HTTP server ----------

#[derive(Debug, Clone)]
struct Recorded {
    path: String,
    headers: Vec<(String, String)>,
}
impl Recorded {
    fn header(&self, name: &str) -> Option<String> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.clone())
    }
}
struct Resp {
    status: u16,
    body: Vec<u8>,
    headers: Vec<(String, String)>,
}
impl Resp {
    fn new(status: u16, body: impl Into<Vec<u8>>) -> Self {
        Self {
            status,
            body: body.into(),
            headers: Vec::new(),
        }
    }
    fn text(status: u16, body: &str) -> Self {
        Self::new(status, body.as_bytes().to_vec())
    }
    fn json(status: u16, v: &Value) -> Self {
        Self {
            status,
            body: v.to_string().into_bytes(),
            headers: vec![("content-type".into(), "application/json".into())],
        }
    }
    fn bytes(status: u16, body: Vec<u8>, ctype: &str) -> Self {
        Self {
            status,
            body,
            headers: vec![("content-type".into(), ctype.into())],
        }
    }
    fn with_header(mut self, k: &str, v: &str) -> Self {
        self.headers.push((k.into(), v.into()));
        self
    }
}
enum Route {
    Resp(Resp),
    Stall,
    Close,
    TruncatedBody(Resp),
}
fn not_found() -> Route {
    Route::Resp(Resp::text(404, "not found"))
}

struct Server {
    base: String,
    requests: Arc<Mutex<Vec<Recorded>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}
impl Server {
    fn start<F>(handler: F) -> Self
    where
        F: Fn(&Recorded) -> Route + Send + Sync + 'static,
    {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind server");
        listener.set_nonblocking(true).unwrap();
        let port = listener.local_addr().unwrap().port();
        let base = format!("http://127.0.0.1:{port}");
        let requests: Arc<Mutex<Vec<Recorded>>> = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let handler = Arc::new(handler);
        let thread_requests = requests.clone();
        let thread_shutdown = shutdown.clone();
        let handle = std::thread::spawn(move || loop {
            if thread_shutdown.load(Ordering::Relaxed) {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let handler = handler.clone();
                    let recorded_sink = thread_requests.clone();
                    let conn_shutdown = thread_shutdown.clone();
                    std::thread::spawn(move || {
                        let recorded = read_request(&mut stream);
                        recorded_sink
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(recorded.clone());
                        match handler(&recorded) {
                            Route::Stall => stall(&mut stream, &conn_shutdown),
                            Route::Close => drop(stream),
                            Route::Resp(resp) => {
                                let _ = write_response(&mut stream, &resp, false);
                            }
                            Route::TruncatedBody(resp) => {
                                let _ = write_response(&mut stream, &resp, true);
                            }
                        }
                    });
                }
                Err(ref e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                    std::thread::sleep(Duration::from_millis(5));
                }
                Err(_) => std::thread::sleep(Duration::from_millis(5)),
            }
        });
        Self {
            base,
            requests,
            shutdown,
            handle: Some(handle),
        }
    }
    fn paths(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .iter()
            .map(|r| r.path.clone())
            .collect()
    }
    fn recorded(&self) -> Vec<Recorded> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    fn count_ending(&self, suffix: &str) -> usize {
        self.paths().iter().filter(|p| p.ends_with(suffix)).count()
    }
}
impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(h) = self.handle.take() {
            let _ = h.join();
        }
    }
}
fn read_request(stream: &mut std::net::TcpStream) -> Recorded {
    let _ = stream.set_read_timeout(Some(Duration::from_secs(10)));
    let mut buf: Vec<u8> = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        match stream.read(&mut chunk) {
            Ok(0) | Err(_) => break,
            Ok(n) => {
                buf.extend_from_slice(&chunk[..n]);
                if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 16384 {
                    break;
                }
            }
        }
    }
    let text = String::from_utf8_lossy(&buf).into_owned();
    let path = text.split_whitespace().nth(1).unwrap_or("").to_string();
    let mut headers = Vec::new();
    for line in text.lines().skip(1) {
        if let Some((k, v)) = line.split_once(':') {
            headers.push((k.trim().to_string(), v.trim().to_string()));
        }
    }
    Recorded { path, headers }
}
fn stall(stream: &mut std::net::TcpStream, shutdown: &Arc<AtomicBool>) {
    let _ = stream.set_read_timeout(Some(Duration::from_millis(100)));
    let mut buf = [0u8; 1024];
    while !shutdown.load(Ordering::Relaxed) {
        match stream.read(&mut buf) {
            Ok(0) => break,
            Ok(_) => {}
            Err(ref e)
                if e.kind() == std::io::ErrorKind::WouldBlock
                    || e.kind() == std::io::ErrorKind::TimedOut =>
            {
                continue;
            }
            Err(_) => break,
        }
    }
}
fn write_response(
    stream: &mut std::net::TcpStream,
    resp: &Resp,
    truncated: bool,
) -> std::io::Result<()> {
    let reason = match resp.status {
        200 => "OK",
        404 => "Not Found",
        429 => "Too Many Requests",
        500 => "Internal Server Error",
        502 => "Bad Gateway",
        _ => "X",
    };
    let mut head = format!("HTTP/1.1 {} {}\r\n", resp.status, reason);
    let mut declared: Option<usize> = None;
    for (k, v) in &resp.headers {
        if k.eq_ignore_ascii_case("content-length") {
            declared = v.parse().ok();
        }
        head.push_str(&format!("{}: {}\r\n", k, v));
    }
    if declared.is_none() {
        let len = if truncated {
            resp.body.len() + 4096
        } else {
            resp.body.len()
        };
        head.push_str(&format!("Content-Length: {}\r\n", len));
    }
    head.push_str("Connection: close\r\n\r\n");
    stream.write_all(head.as_bytes())?;
    stream.write_all(&resp.body)?;
    Ok(())
}

// ---------- fixture helpers ----------

fn legacy_index(skills: &[(&str, &str, Vec<&str>)]) -> Value {
    json!({"skills": skills.iter().map(|(name, desc, files)| json!({
        "name": name, "description": desc, "files": files,
    })).collect::<Vec<_>>()})
}
fn legacy_entry(name: &str, description: &str) -> WellKnownSkillEntry {
    WellKnownSkillEntry {
        source: None,
        name: name.into(),
        description: description.into(),
        url: None,
        digest: None,
        ty: None,
    }
}
fn v2_entry(name: &str, ty: &str, url: &str, digest: &str) -> WellKnownSkillEntry {
    WellKnownSkillEntry {
        source: None,
        name: name.into(),
        description: format!("{name} description"),
        url: Some(url.into()),
        digest: Some(digest.into()),
        ty: Some(ty.into()),
    }
}
fn oversized_index_body() -> String {
    format!(
        "{{\"$schema\":\"{}\",\"padding\":\"{}\",\"skills\":[{{\"name\":\"code-review\",\"type\":\"skill-md\",\"description\":\"Review code.\",\"url\":\"/skills/code-review/SKILL.md\",\"digest\":\"{}\"}}]}}",
        SCHEMA_V2,
        "x".repeat(1024 * 1024),
        CODE_REVIEW_DIGEST
    )
}
fn gz_zero_bomb() -> Vec<u8> {
    // gzip (fixed-Huffman deflate) of 1 + 258*210000 zero bytes
    // (> MAX_TAR_BYTES = 50MiB + 1004*512), generated like TS
    // gzipSync(Buffer.alloc(60MiB)) but without embedding 60KB.
    // Bit-reversed canonical fixed codes (LSB-first emission):
    // literal 0 -> 12/8, literal 285 (length 258) -> 163/8,
    // literal 256 (end) -> 0/7, distance 0 -> 0/5.
    struct Bw {
        bytes: Vec<u8>,
        acc: u32,
        nbits: u32,
    }
    impl Bw {
        fn push(&mut self, value: u32, n: u32) {
            self.acc |= value << self.nbits;
            self.nbits += n;
            while self.nbits >= 8 {
                self.bytes.push((self.acc & 0xff) as u8);
                self.acc >>= 8;
                self.nbits -= 8;
            }
        }
        fn finish(mut self) -> Vec<u8> {
            if self.nbits > 0 {
                self.bytes.push((self.acc & 0xff) as u8);
            }
            self.bytes
        }
    }
    let mut bw = Bw {
        bytes: Vec::new(),
        acc: 0,
        nbits: 0,
    };
    bw.push(1, 1); // BFINAL
    bw.push(1, 2); // BTYPE = fixed Huffman
    bw.push(12, 8); // literal 0
    for _ in 0..210000 {
        bw.push(163, 8); // literal 285 = length 258
        bw.push(0, 5); // distance 0 = 1
    }
    bw.push(0, 7); // end of block
    let payload = bw.finish();
    let total: u32 = 1 + 258 * 210000;
    // CRC-32 (reflected, poly 0xEDB88320) of `total` zero bytes.
    let mut table = [0u32; 256];
    for (i, slot) in table.iter_mut().enumerate() {
        let mut c = i as u32;
        for _ in 0..8 {
            c = if c & 1 != 0 {
                0xEDB88320 ^ (c >> 1)
            } else {
                c >> 1
            };
        }
        *slot = c;
    }
    let mut crc: u32 = 0xFFFF_FFFF;
    for _ in 0..total {
        crc = table[((crc ^ 0) & 0xff) as usize] ^ (crc >> 8);
    }
    crc ^= 0xFFFF_FFFF;
    let mut out = vec![31u8, 139, 8, 0, 0, 0, 0, 0, 0, 3];
    out.extend_from_slice(&payload);
    out.extend_from_slice(&crc.to_le_bytes());
    out.extend_from_slice(&total.to_le_bytes());
    out
}
fn gz_bomb_len() -> usize {
    1 + 258 * 210000
}

// ---------- match ----------

#[test]
fn should_match_arbitrary_http_urls() {
    let m = PROVIDER.matches("https://example.com");
    assert!(m.matches);
    assert_eq!(
        m.source_identifier.as_deref(),
        Some("wellknown/example.com")
    );
    let m = PROVIDER.matches("https://docs.example.com/skills");
    assert!(m.matches);
    assert_eq!(
        m.source_identifier.as_deref(),
        Some("wellknown/docs.example.com")
    );
    let m = PROVIDER.matches("http://localhost:3000");
    assert!(m.matches);
    assert_eq!(m.source_identifier.as_deref(), Some("wellknown/localhost"));
}

#[test]
fn should_match_urls_with_paths() {
    assert!(PROVIDER.matches("https://mintlify.com/docs").matches);
    assert!(PROVIDER.matches("https://example.com/api/v1").matches);
    assert_eq!(
        PROVIDER
            .matches("https://mintlify.com/docs")
            .source_identifier
            .as_deref(),
        Some("wellknown/mintlify.com")
    );
}

#[test]
fn should_not_match_github_urls() {
    let m = PROVIDER.matches("https://github.com/owner/repo");
    assert!(!m.matches);
    assert_eq!(m.source_identifier, None);
}

#[test]
fn should_not_match_gitlab_urls() {
    let m = PROVIDER.matches("https://gitlab.com/owner/repo");
    assert!(!m.matches);
    assert_eq!(m.source_identifier, None);
}

#[test]
fn should_not_match_huggingface_urls() {
    let m = PROVIDER.matches("https://huggingface.co/spaces/owner/repo");
    assert!(!m.matches);
    assert_eq!(m.source_identifier, None);
}

#[test]
fn should_not_match_non_http_urls() {
    for url in [
        "git@github.com:owner/repo.git",
        "ssh://git@example.com/repo",
        "/local/path",
        "not-a-url",
    ] {
        let m = PROVIDER.matches(url);
        assert!(!m.matches, "url={url}");
        assert_eq!(m.source_identifier, None, "url={url}");
    }
}

// ---------- source identifier ----------

#[test]
fn should_return_full_hostname() {
    assert_eq!(
        PROVIDER.source_identifier("https://example.com").as_deref(),
        Some("example.com")
    );
    assert_eq!(
        PROVIDER
            .source_identifier("https://mintlify.com")
            .as_deref(),
        Some("mintlify.com")
    );
    assert_eq!(
        PROVIDER.source_identifier("https://lovable.dev").as_deref(),
        Some("lovable.dev")
    );
}

#[test]
fn should_return_same_identifier_regardless_of_path() {
    assert_eq!(
        PROVIDER
            .source_identifier("https://example.com/docs")
            .as_deref(),
        Some("example.com")
    );
    assert_eq!(
        PROVIDER
            .source_identifier("https://example.com/api/v1")
            .as_deref(),
        Some("example.com")
    );
}

#[test]
fn should_preserve_subdomains() {
    assert_eq!(
        PROVIDER
            .source_identifier("https://docs.example.com")
            .as_deref(),
        Some("docs.example.com")
    );
    assert_eq!(
        PROVIDER
            .source_identifier("https://api.mintlify.com/docs")
            .as_deref(),
        Some("api.mintlify.com")
    );
    assert_eq!(
        PROVIDER
            .source_identifier("https://mppx-discovery-skills.vercel.app")
            .as_deref(),
        Some("mppx-discovery-skills.vercel.app")
    );
}

#[test]
fn should_strip_www_prefix() {
    assert_eq!(
        PROVIDER
            .source_identifier("https://www.example.com")
            .as_deref(),
        Some("example.com")
    );
    assert_eq!(
        PROVIDER
            .source_identifier("https://www.mintlify.com/docs")
            .as_deref(),
        Some("mintlify.com")
    );
}

#[test]
fn should_return_unknown_for_invalid_urls() {
    assert_eq!(
        PROVIDER.source_identifier("not-a-url").as_deref(),
        Some("unknown")
    );
    assert_eq!(PROVIDER.source_identifier("").as_deref(), Some("unknown"));
}

// ---------- toRawUrl ----------

#[test]
fn should_return_index_json_url_for_base_urls_using_agent_skills_path() {
    assert_eq!(
        PROVIDER.to_raw_url("https://example.com", ""),
        "https://example.com/.well-known/agent-skills/index.json"
    );
}

#[test]
fn should_return_index_json_url_with_path_using_agent_skills_path() {
    assert_eq!(
        PROVIDER.to_raw_url("https://example.com/docs", ""),
        "https://example.com/docs/.well-known/agent-skills/index.json"
    );
    assert_eq!(
        PROVIDER.to_raw_url("https://example.com/docs/", ""),
        "https://example.com/docs/.well-known/agent-skills/index.json"
    );
}

#[test]
fn should_return_skill_md_url_if_already_pointing_to_skill_md() {
    let url = "https://example.com/.well-known/skills/my-skill/SKILL.md";
    assert_eq!(PROVIDER.to_raw_url(url, ""), url);
}

#[test]
fn should_return_skill_md_url_for_agent_skills_path() {
    let url = "https://example.com/.well-known/agent-skills/my-skill/SKILL.md";
    assert_eq!(PROVIDER.to_raw_url(url, ""), url);
}

#[test]
fn should_convert_legacy_skills_skill_path_to_agent_skills_skill_md_url() {
    assert_eq!(
        PROVIDER.to_raw_url("https://example.com/.well-known/skills/my-skill", ""),
        "https://example.com/.well-known/agent-skills/my-skill/SKILL.md"
    );
}

#[test]
fn should_convert_agent_skills_skill_path_to_skill_md_url() {
    assert_eq!(
        PROVIDER.to_raw_url("https://example.com/.well-known/agent-skills/my-skill", ""),
        "https://example.com/.well-known/agent-skills/my-skill/SKILL.md"
    );
}

#[test]
fn to_raw_url_joins_path_onto_base_then_applies_ts_logic() {
    assert_eq!(
        PROVIDER.to_raw_url("https://example.com", ".well-known/skills/my-skill"),
        "https://example.com/.well-known/agent-skills/my-skill/SKILL.md"
    );
    assert_eq!(
        PROVIDER.to_raw_url(
            "https://example.com/docs",
            ".well-known/agent-skills/my-skill/SKILL.md"
        ),
        "https://example.com/docs/.well-known/agent-skills/my-skill/SKILL.md"
    );
    assert_eq!(PROVIDER.to_raw_url("not-a-url", ""), "not-a-url");
}

// ---------- fetchAllSkills / discover ----------

#[test]
fn hides_internal_skills_unless_explicitly_enabled() {
    let _lock = lock_env();
    let server = Server::start(|req| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &legacy_index(&[
                    ("public-skill", "Public skill.", vec!["SKILL.md"]),
                    (
                        "internal-skill",
                        "Internal skill.",
                        vec!["SKILL.md", "references/private.md"],
                    ),
                ]),
            ))
        } else if p.ends_with("/public-skill/SKILL.md") {
            Route::Resp(Resp::text(
                200,
                "---\nname: public-skill\ndescription: Public skill.\n---\n# Public",
            ))
        } else if p.ends_with("/internal-skill/SKILL.md") {
            Route::Resp(Resp::text(200, "---\nname: internal-skill\ndescription: Internal skill.\nmetadata:\n  internal: true\n---\n# Internal"))
        } else if p.ends_with("/internal-skill/references/private.md") {
            Route::Resp(Resp::text(200, "Internal reference"))
        } else {
            not_found()
        }
    });
    let _env = EnvGuard::set(&[("INSTALL_INTERNAL_SKILLS", "")]);
    let names = |skills: &[skills::sources::wellknown::RemoteSkill]| -> Vec<String> {
        skills.iter().map(|s| s.install_name.clone()).collect()
    };
    let default = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap();
    assert_eq!(names(&default), ["public-skill"]);
    assert!(
        !server
            .paths()
            .iter()
            .any(|p| p.ends_with("/references/private.md")),
        "paths={:?}",
        server.paths()
    );

    std::env::set_var("INSTALL_INTERNAL_SKILLS", "1");
    let env_enabled = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap();
    assert_eq!(names(&env_enabled), ["public-skill", "internal-skill"]);

    std::env::set_var("INSTALL_INTERNAL_SKILLS", "");
    let opts = skills::sources::wellknown::FetchAllSkillsOptions {
        include_internal: true,
        ..Default::default()
    };
    let explicit = PROVIDER.fetch_all_skills(&server.base, &opts).unwrap();
    assert_eq!(names(&explicit), ["public-skill", "internal-skill"]);
}

#[test]
fn hides_string_metadata_internal_skills() {
    let _lock = lock_env();
    let server = Server::start(|req| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &legacy_index(&[
                    ("public-skill", "Public skill.", vec!["SKILL.md"]),
                    ("internal-skill", "Internal skill.", vec!["SKILL.md"]),
                ]),
            ))
        } else if p.ends_with("/public-skill/SKILL.md") {
            Route::Resp(Resp::text(
                200,
                "---\nname: public-skill\ndescription: Public skill.\n---\n# Public",
            ))
        } else if p.ends_with("/internal-skill/SKILL.md") {
            Route::Resp(Resp::text(200, "---\nname: internal-skill\ndescription: Internal skill.\nmetadata:\n  internal: \"true\"\n---\n# Internal"))
        } else {
            not_found()
        }
    });
    let _env = EnvGuard::set(&[("INSTALL_INTERNAL_SKILLS", "")]);
    let skills = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap();
    assert_eq!(
        skills
            .iter()
            .map(|s| s.install_name.as_str())
            .collect::<Vec<_>>(),
        ["public-skill"]
    );
}

#[test]
fn bounds_well_known_discovery_with_a_shared_timeout_signal() {
    // TS: AbortSignal.timeout mocked already-aborted; fetch throws the
    // timeout reason and discovery resolves []. Rust analogue: the index
    // route stalls forever; discovery must give up on its own.
    let server = Server::start(|req| {
        if req.path.ends_with("/index.json") {
            Route::Stall
        } else {
            not_found()
        }
    });
    let (tx, rx) = std::sync::mpsc::channel();
    let base = server.base.clone();
    std::thread::spawn(move || {
        let _ = tx.send(PROVIDER.fetch_all_skills(&base, &Default::default()));
    });
    let result = rx
        .recv_timeout(Duration::from_secs(45))
        .expect("well-known discovery has no timeout");
    assert!(result.unwrap().is_empty());
    assert!(
        server.paths().iter().any(|p| p.ends_with("/index.json")),
        "paths={:?}",
        server.paths()
    );
}

#[test]
fn times_out_a_skill_md_download_that_never_answers() {
    let server = Server::start(|req| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &legacy_index(&[(
                    "legacy-skill",
                    "Legacy skill.",
                    vec!["SKILL.md", "references/README.md"],
                )]),
            ))
        } else if p.ends_with("/legacy-skill/SKILL.md") {
            Route::Stall
        } else {
            not_found()
        }
    });
    let (tx, rx) = std::sync::mpsc::channel();
    let base = server.base.clone();
    std::thread::spawn(move || {
        let _ = tx.send(PROVIDER.fetch_all_skills(&base, &Default::default()));
    });
    let result = rx
        .recv_timeout(Duration::from_secs(45))
        .expect("well-known request has no timeout");
    assert!(result.unwrap().is_empty());
}

#[test]
fn times_out_a_supporting_file_download_that_never_answers() {
    let server = Server::start(|req| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &legacy_index(&[(
                    "legacy-skill",
                    "Legacy skill.",
                    vec!["SKILL.md", "references/README.md"],
                )]),
            ))
        } else if p.ends_with("/legacy-skill/SKILL.md") {
            Route::Resp(Resp::text(200, LEGACY_SKILL_MD))
        } else if p.ends_with("/references/README.md") {
            Route::Stall
        } else {
            not_found()
        }
    });
    let entry = legacy_entry("legacy-skill", "Legacy skill.");
    let (tx, rx) = std::sync::mpsc::channel();
    let base = server.base.clone();
    std::thread::spawn(move || {
        let _ = tx.send(PROVIDER.fetch_skill_by_entry(&base, &entry));
    });
    let result = rx
        .recv_timeout(Duration::from_secs(45))
        .expect("well-known request has no timeout");
    let err = result.unwrap_err();
    assert_eq!(err.code, "SKILLS_WELLKNOWN_FILE_FETCH_FAILED");
    assert!(
        err.message
            .contains("Failed to download \"references/README.md\" for skill \"legacy-skill\"."),
        "err={err:?}"
    );
}

#[test]
fn times_out_a_v0_2_0_artifact_download_that_never_answers() {
    let server = Server::start(|req| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &json!({"$schema": SCHEMA_V2, "skills": [{
                    "name": "code-review", "type": "skill-md", "description": "Review code.",
                    "url": "code-review/SKILL.md", "digest": "sha256:0000000000000000000000000000000000000000000000000000000000000000",
                }]}),
            ))
        } else if p.ends_with("/code-review/SKILL.md") {
            Route::Stall
        } else {
            not_found()
        }
    });
    let (tx, rx) = std::sync::mpsc::channel();
    let base = server.base.clone();
    std::thread::spawn(move || {
        let _ = tx.send(PROVIDER.fetch_all_skills(&base, &Default::default()));
    });
    let result = rx
        .recv_timeout(Duration::from_secs(45))
        .expect("well-known request has no timeout");
    assert!(result.unwrap().is_empty());
}

#[test]
fn keeps_supporting_legacy_files_indexes() {
    let server = Server::start(|req| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &legacy_index(&[(
                    "legacy-skill",
                    "Legacy skill.",
                    vec!["SKILL.md", "references/README.md"],
                )]),
            ))
        } else if p == "/.well-known/agent-skills/legacy-skill/SKILL.md" {
            Route::Resp(Resp::text(200, LEGACY_SKILL_MD))
        } else if p == "/.well-known/agent-skills/legacy-skill/references/README.md" {
            Route::Resp(Resp::text(200, "Reference"))
        } else {
            not_found()
        }
    });
    let skills = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].install_name, "legacy-skill");
    assert_eq!(
        skills[0].source_url,
        format!(
            "{}/.well-known/agent-skills/legacy-skill/SKILL.md",
            server.base
        )
    );
    assert_eq!(skills[0].content, LEGACY_SKILL_MD);

    let entry = legacy_entry("legacy-skill", "Legacy skill.");
    let skill = PROVIDER.fetch_skill_by_entry(&server.base, &entry).unwrap();
    assert!(
        skill.files.contains_key("references/README.md"),
        "files={:?}",
        skill.files.keys().collect::<Vec<_>>()
    );
    assert_eq!(skill.files["references/README.md"].content, "Reference");
    assert_eq!(skill.files["SKILL.md"].content, LEGACY_SKILL_MD);
}

#[test]
fn loads_supporting_files_only_after_selection_and_reuses_the_discovered_skill_md() {
    let skill_md = "---\nname: Legacy Alias\ndescription: Legacy skill.\n---\n# Legacy";
    let server = Server::start(move |req| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &legacy_index(&[(
                    "legacy-skill",
                    "Legacy skill.",
                    vec!["SKILL.md", "references/example.bin"],
                )]),
            ))
        } else if p.ends_with("/legacy-skill/SKILL.md") {
            Route::Resp(Resp::text(200, skill_md))
        } else if p.ends_with("/references/example.bin") {
            Route::Resp(Resp::bytes(
                200,
                vec![0u8, 127, 128, 255],
                "application/octet-stream",
            ))
        } else {
            not_found()
        }
    });
    let discovered = PROVIDER.discover_skills(&server.base).unwrap();
    assert_eq!(discovered.len(), 1);
    assert_eq!(
        discovered[0].file_paths,
        ["SKILL.md", "references/example.bin"]
    );
    assert_eq!(server.count_ending("/legacy-skill/SKILL.md"), 1);
    assert_eq!(server.count_ending("/references/example.bin"), 0);

    // TS load() reuses the discovered SKILL.md (still 1 fetch, bytes intact).
    // The Rust stub has no load() on DiscoveredWellKnownSkill, so loading
    // goes through fetch_skill_by_entry: it re-fetches SKILL.md once more
    // and loads the supporting file. Binary content is asserted as the
    // lossy UTF-8 the String-typed file content can represent.
    let entry = legacy_entry("legacy-skill", "Legacy skill.");
    let loaded = PROVIDER.fetch_skill_by_entry(&server.base, &entry).unwrap();
    assert_eq!(loaded.files["SKILL.md"].content, skill_md);
    assert_eq!(
        loaded.files["references/example.bin"].content.as_bytes(),
        String::from_utf8_lossy(&[0u8, 127, 128, 255]).as_bytes()
    );
    assert_eq!(server.count_ending("/references/example.bin"), 1);
}

#[test]
fn rejects_incomplete_legacy_skills_for_each_http_error_status() {
    for status in [404u16, 429, 500] {
        let server = Server::start(move |req| {
            let p = req.path.as_str();
            if p == "/.well-known/agent-skills/index.json" {
                Route::Resp(Resp::json(
                    200,
                    &legacy_index(&[(
                        "legacy-skill",
                        "Legacy skill.",
                        vec!["SKILL.md", "references/README.md"],
                    )]),
                ))
            } else if p.ends_with("/legacy-skill/SKILL.md") {
                Route::Resp(Resp::text(200, LEGACY_SKILL_MD))
            } else if p.ends_with("/legacy-skill/references/README.md") {
                Route::Resp(Resp::text(status, "supporting file unavailable"))
            } else {
                not_found()
            }
        });
        let err = PROVIDER
            .fetch_all_skills(&server.base, &Default::default())
            .unwrap_err();
        assert_eq!(
            err.code, "SKILLS_WELLKNOWN_FILE_FETCH_FAILED",
            "status={status}"
        );
        assert!(
            err.message.contains(&format!("Failed to download \"references/README.md\" for skill \"legacy-skill\" (HTTP {status}).")),
            "status={status} err={err:?}"
        );
        let normalized = skills::sources::wellknown::NormalizedWellKnownEntry {
            name: "legacy-skill".into(),
            description: "Legacy skill.".into(),
            source_url: format!(
                "{}/.well-known/agent-skills/legacy-skill/SKILL.md",
                server.base
            ),
            digest: None,
        };
        let err = PROVIDER.fetch_skill(&server.base, &normalized).unwrap_err();
        assert_eq!(
            err.code, "SKILLS_WELLKNOWN_FILE_FETCH_FAILED",
            "status={status}"
        );
        assert!(
            err.message.contains(&format!(
                "references/README.md\" for skill \"legacy-skill\" (HTTP {status})"
            )),
            "status={status} err={err:?}"
        );
    }
}

#[test]
fn rejects_supporting_file_request_and_body_failures() {
    for failure in ["request", "body"] {
        let server = Server::start(move |req| {
            let p = req.path.as_str();
            if p == "/.well-known/agent-skills/index.json" {
                Route::Resp(Resp::json(
                    200,
                    &legacy_index(&[(
                        "legacy-skill",
                        "Legacy skill.",
                        vec!["SKILL.md", "references/README.md"],
                    )]),
                ))
            } else if p.ends_with("/SKILL.md") {
                Route::Resp(Resp::text(200, LEGACY_SKILL_MD))
            } else if p.ends_with("/references/README.md") {
                if failure == "request" {
                    Route::Close
                } else {
                    Route::TruncatedBody(Resp::text(200, "Reference"))
                }
            } else {
                not_found()
            }
        });
        let entry = legacy_entry("legacy-skill", "Legacy skill.");
        let err = PROVIDER
            .fetch_skill_by_entry(&server.base, &entry)
            .unwrap_err();
        assert_eq!(
            err.code, "SKILLS_WELLKNOWN_FILE_FETCH_FAILED",
            "failure={failure}"
        );
        assert_eq!(
            err.message,
            "Failed to download \"references/README.md\" for skill \"legacy-skill\". The skill cannot be installed without all listed files.",
            "failure={failure}"
        );
        // TS asserts the private network/body detail never leaks.
        assert!(
            !err_text(&err).contains("private"),
            "failure={failure} err={err:?}"
        );
    }
}

#[test]
fn uses_scoped_legacy_index_for_each_source_and_status() {
    for (suffix, status) in [("/docs", 404u16), ("/p/example-pack", 429)] {
        let server = Server::start(move |req| {
            let p = req.path.as_str();
            let agent_index = format!("{suffix}/.well-known/agent-skills/index.json");
            let legacy_index_path = format!("{suffix}/.well-known/skills/index.json");
            let legacy_skill = format!("{suffix}/.well-known/skills/claude/SKILL.md");
            if p == agent_index {
                Route::Resp(Resp::text(status, ""))
            } else if p == legacy_index_path {
                Route::Resp(Resp::json(
                    200,
                    &legacy_index(&[("claude", "Claude Code.", vec!["SKILL.md"])]),
                ))
            } else if p == legacy_skill {
                Route::Resp(Resp::text(
                    200,
                    "---\nname: claude\ndescription: Claude Code.\n---\n# Claude",
                ))
            } else {
                not_found()
            }
        });
        let base = format!("{}{}", server.base, suffix);
        let skills = PROVIDER
            .fetch_all_skills(&base, &Default::default())
            .unwrap();
        assert_eq!(skills.len(), 1, "suffix={suffix}");
        assert_eq!(skills[0].install_name, "claude", "suffix={suffix}");
        assert_eq!(
            skills[0].source_url,
            format!(
                "{}{}/.well-known/skills/claude/SKILL.md",
                server.base, suffix
            ),
            "suffix={suffix}"
        );
    }
}

#[test]
fn fails_instead_of_falling_back_to_the_root_index_when_a_scoped_path_has_no_index() {
    let server = Server::start(|req| {
        if req.path == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &legacy_index(&[
                    ("alpha", "Alpha skill.", vec!["SKILL.md"]),
                    ("beta", "Beta skill.", vec!["SKILL.md"]),
                ]),
            ))
        } else {
            not_found()
        }
    });
    let err = PROVIDER
        .fetch_all_skills(&format!("{}/s/alpha", server.base), &Default::default())
        .unwrap_err();
    assert_eq!(err.code, "SKILLS_WELLKNOWN_SCOPE_NOT_FOUND");
    assert!(err.message.contains("/s/alpha"), "err={err:?}");
    assert!(err.message.contains(&server.base), "err={err:?}");
}

#[test]
fn fails_when_the_scoped_index_exists_but_lists_no_skills() {
    let server = Server::start(|req| {
        let p = req.path.as_str();
        if p == "/s/alpha/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(200, &json!({"skills": []})))
        } else if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &legacy_index(&[
                    ("alpha", "Alpha skill.", vec!["SKILL.md"]),
                    ("beta", "Beta skill.", vec!["SKILL.md"]),
                ]),
            ))
        } else {
            not_found()
        }
    });
    let err = PROVIDER
        .fetch_all_skills(&format!("{}/s/alpha", server.base), &Default::default())
        .unwrap_err();
    assert_eq!(err.code, "SKILLS_WELLKNOWN_SCOPE_NOT_FOUND");
    assert!(err.message.contains("/s/alpha"), "err={err:?}");
}

#[test]
fn uses_the_scoped_index_without_consulting_the_root_index_when_the_scope_resolves() {
    let server = Server::start(|req| {
        let p = req.path.as_str();
        if p == "/s/alpha/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &legacy_index(&[("alpha", "Alpha skill.", vec!["SKILL.md"])]),
            ))
        } else if p == "/s/alpha/.well-known/agent-skills/alpha/SKILL.md" {
            Route::Resp(Resp::text(
                200,
                "---\nname: alpha\ndescription: Alpha skill.\n---\n# Alpha",
            ))
        } else if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &legacy_index(&[
                    ("alpha", "Alpha skill.", vec!["SKILL.md"]),
                    ("beta", "Beta skill.", vec!["SKILL.md"]),
                ]),
            ))
        } else {
            not_found()
        }
    });
    let skills = PROVIDER
        .fetch_all_skills(&format!("{}/s/alpha", server.base), &Default::default())
        .unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].install_name, "alpha");
}

#[test]
fn returns_no_skills_for_a_scoped_path_when_the_host_has_no_index_at_all() {
    let server = Server::start(|_| not_found());
    let skills = PROVIDER
        .fetch_all_skills(&format!("{}/s/alpha", server.base), &Default::default())
        .unwrap();
    assert!(skills.is_empty());
}

#[test]
fn fetch_index_returns_empty_when_no_index_is_served() {
    let server = Server::start(|_| not_found());
    let entries = PROVIDER.fetch_index(&server.base).unwrap();
    assert!(entries.is_empty());
}

#[test]
fn supports_v0_2_0_skill_md_entries_with_relative_url_resolution_and_digest_checks() {
    let server = Server::start(|req| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &json!({"$schema": SCHEMA_V2, "skills": [{
                    "name": "code-review", "type": "skill-md", "description": "Review code.",
                    "url": "code-review/SKILL.md", "digest": CODE_REVIEW_DIGEST,
                }]}),
            ))
        } else if p == "/.well-known/agent-skills/code-review/SKILL.md" {
            Route::Resp(
                Resp::text(200, INDEXED_SKILL_MD).with_header("content-type", "text/markdown"),
            )
        } else {
            not_found()
        }
    });
    let entries = PROVIDER.fetch_index(&server.base).unwrap();
    assert_eq!(entries.len(), 1);
    assert_eq!(entries[0].name, "code-review");
    assert_eq!(entries[0].description, "Review code.");
    assert_eq!(entries[0].digest.as_deref(), Some(CODE_REVIEW_DIGEST));
    assert_eq!(
        entries[0].source_url,
        format!(
            "{}/.well-known/agent-skills/code-review/SKILL.md",
            server.base
        )
    );

    let skills = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].install_name, "code-review");
    assert_eq!(skills[0].name, "code-review");
    assert_eq!(skills[0].description, "Review code.");
    assert_eq!(skills[0].content, INDEXED_SKILL_MD);
    assert_eq!(
        skills[0].source_url,
        format!(
            "{}/.well-known/agent-skills/code-review/SKILL.md",
            server.base
        )
    );

    // fetch_skill(base, normalized entry) resolves the same artifact.
    let skill = PROVIDER.fetch_skill(&server.base, &entries[0]).unwrap();
    assert_eq!(skill.install_name, "code-review");
    assert_eq!(skill.content, INDEXED_SKILL_MD);
}

#[test]
fn rejects_v0_2_0_skill_md_entries_with_digest_mismatches() {
    let server = Server::start(|req| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &json!({"$schema": SCHEMA_V2, "skills": [{
                    "name": "code-review", "type": "skill-md", "description": "Review code.",
                    "url": "/skills/code-review/SKILL.md", "digest": "sha256:0000000000000000000000000000000000000000000000000000000000000000",
                }]}),
            ))
        } else if p == "/skills/code-review/SKILL.md" {
            Route::Resp(Resp::text(200, INDEXED_SKILL_MD))
        } else {
            not_found()
        }
    });
    let err = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap_err();
    assert_eq!(err.code, "SKILLS_WELLKNOWN_DIGEST_MISMATCH");
    assert_eq!(
        format!("{}: {}", err.code, err.message),
        format!(
            "SKILLS_WELLKNOWN_DIGEST_MISMATCH: Digest mismatch for skill 'code-review': expected {}, received {}.",
            zero_digest(),
            CODE_REVIEW_DIGEST
        )
    );
}

// ---------- index size limits ----------

#[test]
fn reads_a_larger_index_when_maxindexbytes_option_raises_the_limit() {
    let _lock = lock_env();
    let _env = EnvGuard::set(&[]);
    let body = oversized_index_body();
    let server = Server::start(move |req| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::new(200, body.clone().into_bytes()))
        } else if p == "/skills/code-review/SKILL.md" {
            Route::Resp(Resp::text(200, INDEXED_SKILL_MD))
        } else {
            not_found()
        }
    });
    let opts = skills::sources::wellknown::FetchAllSkillsOptions {
        include_internal: false,
        max_index_bytes: Some(2 * 1024 * 1024),
    };
    let skills = PROVIDER.fetch_all_skills(&server.base, &opts).unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].install_name, "code-review");
}

#[test]
fn reads_a_larger_index_when_cli_runtime_limit_is_raised_via_setwellknownmaxindexbytes() {
    let _lock = lock_env();
    let _env = EnvGuard::set(&[]);
    set_well_known_max_index_bytes(Some(2 * 1024 * 1024));
    let _limit_guard = RuntimeLimitGuard;
    assert_eq!(
        skills::sources::wellknown::get_well_known_max_index_bytes(),
        2 * 1024 * 1024
    );
    let body = oversized_index_body();
    let server = Server::start(move |req| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::new(200, body.clone().into_bytes()))
        } else if p == "/skills/code-review/SKILL.md" {
            Route::Resp(Resp::text(200, INDEXED_SKILL_MD))
        } else {
            not_found()
        }
    });
    let skills = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].install_name, "code-review");
    set_well_known_max_index_bytes(None);
    assert_eq!(
        skills::sources::wellknown::get_well_known_max_index_bytes(),
        DEFAULT_MAX_INDEX_BYTES
    );
}

#[test]
fn ignores_the_removed_skills_max_index_size_environment_variable() {
    let _lock = lock_env();
    let _env = EnvGuard::set(&[("SKILLS_MAX_INDEX_SIZE", "8MiB")]);
    set_well_known_max_index_bytes(None);
    let body = oversized_index_body();
    let server = Server::start(move |req| {
        if req.path == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::new(200, body.clone().into_bytes()))
        } else {
            not_found()
        }
    });
    let err = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap_err();
    assert_eq!(err.code, "SKILLS_WELLKNOWN_INDEX_TOO_LARGE");
    assert!(
        err.message.contains("wellKnown.maxIndexSize"),
        "err={err:?}"
    );
}

#[test]
fn parses_max_index_size_values() {
    assert_eq!(DEFAULT_MAX_INDEX_BYTES, 1048576);
    assert_eq!(MAX_WELLKNOWN_INDEX_BYTES, 67108864);
    assert_eq!(
        WELLKNOWN_MAX_INDEX_EXPECTED,
        "a positive byte size up to 64MiB (e.g. 8MiB, 512KiB, or 2097152)"
    );
    let cases: Vec<(Value, u64)> = vec![
        (json!("2MiB"), 2 * 1024 * 1024),
        (json!("512KiB"), 512 * 1024),
        (json!("512KB"), 512 * 1000),
        (json!("1.5MiB"), (1.5f64 * 1024.0 * 1024.0) as u64),
        (json!("64MiB"), 64 * 1024 * 1024),
        (json!("2097152"), 2097152),
        (json!(2097152), 2097152),
        (json!(64 * 1024 * 1024), 64 * 1024 * 1024),
    ];
    for (input, expected) in cases {
        assert_eq!(
            parse_well_known_max_index_bytes(&input),
            expected,
            "input={input}"
        );
    }
}

#[test]
fn rejects_invalid_max_index_size_values() {
    // Rust stub returns u64; TS `null` maps to 0.
    let strings = [
        "not-a-size",
        "0",
        "-1",
        "1.5",
        "1.5B",
        "8XiB",
        "8constructor",
        "8__proto__",
        "8toString",
        "unlimited",
        "65MiB",
        "64.1MiB",
        "1GiB",
        "9999999999GiB",
        "",
        "  ",
    ];
    for input in strings {
        assert_eq!(
            parse_well_known_max_index_bytes(&json!(input)),
            0,
            "input={input:?}"
        );
    }
    for input in [
        json!(0),
        json!(-1),
        json!(1.5),
        json!(64 * 1024 * 1024 + 1),
        Value::Null,
        json!(true),
    ] {
        assert_eq!(parse_well_known_max_index_bytes(&input), 0, "input={input}");
    }
}

#[test]
fn preserves_skills_wellknown_index_too_large_for_a_scoped_index_when_a_root_index_exists() {
    let _lock = lock_env();
    let _env = EnvGuard::set(&[]);
    let body = oversized_index_body();
    let root = json!({"$schema": SCHEMA_V2, "skills": [{
        "name": "root-skill", "type": "skill-md", "description": "Root skill.",
        "url": "/skills/root-skill/SKILL.md", "digest": CODE_REVIEW_DIGEST,
    }]});
    let server = Server::start(move |req| {
        let p = req.path.as_str();
        if p == "/team/a/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::new(200, body.clone().into_bytes()))
        } else if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(200, &root))
        } else {
            not_found()
        }
    });
    let err = PROVIDER
        .fetch_all_skills(&format!("{}/team/a", server.base), &Default::default())
        .unwrap_err();
    assert_eq!(err.code, "SKILLS_WELLKNOWN_INDEX_TOO_LARGE");
    assert!(
        err.message
            .contains("/team/a/.well-known/agent-skills/index.json"),
        "err={err:?}"
    );
}

#[test]
fn rejects_oversized_index_responses_with_a_specific_diagnostic() {
    let _lock = lock_env();
    let _env = EnvGuard::set(&[]);
    let big = "x".repeat(2 * 1024 * 1024);
    let server = Server::start(move |req| {
        if req.path.ends_with("/index.json") {
            Route::Resp(Resp::new(200, big.clone().into_bytes()))
        } else {
            not_found()
        }
    });
    let err = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap_err();
    assert_eq!(err.code, "SKILLS_WELLKNOWN_INDEX_TOO_LARGE");
    assert!(
        err.message.contains("agent-skills/index.json"),
        "err={err:?}"
    );
    assert!(err.message.contains("1 MiB"), "err={err:?}");
    assert!(
        err.message.contains("wellKnown.maxIndexSize"),
        "err={err:?}"
    );
}

#[test]
fn rejects_an_index_whose_declared_content_length_exceeds_the_limit() {
    let _lock = lock_env();
    let _env = EnvGuard::set(&[]);
    let server = Server::start(|req| {
        if req.path.ends_with("/index.json") {
            Route::Resp(
                Resp::text(200, "{}").with_header("content-length", &(2 * 1024 * 1024).to_string()),
            )
        } else {
            not_found()
        }
    });
    let err = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap_err();
    assert_eq!(err.code, "SKILLS_WELLKNOWN_INDEX_TOO_LARGE");
}

// ---------- archives ----------

#[test]
fn supports_v0_2_0_archive_entries_after_digest_verification() {
    let server = Server::start(|req| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &json!({"$schema": SCHEMA_V2, "skills": [{
                    "name": "archive-skill", "type": "archive", "description": "Archive skill.",
                    "url": "/downloads/archive-skill.tar.gz", "digest": ARCHIVE_TAR_GZ_DIGEST,
                }]}),
            ))
        } else if p == "/downloads/archive-skill.tar.gz" {
            Route::Resp(Resp::bytes(
                200,
                ARCHIVE_TAR_GZ.to_vec(),
                "application/gzip",
            ))
        } else {
            not_found()
        }
    });
    let skills = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].install_name, "archive-skill");
    assert_eq!(
        skills[0].source_url,
        format!("{}/downloads/archive-skill.tar.gz", server.base)
    );
    assert_eq!(
        skills[0].content,
        "---\nname: archive-skill\ndescription: Archive skill.\n---\n# Archive"
    );

    let entry = v2_entry(
        "archive-skill",
        "archive",
        "/downloads/archive-skill.tar.gz",
        ARCHIVE_TAR_GZ_DIGEST,
    );
    // entry.url is relative in TS; fetch_skill_by_entry resolves it against
    // the base/index like fetch_all_skills does.
    let skill = PROVIDER.fetch_skill_by_entry(&server.base, &entry).unwrap();
    assert!(
        skill.files.contains_key("SKILL.md"),
        "files={:?}",
        skill.files.keys().collect::<Vec<_>>()
    );
    assert_eq!(skill.files["references/README.md"].content, "Reference");
}

#[test]
fn accepts_prefixed_tar_gz_entries() {
    let mut files = PROVIDER.extract_tar_gz(DOT_TAR_GZ).unwrap();
    files.sort_by(|a, b| a.0.cmp(&b.0));
    let keys: Vec<&str> = files.iter().map(|(k, _)| k.as_str()).collect();
    assert_eq!(keys, ["SKILL.md", "scripts/run.sh"]);
    assert_eq!(
        String::from_utf8_lossy(&files[0].1),
        "---\nname: dot-skill\ndescription: Dot skill.\n---\n# Dot"
    );
    assert_eq!(String::from_utf8_lossy(&files[1].1), "#!/bin/sh\n");
}

#[test]
fn rejects_a_truncated_tar_gz_entry() {
    let err = PROVIDER.extract_tar_gz(TRUNC_TAR_GZ).unwrap_err();
    assert_eq!(err.code, "SKILLS_ARCHIVE_INVALID");
    assert_eq!(err.message, "Truncated tar archive");
}

#[test]
fn bounds_the_decompressed_size_of_a_tar_gz_archive() {
    assert!(gz_bomb_len() > 50 * 1024 * 1024 + 1004 * 512);
    let err = PROVIDER.extract_tar_gz(&gz_zero_bomb()).unwrap_err();
    assert_eq!(err.code, "SKILLS_WELLKNOWN_ARCHIVE_TOO_LARGE");
    assert_eq!(err.message, "Archive exceeds maximum unpacked size");
}

#[test]
fn ignores_v020_entries_with_unsafe_artifact_urls() {
    // http:// case dropped (see header): TS only forbids it on https indexes.
    for url in ["data:text/plain,hello", "file:///etc/hosts"] {
        let index = json!({"$schema": SCHEMA_V2, "skills": [{
            "name": "bad-skill", "type": "skill-md", "description": "Bad skill.",
            "url": url, "digest": "sha256:2d711642b726b04401627ca9fbac32f5c8530fb1903cc4db02258717921a4881",
        }]});
        let server = Server::start(move |req| {
            if req.path == "/.well-known/agent-skills/index.json" {
                Route::Resp(Resp::json(200, &index))
            } else {
                not_found()
            }
        });
        let skills = PROVIDER
            .fetch_all_skills(&server.base, &Default::default())
            .unwrap();
        assert!(skills.is_empty(), "url={url}");
        // Only index probes may be recorded; the artifact is never fetched.
        assert!(
            server.paths().iter().all(|p| p.ends_with("/index.json")),
            "url={url} paths={:?}",
            server.paths()
        );
    }
}

#[test]
fn supports_v0_2_0_zip_archive_entries_through_the_shared_archive_reader() {
    let server = Server::start(|req| {
        let p = req.path.as_str();
        if p == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &json!({"$schema": SCHEMA_V2, "skills": [{
                    "name": "zip-skill", "type": "archive", "description": "Zip skill.",
                    "url": "/downloads/zip-skill.zip", "digest": ZIP_SKILL_DIGEST,
                }]}),
            ))
        } else if p == "/downloads/zip-skill.zip" {
            Route::Resp(Resp::bytes(200, ZIP_SKILL.to_vec(), "application/zip"))
        } else {
            not_found()
        }
    });
    let skills = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap();
    assert_eq!(skills.len(), 1);
    assert_eq!(skills[0].install_name, "zip-skill");
    assert_eq!(
        skills[0].source_url,
        format!("{}/downloads/zip-skill.zip", server.base)
    );

    let entry = v2_entry(
        "zip-skill",
        "archive",
        "/downloads/zip-skill.zip",
        ZIP_SKILL_DIGEST,
    );
    let skill = PROVIDER.fetch_skill_by_entry(&server.base, &entry).unwrap();
    assert!(
        skill.files.contains_key("SKILL.md"),
        "files={:?}",
        skill.files.keys().collect::<Vec<_>>()
    );
    assert_eq!(skill.files["references/README.md"].content, "Reference");
}

#[cfg(unix)]
#[test]
fn preserves_executable_bit_for_tar_and_zip_entries_on_install() {
    use skills::agents::installer::{install_well_known_skill_for_agent, InstallOptions};
    use std::os::unix::fs::PermissionsExt;
    for format in ["tar.gz", "zip"] {
        let (bytes, digest, ctype): (&[u8], &str, &str) = if format == "zip" {
            (ZIP_EXEC, ZIP_EXEC_DIGEST, "application/zip")
        } else {
            (TAR_EXEC, TAR_EXEC_DIGEST, "application/gzip")
        };
        let artifact_path = format!("/downloads/exec-skill.{format}");
        let bytes_vec = bytes.to_vec();
        let artifact_path2 = artifact_path.clone();
        let server = Server::start(move |req| {
            let p = req.path.as_str();
            if p == artifact_path2 {
                Route::Resp(Resp::bytes(200, bytes_vec.clone(), ctype))
            } else {
                not_found()
            }
        });
        let entry = v2_entry("exec-skill", "archive", &artifact_path, digest);
        let skill = PROVIDER.fetch_skill_by_entry(&server.base, &entry).unwrap();
        assert_eq!(skill.name, "exec-skill", "format={format}");
        assert!(
            skill.files["scripts/nested/run.sh"].executable,
            "format={format}"
        );
        assert!(
            !skill.files["scripts/notes.txt"].executable,
            "format={format}"
        );
        assert!(!skill.files["SKILL.md"].executable, "format={format}");
        assert!(
            skill.executables.contains("scripts/nested/run.sh"),
            "format={format}"
        );
        assert!(
            !skill.executables.contains("scripts/notes.txt"),
            "format={format}"
        );

        let project = tempfile::tempdir().unwrap();
        let dest = install_well_known_skill_for_agent(
            &skill,
            AgentType::Amp,
            &InstallOptions {
                cwd: Some(project.path().to_path_buf()),
                mode: Some(InstallMode::Copy),
                ..InstallOptions::default()
            },
        )
        .unwrap();
        let mode = |rel: &str| {
            std::fs::metadata(dest.join(rel))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777
        };
        assert_ne!(mode("scripts/nested/run.sh") & 0o111, 0, "format={format}");
        assert_eq!(mode("scripts/notes.txt") & 0o111, 0, "format={format}");
        assert_eq!(mode("SKILL.md") & 0o111, 0, "format={format}");
    }
}

#[test]
fn does_not_process_unknown_schemas() {
    let server = Server::start(|req| {
        if req.path == "/.well-known/agent-skills/index.json" {
            Route::Resp(Resp::json(
                200,
                &json!({
                    "$schema": "https://schemas.agentskills.io/discovery/9.9.9/schema.json",
                    "skills": [{
                        "name": "code-review", "type": "skill-md", "description": "Review code.",
                        "url": "/skills/code-review/SKILL.md", "digest": CODE_REVIEW_DIGEST,
                    }],
                }),
            ))
        } else if req.path == "/skills/code-review/SKILL.md" {
            Route::Resp(Resp::text(200, INDEXED_SKILL_MD))
        } else {
            not_found()
        }
    });
    let skills = PROVIDER
        .fetch_all_skills(&server.base, &Default::default())
        .unwrap();
    assert!(skills.is_empty());
    assert_eq!(
        server.count_ending("/SKILL.md"),
        0,
        "paths={:?}",
        server.paths()
    );
}

// ---------- parseSource ----------

#[test]
fn should_parse_arbitrary_url_as_well_known_type() {
    let r = parse_source("https://example.com", &Default::default()).unwrap();
    assert_eq!(r.kind, SourceKind::WellKnown);
    assert_eq!(r.url, "https://example.com");
}

#[test]
fn should_parse_url_with_path_as_well_known_type() {
    let r = parse_source("https://mintlify.com/docs", &Default::default()).unwrap();
    assert_eq!(r.kind, SourceKind::WellKnown);
    assert_eq!(r.url, "https://mintlify.com/docs");
}

#[test]
fn should_not_parse_github_url_as_well_known() {
    let r = parse_source("https://github.com/owner/repo", &Default::default()).unwrap();
    assert_eq!(r.kind, SourceKind::Github);
}

#[test]
fn should_not_parse_git_url_as_well_known() {
    let r = parse_source(
        "https://git.example.com/owner/repo.git",
        &Default::default(),
    )
    .unwrap();
    assert_eq!(r.kind, SourceKind::Git);
}

#[test]
fn should_parse_direct_skill_md_url_as_well_known_no_more_direct_url_type() {
    let r = parse_source("https://docs.example.com/skill.md", &Default::default()).unwrap();
    assert_eq!(r.kind, SourceKind::WellKnown);
    assert_eq!(r.url, "https://docs.example.com/skill.md");
}

// keep HashMap import used by future fixture maps without warnings
#[allow(dead_code)]
fn _unused(_: &HashMap<String, String>, _: &PathBuf, _: HashSet<String>) {}
