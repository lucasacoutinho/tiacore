use std::{
    fs,
    io::Write,
    path::{Component, Path, PathBuf},
    time::{Duration, UNIX_EPOCH},
};

use tempfile::NamedTempFile;
use tiacore_core::{
    path::is_safe_relative_path,
    retention::{is_archive_key, resolve_retention, retention_problem, Retention, MANIFEST_KEY},
};
use tiacore_wire::{artifacts::TiaArtifactId, TiaError};
use url::Url;

use crate::{
    retention::prune_artifact_directory_at,
    support::{io_error, now_ms},
};

pub const FILESYSTEM_SINK_NAME: &str = "filesystem artifact sink";
const ESCAPES_DIRECTORY: &str = "TIA artifact sink key escapes its directory";

pub struct ArtifactSinkInput<'a> {
    pub body: &'a [u8],
    pub content_type: &'a str,
    pub key: &'a str,
    pub sha256: &'a str,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct ArtifactSinkResult {
    pub id: Option<TiaArtifactId>,
    pub url: String,
}

pub trait ArtifactSink {
    fn name(&self) -> &str;
    fn put(&self, input: ArtifactSinkInput<'_>) -> Result<ArtifactSinkResult, TiaError>;
}

pub struct FilesystemArtifactSink {
    pub directory: PathBuf,
    pub base_url: Option<String>,
    pub retention: Retention,
}

impl ArtifactSink for FilesystemArtifactSink {
    fn name(&self) -> &str {
        FILESYSTEM_SINK_NAME
    }

    fn put(&self, input: ArtifactSinkInput<'_>) -> Result<ArtifactSinkResult, TiaError> {
        put_to_directory(
            &self.directory,
            self.base_url.as_deref(),
            input,
            self.retention,
        )
    }
}

pub(crate) struct TimedFilesystemArtifactSink {
    pub sink: FilesystemArtifactSink,
    pub issued_ms: i64,
}

impl ArtifactSink for TimedFilesystemArtifactSink {
    fn name(&self) -> &str {
        self.sink.name()
    }

    fn put(&self, input: ArtifactSinkInput<'_>) -> Result<ArtifactSinkResult, TiaError> {
        put_to_directory_with_time(
            &self.sink.directory,
            self.sink.base_url.as_deref(),
            input,
            self.sink.retention,
            Some(self.issued_ms),
        )
    }
}

pub fn put_to_directory(
    directory: &Path,
    base_url: Option<&str>,
    input: ArtifactSinkInput<'_>,
    retention: Retention,
) -> Result<ArtifactSinkResult, TiaError> {
    put_to_directory_with_time(directory, base_url, input, retention, None)
}

fn put_to_directory_with_time(
    directory: &Path,
    base_url: Option<&str>,
    input: ArtifactSinkInput<'_>,
    retention: Retention,
    issued_ms: Option<i64>,
) -> Result<ArtifactSinkResult, TiaError> {
    put_with_prune(
        directory,
        base_url,
        input,
        retention,
        issued_ms,
        prune_artifact_directory_at,
        |message| eprintln!("{message}"),
    )
}

fn put_with_prune(
    directory: &Path,
    base_url: Option<&str>,
    input: ArtifactSinkInput<'_>,
    retention: Retention,
    issued_ms: Option<i64>,
    prune: impl FnOnce(
        &Path,
        tiacore_core::retention::RetentionPolicy,
        &[u8],
        i64,
    ) -> std::io::Result<()>,
    warn: impl FnOnce(String),
) -> Result<ArtifactSinkResult, TiaError> {
    if !is_safe_relative_path(input.key) || input.key.starts_with("..") {
        return Err(TiaError::Invalid(ESCAPES_DIRECTORY.into()));
    }
    let segments: Vec<_> = Path::new(input.key)
        .components()
        .filter(|component| *component != Component::CurDir)
        .collect();
    let valid = |segment: &Component<'_>| matches!(segment, Component::Normal(_));
    let (filename, parents) = segments
        .split_last()
        .filter(|_| segments.iter().all(valid))
        .ok_or_else(|| TiaError::Invalid(ESCAPES_DIRECTORY.into()))?;
    if let Some(problem) = retention_problem(retention) {
        return Err(TiaError::Invalid(problem.into()));
    }
    let url = match base_url {
        None => format!("./{}", input.key),
        Some(base) => {
            let base = if base.ends_with('/') {
                base.into()
            } else {
                format!("{base}/")
            };
            Url::parse(&base)
                .and_then(|url| url.join(input.key))
                .map_err(|_| TiaError::Invalid("TIA artifact sink base URL is invalid".into()))?
                .into()
        }
    };
    let failed = |error: std::io::Error| io_error(error.to_string());
    fs::create_dir_all(directory).map_err(failed)?;
    let mut parent = directory.to_path_buf();
    for segment in parents {
        parent.push(segment);
        match fs::create_dir(&parent) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                if !parent.symlink_metadata().map_err(failed)?.is_dir() {
                    return Err(TiaError::Invalid(ESCAPES_DIRECTORY.into()));
                }
            }
            Err(error) => return Err(failed(error)),
        }
    }
    let mut temporary = temporary_sibling(&parent).map_err(failed)?;
    temporary.write_all(input.body).map_err(failed)?;
    if let Some(time) = issued_ms.filter(|_| is_archive_key(input.key)) {
        let offset = Duration::from_millis(time.unsigned_abs());
        let modified = if time < 0 {
            UNIX_EPOCH.checked_sub(offset)
        } else {
            UNIX_EPOCH.checked_add(offset)
        }
        .ok_or_else(|| TiaError::Invalid("TIA artifact modification time is invalid".into()))?;
        temporary.as_file().set_modified(modified).map_err(failed)?;
    }
    temporary
        .persist(parent.join(filename))
        .map_err(|error| failed(error.error))?;
    if input.key == MANIFEST_KEY
        && let Some(policy) = resolve_retention(retention)
    {
        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            prune(
                directory,
                policy,
                input.body,
                issued_ms.unwrap_or_else(now_ms),
            )
        }));
        let error = match result {
            Ok(Ok(())) => None,
            Ok(Err(error)) => Some(error.to_string()),
            Err(_) => Some("pruning panicked".into()),
        };
        if let Some(error) = error {
            warn(format!(
                "TIA could not prune the artifact directory {}: {error}",
                directory.display()
            ));
        }
    }
    Ok(ArtifactSinkResult { id: None, url })
}

fn temporary_sibling(parent: &Path) -> std::io::Result<NamedTempFile> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o666))
            .tempfile_in(parent)
    }
    #[cfg(not(unix))]
    NamedTempFile::new_in(parent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    #[test]
    fn manifest_write_survives_prune_errors_and_panics_with_warning() {
        let dir = tempfile::tempdir().unwrap();
        let body = br#"{"version":1,"artifacts":[]}"#;
        let warnings = RefCell::new(Vec::new());
        let archives = [
            "tiacore-000000000000000000000001.zip",
            "tiacore-000000000000000000000002.zip",
        ];
        for archive in archives {
            fs::write(dir.path().join(archive), b"archive").unwrap();
        }
        for panic in [false, true] {
            let result = put_with_prune(
                dir.path(),
                None,
                ArtifactSinkInput {
                    body,
                    content_type: "application/json",
                    key: MANIFEST_KEY,
                    sha256: "unused",
                },
                Retention::Default,
                None,
                |_, _, _, _| {
                    if panic {
                        panic!("listing exploded")
                    }
                    Err(std::io::Error::other("listing failed"))
                },
                |message| warnings.borrow_mut().push(message),
            )
            .unwrap();
            assert_eq!(result.url, "./manifest.json");
            assert_eq!(fs::read(dir.path().join(MANIFEST_KEY)).unwrap(), body);
            assert!(archives
                .iter()
                .all(|archive| dir.path().join(archive).exists()));
        }
        let warnings = warnings.into_inner();
        assert_eq!(warnings.len(), 2);
        assert!(warnings
            .iter()
            .all(|message| message.contains("TIA could not prune the artifact directory")));
    }
}
