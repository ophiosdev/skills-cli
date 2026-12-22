//!
//! upstream stubs `fetch` with canned file bytes; here a real localhost HTTP
//! server (TcpListener) answers the Rust `download_source` GET. Tar/tgz
//! payloads are built in-test (minimal ustar writer + gzip stored-block
//! writer) instead of shelling to `tar`/`gzip`, and ZIP payloads with an
//! in-test stored-ZIP writer mirroring `tests/fixtures/zip`.
//!
//! Adaptations vs upstream:
//! - The provider-limit test in upstream lies in-memory (`Content-Length`
//!   claims 11 MiB over a small body). On real HTTP that is a truncated
//!   response, so here the tgz is genuinely ~11 MiB on the wire (see
//!   the test): the default 10 MiB limit rejects it and the explicit
//!   12 MiB `download_max_bytes` admits it. The lying-header case is
//!   kept separately as a truncated-download test.
//! - `SKILLS_EXTRACT_MAX_FILES=1` stubEnv in upstream maps to the Rust option
//!   field `extract_max_files: Some(1)` (the stub has no env seam reason
//!   to prefer env here; the option is the public knob).

use skills::diagnostics::Diagnostic;
use skills::skills::discovery::{discover_skills, DiscoverSkillsOptions};
use skills::sources::download::{download_source, DownloadSourceOptions, DownloadedSource};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::path::MAIN_SEPARATOR;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

// ---------------------------------------------------------------------------
// Localhost HTTP server
// ---------------------------------------------------------------------------

struct Resp {
    status: u16,
    /// Overrides the real body length when set (lying Content-Length).
    content_length: Option<usize>,
    body: Vec<u8>,
}

struct Server {
    base: String,
    requests: Arc<Mutex<Vec<String>>>,
    shutdown: Arc<AtomicBool>,
    handle: Option<std::thread::JoinHandle<()>>,
}

impl Server {
    fn start<F: Fn(&str) -> Resp + Send + 'static>(handler: F) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").expect("bind server");
        listener.set_nonblocking(true).expect("nonblocking");
        let base = format!("http://127.0.0.1:{}", listener.local_addr().unwrap().port());
        let requests: Arc<Mutex<Vec<String>>> = Arc::new(Mutex::new(Vec::new()));
        let shutdown = Arc::new(AtomicBool::new(false));
        let recorded = requests.clone();
        let stop = shutdown.clone();
        let handle = std::thread::spawn(move || loop {
            if stop.load(Ordering::Relaxed) {
                break;
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false).expect("blocking stream");
                    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
                    let mut buf: Vec<u8> = Vec::new();
                    let mut chunk = [0u8; 4096];
                    loop {
                        match stream.read(&mut chunk) {
                            Ok(0) | Err(_) => break,
                            Ok(n) => {
                                buf.extend_from_slice(&chunk[..n]);
                                if buf.windows(4).any(|w| w == b"\r\n\r\n") || buf.len() > 65536 {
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
                        .push(path.clone());
                    let resp = handler(&path);
                    let reason = match resp.status {
                        200 => "OK",
                        404 => "Not Found",
                        _ => "X",
                    };
                    let content_length = resp.content_length.unwrap_or(resp.body.len());
                    let head = format!(
                        "HTTP/1.1 {} {}\r\nContent-Type: application/octet-stream\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                        resp.status, reason, content_length
                    );
                    let _ = stream.write_all(head.as_bytes());
                    let _ = stream.write_all(&resp.body);
                    let _ = stream.flush();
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

    fn url(&self) -> String {
        format!("{}/download", self.base)
    }

    fn recorded(&self) -> Vec<String> {
        self.requests
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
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

fn serve(body: Vec<u8>, lying_content_length: Option<usize>) -> Server {
    Server::start(move |_path| Resp {
        status: 200,
        content_length: lying_content_length,
        body: body.clone(),
    })
}

// ---------------------------------------------------------------------------
// Payload builders (tar + gzip + zip)
// ---------------------------------------------------------------------------

fn crc32(bytes: &[u8]) -> u32 {
    let mut crc = !0u32;
    for byte in bytes {
        crc ^= u32::from(*byte);
        for _ in 0..8 {
            crc = if crc & 1 == 1 {
                (crc >> 1) ^ 0xedb8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}

fn tar_entry(name: &str, mode: u32, is_dir: bool, data: &[u8]) -> Vec<u8> {
    assert!(name.len() <= 100, "ustar name too long: {name}");
    let mut header = [0u8; 512];
    header[..name.len()].copy_from_slice(name.as_bytes());
    let field = |header: &mut [u8; 512], range: std::ops::Range<usize>, text: &str| {
        header[range.start..range.start + text.len()].copy_from_slice(text.as_bytes());
    };
    field(&mut header, 100..108, &format!("{mode:07o}\0"));
    field(&mut header, 108..116, "0000000\0");
    field(&mut header, 116..124, "0000000\0");
    field(&mut header, 124..136, &format!("{:011o}\0", data.len()));
    field(&mut header, 136..148, "00000000000\0");
    for byte in &mut header[148..156] {
        *byte = b' ';
    }
    header[156] = if is_dir { b'5' } else { b'0' };
    header[257..263].copy_from_slice(b"ustar\0");
    header[263..265].copy_from_slice(b"00");
    field(&mut header, 329..337, "0000000\0");
    field(&mut header, 337..345, "0000000\0");
    let sum: u32 = header.iter().map(|&b| u32::from(b)).sum();
    field(&mut header, 148..156, &format!("{sum:06o}\0 "));

    let mut out = header.to_vec();
    out.extend_from_slice(data);
    let pad = (512 - (data.len() % 512)) % 512;
    out.extend(std::iter::repeat_n(0u8, pad));
    out
}

/// Minimal tar from `(path, is_dir, contents)` entries; directories get
/// real directory entries (as `tar.c(..., ['repo-main'])` emits).
fn make_tar(entries: &[(&str, bool, &[u8])]) -> Vec<u8> {
    let mut out = Vec::new();
    for (path, is_dir, data) in entries {
        out.extend(tar_entry(
            path,
            if *is_dir { 0o755 } else { 0o644 },
            *is_dir,
            data,
        ));
    }
    out.extend(std::iter::repeat_n(0u8, 1024));
    out
}

/// gzip wrapping with stored (uncompressed) DEFLATE blocks — valid gzip
/// that any inflater accepts, no compressor needed in-test.
fn gzip_stored(data: &[u8]) -> Vec<u8> {
    let mut out: Vec<u8> = vec![31, 139, 8, 0, 0, 0, 0, 0, 0, 255];
    for (i, chunk) in data.chunks(65535).enumerate() {
        let last = (i + 1) * 65535 >= data.len();
        out.push(if last { 1 } else { 0 }); // BFINAL, BTYPE=00 (stored)
        let len = chunk.len() as u16;
        out.extend_from_slice(&len.to_le_bytes());
        out.extend_from_slice(&(!len).to_le_bytes());
        out.extend_from_slice(chunk);
    }
    if data.is_empty() {
        out.push(1);
        out.extend_from_slice(&0u16.to_le_bytes());
        out.extend_from_slice(&0u16.to_le_bytes());
    }
    out.extend_from_slice(&crc32(data).to_le_bytes());
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out
}

fn put16(out: &mut Vec<u8>, v: u16) {
    out.extend_from_slice(&v.to_le_bytes());
}
fn put32(out: &mut Vec<u8>, v: u32) {
    out.extend_from_slice(&v.to_le_bytes());
}

/// Stored-ZIP writer mirroring tests/fixtures/zip (single/multiple
/// entries, per-entry unix mode).
fn zip_file(entries: &[(&str, &[u8], u32)]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    for (path, contents, mode) in entries {
        let name = path.as_bytes();
        let crc = crc32(contents);
        let size = contents.len() as u32;
        let offset = out.len() as u32;
        put32(&mut out, 0x0403_4b50);
        put16(&mut out, 20);
        put16(&mut out, 0);
        put16(&mut out, 0);
        put16(&mut out, 0);
        put16(&mut out, 0);
        put32(&mut out, crc);
        put32(&mut out, size);
        put32(&mut out, size);
        put16(&mut out, name.len() as u16);
        put16(&mut out, 0);
        out.extend_from_slice(name);
        out.extend_from_slice(contents);

        put32(&mut central, 0x0201_4b50);
        put16(&mut central, (3 << 8) | 20);
        put16(&mut central, 20);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put32(&mut central, crc);
        put32(&mut central, size);
        put32(&mut central, size);
        put16(&mut central, name.len() as u16);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put32(&mut central, mode << 16);
        put32(&mut central, offset);
        central.extend_from_slice(name);
    }
    let cd_offset = out.len() as u32;
    let cd_size = central.len() as u32;
    out.extend_from_slice(&central);
    put32(&mut out, 0x0605_4b50);
    put16(&mut out, 0);
    put16(&mut out, 0);
    put16(&mut out, entries.len() as u16);
    put16(&mut out, entries.len() as u16);
    put32(&mut out, cd_size);
    put32(&mut out, cd_offset);
    put16(&mut out, 0);
    out
}

fn skill_md(name: &str, description: &str) -> Vec<u8> {
    format!("---\nname: {name}\ndescription: {description}\n---\n\n# {name}\n").into_bytes()
}

fn tar_payload(skill_dir: &str, contents: &[u8]) -> Vec<u8> {
    // Entries equivalent to tar.c({cwd}, ['repo-main']): the top dir,
    // each ancestor dir, then the file.
    let mut entries: Vec<(String, bool, Vec<u8>)> = Vec::new();
    let parts: Vec<&str> = skill_dir.split('/').collect();
    for i in 1..parts.len() {
        entries.push((format!("{}/", parts[..i].join("/")), true, Vec::new()));
    }
    entries.push((format!("{skill_dir}/SKILL.md"), false, contents.to_vec()));
    let refs: Vec<(&str, bool, &[u8])> = entries
        .iter()
        .map(|(p, d, c)| (p.as_str(), *d, c.as_slice()))
        .collect();
    make_tar(&refs)
}

fn cleanup(downloaded: &DownloadedSource) {
    let _ = std::fs::remove_dir_all(&downloaded.temp_dir);
}

fn expect_err(result: skills::diagnostics::Result<DownloadedSource>) -> Diagnostic {
    match result {
        Ok(downloaded) => {
            let msg = format!(
                "expected download error, got kind={} root={}",
                downloaded.kind,
                downloaded.root_dir.display()
            );
            cleanup(&downloaded);
            panic!("{msg}");
        }
        Err(e) => e,
    }
}

fn discovered_names(root: &std::path::Path) -> Vec<String> {
    discover_skills(root, None, &DiscoverSkillsOptions::default())
        .unwrap()
        .iter()
        .map(|s| s.name.clone())
        .collect()
}

#[cfg(unix)]
fn current_umask() -> u32 {
    let out = std::process::Command::new("sh")
        .args(["-c", "umask"])
        .output()
        .expect("run umask");
    let text = String::from_utf8_lossy(&out.stdout);
    u32::from_str_radix(text.trim(), 8).expect("parse umask")
}

// ---------------------------------------------------------------------------
// Tests (mirror tests/download-source.test)
// ---------------------------------------------------------------------------

#[test]
fn accepts_a_direct_skill_md_download() {
    let body = skill_md(
        "direct-url-skill",
        "A skill served as a bare markdown download",
    );
    let server = serve(body.clone(), None);
    let downloaded = download_source(&server.url(), &DownloadSourceOptions::default()).unwrap();
    assert_eq!(server.recorded(), ["/download"]);
    let root = downloaded.root_dir.clone();
    let kind = downloaded.kind.clone();
    let names = discovered_names(&root);
    let on_disk = std::fs::read(root.join("SKILL.md")).unwrap();
    cleanup(&downloaded);

    assert_eq!(kind, "skill-md");
    assert_eq!(names, ["direct-url-skill"]);
    assert_eq!(on_disk, body);
}

#[test]
fn accepts_a_tar_archive_download_without_relying_on_the_url_extension() {
    let contents = skill_md("archive-url-skill", "A skill served from an archive");
    let tar = tar_payload("repo-main/skills/archive-url-skill", &contents);
    let server = serve(tar, None);
    let downloaded = download_source(&server.url(), &DownloadSourceOptions::default()).unwrap();
    assert_eq!(server.recorded(), ["/download"]);
    let root = downloaded.root_dir.clone();
    let kind = downloaded.kind.clone();
    let names = discovered_names(&root);
    cleanup(&downloaded);

    assert_eq!(kind, "archive");
    assert_eq!(names, ["archive-url-skill"]);
}

#[test]
fn accepts_a_tgz_archive_download_without_relying_on_the_url_extension() {
    let contents = skill_md("archive-url-skill", "A skill served from an archive");
    let tgz = gzip_stored(&tar_payload(
        "repo-main/skills/archive-url-skill",
        &contents,
    ));
    let server = serve(tgz, None);
    let downloaded = download_source(&server.url(), &DownloadSourceOptions::default()).unwrap();
    assert_eq!(server.recorded(), ["/download"]);
    let root = downloaded.root_dir.clone();
    let kind = downloaded.kind.clone();
    let names = discovered_names(&root);
    cleanup(&downloaded);

    assert_eq!(kind, "archive");
    assert_eq!(names, ["archive-url-skill"]);
}

#[test]
fn accepts_an_explicit_provider_download_size_limit_without_changing_the_default() {
    // upstream: Content-Length header lies at 11 MiB (over the 10 MiB default,
    // under the explicit 12 MiB limit) while the body is the real small
    // tgz. Real HTTP cannot do that (see the truncated-download test),
    // and upstream `downloadToFile` limits wire bytes (Content-Length header
    // and streamed byte count), not decompressed bytes. So pad
    // SKILL.md with repeating comment lines to a genuine 11 MiB: the
    // decompressed content and the `gzip_stored` wire bytes then both
    // land in (10 MiB, 12 MiB), and the server sends the correct
    // Content-Length for the actual bytes.
    let mut contents =
        b"---\nname: large-url-skill\ndescription: A skill in a large provider bundle\n---\n"
            .to_vec();
    let target = 11 * 1024 * 1024;
    let padding_line = b"<!-- padding -->\n";
    while contents.len() + padding_line.len() < target {
        contents.extend_from_slice(padding_line);
    }
    contents.resize(target, b'x');
    assert!(10 * 1024 * 1024 < contents.len() && contents.len() < 12 * 1024 * 1024);

    let tgz = gzip_stored(&tar_payload("repo-main/skills/large-url-skill", &contents));
    assert!(10 * 1024 * 1024 < tgz.len() && tgz.len() < 12 * 1024 * 1024);
    let server = serve(tgz, None);

    // Default limit unchanged (10 MiB): the valid ~11 MiB download fails.
    let err = expect_err(download_source(
        &server.url(),
        &DownloadSourceOptions::default(),
    ));
    assert_eq!(err.code, "SKILLS_DOWNLOAD_TOO_LARGE");
    assert!(
        err.message
            .contains("Download is larger than 10485760 bytes"),
        "{err:?}"
    );
    assert!(err.message.contains("SKILLS_DOWNLOAD_MAX_BYTES"), "{err:?}");
    assert_eq!(server.recorded(), ["/download"]);

    // Explicit 12 MiB limit admits the same download.
    let options = DownloadSourceOptions {
        download_max_bytes: Some(12 * 1024 * 1024),
        extract_max_bytes: None,
        extract_max_files: None,
    };
    let downloaded = download_source(&server.url(), &options).unwrap();
    assert_eq!(server.recorded(), ["/download", "/download"]);
    let root = downloaded.root_dir.clone();
    let kind = downloaded.kind.clone();
    let names = discovered_names(&root);
    cleanup(&downloaded);

    assert_eq!(kind, "archive");
    assert_eq!(names, ["large-url-skill"]);
}

#[test]
fn rejects_a_truncated_download_response() {
    // Content-Length promises 4096 bytes more than the (valid, small)
    // tgz body actually sent before EOF: over real HTTP this is a
    // truncated download, never a success.
    let contents = skill_md("truncated-url-skill", "A skill in a truncated download");
    let tgz = gzip_stored(&tar_payload(
        "repo-main/skills/truncated-url-skill",
        &contents,
    ));
    let server = serve(tgz.clone(), Some(tgz.len() + 4096));
    let err = expect_err(download_source(
        &server.url(),
        &DownloadSourceOptions::default(),
    ));
    assert_eq!(server.recorded(), ["/download"]);
    assert_ne!(err.code, "SKILLS_DOWNLOAD_TOO_LARGE");
    let detail = format!("{} {}", err.code, err.message).to_ascii_lowercase();
    assert!(
        [
            "incompl",
            "truncat",
            "unexpected",
            "premature",
            "content-length",
            "eof",
            "end of",
        ]
        .iter()
        .any(|&marker| detail.contains(marker)),
        "{err:?}"
    );
}

#[test]
fn accepts_a_zip_archive_download_without_relying_on_the_url_extension() {
    let contents = skill_md("zip-url-skill", "A skill served from a zip archive");
    let zip = zip_file(&[(
        "repo-main/skills/zip-url-skill/SKILL.md",
        &contents,
        0o100644,
    )]);
    let server = serve(zip, None);
    let downloaded = download_source(&server.url(), &DownloadSourceOptions::default()).unwrap();
    assert_eq!(server.recorded(), ["/download"]);
    let root = downloaded.root_dir.clone();
    let kind = downloaded.kind.clone();
    let names = discovered_names(&root);
    cleanup(&downloaded);

    assert_eq!(kind, "archive");
    assert_eq!(names, ["zip-url-skill"]);
}

#[test]
fn keeps_the_executable_bit_of_zip_archive_entries() {
    let skill = b"---\nname: exec-skill\ndescription: Exec skill\n---\n".to_vec();
    let zip = zip_file(&[
        ("repo-main/SKILL.md", &skill, 0o100644),
        (
            "repo-main/scripts/run.sh",
            b"#!/bin/sh\n".as_slice(),
            0o106777,
        ),
    ]);
    let server = serve(zip, None);
    let downloaded = download_source(&server.url(), &DownloadSourceOptions::default()).unwrap();
    let root = downloaded.root_dir.clone();
    #[cfg(unix)]
    let (run_mode, skill_mode) = {
        use std::os::unix::fs::PermissionsExt;
        (
            std::fs::metadata(root.join(format!("scripts{MAIN_SEPARATOR}run.sh")))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
            std::fs::metadata(root.join("SKILL.md"))
                .unwrap()
                .permissions()
                .mode()
                & 0o7777,
        )
    };
    cleanup(&downloaded);

    #[cfg(unix)]
    {
        // upstream: mode('scripts/run.sh') == 0o755 & ~process.umask()
        assert_eq!(run_mode, 0o755 & !current_umask());
        assert_eq!(skill_mode & 0o111, 0);
    }
    #[cfg(not(unix))]
    let _ = root;
}

#[test]
fn reports_unsafe_archive_paths_instead_of_treating_the_archive_as_unsupported() {
    let contents = skill_md("unsafe-skill", "Unsafe archive path");
    let zip = zip_file(&[("../SKILL.md", &contents, 0o100644)]);
    let server = serve(zip, None);
    let err = expect_err(download_source(
        &server.url(),
        &DownloadSourceOptions::default(),
    ));
    assert_eq!(err.code, "SKILLS_ARCHIVE_UNSAFE_PATH");
    assert!(
        err.message.contains("Archive contains unsafe path"),
        "{err:?}"
    );
    assert!(err.message.contains("../SKILL.md"), "{err:?}");
}

#[test]
fn reports_archive_file_count_limit_errors_instead_of_treating_the_archive_as_unsupported() {
    // upstream fixture: 2 files, SKILLS_EXTRACT_MAX_FILES=1 -> Rust option Some(1).
    let contents = b"---\nname: limited\ndescription: Limited\n---\n".to_vec();
    let zip = zip_file(&[
        ("repo-main/skills/limited/SKILL.md", &contents, 0o100644),
        (
            "repo-main/skills/limited/extra.txt",
            b"extra".as_slice(),
            0o100644,
        ),
    ]);
    let server = serve(zip, None);
    let options = DownloadSourceOptions {
        download_max_bytes: None,
        extract_max_bytes: None,
        extract_max_files: Some(1),
    };
    let err = expect_err(download_source(&server.url(), &options));
    assert_eq!(err.code, "SKILLS_ARCHIVE_TOO_MANY_FILES");
    assert!(
        err.message.contains("Archive contains too many files"),
        "{err:?}"
    );
}

#[test]
fn counts_tar_directory_entries_toward_the_archive_entry_limit() {
    // The tgz contains directory entries (repo-main/, .../skills/, ...),
    // all of which count: limit 1 must reject even though only 1 file.
    let contents = b"---\nname: limited\ndescription: Limited\n---\n".to_vec();
    let tgz = gzip_stored(&tar_payload("repo-main/skills/limited", &contents));
    let server = serve(tgz, None);
    let options = DownloadSourceOptions {
        download_max_bytes: None,
        extract_max_bytes: None,
        extract_max_files: Some(1),
    };
    let err = expect_err(download_source(&server.url(), &options));
    assert_eq!(err.code, "SKILLS_ARCHIVE_TOO_MANY_FILES");
    assert!(
        err.message.contains("Archive contains too many files"),
        "{err:?}"
    );
}
