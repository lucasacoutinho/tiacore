use std::{
    borrow::Cow,
    collections::HashMap,
    io::{Cursor, Read, Write},
};

use tiacore_core::{
    canonical::cmp_utf16,
    path::{is_safe_relative_path, is_safe_runner},
    retention::is_archive_key,
};
use tiacore_scalar::archive_entry_allowed;
use tiacore_wire::{
    artifacts::{parse_artifact_attestation, TiaArtifactAttestationV1},
    canonical::sha256_hex,
    runtime_graph::TiaRuntimeGraph,
    TiaError,
};
use zip::{write::SimpleFileOptions, CompressionMethod, DateTime, ZipArchive, ZipWriter};

use crate::{portable_graph::parse_artifact_graph_bytes, support::io_error};

pub use tiacore_wire::artifacts::{MAX_ARTIFACT_ARCHIVE_BYTES, MAX_ARTIFACT_GRAPH_BYTES};

pub const MAX_ARCHIVE_ENTRIES: u64 = 10_000;
pub const MAX_ARCHIVE_EXPANDED_BYTES: u64 = 64 * 1024 * 1024;
pub const MAX_NESTED_ARCHIVES: usize = 8;
pub const RATIO_FLOOR_BYTES: u64 = 1024 * 1024;
pub const MAX_COMPRESSION_RATIO: u64 = 500;

const ATTESTATION_PATHS: [&str; 2] = ["attestation.json", ".tia/attestation.json"];

#[derive(Debug)]
pub struct TiaArtifactArchive {
    pub attestation: Option<TiaArtifactAttestationV1>,
    pub graph: TiaRuntimeGraph,
    pub graph_sha256: String,
}

struct Archive<'a> {
    zip: ZipArchive<Cursor<Cow<'a, [u8]>>>,
    input: &'a [u8],
    listed: u64,
    aliases: HashMap<&'a [u8], u64>,
}

impl<'a> Archive<'a> {
    fn open(bytes: &'a [u8]) -> Option<Self> {
        if bytes.len() as u64 > MAX_ARTIFACT_ARCHIVE_BYTES {
            return None;
        }
        let (listed, directory_start) = directory_bounds(bytes)?;
        if listed > MAX_ARCHIVE_ENTRIES {
            return None;
        }
        let zip = ZipArchive::new(Cursor::new(Cow::Borrowed(bytes)))
            .or_else(|error| {
                let Some(directory) = mark_unsupported_methods(bytes, directory_start, listed)
                else {
                    return Err(error);
                };
                ZipArchive::new(Cursor::new(Cow::Owned(directory)))
            })
            .ok()?;
        if zip.central_directory_start() != directory_start
            || !zip.file_names().all(is_safe_relative_path)
        {
            return None;
        }
        let aliases = if zip.len() as u64 == listed {
            HashMap::new()
        } else {
            directory_aliases(bytes, directory_start, listed, zip.len())?
        };
        Some(Self {
            zip,
            input: bytes,
            listed,
            aliases,
        })
    }

    fn extract(
        &mut self,
        wanted: impl Fn(&str) -> bool,
        nested: bool,
        used: &mut u64,
    ) -> Option<HashMap<String, Vec<u8>>> {
        let entry_limit = if nested {
            MAX_ARTIFACT_ARCHIVE_BYTES
        } else {
            MAX_ARTIFACT_GRAPH_BYTES
        };
        let selected: Vec<_> = self
            .zip
            .file_names()
            .enumerate()
            .filter_map(|(index, name)| wanted(name).then_some(index))
            .collect();
        let mut nested_count = 0;
        let mut entries = HashMap::new();
        for index in selected {
            let raw = self.zip.by_index_raw(index).ok()?;
            let compressed = raw.compressed_size();
            let declared = raw.size();
            let charged = compressed.max(declared);
            if charged > entry_limit {
                continue;
            }
            let copies = self.aliases.get(raw.name_raw()).copied().unwrap_or(1);
            let charged_total = charged.checked_mul(copies)?;
            if nested {
                nested_count += copies;
            }
            if nested_count > MAX_NESTED_ARCHIVES as u64
                || charged_total > MAX_ARCHIVE_EXPANDED_BYTES - *used
                || !archive_entry_allowed(
                    self.listed,
                    MAX_ARCHIVE_ENTRIES,
                    compressed,
                    declared,
                    entry_limit,
                    *used,
                    MAX_ARCHIVE_EXPANDED_BYTES,
                    RATIO_FLOOR_BYTES,
                    MAX_COMPRESSION_RATIO,
                )
            {
                return None;
            }
            let name = raw.name().to_owned();
            let header = usize::try_from(raw.header_start()).ok()?;
            drop(raw);
            let remaining = (MAX_ARCHIVE_EXPANDED_BYTES - *used) / copies;
            *used += charged_total;
            let mut entry = self.zip.by_index(index).ok()?;
            let deflated_size =
                (entry.compression() == CompressionMethod::Deflated).then_some(declared);
            let limit = inflated_limit(entry_limit, remaining, compressed, deflated_size);
            let bytes = if deflated_size == Some(limit)
                && read_u16(self.input, header + 6).is_some_and(|flags| flags & 8 == 0)
                && read_u32(self.input, header + 22)
                    .is_some_and(|local| local != u32::MAX && u64::from(local) > declared)
            {
                // A shorter central-directory size bounds the exposed prefix.
                inflate(entry.take(declared), limit)?
            } else {
                inflate(&mut entry, limit)?
            };
            *used += (bytes.len() as u64).saturating_sub(charged) * copies;
            entries.insert(name, bytes);
        }
        Some(entries)
    }
}

// Method 99 is reserved for AES and requires metadata in the extra fields.
// Mark a method-99 record without that metadata as unsupported so ZIP readers
// can still open the directory and read the graph from another entry.
fn mark_unsupported_methods(bytes: &[u8], start: u64, entries: u64) -> Option<Vec<u8>> {
    let mut cursor = usize::try_from(start).ok()?;
    let mut result: Option<Vec<u8>> = None;
    for _ in 0..entries {
        let record = directory_record(bytes, cursor)?;
        if read_u16(bytes, cursor + 10)? == 99 && !contains_aes_metadata(record.extra)? {
            result.get_or_insert_with(|| bytes.to_vec())[cursor + 10..cursor + 12]
                .copy_from_slice(&u16::MAX.to_le_bytes());
        }
        cursor += record.bytes.len();
    }
    result
}

struct DirectoryRecord<'a> {
    bytes: &'a [u8],
    name: &'a [u8],
    extra: &'a [u8],
}

fn directory_record(bytes: &[u8], cursor: usize) -> Option<DirectoryRecord<'_>> {
    if !bytes.get(cursor..)?.starts_with(b"PK\x01\x02") {
        return None;
    }
    let name_end = cursor + 46 + usize::from(read_u16(bytes, cursor + 28)?);
    let extra_end = name_end + usize::from(read_u16(bytes, cursor + 30)?);
    let record_end = extra_end + usize::from(read_u16(bytes, cursor + 32)?);
    Some(DirectoryRecord {
        bytes: bytes.get(cursor..record_end)?,
        name: bytes.get(cursor + 46..name_end)?,
        extra: bytes.get(name_end..extra_end)?,
    })
}

fn directory_aliases(
    bytes: &[u8],
    start: u64,
    entries: u64,
    unique: usize,
) -> Option<HashMap<&[u8], u64>> {
    let mut cursor = usize::try_from(start).ok()?;
    let mut records = HashMap::new();
    for _ in 0..entries {
        let record = directory_record(bytes, cursor)?;
        let (first, count) = records.entry(record.name).or_insert((record.bytes, 0));
        if *first != record.bytes {
            return None;
        }
        *count += 1;
        cursor += record.bytes.len();
    }
    // ZipArchive indexes decoded names. Reject collisions between different
    // raw names, and count every identical directory alias against the budget.
    (records.len() == unique).then(|| {
        records
            .into_iter()
            .filter_map(|(name, (_, count))| (count > 1).then_some((name, count)))
            .collect()
    })
}

fn contains_aes_metadata(mut extra: &[u8]) -> Option<bool> {
    while !extra.is_empty() {
        let id = read_u16(extra, 0)?;
        let length = usize::from(read_u16(extra, 2)?);
        extra = extra.get(4 + length..)?;
        if id == 0x9901 {
            return Some(true);
        }
    }
    Some(false)
}

fn inflated_limit(entry: u64, remaining: u64, compressed: u64, deflated_size: Option<u64>) -> u64 {
    let ratio_ceiling = compressed
        .saturating_mul(MAX_COMPRESSION_RATIO)
        .max(RATIO_FLOOR_BYTES);
    // A deflated entry can stop at its declared length even when the
    // resource limits leave room. Stored entries are bounded by compressed size.
    entry
        .min(remaining)
        .min(ratio_ceiling)
        .min(deflated_size.unwrap_or(u64::MAX))
}

fn inflate(mut entry: impl Read, limit: u64) -> Option<Vec<u8>> {
    let mut chunk = [0; 8192];
    let mut result = Vec::new();
    loop {
        let remaining = limit - result.len() as u64;
        let request = (remaining + 1).min(chunk.len() as u64) as usize;
        let read = entry.read(&mut chunk[..request]).ok()?;
        if read == 0 {
            return Some(result);
        }
        if read as u64 > remaining {
            return None;
        }
        result.extend_from_slice(&chunk[..read]);
    }
}

// Read the terminal directory count before ZipArchive allocates its index.
// Both footer variants report the byte length of the central directory.
fn directory_bounds(bytes: &[u8]) -> Option<(u64, u64)> {
    const END_SIZE: usize = 22;
    let end = bytes.len().checked_sub(END_SIZE)?;
    let start = end.saturating_sub(usize::from(u16::MAX));
    let offset = (start..=end).rev().find(|&at| {
        bytes[at..].starts_with(b"PK\x05\x06")
            && read_u16(bytes, at + 20)
                .is_some_and(|size| at + END_SIZE + usize::from(size) == bytes.len())
    })?;
    if let Some(locator) = offset.checked_sub(20)
        && bytes[locator..].starts_with(b"PK\x06\x07")
    {
        let zip64 = usize::try_from(read_u64(bytes, locator + 8)?).ok()?;
        if !bytes.get(zip64..)?.starts_with(b"PK\x06\x06")
            || zip64
                .checked_add(12)?
                .checked_add(usize::try_from(read_u64(bytes, zip64 + 4)?).ok()?)?
                != locator
            || zip64 + 56 > locator
        {
            return None;
        }
        let count = read_u64(bytes, zip64 + 32)?;
        let size = read_u64(bytes, zip64 + 40)?;
        return Some((count, (zip64 as u64).checked_sub(size)?));
    }
    let count = u64::from(read_u16(bytes, offset + 10)?);
    let size = u64::from(u32::from_le_bytes(
        bytes[offset + 12..offset + 16].try_into().ok()?,
    ));
    Some((count, (offset as u64).checked_sub(size)?))
}

fn read_u16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

fn read_u32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn read_u64(bytes: &[u8], at: usize) -> Option<u64> {
    Some(u64::from_le_bytes(bytes.get(at..at + 8)?.try_into().ok()?))
}

fn parse_attestation(bytes: &[u8]) -> Option<TiaArtifactAttestationV1> {
    parse_artifact_attestation(&serde_json::from_slice(bytes).ok()?)
}

fn graph_entry(
    archive: &mut Archive<'_>,
    runner: Option<&str>,
    used: &mut u64,
) -> Option<Option<TiaArtifactArchive>> {
    let prefix = runner.map_or_else(String::new, |runner| format!("{runner}/"));
    let graphs = [
        format!("{prefix}graph.json"),
        format!(".tia/{prefix}graph.json"),
    ];
    let mut attestations = vec![
        format!("{prefix}attestation.json"),
        format!(".tia/{prefix}attestation.json"),
    ];
    if runner.is_some() {
        attestations.push("attestation.json".into());
    }
    let entries = archive.extract(
        |name| graphs.iter().chain(&attestations).any(|path| path == name),
        false,
        used,
    )?;
    for name in graphs {
        if let Some(bytes) = entries.get(&name)
            && let Some(graph) = parse_artifact_graph_bytes(bytes)
        {
            let attestation = attestations
                .iter()
                .filter_map(|path| entries.get(path))
                .find_map(|bytes| parse_attestation(bytes));
            return Some(Some(TiaArtifactArchive {
                attestation,
                graph,
                graph_sha256: sha256_hex(bytes),
            }));
        }
    }
    Some(None)
}

pub fn read_artifact_archive(bytes: &[u8], runner: Option<&str>) -> Option<TiaArtifactArchive> {
    if runner.is_some_and(|runner| !is_safe_runner(runner)) {
        return None;
    }
    let mut used = 0;
    let mut outer = Archive::open(bytes)?;
    if let Some(graph) = graph_entry(&mut outer, runner, &mut used)? {
        return Some(graph);
    }
    let mut inner: Vec<_> = outer
        .extract(
            |name| name.rsplit('/').next().is_some_and(is_archive_key),
            true,
            &mut used,
        )?
        .into_iter()
        .collect();
    inner.sort_by(|(left, _), (right, _)| cmp_utf16(left, right));
    inner
        .into_iter()
        .find_map(|(_, bytes)| graph_entry(&mut Archive::open(&bytes)?, runner, &mut used)?)
}

pub fn read_archive_attestation(bytes: &[u8]) -> Option<TiaArtifactAttestationV1> {
    let mut used = 0;
    let entries = Archive::open(bytes)?.extract(
        |name| ATTESTATION_PATHS.contains(&name),
        false,
        &mut used,
    )?;
    ATTESTATION_PATHS
        .iter()
        .filter_map(|path| entries.get(*path))
        .find_map(|bytes| parse_attestation(bytes))
}

/// Writes the entries in caller order with a fixed DOS timestamp and DEFLATE level.
pub fn write_artifact_archive<N: AsRef<str>, B: AsRef<[u8]>>(
    entries: &[(N, B)],
) -> Result<Vec<u8>, TiaError> {
    let failed = |_| io_error("TIA could not write the artifact archive");
    let options = SimpleFileOptions::default()
        .compression_method(CompressionMethod::Deflated)
        .compression_level(Some(9))
        .last_modified_time(DateTime::default());
    let mut zip = ZipWriter::new(Cursor::new(Vec::new()));
    for (name, data) in entries {
        zip.start_file(name.as_ref(), options).map_err(failed)?;
        zip.write_all(data.as_ref())
            .map_err(|_| io_error("TIA could not write the artifact archive"))?;
    }
    Ok(zip.finish().map_err(failed)?.into_inner())
}

#[cfg(test)]
mod tests {
    use std::io;

    use super::*;

    #[test]
    fn identical_directory_aliases_each_charge_the_entry_budget() {
        let body = b"stored body";
        let mut writer = ZipWriter::new(Cursor::new(Vec::new()));
        writer
            .start_file(
                "graph.json",
                SimpleFileOptions::default().compression_method(CompressionMethod::Stored),
            )
            .unwrap();
        writer.write_all(body).unwrap();
        let mut bytes = writer.finish().unwrap().into_inner();
        let (_, start) = directory_bounds(&bytes).unwrap();
        let record = directory_record(&bytes, start as usize)
            .unwrap()
            .bytes
            .to_vec();
        let end = bytes.len() - 22;
        bytes.splice(end..end, record.iter().copied());
        let end = end + record.len();
        bytes[end + 8..end + 10].copy_from_slice(&2_u16.to_le_bytes());
        bytes[end + 10..end + 12].copy_from_slice(&2_u16.to_le_bytes());
        bytes[end + 12..end + 16].copy_from_slice(&(2 * record.len() as u32).to_le_bytes());

        let mut archive = Archive::open(&bytes).unwrap();
        let mut budget_used = MAX_ARCHIVE_EXPANDED_BYTES - 2 * body.len() as u64;
        let entries = archive.extract(|_| true, false, &mut budget_used).unwrap();
        assert_eq!(entries["graph.json"], body);
        assert_eq!(budget_used, MAX_ARCHIVE_EXPANDED_BYTES);
        assert!(archive
            .extract(
                |_| true,
                false,
                &mut (MAX_ARCHIVE_EXPANDED_BYTES - body.len() as u64)
            )
            .is_none());
    }

    #[test]
    fn a_shorter_deflate_directory_size_exposes_only_the_declared_prefix() {
        let body = b"graph prefix and additional bytes";
        let mut bytes = write_artifact_archive(&[("graph.json", body)]).unwrap();
        let (_, start) = directory_bounds(&bytes).unwrap();
        let size = start as usize + 24;
        bytes[size..size + 4].copy_from_slice(&12_u32.to_le_bytes());
        let mut archive = Archive::open(&bytes).unwrap();
        let mut budget_used = 0;
        let entries = archive.extract(|_| true, false, &mut budget_used).unwrap();
        assert_eq!(entries["graph.json"], b"graph prefix");
    }

    #[test]
    fn an_unrelated_unsupported_method_does_not_hide_the_graph_entry() {
        let mut bytes = write_artifact_archive(&[
            ("graph.json", b"graph".as_slice()),
            ("unrelated.bin", b"other".as_slice()),
        ])
        .unwrap();
        let (_, start) = directory_bounds(&bytes).unwrap();
        let first = start as usize;
        let second = first
            + 46
            + usize::from(read_u16(&bytes, first + 28).unwrap())
            + usize::from(read_u16(&bytes, first + 30).unwrap())
            + usize::from(read_u16(&bytes, first + 32).unwrap());
        bytes[second + 10..second + 12].copy_from_slice(&99_u16.to_le_bytes());
        let mut archive = Archive::open(&bytes).unwrap();
        let selected = archive
            .extract(|name| name == "graph.json", false, &mut 0)
            .unwrap();
        assert_eq!(selected["graph.json"], b"graph");
        assert!(archive
            .extract(|name| name == "unrelated.bin", false, &mut 0)
            .is_none());
    }

    struct Counted<R> {
        input: R,
        bytes_read: usize,
    }

    impl<R: Read> Read for Counted<R> {
        fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
            let size = self.input.read(buffer)?;
            self.bytes_read += size;
            Ok(size)
        }
    }

    #[test]
    fn inflater_stops_at_the_first_byte_over_its_ceiling() {
        let body: Vec<_> = (0..32_768).map(|index| (index % 251) as u8).collect();
        let bytes = write_artifact_archive(&[("graph.json", body.as_slice())]).unwrap();
        let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
        let entry = zip.by_index(0).unwrap();
        assert_eq!(entry.compression(), CompressionMethod::Deflated);
        let declared = 37;
        let compressed = entry.compressed_size();
        assert!(archive_entry_allowed(
            1,
            MAX_ARCHIVE_ENTRIES,
            compressed,
            declared,
            MAX_ARTIFACT_GRAPH_BYTES,
            0,
            MAX_ARCHIVE_EXPANDED_BYTES,
            RATIO_FLOOR_BYTES,
            MAX_COMPRESSION_RATIO,
        ));
        let limit = inflated_limit(
            MAX_ARTIFACT_GRAPH_BYTES,
            MAX_ARCHIVE_EXPANDED_BYTES,
            compressed,
            Some(declared),
        );
        let mut counted = Counted {
            input: entry,
            bytes_read: 0,
        };
        assert!(inflate(&mut counted, limit).is_none());
        assert_eq!(counted.bytes_read as u64, declared + 1);
    }

    #[test]
    fn actual_byte_limit_applies_entry_remaining_and_ratio_ceilings() {
        for (entry, remaining, compressed, limit) in [
            (300, 800, 1, 300),
            (800, 300, 1, 300),
            (u64::MAX, u64::MAX, 1, RATIO_FLOOR_BYTES),
            (u64::MAX, u64::MAX, 3_000, 1_500_000),
        ] {
            assert_eq!(inflated_limit(entry, remaining, compressed, None), limit);
            let mut reader = Counted {
                input: io::repeat(0),
                bytes_read: 0,
            };
            assert!(inflate(&mut reader, limit).is_none());
            assert_eq!(reader.bytes_read as u64, limit + 1);
        }
    }
}
