//! Ported from referenences/vendor/skills/tests/direct-download-add.test.ts
//!
//! TS stubs global `fetch`, `@clack/prompts`, telemetry `track`,
//! `searchMultiselect` and `process.exit`. Rust equivalent: one mutable
//! localhost `TcpListener` server behind the central env seams
//! (`SKILLS_DOWNLOAD_URL` / `SKILLS_GITHUB_API_URL` redirect transport by
//! path; `SKILLS_TELEMETRY_URL` captures telemetry) and the real CLI with
//! `add -y -a codex --copy`, `--skill`, `--exclude`, `--list`, fragments.
//! Literal TS URLs (registry.example.com, skills.sh, cdn.example.net) stay
//! as CLI/lock/telemetry values. `tar_gz` below is the in-test manual ustar
//! writer from TS `createTarGz` plus a stored-block gzip wrapper (verified
//! against Python `tarfile`/`hashlib`); `sha256_hex` mirrors TS
//! `createHash('sha256')` for v2 digests (verified vectors in port notes).
//!
//! Seam mappings / gaps:
//! - TS `searchMultiselect` mock (returns exactly `healthy`) -> real CLI
//!   keystrokes via `run_cli_with_input`. For a `/p/...` pack URL the picker
//!   preselects every available skill (TS `initialSelected: isPack`), so
//!   the interactive cases toggle the unwanted entry off (search query +
//!   space + backspaces), Enter, then `y` at Proceed. `--project` stands in
//!   for TS `global: false`. The picker-item assertion (TS mock argument)
//!   maps to rendered stdout: labels present, `incomplete` absent.
//! - TS `track` mock -> captured `/tele/t` query pairs on the server.
//! - TS `process.exit` spy -> real CLI `exit_code`.
//! - Config `exclude` union -> project `skills.config.yaml` file plus CLI
//!   `--exclude`.
//! - Read-only lock files lose their `0o444` mode on drop cleanup so the
//!   tempdir can be removed.
mod common;
use common::*;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

const DISCOVERY_SCHEMA_V2: &str = "https://schemas.agentskills.io/discovery/0.2.0/schema.json";
const INSTALL_URL: &str = "https://registry.example.com/p/example-pack";
const PACK_BASE_PATH: &str = "/p/example-pack/.well-known/agent-skills";
const HEALTHY_SKILL_MD: &str =
    "---\nname: Friendly Skill\ndescription: Healthy skill.\n---\n# Healthy";
const DIRECT_SKILL_MD: &str =
    "---\nname: direct-skill\ndescription: Direct skill\n---\n\n# Direct skill\n";

fn out(result: &CliResult) -> String {
    format!("{}{}", result.stdout, result.stderr)
}

// --- tar.gz + sha256 helpers ------------------------------------------------

fn crc32(bytes: &[u8]) -> u32 {
    let mut c = !0u32;
    for &b in bytes {
        c ^= u32::from(b);
        for _ in 0..8 {
            c = if c & 1 == 1 {
                (c >> 1) ^ 0xedb8_8320
            } else {
                c >> 1
            };
        }
    }
    !c
}

fn gzip_stored(data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = vec![0x1f, 0x8b, 0x08, 0x00, 0, 0, 0, 0, 0x00, 0xff];
    if data.is_empty() {
        out.push(0x01);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&(!0u16).to_le_bytes());
    }
    let mut chunks = data.chunks(65535).peekable();
    while let Some(chunk) = chunks.next() {
        let last = chunks.peek().is_none();
        out.push(if last { 0x01 } else { 0x00 });
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

fn tar_gz(files: &[(&str, &[u8])]) -> Vec<u8> {
    // Manual ustar writer mirroring TS `createTarGz` field-for-field.
    let mut tar: Vec<u8> = Vec::new();
    for (name, contents) in files {
        let mut header = [0u8; 512];
        header[..name.len()].copy_from_slice(name.as_bytes());
        let field = |header: &mut [u8; 512], off: usize, bytes: &[u8]| {
            header[off..off + bytes.len()].copy_from_slice(bytes);
        };
        field(&mut header, 100, b"0000644\0");
        field(&mut header, 108, b"0000000\0");
        field(&mut header, 116, b"0000000\0");
        let size = format!("{:011o}\0", contents.len());
        field(&mut header, 124, size.as_bytes());
        field(&mut header, 136, b"00000000000\0");
        for b in &mut header[148..156] {
            *b = b' ';
        }
        header[156] = b'0';
        field(&mut header, 257, b"ustar\0");
        field(&mut header, 263, b"00");
        let checksum: u32 = header.iter().map(|&b| u32::from(b)).sum();
        let chk = format!("{:06o}\0 ", checksum);
        field(&mut header, 148, chk.as_bytes());
        tar.extend_from_slice(&header);
        tar.extend_from_slice(contents);
        let pad = (512 - (contents.len() % 512)) % 512;
        tar.resize(tar.len() + pad, 0);
    }
    tar.resize(tar.len() + 1024, 0);
    gzip_stored(&tar)
}

// K constants are the fractional parts of the cube roots of the first 64
// primes scaled by 2^32 (FIPS 180-4); verified against hashlib vectors.
const SHA256_K: [u32; 64] = [
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5,
    0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da,
    0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85,
    0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3,
    0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2,
];

fn sha256_hex(data: &[u8]) -> String {
    let mut h: [u32; 8] = [
        0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab,
        0x5be0cd19,
    ];
    let bitlen = (data.len() as u64).wrapping_mul(8);
    let mut msg = data.to_vec();
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bitlen.to_be_bytes());
    for block in msg.chunks(64) {
        let mut w = [0u32; 64];
        for i in 0..16 {
            w[i] = u32::from_be_bytes(block[i * 4..i * 4 + 4].try_into().unwrap());
        }
        for i in 16..64 {
            let s0 = w[i - 15].rotate_right(7) ^ w[i - 15].rotate_right(18) ^ (w[i - 15] >> 3);
            let s1 = w[i - 2].rotate_right(17) ^ w[i - 2].rotate_right(19) ^ (w[i - 2] >> 10);
            w[i] = w[i - 16]
                .wrapping_add(s0)
                .wrapping_add(w[i - 7])
                .wrapping_add(s1);
        }
        let (mut a, mut b, mut c, mut d, mut e, mut f, mut g, mut hh) =
            (h[0], h[1], h[2], h[3], h[4], h[5], h[6], h[7]);
        for i in 0..64 {
            let s1 = e.rotate_right(6) ^ e.rotate_right(11) ^ e.rotate_right(25);
            let ch = (e & f) ^ ((!e) & g);
            let t1 = hh
                .wrapping_add(s1)
                .wrapping_add(ch)
                .wrapping_add(SHA256_K[i])
                .wrapping_add(w[i]);
            let s0 = a.rotate_right(2) ^ a.rotate_right(13) ^ a.rotate_right(22);
            let maj = (a & b) ^ (a & c) ^ (b & c);
            let t2 = s0.wrapping_add(maj);
            hh = g;
            g = f;
            f = e;
            e = d.wrapping_add(t1);
            d = c;
            c = b;
            b = a;
            a = t1.wrapping_add(t2);
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
        h[4] = h[4].wrapping_add(e);
        h[5] = h[5].wrapping_add(f);
        h[6] = h[6].wrapping_add(g);
        h[7] = h[7].wrapping_add(hh);
    }
    h.iter().map(|x| format!("{x:08x}")).collect()
}

// --- mutable localhost HTTP server ------------------------------------------

#[derive(Debug, Clone)]
struct Recorded {
    path: String,
}

struct Server {
    base: String,
    routes: Arc<Mutex<HashMap<String, (u16, Vec<u8>)>>>,
    recorded: Arc<Mutex<Vec<Recorded>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

fn status_text(status: u16) -> &'static str {
    match status {
        200 => "OK",
        404 => "Not Found",
        _ => "Too Many Requests",
    }
}

fn content_type(path: &str) -> &'static str {
    let bare = path.split('?').next().unwrap_or(path);
    if bare.ends_with(".json") {
        "application/json"
    } else if bare.ends_with(".tgz") || bare.ends_with(".tar.gz") || bare.ends_with(".gz") {
        "application/gzip"
    } else {
        "text/plain"
    }
}

impl Server {
    fn start() -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind server");
        listener.set_nonblocking(true).expect("nonblocking");
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let routes: Arc<Mutex<HashMap<String, (u16, Vec<u8>)>>> =
            Arc::new(Mutex::new(HashMap::new()));
        let recorded: Arc<Mutex<Vec<Recorded>>> = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let thread_routes = routes.clone();
        let thread_recorded = recorded.clone();
        let thread_shutdown = shutdown.clone();
        let handle = std::thread::spawn(move || loop {
            if thread_shutdown.load(Ordering::Relaxed) {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let routes = thread_routes.clone();
                    let recorded = thread_recorded.clone();
                    std::thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let mut buf: Vec<u8> = Vec::new();
                        let mut chunk = [0u8; 4096];
                        loop {
                            match stream.read(&mut chunk) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    buf.extend_from_slice(&chunk[..n]);
                                    if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 65536
                                    {
                                        break;
                                    }
                                }
                            }
                        }
                        let raw = String::from_utf8_lossy(&buf).into_owned();
                        let path = raw
                            .lines()
                            .next()
                            .and_then(|line| line.split_whitespace().nth(1))
                            .unwrap_or("")
                            .to_string();
                        recorded
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(Recorded { path: path.clone() });
                        let (status, body) = if path.starts_with("/tele/") {
                            (200, b"{}".to_vec())
                        } else {
                            routes
                                .lock()
                                .unwrap_or_else(|e| e.into_inner())
                                .get(&path)
                                .cloned()
                                .unwrap_or_else(|| (404, b"not found".to_vec()))
                        };
                        let resp = format!(
                            "HTTP/1.1 {} {}\r\nContent-Type: {}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            status,
                            status_text(status),
                            content_type(&path),
                            body.len()
                        );
                        let _ = stream.write_all(resp.as_bytes());
                        let _ = stream.write_all(&body);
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
            routes,
            recorded,
            shutdown,
            handle: Some(handle),
        }
    }

    fn set(&self, path: &str, status: u16, body: Vec<u8>) {
        self.routes
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .insert(path.to_string(), (status, body));
    }

    fn set_text(&self, path: &str, status: u16, body: &str) {
        self.set(path, status, body.as_bytes().to_vec());
    }

    fn recorded(&self) -> Vec<Recorded> {
        self.recorded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn paths(&self) -> Vec<String> {
        self.recorded().into_iter().map(|r| r.path).collect()
    }

    fn fetched(&self, path: &str) -> bool {
        self.paths().iter().any(|p| p == path)
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.shutdown.store(true, Ordering::Relaxed);
        if let Some(handle) = self.handle.take() {
            let _ = handle.join();
        }
    }
}

fn percent_decode(s: &str) -> String {
    let bytes = s.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'+' {
            out.push(b' ');
            i += 1;
        } else if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Ok(hex) = std::str::from_utf8(&bytes[i + 1..i + 3]) {
                if let Ok(b) = u8::from_str_radix(hex, 16) {
                    out.push(b);
                    i += 3;
                    continue;
                }
            }
            out.push(bytes[i]);
            i += 1;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn wait_telemetry(server: &Server) -> Vec<Vec<(String, String)>> {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        let found: Vec<Vec<(String, String)>> = server
            .paths()
            .into_iter()
            .filter(|p| p.starts_with("/tele/t"))
            .map(|p| {
                let query = p.split_once('?').map(|(_, q)| q).unwrap_or("");
                query
                    .split('&')
                    .filter(|pair| !pair.is_empty())
                    .map(|pair| {
                        let (k, v) = pair.split_once('=').unwrap_or((pair, ""));
                        (percent_decode(k), percent_decode(v))
                    })
                    .collect()
            })
            .collect();
        if !found.is_empty() || Instant::now() >= deadline {
            return found;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
}

// --- fixture -----------------------------------------------------------------

struct Fixture {
    _root: tempfile::TempDir,
    home: PathBuf,
    project: PathBuf,
    server: Server,
}

impl Fixture {
    fn new() -> Self {
        let root = tempfile::tempdir().expect("tempdir");
        let home = root.path().join("home");
        let project = root.path().join("project");
        std::fs::create_dir_all(&project).expect("mkdir project");
        std::fs::create_dir_all(&home).expect("mkdir home");
        Self {
            home,
            project,
            server: Server::start(),
            _root: root,
        }
    }

    fn env(&self) -> HashMap<String, String> {
        self.env_extra(&[])
    }

    fn env_extra(&self, extra: &[(&str, &str)]) -> HashMap<String, String> {
        let mut pairs: Vec<(&str, &str)> = vec![
            ("HOME", self.home.to_str().unwrap()),
            ("USERPROFILE", self.home.to_str().unwrap()),
            ("SKILLS_DOWNLOAD_URL", &self.server.base),
            ("SKILLS_GITHUB_API_URL", &self.server.base),
        ];
        pairs.extend_from_slice(extra);
        env_of(&pairs)
    }

    fn telemetry_env(&self) -> HashMap<String, String> {
        let tele = format!("{}/tele/t", self.server.base);
        let audit = format!("{}/tele/audit", self.server.base);
        // Leak-free: env_of owns Strings; build pairs from owned locals via
        // a leak is unnecessary - construct the map directly.
        let mut env = self.env();
        env.insert("SKILLS_TELEMETRY_URL".to_string(), tele);
        env.insert("SKILLS_AUDIT_URL".to_string(), audit);
        env.insert("DISABLE_TELEMETRY".to_string(), String::new());
        env.insert("DO_NOT_TRACK".to_string(), String::new());
        env
    }

    fn lock_path(&self) -> PathBuf {
        self.project.join("skills-lock.json")
    }

    fn installed_path(&self, rel: &str) -> PathBuf {
        self.project.join(".agents/skills").join(rel)
    }

    fn installed_text(&self, rel: &str) -> String {
        std::fs::read_to_string(self.installed_path(rel))
            .unwrap_or_else(|e| panic!("installed {rel}: {e}"))
    }
}

/// TS `mockLegacyPack`: healthy (Friendly Skill + reference.txt), incomplete
/// (SKILL.md + references/README.md answering 429), optional another.
fn legacy_pack(server: &Server, internal: bool, extra: bool) {
    let mut skills: Vec<serde_json::Value> = vec![
        serde_json::json!({
            "name": "healthy",
            "description": "Healthy skill.",
            "files": ["SKILL.md", "reference.txt"],
        }),
        serde_json::json!({
            "name": "incomplete",
            "description": "Incomplete skill.",
            "files": ["SKILL.md", "references/README.md"],
        }),
    ];
    if extra {
        skills.push(serde_json::json!({
            "name": "another",
            "description": "Another skill.",
            "files": ["SKILL.md"],
        }));
    }
    let index = serde_json::json!({ "skills": skills }).to_string();
    server.set_text(&format!("{PACK_BASE_PATH}/index.json"), 200, &index);
    server.set_text(
        &format!("{PACK_BASE_PATH}/healthy/SKILL.md"),
        200,
        HEALTHY_SKILL_MD,
    );
    server.set_text(
        &format!("{PACK_BASE_PATH}/healthy/reference.txt"),
        200,
        "Healthy reference",
    );
    let incomplete_md = if internal {
        "---\nname: incomplete\ndescription: Incomplete skill.\nmetadata:\n  internal: true\n---\n# Incomplete"
    } else {
        "---\nname: incomplete\ndescription: Incomplete skill.\n---\n# Incomplete"
    };
    server.set_text(
        &format!("{PACK_BASE_PATH}/incomplete/SKILL.md"),
        200,
        incomplete_md,
    );
    server.set_text(
        &format!("{PACK_BASE_PATH}/incomplete/references/README.md"),
        429,
        "rate limited",
    );
    if extra {
        server.set_text(
            &format!("{PACK_BASE_PATH}/another/SKILL.md"),
            200,
            "---\nname: another\ndescription: Another skill.\n---\n# Another",
        );
    }
}

fn add(fx: &Fixture, url: &str, extra: &[&str]) -> CliResult {
    add_env(fx, url, extra, &fx.env())
}

fn add_env(fx: &Fixture, url: &str, extra: &[&str], env: &HashMap<String, String>) -> CliResult {
    let mut args: Vec<&str> = vec!["add", url, "-y", "-a", "codex", "--copy"];
    args.extend_from_slice(extra);
    run_cli(&args, Some(&fx.project), Some(env), None, None)
}

fn assert_healthy_only(fx: &Fixture) {
    assert_eq!(
        fx.installed_text("healthy/reference.txt"),
        "Healthy reference"
    );
    assert!(
        std::fs::symlink_metadata(fx.installed_path("incomplete")).is_err(),
        "incomplete must not be installed"
    );
    assert!(
        !fx.server
            .fetched(&format!("{PACK_BASE_PATH}/incomplete/references/README.md")),
        "broken supporting file must never be downloaded: {:?}",
        fx.server.paths()
    );
}

/// Search-multiselect keystrokes: type query, space toggles the first match,
/// backspaces clear the query (same helper as tests/src_commands_add_add-prompt.rs).
fn toggle(query: &str) -> String {
    format!("{} {}", query, "\u{7f}".repeat(query.len()))
}

// --- TS: installs a signed direct URL without persisting it ------------------

#[test]
fn installs_a_signed_direct_url_without_persisting_it_for_updates() {
    let fx = Fixture::new();
    let url = "https://downloads.example.com/artifacts/direct-skill?x-amz-signature=secret";
    fx.server.set_text(
        "/artifacts/direct-skill?x-amz-signature=secret",
        200,
        DIRECT_SKILL_MD,
    );

    let result = add(&fx, url, &[]);
    assert_eq!(result.exit_code, 0, "{}", out(&result));
    assert_eq!(fx.installed_text("direct-skill/SKILL.md"), DIRECT_SKILL_MD);
    assert!(!fx.lock_path().exists());
}

// --- TS it.each: direct download after an index probe returns 429 ------------

fn direct_after_429_index_probe(url: &str, path: &str) {
    let fx = Fixture::new();
    fx.server.set_text(
        &format!("{path}/.well-known/agent-skills/index.json"),
        429,
        "",
    );
    fx.server.set_text(path, 200, DIRECT_SKILL_MD);

    let result = add(&fx, url, &[]);
    assert_eq!(result.exit_code, 0, "{}", out(&result));
    assert_eq!(fx.installed_text("direct-skill/SKILL.md"), DIRECT_SKILL_MD);
}

#[test]
fn installs_a_direct_download_after_an_index_probe_returns_429() {
    direct_after_429_index_probe(
        "https://downloads.example.com/artifacts/direct-skill",
        "/artifacts/direct-skill",
    );
}

#[test]
fn installs_a_skills_sh_skill_md_after_an_index_probe_returns_429() {
    direct_after_429_index_probe(
        "https://skills.sh/p/example-pack/.well-known/skills/direct-skill/SKILL.md",
        "/p/example-pack/.well-known/skills/direct-skill/SKILL.md",
    );
}

// --- TS it.each([404, 200]): scoped pack HTTP 429 is preserved ---------------

fn scoped_pack_429_preserved(root_status: u16) {
    let fx = Fixture::new();
    fx.server.set_text(
        "/p/example-pack/.well-known/agent-skills/index.json",
        429,
        "",
    );
    if root_status == 200 {
        fx.server.set_text(
            "/.well-known/agent-skills/index.json",
            200,
            &serde_json::json!({
                "skills": [{ "name": "unrelated", "description": "Root skill", "files": ["SKILL.md"] }]
            })
            .to_string(),
        );
    }

    let result = add(&fx, "https://skills.sh/p/example-pack", &[]);
    assert_eq!(result.exit_code, 1, "{}", out(&result));
    assert!(out(&result).contains("HTTP 429"), "{}", out(&result));
    assert!(
        fx.server
            .fetched("/p/example-pack/.well-known/agent-skills/index.json"),
        "scoped index must be probed: {:?}",
        fx.server.paths()
    );
    assert!(
        !fx.server.fetched("/p/example-pack"),
        "bare pack URL fetched (fallback): {:?}",
        fx.server.paths()
    );
    assert!(std::fs::symlink_metadata(fx.project.join(".agents/skills")).is_err());
    assert!(!fx.lock_path().exists());
}

#[test]
fn preserves_scoped_pack_http_429_when_the_root_index_returns_http_404() {
    scoped_pack_429_preserved(404);
}

#[test]
fn preserves_scoped_pack_http_429_when_the_root_index_returns_http_200() {
    scoped_pack_429_preserved(200);
}

// --- TS: stops before installing when a pack file cannot be downloaded -------

#[test]
fn stops_before_installing_when_a_pack_file_cannot_be_downloaded() {
    let fx = Fixture::new();
    legacy_pack(&fx.server, false, false);

    let result = add_env(&fx, INSTALL_URL, &[], &fx.telemetry_env());
    assert_eq!(result.exit_code, 1, "{}", out(&result));
    assert!(
        out(&result).contains("references/README.md\" for skill \"incomplete\" (HTTP 429)"),
        "{}",
        out(&result)
    );
    assert!(std::fs::symlink_metadata(fx.project.join(".agents/skills")).is_err());
    assert!(!fx.lock_path().exists());
    assert!(
        !fx.server.fetched("/p/example-pack"),
        "{:?}",
        fx.server.paths()
    );

    let telemetry = wait_telemetry(&fx.server);
    assert!(
        !telemetry
            .iter()
            .any(|pairs| pairs.iter().any(|(k, v)| k == "event" && v == "install")),
        "install telemetry must not fire: {telemetry:?}"
    );
}

// --- TS it.each selection forms: healthy without downloading broken skill ---

fn selection_installs_healthy(url_suffix: &str, skill_args: &[&str]) {
    let fx = Fixture::new();
    legacy_pack(&fx.server, false, false);
    let url = format!("{INSTALL_URL}{url_suffix}");
    let result = add(&fx, &url, skill_args);
    assert_eq!(result.exit_code, 0, "{}", out(&result));
    assert_healthy_only(&fx);
}

#[test]
fn installs_the_selection_by_install_name_without_downloading_the_broken_skill() {
    selection_installs_healthy("", &["--skill", "healthy"]);
}

#[test]
fn installs_the_selection_by_display_name_without_downloading_the_broken_skill() {
    selection_installs_healthy("", &["--skill", "FRIENDLY SKILL"]);
}

#[test]
fn installs_the_selection_by_install_name_glob_without_downloading_the_broken_skill() {
    selection_installs_healthy("", &["--skill", "heal*"]);
}

#[test]
fn installs_the_selection_by_display_name_glob_without_downloading_the_broken_skill() {
    selection_installs_healthy("", &["--skill", "FRIENDLY*"]);
}

#[test]
fn installs_the_selection_by_fragment_without_downloading_the_broken_skill() {
    selection_installs_healthy("#@Friendly%20Skill", &[]);
}

// --- TS it.each invalid selectors: rejected before discovery -----------------

fn invalid_selector_rejected_before_discovery(fragment: &str) {
    let fx = Fixture::new();
    legacy_pack(&fx.server, false, false);
    let url = format!("{INSTALL_URL}{fragment}");
    let result = add(&fx, &url, &[]);
    assert_eq!(result.exit_code, 1, "{}", out(&result));
    assert!(out(&result).contains("#@skill"), "{}", out(&result));
    assert!(
        fx.server.recorded().is_empty(),
        "no discovery fetch may run: {:?}",
        fx.server.paths()
    );
    assert!(!fx.lock_path().exists());
}

#[test]
fn rejects_the_empty_url_selector_before_discovery() {
    invalid_selector_rejected_before_discovery("#@");
}

#[test]
fn rejects_the_blank_url_selector_before_discovery() {
    invalid_selector_rejected_before_discovery("#@%20");
}

#[test]
fn rejects_the_multiline_url_selector_before_discovery() {
    invalid_selector_rejected_before_discovery("#@first%0Asecond");
}

// --- TS: --exclude / config-exclude union ------------------------------------

#[test]
fn excludes_well_known_skills_before_downloading_their_supporting_files() {
    let fx = Fixture::new();
    legacy_pack(&fx.server, false, false);
    let result = add(&fx, INSTALL_URL, &["--exclude", "incomplete"]);
    assert_eq!(result.exit_code, 0, "{}", out(&result));
    assert_healthy_only(&fx);
}

#[test]
fn unions_config_exclude_with_cli_exclude_for_well_known_installs() {
    let fx = Fixture::new();
    legacy_pack(&fx.server, false, true);
    write_file(
        &fx.project.join("skills.config.yaml"),
        "exclude:\n  - incomplete\n",
    );
    let result = add(&fx, INSTALL_URL, &["--exclude", "another"]);
    assert_eq!(result.exit_code, 0, "{}", out(&result));
    assert_healthy_only(&fx);
    assert!(std::fs::symlink_metadata(fx.installed_path("another")).is_err());
}

// --- TS interactive picker cases (keystrokes; see header mapping) ------------

#[test]
fn omits_excluded_skills_from_the_interactive_well_known_picker() {
    let fx = Fixture::new();
    legacy_pack(&fx.server, false, true);

    // Pack picker preselects healthy+another (incomplete already excluded);
    // toggle another off, submit, confirm.
    let mut input = toggle("another");
    input.push('\r');
    input.push('y');
    let result = run_cli_with_input(
        &[
            "add",
            INSTALL_URL,
            "-a",
            "codex",
            "--copy",
            "--project",
            "--exclude",
            "incomplete",
        ],
        &input,
        Some(&fx.project),
        Some(&fx.env()),
    );
    assert_eq!(result.exit_code, 0, "{}", out(&result));
    let combined = out(&result);
    assert!(combined.contains("Select skills to install"), "{combined}");
    assert!(combined.contains("healthy"), "{combined}");
    assert!(combined.contains("another"), "{combined}");
    assert!(
        !combined.contains("incomplete"),
        "excluded skill reached the picker: {combined}"
    );
    assert!(fx.installed_path("healthy/SKILL.md").exists());
    assert!(std::fs::symlink_metadata(fx.installed_path("incomplete")).is_err());
    assert!(
        !fx.server
            .fetched(&format!("{PACK_BASE_PATH}/incomplete/references/README.md")),
        "{:?}",
        fx.server.paths()
    );
}

#[test]
fn lets_an_interactive_selection_skip_a_broken_skill() {
    let fx = Fixture::new();
    legacy_pack(&fx.server, false, false);

    // Pack picker preselects healthy+incomplete; toggle incomplete off.
    let mut input = toggle("incomplete");
    input.push('\r');
    input.push('y');
    let result = run_cli_with_input(
        &["add", INSTALL_URL, "-a", "codex", "--copy", "--project"],
        &input,
        Some(&fx.project),
        Some(&fx.env()),
    );
    assert_eq!(result.exit_code, 0, "{}", out(&result));
    assert!(
        out(&result).contains("Select skills to install"),
        "{}",
        out(&result)
    );
    assert_healthy_only(&fx);
}

// --- TS: internal skills hidden without INSTALL_INTERNAL_SKILLS --------------

#[test]
fn installs_public_skills_without_downloading_a_hidden_internal_skill() {
    let fx = Fixture::new();
    legacy_pack(&fx.server, true, false);
    let env = fx.env_extra(&[("INSTALL_INTERNAL_SKILLS", "")]);
    let result = add_env(&fx, INSTALL_URL, &[], &env);
    assert_eq!(result.exit_code, 0, "{}", out(&result));
    assert_healthy_only(&fx);
}

// --- TS: --list ---------------------------------------------------------------

#[test]
fn lists_all_discovered_skills_without_downloading_their_supporting_files() {
    let fx = Fixture::new();
    legacy_pack(&fx.server, false, false);

    let result = run_cli(
        &["add", INSTALL_URL, "--list", "--skill", "healthy"],
        Some(&fx.project),
        Some(&fx.env()),
        None,
        None,
    );
    assert_eq!(result.exit_code, 0, "{}", out(&result));
    let combined = out(&result);
    assert!(combined.contains("  healthy"), "{combined}");
    assert!(combined.contains("  incomplete"), "{combined}");
    let paths = fx.server.paths();
    assert!(!paths.is_empty(), "discovery must fetch the index");
    assert!(
        paths
            .iter()
            .all(|p| p.ends_with("/index.json") || p.ends_with("/SKILL.md")),
        "supporting files must not be downloaded: {paths:?}"
    );
    assert!(std::fs::symlink_metadata(fx.project.join(".agents/skills")).is_err());
}

// --- TS: fragment + --skill union locks ----------------------------------------

#[test]
fn installs_and_locks_the_union_of_the_fragment_and_skill_selections() {
    let fx = Fixture::new();
    legacy_pack(&fx.server, false, true);
    let url = format!("{INSTALL_URL}#@Friendly%20Skill");

    let result = add(&fx, &url, &["--skill", "another"]);
    assert_eq!(result.exit_code, 0, "{}", out(&result));

    assert_eq!(
        fx.installed_text("healthy/reference.txt"),
        "Healthy reference"
    );
    assert!(fx.installed_text("another/SKILL.md").contains("# Another"));
    assert!(std::fs::symlink_metadata(fx.installed_path("incomplete")).is_err());

    let lock: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(fx.lock_path()).expect("lock")).unwrap();
    let mut keys: Vec<&str> = lock["skills"]
        .as_object()
        .expect("lock skills object")
        .keys()
        .map(|k| k.as_str())
        .collect();
    keys.sort();
    assert_eq!(keys, ["another", "healthy"]);
}

// --- TS: unmatched / missing selectors -----------------------------------------

#[test]
fn reports_an_unmatched_selector_without_downloading_files_or_falling_back() {
    let fx = Fixture::new();
    legacy_pack(&fx.server, false, false);

    let result = add(&fx, INSTALL_URL, &["--skill", "missing"]);
    assert_eq!(result.exit_code, 1, "{}", out(&result));
    let combined = out(&result);
    assert!(
        combined.contains("No matching skills found for: missing"),
        "{combined}"
    );
    assert!(combined.contains("Available skills:"), "{combined}");
    let paths = fx.server.paths();
    assert!(
        paths
            .iter()
            .all(|p| p.ends_with("/index.json") || p.ends_with("/SKILL.md")),
        "{paths:?}"
    );
    assert!(!fx.lock_path().exists());
}

#[test]
fn reports_a_missing_selector_even_when_every_other_skill_is_excluded() {
    let fx = Fixture::new();
    legacy_pack(&fx.server, false, false);

    let result = add(
        &fx,
        INSTALL_URL,
        &["--skill", "healthy", "missing", "--exclude", "*"],
    );
    assert_eq!(result.exit_code, 1, "{}", out(&result));
    assert!(
        out(&result).contains("No matching skills found for: missing"),
        "{}",
        out(&result)
    );
    let paths = fx.server.paths();
    assert!(
        paths
            .iter()
            .all(|p| p.ends_with("/index.json") || p.ends_with("/SKILL.md")),
        "{paths:?}"
    );
    assert!(!fx.lock_path().exists());
}

// --- TS: v2 archive telemetry URL separation -----------------------------------

#[test]
fn reports_the_canonical_discovery_url_separately_from_its_archive_artifact() {
    let fx = Fixture::new();
    let install_url = "https://registry.example.com/publishers/acme/skills/archive-skill";
    let artifact_url = "https://cdn.example.net/artifacts/archive-skill.tar.gz?version=1.2.5";
    let skill_md = "---\nname: archive-skill\ndescription: Archive skill\n---\n\n# Archive skill\n";
    let archive = tar_gz(&[("SKILL.md", skill_md.as_bytes())]);
    let digest = format!("sha256:{}", sha256_hex(&archive));

    fx.server.set_text(
        "/publishers/acme/skills/archive-skill/.well-known/agent-skills/index.json",
        200,
        &serde_json::json!({
            "$schema": DISCOVERY_SCHEMA_V2,
            "skills": [{
                "name": "archive-skill",
                "type": "archive",
                "description": "Archive skill",
                "url": artifact_url,
                "digest": digest,
            }],
        })
        .to_string(),
    );
    fx.server.set(
        "/artifacts/archive-skill.tar.gz?version=1.2.5",
        200,
        archive,
    );

    let result = add_env(&fx, install_url, &[], &fx.telemetry_env());
    assert_eq!(result.exit_code, 0, "{}", out(&result));
    assert_eq!(fx.installed_text("archive-skill/SKILL.md"), skill_md);
    assert!(
        fx.server
            .fetched("/artifacts/archive-skill.tar.gz?version=1.2.5"),
        "artifact must be fetched with its query: {:?}",
        fx.server.paths()
    );

    let telemetry = wait_telemetry(&fx.server);
    let install = telemetry
        .iter()
        .find(|pairs| pairs.iter().any(|(k, v)| k == "event" && v == "install"))
        .unwrap_or_else(|| panic!("install telemetry missing: {telemetry:?}"));
    let get = |key: &str| {
        install
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v.clone())
            .unwrap_or_else(|| panic!("telemetry missing {key}: {install:?}"))
    };
    assert_eq!(get("source"), "registry.example.com");
    assert_eq!(get("installUrl"), install_url);
    assert_eq!(get("sourceType"), "well-known");
    let skill_files: serde_json::Value = serde_json::from_str(&get("skillFiles")).unwrap();
    assert_eq!(
        skill_files,
        serde_json::json!({
            "archive-skill": "https://cdn.example.net/artifacts/archive-skill.tar.gz"
        })
    );
}

// --- TS: well-known skill whose lock cannot be written -------------------------

#[cfg(unix)]
fn chmod(path: &Path, mode: u32) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).unwrap();
}

#[cfg(not(unix))]
fn chmod(_path: &Path, _mode: u32) {}

fn locked_skill_server(server: &Server) {
    let archive = tar_gz(&[(
        "SKILL.md",
        b"---\nname: locked-skill\ndescription: Locked skill\n---\n",
    )]);
    let digest = format!("sha256:{}", sha256_hex(&archive));
    server.set_text(
        "/skills/locked-skill/.well-known/agent-skills/index.json",
        200,
        &serde_json::json!({
            "$schema": DISCOVERY_SCHEMA_V2,
            "skills": [{
                "name": "locked-skill",
                "type": "archive",
                "description": "x",
                "url": "https://cdn.example.net/locked-skill.tar.gz",
                "digest": digest,
            }],
        })
        .to_string(),
    );
    server.set("/locked-skill.tar.gz", 200, archive);
}

fn write_read_only_lock(path: &Path, version: u64) -> serde_json::Value {
    let value = serde_json::json!({ "version": version, "skills": {} });
    write_file(path, &value.to_string());
    chmod(path, 0o444);
    value
}

#[test]
fn exits_1_when_the_project_lock_cannot_be_written() {
    let fx = Fixture::new();
    locked_skill_server(&fx.server);
    let lock_path = fx.lock_path();
    let expected = write_read_only_lock(&lock_path, 1);

    let result = add(&fx, "https://registry.example.com/skills/locked-skill", &[]);
    assert_eq!(result.exit_code, 1, "{}", out(&result));
    assert!(fx.installed_path("locked-skill/SKILL.md").exists());
    chmod(&lock_path, 0o644);
    let lock: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(lock, expected);
}

#[test]
fn exits_1_when_the_global_lock_cannot_be_written() {
    let fx = Fixture::new();
    locked_skill_server(&fx.server);
    // TS stubs HOME=<project> and XDG_STATE_HOME=<project>/state.
    let state_skills = fx.project.join("state/skills");
    std::fs::create_dir_all(&state_skills).unwrap();
    let lock_path = state_skills.join(".skill-lock.json");
    let expected = write_read_only_lock(&lock_path, 3);

    let mut env = fx.env();
    env.insert("HOME".to_string(), fx.project.to_str().unwrap().to_string());
    env.insert(
        "USERPROFILE".to_string(),
        fx.project.to_str().unwrap().to_string(),
    );
    env.insert(
        "XDG_STATE_HOME".to_string(),
        fx.project.join("state").to_str().unwrap().to_string(),
    );
    let result = add_env(
        &fx,
        "https://registry.example.com/skills/locked-skill",
        &["-g"],
        &env,
    );
    assert_eq!(result.exit_code, 1, "{}", out(&result));
    chmod(&lock_path, 0o644);
    let lock: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&lock_path).unwrap()).unwrap();
    assert_eq!(lock, expected);
}
