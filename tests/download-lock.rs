//!
//! upstream stubs global `fetch`, `cloneRepo`, audit and agent
//! detection, and runs `runAdd`/`runUpdate`/`runInstallFromLock` in-process.
//! Rust equivalent: one mutable localhost `TcpListener` server (routes can
//! be repointed mid-test, every request path + header recorded) behind the
//! central env seams `SKILLS_DOWNLOAD_URL` / `SKILLS_GITHUB_API_URL`, and the
//! real CLI (`run_cli`) with `add -y -a codex`, `update -p/-g`, `check -p`
//! and `install`. Literal upstream URLs are kept as CLI/lock values; the seams
//! redirect transport to the localhost server by path (the convention used
//! by tests/blob-*.rs). Archives are built by an in-test manual ustar writer
//! plus a stored-block gzip wrapper (see `tar_gz`), byte-equivalent in
//! content to the upstream `tar.c({gzip:true})` fixture (`pack/...` entries).
//!
//! Seam mappings / gaps:
//! - upstream `cloneRepo` spy ("Must download, not clone"): no Rust seam. Proxy:
//!   no recorded request path contains `/info/refs` (git smart-HTTP probe),
//!   and the restore succeeds from the download lock entry alone.
//! - upstream `console.warn` capture: CLI combined stdout+stderr.
//! - Global lock path: upstream stubs `XDG_STATE_HOME=<root>/home/state`; the Rust
//!   harness derives `<home>/.local/state`, so the lock is asserted at
//!   `<home>/.local/state/skills/.skill-lock.json`.
mod common;
use common::*;
use std::collections::HashMap;
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::{PathBuf, MAIN_SEPARATOR};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const SKILL_URL: &str = "https://downloads.example.com/skills/alpha.md";
const SKILL_PATH: &str = "/skills/alpha.md";
const ARCHIVE_URL: &str = "https://downloads.example.com/skills/pack.tgz";
const ARCHIVE_PATH: &str = "/skills/pack.tgz";

fn skill_md(name: &str, body: &str) -> String {
    format!("---\nname: {name}\ndescription: {name}\n---\n\n# {body}\n")
}

fn is_hex64(s: &str) -> bool {
    s.len() == 64 && s.chars().all(|c| matches!(c, '0'..='9' | 'a'..='f'))
}

fn out(result: &CliResult) -> String {
    format!("{}{}", result.stdout, result.stderr)
}

// --- tar.gz writer (manual ustar + stored-block gzip) ---------------------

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
    // Gzip wrapper around stored (uncompressed) DEFLATE blocks: a valid gzip
    // stream any inflater reads back as `data` byte-for-byte. Provenance:
    // verified against Python `tarfile` (r:gz) and `hashlib` during the port.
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
    // Manual ustar writer mirroring the upstream `packArchive` fixture layout:
    // callers pass `pack/...` entry names, exactly as upstream packs `pack/`.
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

// --- mutable localhost HTTP server ----------------------------------------

#[derive(Debug, Clone)]
struct Recorded {
    path: String,
    headers: Vec<(String, String)>,
}

type Routes = Arc<Mutex<HashMap<String, (u16, Vec<u8>)>>>;

struct Server {
    base: String,
    routes: Routes,
    recorded: Arc<Mutex<Vec<Recorded>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

fn status_text(status: u16) -> &'static str {
    match status {
        200 => "OK",
        404 => "Not Found",
        429 => "Too Many Requests",
        _ => "X",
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
        let routes: Routes = Arc::new(Mutex::new(HashMap::new()));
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
                    stream.set_nonblocking(false).expect("blocking stream");
                    let routes = thread_routes.clone();
                    let recorded = thread_recorded.clone();
                    std::thread::spawn(move || {
                        let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                        let mut buf: Vec<u8> = Vec::new();
                        let mut chunk = [0u8; 4096];
                        let mut content_length: usize;
                        loop {
                            match stream.read(&mut chunk) {
                                Ok(0) | Err(_) => break,
                                Ok(n) => {
                                    buf.extend_from_slice(&chunk[..n]);
                                    if let Some(pos) = buf.windows(4).position(|w| w == b"\r\n\r\n")
                                    {
                                        let head =
                                            String::from_utf8_lossy(&buf[..pos]).into_owned();
                                        content_length = head
                                            .lines()
                                            .find_map(|line| {
                                                let (name, value) = line.split_once(':')?;
                                                if name
                                                    .trim()
                                                    .eq_ignore_ascii_case("content-length")
                                                {
                                                    value.trim().parse().ok()
                                                } else {
                                                    None
                                                }
                                            })
                                            .unwrap_or(0);
                                        if buf.len() >= pos + 4 + content_length {
                                            break;
                                        }
                                    }
                                    if buf.len() > 65536 {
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
                        let headers: Vec<(String, String)> = raw
                            .lines()
                            .skip(1)
                            .filter_map(|line| {
                                let (name, value) = line.split_once(':')?;
                                Some((name.trim().to_string(), value.trim().to_string()))
                            })
                            .collect();
                        recorded
                            .lock()
                            .unwrap_or_else(|e| e.into_inner())
                            .push(Recorded {
                                path: path.clone(),
                                headers,
                            });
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

    fn recorded(&self) -> Vec<Recorded> {
        self.recorded
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }

    fn paths(&self) -> Vec<String> {
        self.recorded().into_iter().map(|r| r.path).collect()
    }

    fn authorization_for(&self, path: &str) -> Option<String> {
        self.recorded()
            .into_iter()
            .filter(|r| r.path == path)
            .find_map(|r| {
                r.headers
                    .into_iter()
                    .find(|(name, _)| name.eq_ignore_ascii_case("authorization"))
                    .map(|(_, value)| value)
            })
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

// --- fixture ---------------------------------------------------------------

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
        std::fs::create_dir_all(project.join(".agents")).expect("mkdir project");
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

    fn lock_path(&self) -> PathBuf {
        self.project.join("skills-lock.json")
    }

    fn lock(&self) -> serde_json::Value {
        serde_json::from_str(&std::fs::read_to_string(self.lock_path()).expect("project lock"))
            .expect("parse project lock")
    }

    fn lock_raw(&self) -> String {
        std::fs::read_to_string(self.lock_path()).expect("project lock raw")
    }

    fn installed(&self, name: &str) -> String {
        std::fs::read_to_string(
            self.project
                .join(format!(".agents{MAIN_SEPARATOR}skills"))
                .join(name)
                .join("SKILL.md"),
        )
        .unwrap_or_else(|e| panic!("installed {name} SKILL.md: {e}"))
    }

    fn add(&self, url: &str, extra: &[&str]) -> CliResult {
        self.add_env(url, extra, &self.env())
    }

    fn add_env(&self, url: &str, extra: &[&str], env: &HashMap<String, String>) -> CliResult {
        let mut args: Vec<&str> = vec!["add", url, "-y", "-a", "codex"];
        args.extend_from_slice(extra);
        run_cli(&args, Some(&self.project), Some(env), None, None)
    }
}

fn pack_archive(files: &[(&str, &str)]) -> Vec<u8> {
    let owned: Vec<(&str, &[u8])> = files.iter().map(|(p, c)| (*p, c.as_bytes())).collect();
    tar_gz(&owned)
}

// --- upstream: locks a raw SKILL.md URL so update can download it again ----------

#[test]
fn locks_a_raw_skill_md_url_so_update_can_download_it_again() {
    let fx = Fixture::new();
    fx.server
        .set(SKILL_PATH, 200, skill_md("alpha", "v1").into_bytes());

    let added = fx.add(SKILL_URL, &[]);
    assert_eq!(added.exit_code, 0, "{}", out(&added));

    let entry = fx.lock()["skills"]["alpha"].clone();
    assert_eq!(entry["source"], SKILL_URL);
    assert_eq!(entry["sourceUrl"], SKILL_URL);
    assert_eq!(entry["sourceType"], "download");
    assert_eq!(entry["skillPath"], "SKILL.md");
    let hash_v1 = entry["computedHash"].as_str().expect("computedHash");
    assert!(is_hex64(hash_v1), "computedHash={hash_v1}");

    let up_to_date = run_cli(
        &["update", "-p", "-y"],
        Some(&fx.project),
        Some(&fx.env()),
        None,
        None,
    );
    assert_eq!(up_to_date.exit_code, 0, "{}", out(&up_to_date));
    assert!(
        out(&up_to_date).contains("All project skills are up to date"),
        "{}",
        out(&up_to_date)
    );

    fx.server
        .set(SKILL_PATH, 200, skill_md("alpha", "v2").into_bytes());
    let checked = run_cli(
        &["check", "-p"],
        Some(&fx.project),
        Some(&fx.env()),
        None,
        None,
    );
    assert_eq!(checked.exit_code, 1, "{}", out(&checked));
    assert!(
        out(&checked).contains("alpha has an update"),
        "{}",
        out(&checked)
    );
    assert!(fx.installed("alpha").contains("# v1"));

    let updated = run_cli(
        &["update", "-p", "-y"],
        Some(&fx.project),
        Some(&fx.env()),
        None,
        None,
    );
    assert_eq!(updated.exit_code, 0, "{}", out(&updated));
    assert!(fx.installed("alpha").contains("# v2"));
    let lock_v2 = fx.lock();
    let hash_v2 = lock_v2["skills"]["alpha"]["computedHash"]
        .as_str()
        .expect("computedHash v2");
    assert_ne!(hash_v2, hash_v1);
    assert!(is_hex64(hash_v2), "computedHash={hash_v2}");
}

// --- upstream: locks each skill of an archive by its path inside the archive -----

#[test]
fn locks_each_skill_of_an_archive_by_its_path_inside_the_archive() {
    let fx = Fixture::new();
    let archive = pack_archive(&[
        ("pack/skills/alpha/SKILL.md", &skill_md("alpha", "alpha")),
        ("pack/skills/beta/SKILL.md", &skill_md("beta", "beta")),
    ]);
    fx.server.set(ARCHIVE_PATH, 200, archive);

    let added = fx.add(ARCHIVE_URL, &["--skill", "*"]);
    assert_eq!(added.exit_code, 0, "{}", out(&added));

    let lock = fx.lock();
    for (name, skill_path) in [
        ("alpha", "skills/alpha/SKILL.md"),
        ("beta", "skills/beta/SKILL.md"),
    ] {
        let entry = &lock["skills"][name];
        assert_eq!(entry["sourceType"], "download", "{name}: {entry}");
        assert_eq!(entry["sourceUrl"], ARCHIVE_URL, "{name}: {entry}");
        assert_eq!(entry["skillPath"], skill_path, "{name}: {entry}");
    }
    assert!(fx.installed("alpha").contains("# alpha"));
    assert!(fx.installed("beta").contains("# beta"));
}

// --- upstream it.each: installs and restores only the requested Gitea download ---

fn gitea_download_restores_without_clone(url: &str, path: &str, body: Vec<u8>, expected: &str) {
    let fx = Fixture::new();
    fx.server.set(path, 200, body);

    let added = fx.add(url, &[]);
    assert_eq!(added.exit_code, 0, "{}", out(&added));

    assert_eq!(fx.installed("alpha"), expected);
    let before = fx.lock_raw();
    let entry = fx.lock()["skills"]["alpha"].clone();
    assert_eq!(entry["source"], url);
    assert_eq!(entry["sourceUrl"], url);
    assert_eq!(entry["sourceType"], "download");

    std::fs::remove_dir_all(fx.project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )))
    .expect("delete installed alpha");

    let restored = run_cli(&["install"], Some(&fx.project), Some(&fx.env()), None, None);
    assert_eq!(restored.exit_code, 0, "{}", out(&restored));
    assert_eq!(fx.installed("alpha"), expected);
    assert_eq!(fx.lock_raw(), before);
    assert!(
        !fx.server.paths().iter().any(|p| p.contains("/info/refs")),
        "git clone probe recorded: {:?}",
        fx.server.paths()
    );
}

#[test]
fn gitea_archive_download_installs_and_restores_without_clone() {
    let url = "https://gitea.example.com/forge/acme/skills/releases/download/v1.0.0/review.tgz";
    let content = skill_md("alpha", "release v1.0.0");
    let archive = pack_archive(&[("pack/skills/alpha/SKILL.md", &content)]);
    gitea_download_restores_without_clone(
        url,
        "/forge/acme/skills/releases/download/v1.0.0/review.tgz",
        archive,
        &content,
    );
}

#[test]
fn gitea_raw_download_installs_and_restores_without_clone() {
    let url = "https://codeberg.org/acme/skills/raw/tag/v1.0.0/SKILL.md";
    let content = skill_md("alpha", "release v1.0.0");
    gitea_download_restores_without_clone(
        url,
        "/acme/skills/raw/tag/v1.0.0/SKILL.md",
        content.clone().into_bytes(),
        &content,
    );
}

// --- upstream: sends GITEA_TOKEN when downloading from a private Gitea instance --

#[test]
fn sends_gitea_token_when_downloading_from_a_private_gitea_instance() {
    let fx = Fixture::new();
    let url = "https://gitea.example.com/acme/skills/archive/v1.0.0.tar.gz";
    let path = "/acme/skills/archive/v1.0.0.tar.gz";
    let archive = pack_archive(&[("pack/skills/alpha/SKILL.md", &skill_md("alpha", "private"))]);
    fx.server.set(path, 200, archive);

    let env = fx.env_extra(&[("GITEA_TOKEN", "test-token-123")]);
    let added = fx.add_env(url, &[], &env);
    assert_eq!(added.exit_code, 0, "{}", out(&added));

    assert!(fx.installed("alpha").contains("# private"));
    let entry = fx.lock()["skills"]["alpha"].clone();
    assert_eq!(entry["sourceUrl"], url);
    assert_eq!(entry["sourceType"], "download");

    // Basic base64("test-token-123:") - verified against Python base64.
    assert_eq!(
        fx.server.authorization_for(path).as_deref(),
        Some("Basic dGVzdC10b2tlbi0xMjM6"),
        "recorded={:?}",
        fx.server.recorded()
    );
    let all_headers = fx
        .server
        .recorded()
        .iter()
        .flat_map(|r| r.headers.iter().map(|(_, v)| v.clone()))
        .collect::<Vec<_>>()
        .join(" ");
    assert!(
        !all_headers.contains("test-token-123"),
        "token leaked in headers: {all_headers}"
    );
    assert!(!fx.lock_raw().contains("test-token-123"));
    assert!(!out(&added).contains("test-token-123"));
}

// --- upstream: restores a downloaded skill whose folder is gone ------------------

#[test]
fn restores_a_downloaded_skill_whose_folder_is_gone() {
    let fx = Fixture::new();
    fx.server
        .set(SKILL_PATH, 200, skill_md("alpha", "alpha").into_bytes());

    let added = fx.add(SKILL_URL, &[]);
    assert_eq!(added.exit_code, 0, "{}", out(&added));
    let locked = fx.lock_raw();

    std::fs::remove_dir_all(fx.project.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha"
    )))
    .expect("delete installed alpha");

    let restored = run_cli(&["install"], Some(&fx.project), Some(&fx.env()), None, None);
    assert_eq!(restored.exit_code, 0, "{}", out(&restored));
    assert!(fx.installed("alpha").contains("# alpha"));
    assert_eq!(fx.lock_raw(), locked);
}

// --- upstream: reports a download that no longer serves the locked skill ---------

#[test]
fn reports_a_download_that_no_longer_serves_the_locked_skill() {
    let fx = Fixture::new();
    fx.server
        .set(SKILL_PATH, 200, skill_md("alpha", "alpha").into_bytes());
    let added = fx.add(SKILL_URL, &[]);
    assert_eq!(added.exit_code, 0, "{}", out(&added));

    fx.server
        .set(SKILL_PATH, 200, skill_md("renamed", "renamed").into_bytes());
    let updated = run_cli(
        &["update", "-p", "-y"],
        Some(&fx.project),
        Some(&fx.env()),
        None,
        None,
    );
    assert_eq!(updated.exit_code, 1, "{}", out(&updated));
    assert!(
        out(&updated).contains("alpha is no longer in this download"),
        "{}",
        out(&updated)
    );
}

// --- upstream: does not lock a URL with a query string (may carry a signature) ---

#[test]
fn does_not_lock_a_signed_url_and_never_echoes_the_signature() {
    let fx = Fixture::new();
    let signed = format!("{SKILL_URL}?x-amz-signature=secret");
    fx.server.set(
        "/skills/alpha.md?x-amz-signature=secret",
        200,
        skill_md("alpha", "alpha").into_bytes(),
    );

    let added = fx.add(&signed, &[]);
    assert_eq!(added.exit_code, 0, "{}", out(&added));

    assert!(fx.installed("alpha").contains("# alpha"));
    assert!(!fx.lock_path().exists());
    assert!(
        out(&added).contains("Not recording alpha in the lock file"),
        "{}",
        out(&added)
    );
    assert!(!out(&added).contains("x-amz-signature"), "{}", out(&added));
}

// --- upstream: locks a global download by its folder hash ------------------------

#[test]
fn locks_a_global_download_by_its_folder_hash_and_updates_it() {
    let fx = Fixture::new();
    fx.server
        .set(SKILL_PATH, 200, skill_md("alpha", "v1").into_bytes());

    let added = fx.add(SKILL_URL, &["-g"]);
    assert_eq!(added.exit_code, 0, "{}", out(&added));

    let global_lock_path: PathBuf = fx.home.join(format!(
        ".local{MAIN_SEPARATOR}state{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}.skill-lock.json"
    ));
    let global_lock: serde_json::Value =
        serde_json::from_str(&std::fs::read_to_string(&global_lock_path).expect("global lock"))
            .expect("parse global lock");
    let entry = &global_lock["skills"]["alpha"];
    assert_eq!(entry["source"], SKILL_URL, "{entry}");
    assert_eq!(entry["sourceUrl"], SKILL_URL, "{entry}");
    assert_eq!(entry["sourceType"], "download", "{entry}");
    assert_eq!(entry["skillPath"], "SKILL.md", "{entry}");
    let folder_hash = entry["skillFolderHash"].as_str().expect("skillFolderHash");
    assert!(is_hex64(folder_hash), "skillFolderHash={folder_hash}");

    fx.server
        .set(SKILL_PATH, 200, skill_md("alpha", "v2").into_bytes());
    let updated = run_cli(
        &["update", "-g", "-y"],
        Some(&fx.project),
        Some(&fx.env()),
        None,
        None,
    );
    assert_eq!(updated.exit_code, 0, "{}", out(&updated));
    assert!(out(&updated).contains("Updated alpha"), "{}", out(&updated));
    let installed = std::fs::read_to_string(fx.home.join(format!(
        ".agents{MAIN_SEPARATOR}skills{MAIN_SEPARATOR}alpha{MAIN_SEPARATOR}SKILL.md"
    )))
    .expect("global installed alpha");
    assert!(installed.contains("# v2"));
}
