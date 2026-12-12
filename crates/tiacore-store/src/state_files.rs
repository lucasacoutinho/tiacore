//! Bounded reads and atomic writes for the segmented store.

use std::{
    fs::{self, File, OpenOptions},
    io::{self, Read, Write},
    path::{Path, PathBuf},
    time::{Duration, SystemTime},
};

use tiacore_wire::{
    canonical::sha256_hex, ports::StoredGraph, runtime_graph::TiaRuntimeGraph, TiaError,
};
use uuid::Uuid;

use crate::{
    parallel, path_error,
    segment_read::{self, Bucket},
    segments::{
        is_sha256, manifest_body, parse_manifest, referenced_objects, write_segments,
        RuntimeStateManifest, SegmentReference, StoredSegments, MAX_MANIFEST_BYTES,
        MAX_SEGMENT_BYTES,
    },
};

const OBJECT_RETENTION: Duration = Duration::from_secs(24 * 60 * 60);

pub const NO_GRAPH: StoredGraph = StoredGraph {
    graph: None,
    digest: None,
};

pub fn state_path(cache_dir: impl AsRef<Path>) -> PathBuf {
    cache_dir.as_ref().join("state.json")
}

pub fn objects_path(cache_dir: impl AsRef<Path>) -> PathBuf {
    cache_dir.as_ref().join("objects")
}

fn object_path(objects: &Path, digest: &str) -> PathBuf {
    objects.join(format!("{digest}.json"))
}

pub(crate) fn bounded_file(
    path: &Path,
    maximum: usize,
    exact: Option<usize>,
) -> Option<(File, Vec<u8>)> {
    if !fs::metadata(path).ok()?.is_file() {
        return None;
    }
    read_opened_file(open_readonly(path).ok()?, maximum, exact)
}

fn open_readonly(path: &Path) -> io::Result<File> {
    let mut options = OpenOptions::new();
    options.read(true);
    #[cfg(unix)]
    {
        use std::os::unix::fs::OpenOptionsExt;
        // The path can be swapped for a FIFO between stat and open.
        options.custom_flags(libc::O_NONBLOCK);
    }
    options.open(path)
}

fn read_opened_file(
    mut file: File,
    maximum: usize,
    exact: Option<usize>,
) -> Option<(File, Vec<u8>)> {
    let metadata = file.metadata().ok()?;
    let size = usize::try_from(metadata.len()).ok()?;
    if !metadata.is_file() || size == 0 || size > maximum || exact.is_some_and(|len| len != size) {
        return None;
    }
    let mut bytes = vec![0; size];
    file.read_exact(&mut bytes).ok()?;
    if file.read(&mut [0]).ok()? != 0 {
        return None;
    }
    Some((file, bytes))
}

pub fn read_manifest(cache_dir: impl AsRef<Path>) -> Option<RuntimeStateManifest> {
    let (_, bytes) = bounded_file(&state_path(cache_dir), MAX_MANIFEST_BYTES, None)?;
    parse_manifest(bytes)
}

pub fn read_generation(cache_dir: impl AsRef<Path>) -> Option<String> {
    Some(read_manifest(cache_dir)?.generation().to_owned())
}

pub(crate) struct Snapshot {
    pub graph: TiaRuntimeGraph,
    pub manifest: RuntimeStateManifest,
    pub objects: Vec<VerifiedObject>,
}

pub(crate) struct VerifiedObject {
    domain: &'static str,
    reference: SegmentReference,
    bytes: Vec<u8>,
}

pub(crate) fn replay_snapshot(
    manifest: &RuntimeStateManifest,
    objects: &[VerifiedObject],
) -> Option<TiaRuntimeGraph> {
    let header = segment_read::read_header(manifest)?;
    let buckets = parallel::try_map(objects.iter().collect(), |object: &VerifiedObject| {
        Bucket::read(&object.bytes, object.domain, &object.reference).ok_or(())
    })
    .ok()?;
    segment_read::assemble(header, buckets)
}

pub(crate) fn read_snapshot(cache_dir: &Path, retain_objects: bool) -> Option<Snapshot> {
    let manifest = read_manifest(cache_dir)?;
    let header = segment_read::read_header(&manifest)?;
    let dir = objects_path(cache_dir);
    let refs = manifest
        .domains()
        .flat_map(|(domain, refs)| refs.iter().map(move |reference| (domain, reference)))
        .collect();
    let read = parallel::try_map(refs, |(domain, reference)| {
        let path = object_path(&dir, &reference.sha256);
        let (_, bytes) = bounded_file(&path, MAX_SEGMENT_BYTES, Some(reference.bytes)).ok_or(())?;
        let bucket = Bucket::read(&bytes, domain, reference).ok_or(())?;
        let object = retain_objects.then(|| VerifiedObject {
            domain,
            reference: reference.clone(),
            bytes,
        });
        Ok::<_, ()>((bucket, object))
    })
    .ok()?;
    let (buckets, objects): (Vec<_>, Vec<_>) = read.into_iter().unzip();
    let graph = segment_read::assemble(header, buckets)?;
    Some(Snapshot {
        graph,
        manifest,
        objects: objects.into_iter().flatten().collect(),
    })
}

pub fn read(cache_dir: impl AsRef<Path>) -> StoredGraph {
    match read_snapshot(cache_dir.as_ref(), false) {
        Some(Snapshot {
            graph, manifest, ..
        }) => StoredGraph {
            graph: Some(graph),
            digest: Some(manifest.generation().to_owned()),
        },
        None => NO_GRAPH,
    }
}

fn atomic_write(path: &Path, body: &[u8]) -> Result<(), TiaError> {
    let mut temporary = path.as_os_str().to_owned();
    temporary.push(format!(".{}.{}.tmp", std::process::id(), Uuid::new_v4()));
    let mut file = File::create_new(&temporary).map_err(|error| path_error(path, error))?;
    let written = file.write_all(body);
    drop(file);
    let result = written.and_then(|()| fs::rename(&temporary, path));
    if result.is_err() {
        let _ = fs::remove_file(temporary);
    }
    result.map_err(|error| path_error(path, error))
}

fn keep_intact_object(dir: &Path, reference: &SegmentReference) -> bool {
    let path = object_path(dir, &reference.sha256);
    let Some((file, bytes)) = bounded_file(&path, MAX_SEGMENT_BYTES, Some(reference.bytes)) else {
        return false;
    };
    if sha256_hex(&bytes) != reference.sha256 {
        return false;
    }
    let _ = file.set_modified(SystemTime::now());
    true
}

fn collect_garbage(dir: &Path, manifest: &RuntimeStateManifest) {
    let referenced = referenced_objects(manifest);
    let now = SystemTime::now();
    for entry in fs::read_dir(dir).into_iter().flatten().flatten() {
        let name = entry.file_name();
        let Some(digest) = name.to_str().and_then(|name| name.strip_suffix(".json")) else {
            continue;
        };
        if !is_sha256(digest) || referenced.contains(digest) {
            continue;
        }
        if fs::metadata(entry.path())
            .ok()
            .filter(|info| info.is_file())
            .and_then(|info| info.modified().ok())
            .and_then(|mtime| now.duration_since(mtime).ok())
            .is_some_and(|age| age > OBJECT_RETENTION)
        {
            let _ = fs::remove_file(entry.path());
        }
    }
}

/// Writes objects before replacing the manifest. Writers coordinate with the directory lock.
pub fn write(
    cache_dir: impl AsRef<Path>,
    graph: &TiaRuntimeGraph,
    known: Option<StoredSegments<'_>>,
) -> Result<RuntimeStateManifest, TiaError> {
    let cache_dir = cache_dir.as_ref();
    let dir = objects_path(cache_dir);
    fs::create_dir_all(&dir).map_err(|error| path_error(&dir, error))?;
    let manifest = write_segments(
        graph,
        known,
        |reference| keep_intact_object(&dir, reference),
        |segment| {
            if keep_intact_object(&dir, &segment.reference) {
                return Ok(());
            }
            atomic_write(&object_path(&dir, &segment.reference.sha256), &segment.body)
        },
    )?;
    atomic_write(&state_path(cache_dir), &manifest_body(&manifest)?)?;
    collect_garbage(&dir, &manifest);
    Ok(manifest)
}

pub fn purge(cache_dir: impl AsRef<Path>) -> Result<(), TiaError> {
    let path = state_path(cache_dir);
    match fs::remove_file(&path) {
        Ok(()) => Ok(()),
        Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(path_error(&path, error)),
    }
}

fn is_temporary(name: &str) -> bool {
    let Some((prefix, extension)) = name.rsplit_once('.') else {
        return false;
    };
    if !extension.eq_ignore_ascii_case("tmp") {
        return false;
    }
    let Some((prefix, token)) = prefix.rsplit_once('.') else {
        return false;
    };
    let Some((_, pid)) = prefix.rsplit_once('.') else {
        return false;
    };
    !pid.is_empty()
        && pid.bytes().all(|byte| byte.is_ascii_digit())
        && token.len() == 36
        && token
            .bytes()
            .all(|byte| byte == b'-' || byte.is_ascii_hexdigit())
}

pub fn clean_abandoned_writes(cache_dir: impl AsRef<Path>) {
    let dir = cache_dir.as_ref();
    for directory in [dir, &objects_path(dir)] {
        for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
            if entry.file_name().to_str().is_some_and(is_temporary) {
                let _ = fs::remove_file(entry.path());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_opened_manifest_is_bounded_even_if_replaced_after_the_path_check() {
        let temp = tempfile::tempdir().unwrap();
        let state = state_path(temp.path());
        let replacement = temp.path().join("replacement.json");
        fs::write(&state, "{}").unwrap();
        assert!(fs::metadata(&state).unwrap().is_file());
        fs::write(
            &replacement,
            format!("{{}}{}", " ".repeat(MAX_MANIFEST_BYTES)),
        )
        .unwrap();
        fs::rename(replacement, &state).unwrap();
        assert!(
            read_opened_file(open_readonly(&state).unwrap(), MAX_MANIFEST_BYTES, None).is_none()
        );
    }
}
