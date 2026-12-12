use std::{collections::HashSet, fs, io, path::Path, time::UNIX_EPOCH};

use tiacore_core::retention::{
    archive_key, is_archive_key, prune_candidates, ArchiveFile, RetentionPolicy, MANIFEST_KEY,
};
use tiacore_wire::artifacts::{
    parse_artifact_manifest, MAX_ARTIFACT_ARCHIVE_BYTES, MAX_MANIFEST_BYTES,
};

use crate::{
    archive::read_archive_attestation,
    support::{now_ms, read_file_bounded},
    trust::timestamp_ms,
};

pub const MAX_PROMOTED_KEPT: usize = 32;

fn referenced_keys(body: &[u8]) -> Option<HashSet<String>> {
    if body.len() as u64 > MAX_MANIFEST_BYTES {
        return None;
    }
    let manifest = parse_artifact_manifest(&serde_json::from_slice(body).ok()?)?;
    let mut keys = HashSet::new();
    for entry in manifest.artifacts {
        if let Some(digest) = entry.sha256 {
            keys.insert(archive_key(&digest));
        }
        if let Some(name) = entry
            .url
            .split(['?', '#'])
            .next()
            .and_then(|url| url.rsplit('/').next())
            && is_archive_key(name)
        {
            keys.insert(name.to_owned());
        }
    }
    Some(keys)
}

fn modified_ms(info: &fs::Metadata) -> Option<f64> {
    Some(match info.modified().ok()?.duration_since(UNIX_EPOCH) {
        Ok(elapsed) => elapsed.as_secs_f64() * 1000.0,
        Err(elapsed) => -elapsed.duration().as_secs_f64() * 1000.0,
    })
}

/// Prunes eligible top-level files after publication of a manifest.
pub fn prune_artifact_directory(
    directory: &Path,
    policy: RetentionPolicy,
    written: &[u8],
) -> io::Result<()> {
    prune_artifact_directory_at(directory, policy, written, now_ms())
}

/// Prunes using the supplied Unix time in milliseconds for age and expiry checks.
pub fn prune_artifact_directory_at(
    directory: &Path,
    policy: RetentionPolicy,
    written: &[u8],
    now: i64,
) -> io::Result<()> {
    prune_with_remove(directory, policy, written, now, |path| {
        fs::remove_file(path)
    })
}

fn prune_with_remove(
    directory: &Path,
    policy: RetentionPolicy,
    written: &[u8],
    now: i64,
    mut remove: impl FnMut(&Path) -> io::Result<()>,
) -> io::Result<()> {
    let manifest_path = directory.join(MANIFEST_KEY);
    let mut archives = Vec::new();
    for entry in fs::read_dir(directory)?.flatten() {
        let Some(key) = entry
            .file_name()
            .into_string()
            .ok()
            .filter(|key| is_archive_key(key))
        else {
            continue;
        };
        let Ok(info) = entry.path().symlink_metadata() else {
            continue;
        };
        if !info.is_file() {
            continue;
        }
        let modified_ms = modified_ms(&info).unwrap_or(now as f64);
        archives.push(ArchiveFile { key, modified_ms });
    }
    if archives.len() as u64 <= policy.keep && policy.max_age_ms.is_none() {
        return Ok(());
    }

    let Some(mut shielded) = referenced_keys(written) else {
        return Ok(());
    };
    let Some(current) = read_file_bounded(&manifest_path, MAX_MANIFEST_BYTES)?
        .as_deref()
        .and_then(referenced_keys)
    else {
        return Ok(());
    };
    shielded.extend(current);
    let candidates = prune_candidates(&archives, policy, now as f64, &shielded);
    let mut lines = HashSet::new();
    for archive in candidates {
        let path = directory.join(&archive.key);
        if lines.len() < MAX_PROMOTED_KEPT {
            let attestation = match read_file_bounded(&path, MAX_ARTIFACT_ARCHIVE_BYTES) {
                Ok(bytes) => bytes.as_deref().and_then(read_archive_attestation),
                Err(_) => continue,
            };
            if let Some(claim) = attestation.map(|attestation| attestation.claim)
                && claim.promoted
                && timestamp_ms(&claim.expires_at).is_some_and(|expires| expires > now)
                && lines.insert((claim.runner, claim.fingerprint))
            {
                continue;
            }
        }
        // Best effort, including if a reader holds the file open.
        if let Ok(info) = path.symlink_metadata()
            && info.is_file()
            && modified_ms(&info) == Some(archive.modified_ms)
        {
            let _ = remove(&path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{Duration, SystemTime};

    #[test]
    fn failed_removal_does_not_prevent_pruning_other_archives() {
        let dir = tempfile::tempdir().unwrap();
        let names: Vec<_> = (1..=3).map(|n| format!("tiacore-{n:024x}.zip")).collect();
        for (index, name) in names.iter().enumerate() {
            let file = fs::File::create(dir.path().join(name)).unwrap();
            file.set_modified(SystemTime::now() - Duration::from_secs((index as u64 + 1) * 3600))
                .unwrap();
        }
        let manifest = br#"{"version":1,"artifacts":[]}"#;
        fs::write(dir.path().join(MANIFEST_KEY), manifest).unwrap();
        prune_with_remove(
            dir.path(),
            RetentionPolicy {
                keep: 1,
                max_age_ms: None,
            },
            manifest,
            now_ms(),
            |path| {
                if path.ends_with(&names[1]) {
                    Err(io::Error::other("injected removal failure"))
                } else {
                    fs::remove_file(path)
                }
            },
        )
        .unwrap();
        assert!(dir.path().join(&names[0]).exists());
        assert!(dir.path().join(&names[1]).exists());
        assert!(!dir.path().join(&names[2]).exists());
    }
}
