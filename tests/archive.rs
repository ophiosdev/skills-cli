//!
//! Fixture builder mirrors `tests/fixtures/zip` (stored entries by
//! default; extras only in the central directory, as in upstream). The one DEFLATE
//! fixture embeds raw-deflate bytes produced once with
//! `python3 -c` zlib (`compressobj(wbits=-15)`) for `# compressed skill`;
//! see `DEFLATED_COMPRESSED_SKILL`.
//!
//! Gap: upstream `readZipArchive` returns `{ files, executables }`, but the Rust
//! stub `read_zip_archive(bytes, limits) -> Vec<ZipEntry>` exposes only
//! `path` + `contents` — no executable set. The executable-mode test asserts
//! the full fixture's paths/contents and cannot assert the executables set
//! until `ZipEntry` grows such a field (reported, not weakened silently).
mod common;

use skills::diagnostics::Diagnostic;
use skills::sources::archive::{read_zip_archive, ArchiveLimits, ZipEntry};

use common::crc32;
struct Entry<'a> {
    path: &'a [u8],
    data: &'a [u8],
    /// Raw compressed bytes; for stored entries this is `data` itself.
    compressed: &'a [u8],
    method: u16,
    flags: u16,
    mode: u32,
    unicode_path: Option<&'a str>,
    zip64_entry: bool,
}

fn stored<'a>(path: &'a [u8], data: &'a [u8]) -> Entry<'a> {
    Entry {
        path,
        data,
        compressed: data,
        method: 0,
        flags: 0,
        mode: 0o100644,
        unicode_path: None,
        zip64_entry: false,
    }
}

/// Raw DEFLATE of `# compressed skill`, generated with python3 zlib
/// (wbits=-15) and embedded as a literal (provenance: local generation,
/// verified by re-inflating to the original bytes).
const DEFLATED_COMPRESSED_SKILL: &[u8] = &[
    83, 86, 72, 206, 207, 45, 40, 74, 45, 46, 78, 77, 81, 40, 206, 206, 204, 201, 1, 0,
];

fn put16(out: &mut Vec<u8>, value: u16) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn put32(out: &mut Vec<u8>, value: u32) {
    out.extend_from_slice(&value.to_le_bytes());
}
fn put64(out: &mut Vec<u8>, value: u64) {
    out.extend_from_slice(&value.to_le_bytes());
}

/// Mirror of `createZip` in tests/fixtures/zip.
fn create_zip(entries: &[Entry<'_>]) -> Vec<u8> {
    let mut out: Vec<u8> = Vec::new();
    let mut central: Vec<u8> = Vec::new();
    for e in entries {
        let offset = out.len() as u32;
        let crc = crc32(e.data);
        let comp_len = e.compressed.len() as u32;
        let uncomp_len = e.data.len() as u32;

        // Central-only extras (upstream fixture never puts extras in the local header).
        let mut central_extra: Vec<u8> = Vec::new();
        if e.zip64_entry {
            put16(&mut central_extra, 0x0001);
            put16(&mut central_extra, 24);
            put64(&mut central_extra, u64::from(uncomp_len));
            put64(&mut central_extra, u64::from(comp_len));
            put64(&mut central_extra, u64::from(offset));
        }
        if let Some(unicode) = e.unicode_path {
            let unicode_bytes = unicode.as_bytes();
            put16(&mut central_extra, 0x7075);
            put16(&mut central_extra, (5 + unicode_bytes.len()) as u16);
            central_extra.push(1);
            put32(&mut central_extra, crc32(e.path));
            central_extra.extend_from_slice(unicode_bytes);
        }

        // Local header: version 20, flags, method, time/date 0, crc, sizes, name, no extra.
        put32(&mut out, 0x0403_4b50);
        put16(&mut out, 20);
        put16(&mut out, e.flags);
        put16(&mut out, e.method);
        put16(&mut out, 0);
        put16(&mut out, 0);
        put32(&mut out, crc);
        put32(&mut out, comp_len);
        put32(&mut out, uncomp_len);
        put16(&mut out, e.path.len() as u16);
        put16(&mut out, 0);
        out.extend_from_slice(e.path);
        out.extend_from_slice(e.compressed);

        // Central header.
        put32(&mut central, 0x0201_4b50);
        put16(&mut central, (3 << 8) | 20);
        put16(&mut central, if e.zip64_entry { 45 } else { 20 });
        put16(&mut central, e.flags);
        put16(&mut central, e.method);
        put16(&mut central, 0);
        put16(&mut central, 0);
        put32(&mut central, crc);
        put32(
            &mut central,
            if e.zip64_entry { 0xffff_ffff } else { comp_len },
        );
        put32(
            &mut central,
            if e.zip64_entry {
                0xffff_ffff
            } else {
                uncomp_len
            },
        );
        put16(&mut central, e.path.len() as u16);
        put16(&mut central, central_extra.len() as u16);
        put16(&mut central, 0); // comment length
        put16(&mut central, 0); // disk start
        put16(&mut central, 0); // internal attributes
        put32(&mut central, e.mode << 16);
        put32(
            &mut central,
            if e.zip64_entry { 0xffff_ffff } else { offset },
        );
        central.extend_from_slice(e.path);
        central.extend_from_slice(&central_extra);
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

/// Mirror of `convertToZip64` from tests/archive.test.
fn convert_to_zip64(archive: &[u8]) -> Vec<u8> {
    let end_offset = archive.len() - 22;
    let entries = u16::from_le_bytes(
        archive[end_offset + 10..end_offset + 12]
            .try_into()
            .unwrap(),
    );
    let cd_size = u32::from_le_bytes(
        archive[end_offset + 12..end_offset + 16]
            .try_into()
            .unwrap(),
    );
    let cd_offset = u32::from_le_bytes(
        archive[end_offset + 16..end_offset + 20]
            .try_into()
            .unwrap(),
    );
    let prefix = &archive[..end_offset];

    let mut out: Vec<u8> = Vec::new();
    out.extend_from_slice(prefix);
    // ZIP64 end of central directory record (56 bytes).
    put32(&mut out, 0x0606_4b50);
    put64(&mut out, 44);
    put16(&mut out, 45);
    put16(&mut out, 45);
    put32(&mut out, 0);
    put32(&mut out, 0);
    put64(&mut out, u64::from(entries));
    put64(&mut out, u64::from(entries));
    put64(&mut out, u64::from(cd_size));
    put64(&mut out, u64::from(cd_offset));
    // ZIP64 locator (20 bytes).
    put32(&mut out, 0x0706_4b50);
    put32(&mut out, 0);
    put64(&mut out, prefix.len() as u64);
    put32(&mut out, 1);
    // Classic EOCD with zip64 sentinel values.
    let mut end = archive[end_offset..].to_vec();
    end[8..10].copy_from_slice(&0xffffu16.to_le_bytes());
    end[10..12].copy_from_slice(&0xffffu16.to_le_bytes());
    end[12..16].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
    end[16..20].copy_from_slice(&0xffff_ffffu32.to_le_bytes());
    out.extend_from_slice(&end);
    out
}

fn limits(max_entries: usize) -> ArchiveLimits {
    ArchiveLimits {
        max_extracted_bytes: 1024,
        max_entries,
    }
}

fn expect_err(archive: &[u8], limits: &ArchiveLimits) -> Diagnostic {
    match read_zip_archive(archive, limits) {
        Ok(files) => panic!(
            "expected archive error, got {} entries: {:?}",
            files.len(),
            files.iter().map(|f| f.path.as_str()).collect::<Vec<_>>()
        ),
        Err(e) => e,
    }
}

fn paths(files: &[ZipEntry]) -> Vec<&str> {
    files.iter().map(|f| f.path.as_str()).collect()
}

#[test]
fn returns_stored_files() {
    let archive = create_zip(&[
        stored(b"SKILL.md", b"# skill"),
        stored(b"references/README.md", b"reference"),
    ]);
    let files = read_zip_archive(&archive, &limits(10)).unwrap();
    assert_eq!(paths(&files), ["SKILL.md", "references/README.md"]);
    assert_eq!(files[0].contents, b"# skill");
    assert_eq!(files[1].contents, b"reference");
}

#[test]
fn reports_entries_with_an_executable_unix_mode() {
    // upstream asserts executables == ['scripts/run.sh', 'scripts/owner.sh'].
    // GAP: Rust ZipEntry has no executable flag/set, so that assertion is
    // impossible against the stub; assert the complete fixture instead.
    let mut run = stored(b"scripts/run.sh", b"#!/bin/sh");
    run.mode = 0o100755;
    let mut owner = stored(b"scripts/owner.sh", b"#!/bin/sh");
    owner.mode = 0o100744;
    let mut dos = stored(b"scripts/dos.bat", b"echo");
    dos.mode = 0;
    let archive = create_zip(&[stored(b"SKILL.md", b"# skill"), run, owner, dos]);
    let files = read_zip_archive(&archive, &limits(10)).unwrap();
    assert_eq!(
        paths(&files),
        [
            "SKILL.md",
            "scripts/run.sh",
            "scripts/owner.sh",
            "scripts/dos.bat"
        ]
    );
    assert_eq!(files[0].contents, b"# skill");
    assert_eq!(files[1].contents, b"#!/bin/sh");
    assert_eq!(files[2].contents, b"#!/bin/sh");
    assert_eq!(files[3].contents, b"echo");
}

#[test]
fn inflates_deflated_entries() {
    let entry = Entry {
        path: b"SKILL.md",
        data: b"# compressed skill",
        compressed: DEFLATED_COMPRESSED_SKILL,
        method: 8,
        flags: 0,
        mode: 0o100644,
        unicode_path: None,
        zip64_entry: false,
    };
    let archive = create_zip(&[entry]);
    let files = read_zip_archive(&archive, &limits(10)).unwrap();
    assert_eq!(paths(&files), ["SKILL.md"]);
    assert_eq!(files[0].contents, b"# compressed skill");
}

#[test]
fn rejects_paths_that_escape_the_extraction_root() {
    let archive = create_zip(&[stored(b"../SKILL.md", b"# unsafe")]);
    let err = expect_err(&archive, &limits(10));
    assert_eq!(err.code, "SKILLS_ARCHIVE_UNSAFE_PATH");
    assert!(
        err.message.contains("Archive contains unsafe path"),
        "{err:?}"
    );
    assert!(err.message.contains("../SKILL.md"), "{err:?}");
}

#[test]
fn rejects_long_unsafe_paths_in_linear_time() {
    let mut path = b"../".to_vec();
    for _ in 0..7500 {
        path.extend_from_slice(b"\x1b]\x1bP\x1b^\x1b_");
    }
    path.extend_from_slice(b"SKILL.md");
    let archive = create_zip(&[stored(&path, b"# unsafe")]);
    let start = std::time::Instant::now();
    let err = expect_err(&archive, &limits(10));
    let elapsed = start.elapsed();
    assert_eq!(err.code, "SKILLS_ARCHIVE_UNSAFE_PATH");
    assert!(!err.message.contains('\x1b'), "{err:?}");
    assert!(err.message.contains("../SKILL.md"), "{err:?}");
    assert!(
        err.message.contains("Archive contains unsafe path"),
        "{err:?}"
    );
    assert!(elapsed.as_millis() < 500, "took {elapsed:?}");
}

#[test]
fn rejects_drive_prefixed_paths() {
    let archive = create_zip(&[stored(b"C:SKILL.md", b"# unsafe")]);
    let err = expect_err(&archive, &limits(10));
    assert_eq!(err.code, "SKILLS_ARCHIVE_UNSAFE_PATH");
    assert!(
        err.message.contains("Archive contains unsafe path"),
        "{err:?}"
    );
    assert!(err.message.contains("C:SKILL.md"), "{err:?}");
}

#[test]
fn rejects_encrypted_entries() {
    let mut entry = stored(b"SKILL.md", b"# encrypted");
    entry.flags = 1;
    let archive = create_zip(&[entry]);
    let err = expect_err(&archive, &limits(10));
    assert_eq!(err.code, "SKILLS_ARCHIVE_ENCRYPTED_ENTRY");
    assert_eq!(err.message, "Encrypted zip entries are not supported");
}

#[test]
fn rejects_symbolic_links() {
    let mut entry = stored(b"SKILL.md", b"target");
    entry.mode = 0o120777;
    let archive = create_zip(&[entry]);
    let err = expect_err(&archive, &limits(10));
    assert_eq!(err.code, "SKILLS_ARCHIVE_LINK_ENTRY");
    assert_eq!(err.message, "Archive links are not supported");
}

#[test]
fn counts_directory_entries_toward_the_archive_entry_limit() {
    let mut dir = stored(b"skill/", b"");
    dir.mode = 0o040755;
    let archive = create_zip(&[dir, stored(b"skill/SKILL.md", b"# skill")]);
    let err = expect_err(&archive, &limits(1));
    assert_eq!(err.code, "SKILLS_ARCHIVE_TOO_MANY_FILES");
    assert!(
        err.message.contains("Archive contains too many files"),
        "{err:?}"
    );
}

#[test]
fn omits_directory_entries_after_normalizing_dot_segments() {
    let mut dir = stored(b"./", b"");
    dir.mode = 0o040755;
    let archive = create_zip(&[dir, stored(b"./SKILL.md", b"# skill")]);
    let files = read_zip_archive(&archive, &limits(10)).unwrap();
    assert_eq!(paths(&files), ["SKILL.md"]);
    assert_eq!(files[0].contents, b"# skill");
}

#[test]
fn rejects_entries_whose_contents_do_not_match_their_checksum() {
    let mut archive = create_zip(&[stored(b"SKILL.md", b"# skill")]);
    let at = archive.windows(7).position(|w| w == b"# skill").unwrap();
    archive[at] ^= 0xff;
    let err = expect_err(&archive, &limits(10));
    assert_eq!(err.code, "SKILLS_ARCHIVE_INVALID");
    assert!(
        err.message.contains("Zip entry checksum mismatch"),
        "{err:?}"
    );
}

#[test]
fn decodes_legacy_cp437_file_names() {
    // café/SKILL.md with é as CP437 byte 0x82, UTF-8 flag clear (as in upstream).
    let name: &[u8] = &[
        0x63, 0x61, 0x66, 0x82, 0x2f, 0x53, 0x4b, 0x49, 0x4c, 0x4c, 0x2e, 0x6d, 0x64,
    ];
    let archive = create_zip(&[stored(name, b"# skill")]);
    let files = read_zip_archive(&archive, &limits(10)).unwrap();
    assert_eq!(paths(&files), ["café/SKILL.md"]);
    assert_eq!(files[0].contents, b"# skill");
}

#[test]
fn reads_zip64_central_directory_metadata() {
    let archive = convert_to_zip64(&create_zip(&[stored(b"SKILL.md", b"# zip64 skill")]));
    let files = read_zip_archive(&archive, &limits(10)).unwrap();
    assert_eq!(paths(&files), ["SKILL.md"]);
    assert_eq!(files[0].contents, b"# zip64 skill");
}

#[test]
fn uses_a_valid_info_zip_unicode_path() {
    let mut entry = stored(b"cafe/SKILL.md", b"# unicode skill");
    entry.unicode_path = Some("café/SKILL.md");
    let archive = create_zip(&[entry]);
    let files = read_zip_archive(&archive, &limits(10)).unwrap();
    assert_eq!(paths(&files), ["café/SKILL.md"]);
    assert_eq!(files[0].contents, b"# unicode skill");
}

#[test]
fn reads_zip64_entry_sizes_and_offsets() {
    let mut entry = stored(b"SKILL.md", b"# zip64 entry");
    entry.zip64_entry = true;
    let archive = create_zip(&[entry]);
    let files = read_zip_archive(&archive, &limits(10)).unwrap();
    assert_eq!(paths(&files), ["SKILL.md"]);
    assert_eq!(files[0].contents, b"# zip64 entry");
}

#[test]
fn rejects_mismatched_local_and_central_directory_headers() {
    let mut archive = create_zip(&[stored(b"SKILL.md", b"# skill")]);
    archive[30] = b'X';
    let err = expect_err(&archive, &limits(10));
    assert_eq!(err.code, "SKILLS_ARCHIVE_INVALID");
    assert!(
        err.message
            .contains("Zip local header does not match central directory"),
        "{err:?}"
    );
}

#[test]
fn rejects_inconsistent_central_directory_metadata() {
    let mut archive = create_zip(&[stored(b"SKILL.md", b"# skill")]);
    let end_offset = archive.len() - 22;
    let size = u32::from_le_bytes(
        archive[end_offset + 12..end_offset + 16]
            .try_into()
            .unwrap(),
    );
    archive[end_offset + 12..end_offset + 16].copy_from_slice(&(size + 1).to_le_bytes());
    let err = expect_err(&archive, &limits(10));
    assert_eq!(err.code, "SKILLS_ARCHIVE_INVALID");
    assert!(err.message.contains("Invalid zip"), "{err:?}");
}

/// Set the "version made by" host of the nth central directory entry.
fn set_host_system(archive: &mut [u8], entry: usize, host: u8) {
    let offset = archive
        .windows(4)
        .enumerate()
        .filter(|(_, w)| *w == 0x0201_4b50u32.to_le_bytes())
        .nth(entry)
        .unwrap()
        .0;
    archive[offset + 5] = host;
}

#[test]
fn reads_unflagged_zip_names_as_utf8_only_when_a_unix_tool_wrote_valid_utf8() {
    let mut archive = create_zip(&[
        stored("demo/références/日本語.md".as_bytes(), b"x"),
        stored(b"demo/latin-\x81.md", b"x"),
        stored("demo/é.md".as_bytes(), b"x"),
    ]);
    set_host_system(&mut archive, 2, 0);
    let files = read_zip_archive(&archive, &limits(10)).unwrap();
    let paths: Vec<&str> = files.iter().map(|f| f.path.as_str()).collect();
    assert_eq!(
        paths,
        ["demo/références/日本語.md", "demo/latin-ü.md", "demo/├⌐.md"]
    );
}

#[test]
fn rejects_dot_prefixed_drives_and_colliding_deep_or_long_paths() {
    let deep = format!("{}file.md", "a/".repeat(200));
    let long = format!("demo/{}.md", "x".repeat(4200));
    let cases: [(&[&str], &str); 10] = [
        (&["./C:/evil.txt"], "C:/evil.txt"),
        (&[".\\C:\\evil.txt"], "evil.txt"),
        (&["././D:evil.txt"], "D:evil.txt"),
        (&["./C:/"], "C:/"),
        (
            &["demo/guide.md", "demo/guide.md"],
            "demo/guide.md (duplicate archive entry)",
        ),
        (
            &["demo/Guide.md", "demo/guide.md"],
            "demo/guide.md (collides with demo/Guide.md)",
        ),
        (
            &["demo/guide", "demo/Guide/notes.md"],
            "demo/Guide/notes.md (collides with demo/guide)",
        ),
        (
            &["demo/Guide/notes.md", "demo/guide"],
            "demo/guide (collides with demo/Guide/notes.md)",
        ),
        (&[&deep], "(path too deep)"),
        (&[&long], "(path too long)"),
    ];
    for (paths, expected) in cases {
        let entries: Vec<Entry<'_>> = paths.iter().map(|p| stored(p.as_bytes(), b"x")).collect();
        let error = read_zip_archive(&create_zip(&entries), &limits(10)).unwrap_err();
        assert_eq!(error.code, "SKILLS_ARCHIVE_UNSAFE_PATH", "{paths:?}");
        assert!(error.message.contains(expected), "{}", error.message);
    }
}
