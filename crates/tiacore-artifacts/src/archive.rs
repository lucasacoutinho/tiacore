use std::{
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
    zip: ZipArchive<Cursor<&'a [u8]>>,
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
        let zip = ZipArchive::new(Cursor::new(bytes)).ok()?;
        // ZipArchive indexes names, so duplicate directory records can be
        // hidden from len(). Reject that ambiguity before opening any entry.
        if zip.len() as u64 != listed
            || zip.central_directory_start() != directory_start
            || !zip.file_names().all(is_safe_relative_path)
        {
            return None;
        }
        Some(Self { zip })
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
        let listed = self.zip.len() as u64;
        let mut entries = HashMap::new();
        for index in selected {
            let raw = self.zip.by_index_raw(index).ok()?;
            let compressed = raw.compressed_size();
            let declared = raw.size();
            let charged = compressed.max(declared);
            if charged > entry_limit {
                continue;
            }
            if (nested && entries.len() >= MAX_NESTED_ARCHIVES)
                || !archive_entry_allowed(
                    listed,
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
            drop(raw);
            // Charge the declared cost even if the decoder later rejects the stream.
            let remaining = MAX_ARCHIVE_EXPANDED_BYTES - *used;
            *used += charged;
            let mut entry = self.zip.by_index(index).ok()?;
            let deflated_size =
                (entry.compression() == CompressionMethod::Deflated).then_some(declared);
            let limit = inflated_limit(entry_limit, remaining, compressed, deflated_size);
            let bytes = inflate(&mut entry, limit)?;
            *used += (bytes.len() as u64).saturating_sub(charged);
            entries.insert(name, bytes);
        }
        Some(entries)
    }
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
