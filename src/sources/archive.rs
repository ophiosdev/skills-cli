//! Port of `src/sources/archive`: manual ZIP reader enforcing the upstream
//! diagnostics exactly (entry count/size limits, unsafe paths, encrypted
//! and link entries, ZIP64 handling, local/central consistency, CRC32).
use crate::diagnostics::{Diagnostic, Result};
use crate::skills::sanitize::sanitize_metadata;
use std::collections::hash_map::Entry;
use std::collections::{HashMap, HashSet};
use std::io::Read;

const ZIP_LOCAL_FILE_HEADER: u32 = 0x0403_4b50;
const ZIP_CENTRAL_DIRECTORY_HEADER: u32 = 0x0201_4b50;
const ZIP_END_OF_CENTRAL_DIRECTORY: u32 = 0x0605_4b50;
const ZIP64_END_OF_CENTRAL_DIRECTORY: u32 = 0x0606_4b50;
const ZIP64_END_OF_CENTRAL_DIRECTORY_LOCATOR: u32 = 0x0706_4b50;
const ZIP_END_MIN_SIZE: usize = 22;
const ZIP_MAX_COMMENT_SIZE: usize = 0xffff;
const ZIP_HOST_UNIX: u8 = 3;
const MAX_SAFE_INTEGER: u64 = 9_007_199_254_740_991;

const CP437_HIGH_BYTES: [char; 128] = [
    '\u{c7}', '\u{fc}', '\u{e9}', '\u{e2}', '\u{e4}', '\u{e0}', '\u{e5}', '\u{e7}', '\u{ea}',
    '\u{eb}', '\u{e8}', '\u{ef}', '\u{ee}', '\u{ec}', '\u{c4}', '\u{c5}', '\u{c9}', '\u{e6}',
    '\u{c6}', '\u{f4}', '\u{f6}', '\u{f2}', '\u{fb}', '\u{f9}', '\u{ff}', '\u{d6}', '\u{dc}',
    '\u{a2}', '\u{a3}', '\u{a5}', '\u{20a7}', '\u{192}', '\u{e1}', '\u{ed}', '\u{f3}', '\u{fa}',
    '\u{f1}', '\u{d1}', '\u{aa}', '\u{ba}', '\u{bf}', '\u{2310}', '\u{ac}', '\u{bd}', '\u{bc}',
    '\u{a1}', '\u{ab}', '\u{bb}', '\u{2591}', '\u{2592}', '\u{2593}', '\u{2502}', '\u{2524}',
    '\u{2561}', '\u{2562}', '\u{2556}', '\u{2555}', '\u{2563}', '\u{2551}', '\u{2557}', '\u{255d}',
    '\u{255c}', '\u{255b}', '\u{2510}', '\u{2514}', '\u{2534}', '\u{252c}', '\u{251c}', '\u{2500}',
    '\u{253c}', '\u{255e}', '\u{255f}', '\u{255a}', '\u{2554}', '\u{2569}', '\u{2566}', '\u{2560}',
    '\u{2550}', '\u{256c}', '\u{2567}', '\u{2568}', '\u{2564}', '\u{2565}', '\u{2559}', '\u{2558}',
    '\u{2552}', '\u{2553}', '\u{256b}', '\u{256a}', '\u{2518}', '\u{250c}', '\u{2588}', '\u{2584}',
    '\u{258c}', '\u{2590}', '\u{2580}', '\u{3b1}', '\u{df}', '\u{393}', '\u{3c0}', '\u{3a3}',
    '\u{3c3}', '\u{b5}', '\u{3c4}', '\u{3a6}', '\u{398}', '\u{3a9}', '\u{3b4}', '\u{221e}',
    '\u{3c6}', '\u{3b5}', '\u{2229}', '\u{2261}', '\u{b1}', '\u{2265}', '\u{2264}', '\u{2320}',
    '\u{2321}', '\u{f7}', '\u{2248}', '\u{b0}', '\u{2219}', '\u{b7}', '\u{221a}', '\u{207f}',
    '\u{b2}', '\u{25a0}', '\u{a0}',
];

#[derive(Debug, Clone, PartialEq, Default)]
pub struct ArchiveLimits {
    pub max_extracted_bytes: u64,
    pub max_entries: usize,
}
#[derive(Debug, Clone, PartialEq, Default)]
pub struct ZipEntry {
    pub path: String,
    pub contents: Vec<u8>,
}

fn invalid_archive(reason: &str) -> Diagnostic {
    Diagnostic::new("SKILLS_ARCHIVE_INVALID", reason.to_string())
}
fn multi_disk() -> Diagnostic {
    Diagnostic::new(
        "SKILLS_ARCHIVE_MULTI_DISK_ZIP",
        "Multi-disk zip archives are not supported",
    )
}

pub(crate) fn crc32(bytes: &[u8]) -> u32 {
    const TABLE: [u32; 256] = build_table();
    let mut crc = !0u32;
    for &b in bytes {
        crc = TABLE[((crc ^ u32::from(b)) & 0xff) as usize] ^ (crc >> 8);
    }
    !crc
}
const fn build_table() -> [u32; 256] {
    let mut table = [0u32; 256];
    let mut i = 0;
    while i < 256 {
        let mut c = i as u32;
        let mut k = 0;
        while k < 8 {
            c = if c & 1 != 0 {
                0xedb8_8320 ^ (c >> 1)
            } else {
                c >> 1
            };
            k += 1;
        }
        table[i] = c;
        i += 1;
    }
    table
}

fn ensure_range(buffer: &[u8], offset: usize, length: usize, label: &str) -> Result<()> {
    let ok = offset
        .checked_add(length)
        .map(|end| end <= buffer.len())
        .unwrap_or(false);
    if !ok {
        return Err(invalid_archive(&format!(
            "Invalid zip archive: {label} is out of bounds"
        )));
    }
    Ok(())
}

fn u16le(buffer: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([buffer[offset], buffer[offset + 1]])
}
fn u32le(buffer: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        buffer[offset],
        buffer[offset + 1],
        buffer[offset + 2],
        buffer[offset + 3],
    ])
}
fn u64le(buffer: &[u8], offset: usize) -> u64 {
    let mut bytes = [0u8; 8];
    bytes.copy_from_slice(&buffer[offset..offset + 8]);
    u64::from_le_bytes(bytes)
}

fn read_u64_as_number(buffer: &[u8], offset: usize, label: &str) -> Result<u64> {
    ensure_range(buffer, offset, 8, label)?;
    let value = u64le(buffer, offset);
    if value > MAX_SAFE_INTEGER {
        return Err(invalid_archive(&format!(
            "Invalid zip archive: {label} exceeds the safe integer range"
        )));
    }
    Ok(value)
}

fn find_end_of_central_directory(buffer: &[u8]) -> Option<usize> {
    if buffer.len() < ZIP_END_MIN_SIZE {
        return None;
    }
    let min_offset = buffer
        .len()
        .saturating_sub(ZIP_MAX_COMMENT_SIZE + ZIP_END_MIN_SIZE);
    let mut offset = buffer.len() - ZIP_END_MIN_SIZE;
    loop {
        if u32le(buffer, offset) == ZIP_END_OF_CENTRAL_DIRECTORY {
            let comment_length = usize::from(u16le(buffer, offset + 20));
            if offset
                .saturating_add(ZIP_END_MIN_SIZE)
                .saturating_add(comment_length)
                == buffer.len()
            {
                return Some(offset);
            }
        }
        if offset == min_offset {
            return None;
        }
        offset -= 1;
    }
}

struct CentralDirectory {
    entries: u64,
    offset: u64,
    size: u64,
    trailer_offset: u64,
}

fn read_central_directory(buffer: &[u8], end_offset: usize) -> Result<CentralDirectory> {
    let disk_number = u16le(buffer, end_offset + 4);
    let central_directory_disk = u16le(buffer, end_offset + 6);
    let entries_on_disk = u16le(buffer, end_offset + 8);
    let total_entries = u16le(buffer, end_offset + 10);
    let size = u64::from(u32le(buffer, end_offset + 12));
    let offset = u64::from(u32le(buffer, end_offset + 16));
    let uses_zip64 = entries_on_disk == 0xffff
        || total_entries == 0xffff
        || size == u64::from(u32::MAX)
        || offset == u64::from(u32::MAX);

    if disk_number != 0
        || central_directory_disk != 0
        || (!uses_zip64 && entries_on_disk != total_entries)
    {
        return Err(multi_disk());
    }
    if !uses_zip64 {
        return Ok(CentralDirectory {
            entries: u64::from(total_entries),
            offset,
            size,
            trailer_offset: end_offset as u64,
        });
    }

    let locator_offset = end_offset
        .checked_sub(20)
        .ok_or_else(|| invalid_archive("Invalid zip archive: zip64 locator is out of bounds"))?;
    ensure_range(buffer, locator_offset, 20, "zip64 locator")?;
    if u32le(buffer, locator_offset) != ZIP64_END_OF_CENTRAL_DIRECTORY_LOCATOR {
        return Err(invalid_archive("Invalid zip64 locator"));
    }
    if u32le(buffer, locator_offset + 4) != 0 || u32le(buffer, locator_offset + 16) != 1 {
        return Err(multi_disk());
    }

    let zip64_end_offset = read_u64_as_number(buffer, locator_offset + 8, "zip64 end offset")?;
    let invalid_zip64_end = "Invalid zip64 end of central directory";
    // Sentinel on conversion failure: ensure_range reports it out of bounds.
    let zip64_end = usize::try_from(zip64_end_offset).unwrap_or(usize::MAX);
    ensure_range(buffer, zip64_end, 56, "zip64 end of central directory")?;
    if u32le(buffer, zip64_end) != ZIP64_END_OF_CENTRAL_DIRECTORY {
        return Err(invalid_archive(invalid_zip64_end));
    }
    let record_size = read_u64_as_number(buffer, zip64_end + 4, "zip64 end size")?;
    if record_size < 44 {
        return Err(invalid_archive(invalid_zip64_end));
    }
    let record_total = usize::try_from(record_size.saturating_add(12)).unwrap_or(usize::MAX);
    ensure_range(
        buffer,
        zip64_end,
        record_total,
        "zip64 end of central directory",
    )?;
    let expected_end = zip64_end_offset
        .checked_add(record_size)
        .and_then(|end| end.checked_add(12));
    if expected_end != Some(locator_offset as u64) {
        return Err(invalid_archive(invalid_zip64_end));
    }
    if u32le(buffer, zip64_end + 16) != 0 || u32le(buffer, zip64_end + 20) != 0 {
        return Err(multi_disk());
    }
    let zip64_entries_on_disk =
        read_u64_as_number(buffer, zip64_end + 24, "zip64 entries on disk")?;
    let zip64_total_entries = read_u64_as_number(buffer, zip64_end + 32, "zip64 total entries")?;
    if zip64_entries_on_disk != zip64_total_entries {
        return Err(multi_disk());
    }
    Ok(CentralDirectory {
        entries: zip64_total_entries,
        size: read_u64_as_number(buffer, zip64_end + 40, "zip64 central directory size")?,
        offset: read_u64_as_number(buffer, zip64_end + 48, "zip64 central directory offset")?,
        trailer_offset: zip64_end_offset,
    })
}

const MAX_ARCHIVE_PATH_LENGTH: usize = 4096;
const MAX_ARCHIVE_PATH_DEPTH: usize = 128;

pub(crate) fn unsafe_archive_path(path: &str) -> Diagnostic {
    Diagnostic::new(
        "SKILLS_ARCHIVE_UNSAFE_PATH",
        format!("Archive contains unsafe path: {}", sanitize_metadata(path)),
    )
}

/// Whether a path starts with a Windows drive (`C:`).
pub(crate) fn has_drive_prefix(path: &str) -> bool {
    let bytes = path.as_bytes();
    bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':'
}

enum PathNode {
    File(String),
    Dir {
        path: String,
        children: HashMap<String, PathNode>,
    },
}

impl PathNode {
    fn path(&self) -> &str {
        match self {
            PathNode::File(path) | PathNode::Dir { path, .. } => path,
        }
    }
}

/// Rejects duplicate, case-colliding, file/dir-colliding, and excessively
/// deep/long archive paths in linear time.
#[derive(Default)]
pub(crate) struct ArchivePathTracker {
    root: HashMap<String, PathNode>,
}

impl ArchivePathTracker {
    pub(crate) fn add_file(&mut self, normalized_path: &str) -> Result<()> {
        if normalized_path.encode_utf16().count() > MAX_ARCHIVE_PATH_LENGTH {
            let start: String = normalized_path.chars().take(128).collect();
            return Err(unsafe_archive_path(&format!("{start}... (path too long)")));
        }
        let parts: Vec<&str> = normalized_path.split('/').collect();
        if parts.len() > MAX_ARCHIVE_PATH_DEPTH {
            return Err(unsafe_archive_path(&format!(
                "{}/... (path too deep)",
                parts[..8].join("/")
            )));
        }
        let collision = |existing: &PathNode| {
            unsafe_archive_path(&format!(
                "{normalized_path} (collides with {})",
                existing.path()
            ))
        };

        let (name, folders) = parts.split_last().expect("split yields at least one part");
        let mut children = &mut self.root;
        for folder in folders {
            let node = children
                .entry(folder.to_lowercase())
                .or_insert_with(|| PathNode::Dir {
                    path: normalized_path.to_string(),
                    children: HashMap::new(),
                });
            match node {
                PathNode::File(_) => return Err(collision(node)),
                PathNode::Dir { children: next, .. } => children = next,
            }
        }
        match children.entry(name.to_lowercase()) {
            Entry::Occupied(existing) => Err(match existing.get() {
                PathNode::File(path) if path == normalized_path => {
                    unsafe_archive_path(&format!("{normalized_path} (duplicate archive entry)"))
                }
                existing => collision(existing),
            }),
            Entry::Vacant(slot) => {
                slot.insert(PathNode::File(normalized_path.to_string()));
                Ok(())
            }
        }
    }
}

fn normalize_archive_path(raw_path: &str) -> Option<String> {
    if raw_path.is_empty() || raw_path.contains('\0') {
        return None;
    }
    let path = raw_path.replace('\\', "/");
    if path.starts_with('/') || has_drive_prefix(&path) {
        return None;
    }
    let parts: Vec<&str> = path.split('/').collect();
    if parts.contains(&"..") {
        return None;
    }
    let normalized = parts
        .iter()
        .filter(|p| !p.is_empty() && **p != ".")
        .cloned()
        .collect::<Vec<_>>()
        .join("/");
    if (normalized.is_empty() && !path.ends_with('/')) || has_drive_prefix(&normalized) {
        return None;
    }
    if path.ends_with('/') && !normalized.is_empty() {
        Some(format!("{normalized}/"))
    } else {
        Some(normalized)
    }
}

fn find_extra_field(
    buffer: &[u8],
    extra_offset: usize,
    extra_length: usize,
    target_id: u16,
) -> Result<Option<(usize, usize)>> {
    let extra_end = extra_offset + extra_length;
    let mut offset = extra_offset;
    while offset < extra_end {
        if offset + 4 > extra_end {
            return Err(invalid_archive("Invalid zip extra field"));
        }
        let id = u16le(buffer, offset);
        let size = usize::from(u16le(buffer, offset + 2));
        let data_offset = offset + 4;
        ensure_range(buffer, data_offset, size, "zip extra field")?;
        if data_offset + size > extra_end {
            return Err(invalid_archive("Invalid zip extra field"));
        }
        if id == target_id {
            return Ok(Some((data_offset, size)));
        }
        offset = data_offset + size;
    }
    Ok(None)
}

fn decode_file_name(
    bytes: &[u8],
    has_utf8_flag: bool,
    host_system: u8,
    unicode_path_extra: Option<(usize, usize)>,
    buffer: &[u8],
) -> Result<String> {
    if has_utf8_flag {
        return String::from_utf8(bytes.to_vec())
            .map_err(|_| invalid_archive("Invalid zip archive: invalid UTF-8 file name"));
    }
    if let Some((off, len)) = unicode_path_extra {
        let extra = &buffer[off..off + len];
        if extra.len() >= 5 && extra[0] == 1 && u32le(extra, 1) == crc32(bytes) {
            return String::from_utf8(extra[5..].to_vec())
                .map_err(|_| invalid_archive("Invalid zip archive: invalid UTF-8 file name"));
        }
    }
    // `ditto` and `zip` on macOS write UTF-8 names without setting the UTF-8 flag.
    if host_system == ZIP_HOST_UNIX {
        if let Ok(name) = std::str::from_utf8(bytes) {
            return Ok(name.to_string());
        }
    }
    let mut decoded = String::with_capacity(bytes.len());
    for &byte in bytes {
        if byte < 0x80 {
            decoded.push(char::from(byte));
        } else {
            decoded.push(CP437_HIGH_BYTES[usize::from(byte - 0x80)]);
        }
    }
    Ok(decoded)
}

fn read_zip64_entry_values(
    buffer: &[u8],
    extra_offset: usize,
    extra_length: usize,
    compressed_size_in: u32,
    uncompressed_size_in: u32,
    local_header_offset_in: u32,
    disk_start_in: u16,
) -> Result<(u64, u64, u64)> {
    let mut compressed_size = u64::from(compressed_size_in);
    let mut uncompressed_size = u64::from(uncompressed_size_in);
    let mut local_header_offset = u64::from(local_header_offset_in);
    let mut disk_start = u32::from(disk_start_in);

    let needs_zip64 = uncompressed_size_in == u32::MAX
        || compressed_size_in == u32::MAX
        || local_header_offset_in == u32::MAX
        || disk_start_in == 0xffff;

    if !needs_zip64 {
        if disk_start != 0 {
            return Err(multi_disk());
        }
        return Ok((compressed_size, uncompressed_size, local_header_offset));
    }

    let Some((off, len)) = find_extra_field(buffer, extra_offset, extra_length, 0x0001)? else {
        return Err(invalid_archive("Invalid zip64 extra field"));
    };
    let extra = &buffer[off..off + len];
    let mut value_offset = 0usize;
    let mut read_next = |label: &str| -> Result<u64> {
        if value_offset + 8 > extra.len() {
            return Err(invalid_archive(&format!(
                "Invalid zip64 extra field: missing {label}"
            )));
        }
        let value = read_u64_as_number(extra, value_offset, &format!("zip64 {label}"))?;
        value_offset += 8;
        Ok(value)
    };
    if uncompressed_size_in == u32::MAX {
        uncompressed_size = read_next("uncompressed size")?;
    }
    if compressed_size_in == u32::MAX {
        compressed_size = read_next("compressed size")?;
    }
    if local_header_offset_in == u32::MAX {
        local_header_offset = read_next("local header offset")?;
    }
    if disk_start_in == 0xffff {
        if value_offset + 4 > extra.len() {
            return Err(invalid_archive(
                "Invalid zip64 extra field: missing disk start",
            ));
        }
        disk_start = u32le(extra, value_offset);
    }
    if disk_start != 0 {
        return Err(multi_disk());
    }
    Ok((compressed_size, uncompressed_size, local_header_offset))
}

pub fn read_zip_archive(bytes: &[u8], limits: &ArchiveLimits) -> Result<Vec<ZipEntry>> {
    Ok(read_zip_archive_full(bytes, limits)?.0)
}

/// Full upstream `{ files, executables }` shape for internal callers.
pub(crate) fn read_zip_archive_full(
    bytes: &[u8],
    limits: &ArchiveLimits,
) -> Result<(Vec<ZipEntry>, HashSet<String>)> {
    let buffer = bytes;
    let Some(end_offset) = find_end_of_central_directory(buffer) else {
        return Err(invalid_archive("Invalid zip archive"));
    };
    let central_directory = read_central_directory(buffer, end_offset)?;
    if central_directory.entries > limits.max_entries as u64 {
        return Err(Diagnostic::new(
            "SKILLS_ARCHIVE_TOO_MANY_FILES",
            format!(
                "Archive contains too many files ({}). Maximum is {}.",
                central_directory.entries, limits.max_entries
            ),
        ));
    }

    // Sentinels on conversion failure: ensure_range reports them out of bounds.
    let central_offset = usize::try_from(central_directory.offset).unwrap_or(usize::MAX);
    let central_size = usize::try_from(central_directory.size).unwrap_or(usize::MAX);
    ensure_range(buffer, central_offset, central_size, "central directory")?;
    if central_directory
        .offset
        .checked_add(central_directory.size)
        .is_none_or(|end| end > central_directory.trailer_offset)
    {
        return Err(invalid_archive(
            "Invalid zip archive: central directory overlaps archive trailer",
        ));
    }

    let mut files: Vec<ZipEntry> = Vec::new();
    let mut executables: HashSet<String> = HashSet::new();
    let mut path_tracker = ArchivePathTracker::default();
    let mut extracted_bytes: u64 = 0;
    let mut offset = central_offset;

    for _ in 0..central_directory.entries {
        ensure_range(buffer, offset, 46, "central directory entry")?;
        if u32le(buffer, offset) != ZIP_CENTRAL_DIRECTORY_HEADER {
            return Err(invalid_archive("Invalid zip central directory entry"));
        }

        let host_system = buffer[offset + 5];
        let flags = u16le(buffer, offset + 8);
        let method = u16le(buffer, offset + 10);
        let expected_checksum = u32le(buffer, offset + 16);
        let file_name_length = usize::from(u16le(buffer, offset + 28));
        let extra_length = usize::from(u16le(buffer, offset + 30));
        let comment_length = usize::from(u16le(buffer, offset + 32));
        let external_attributes = u32le(buffer, offset + 38);
        let variable_size = file_name_length + extra_length + comment_length;
        ensure_range(
            buffer,
            offset + 46,
            variable_size,
            "central directory entry data",
        )?;

        let name_start = offset + 46;
        let extra_offset = name_start + file_name_length;
        let (compressed_size, uncompressed_size, local_header_offset) = read_zip64_entry_values(
            buffer,
            extra_offset,
            extra_length,
            u32le(buffer, offset + 20),
            u32le(buffer, offset + 24),
            u32le(buffer, offset + 42),
            u16le(buffer, offset + 34),
        )?;

        let central_file_name = &buffer[name_start..extra_offset];
        let unicode_extra = find_extra_field(buffer, extra_offset, extra_length, 0x7075)?;
        let raw_file_name = decode_file_name(
            central_file_name,
            flags & 0x800 != 0,
            host_system,
            unicode_extra,
            buffer,
        )?;
        let Some(file_name) = normalize_archive_path(&raw_file_name) else {
            return Err(unsafe_archive_path(&raw_file_name));
        };
        if flags & 0x1 != 0 {
            return Err(Diagnostic::new(
                "SKILLS_ARCHIVE_ENCRYPTED_ENTRY",
                "Encrypted zip entries are not supported",
            ));
        }

        let file_type = (external_attributes >> 16) & 0o170000;
        if file_type != 0 && file_type != 0o100000 && file_type != 0o040000 {
            return Err(Diagnostic::new(
                "SKILLS_ARCHIVE_LINK_ENTRY",
                "Archive links are not supported",
            ));
        }

        offset += 46 + variable_size;
        extracted_bytes = extracted_bytes.saturating_add(uncompressed_size);
        if extracted_bytes > limits.max_extracted_bytes {
            return Err(Diagnostic::new(
                "SKILLS_ARCHIVE_TOO_LARGE",
                format!(
                    "Archive extracts to more than {} bytes.",
                    limits.max_extracted_bytes
                ),
            ));
        }

        let is_directory = raw_file_name.replace('\\', "/").ends_with('/') || file_type == 0o040000;
        if is_directory {
            continue;
        }
        path_tracker.add_file(&file_name)?;

        let local_header_offset = usize::try_from(local_header_offset).unwrap_or(usize::MAX);
        ensure_range(buffer, local_header_offset, 30, "local file header")?;
        if u32le(buffer, local_header_offset) != ZIP_LOCAL_FILE_HEADER {
            return Err(invalid_archive("Invalid zip local file header"));
        }
        let local_flags = u16le(buffer, local_header_offset + 6);
        let local_method = u16le(buffer, local_header_offset + 8);
        let local_file_name_length = usize::from(u16le(buffer, local_header_offset + 26));
        let local_extra_length = usize::from(u16le(buffer, local_header_offset + 28));
        let local_name_offset = local_header_offset + 30;
        ensure_range(
            buffer,
            local_name_offset,
            local_file_name_length + local_extra_length,
            "local file header data",
        )?;
        let local_file_name =
            &buffer[local_name_offset..local_name_offset + local_file_name_length];
        if local_flags != flags || local_method != method || local_file_name != central_file_name {
            return Err(invalid_archive(
                "Zip local header does not match central directory",
            ));
        }

        let data_offset = local_name_offset + local_file_name_length + local_extra_length;
        let compressed_size_usize = usize::try_from(compressed_size).unwrap_or(usize::MAX);
        ensure_range(buffer, data_offset, compressed_size_usize, "file data")?;
        if (data_offset as u64)
            .checked_add(compressed_size)
            .is_none_or(|end| end > central_directory.offset)
        {
            return Err(invalid_archive(
                "Invalid zip archive: file data overlaps central directory",
            ));
        }

        let compressed = &buffer[data_offset..data_offset + compressed_size_usize];
        let contents: Vec<u8> = if method == 0 {
            compressed.to_vec()
        } else if method == 8 {
            let mut decoder = flate2::read::DeflateDecoder::new(compressed)
                .take(uncompressed_size.saturating_add(1));
            let mut out = Vec::new();
            decoder
                .read_to_end(&mut out)
                .map_err(|e| invalid_archive(&format!("Invalid zip archive: {e}")))?;
            out
        } else {
            return Err(Diagnostic::new(
                "SKILLS_ARCHIVE_UNSUPPORTED_COMPRESSION",
                format!("Unsupported zip compression method: {method}"),
            ));
        };

        if contents.len() as u64 != uncompressed_size {
            return Err(invalid_archive("Zip entry size mismatch"));
        }
        if crc32(&contents) != expected_checksum {
            return Err(invalid_archive("Zip entry checksum mismatch"));
        }

        if (external_attributes >> 16) & 0o111 != 0 {
            executables.insert(file_name.clone());
        }
        files.push(ZipEntry {
            path: file_name,
            contents,
        });
    }

    if Some(offset as u64) != central_directory.offset.checked_add(central_directory.size) {
        return Err(invalid_archive("Invalid zip central directory size"));
    }
    Ok((files, executables))
}
