use std::{
    fs,
    path::{Path, PathBuf},
};

use tiacore_core::canonical::cmp_utf16;
use tiacore_wire::{
    artifacts::{TiaArtifactId, MAX_ARTIFACT_ARCHIVE_BYTES},
    ports::GraphStore,
    TiaError,
};

use crate::{
    archive::read_artifact_archive,
    restore::{ArtifactProvider, ArtifactProviderContext, TiaArtifactCandidate},
    support::{io_error, read_file_bounded, resolve},
};

pub const MAX_FILES: usize = 1_000;

#[derive(Default)]
pub struct TiaFilesystemArtifactOptions {
    pub group: Option<String>,
    pub paths: Option<Vec<PathBuf>>,
}

pub struct FilesystemArtifactProvider<'a, S: GraphStore + ?Sized = dyn GraphStore + 'a> {
    pub options: TiaFilesystemArtifactOptions,
    pub store: &'a S,
}

fn collect_files(path: PathBuf, files: &mut Vec<PathBuf>) {
    let Ok(info) = path.symlink_metadata() else {
        return;
    };
    if info.is_file() {
        if info.len() <= MAX_ARTIFACT_ARCHIVE_BYTES
            && (path.file_name().is_some_and(|name| name == "state.json") || is_zip(&path))
        {
            files.push(path);
        }
    } else if info.is_dir()
        && let Ok(entries) = fs::read_dir(path)
    {
        let mut paths: Vec<_> = entries.flatten().map(|entry| entry.path()).collect();
        paths.sort_by(|a, b| cmp_utf16(&a.to_string_lossy(), &b.to_string_lossy()));
        for path in paths {
            if files.len() >= MAX_FILES {
                break;
            }
            collect_files(path, files);
        }
    }
}

fn is_zip(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with(".zip"))
}

impl<S: GraphStore + ?Sized> ArtifactProvider for FilesystemArtifactProvider<'_, S> {
    fn name(&self) -> &str {
        "filesystem artifacts"
    }

    fn load(
        &self,
        context: ArtifactProviderContext<'_>,
    ) -> Result<Vec<TiaArtifactCandidate>, TiaError> {
        let default = [PathBuf::from(".tia-artifacts")];
        let paths = self.options.paths.as_deref().unwrap_or(&default);
        let mut files = Vec::new();
        for path in paths {
            if files.len() >= MAX_FILES {
                break;
            }
            let path = resolve(context.root, path).map_err(|error| io_error(error.to_string()))?;
            collect_files(path, &mut files);
        }
        Ok(files
            .iter()
            .filter_map(|path| self.candidate_at(path, context))
            .collect())
    }
}

impl<S: GraphStore + ?Sized> FilesystemArtifactProvider<'_, S> {
    fn candidate_at(
        &self,
        path: &Path,
        context: ArtifactProviderContext<'_>,
    ) -> Option<TiaArtifactCandidate> {
        let (graph, attestation, graph_sha256) = if is_zip(path) {
            let bytes = read_file_bounded(path, MAX_ARTIFACT_ARCHIVE_BYTES).ok()??;
            let archive = read_artifact_archive(&bytes, context.runner)?;
            (
                archive.graph,
                archive.attestation,
                Some(archive.graph_sha256),
            )
        } else {
            (self.store.read(path.parent()?.to_str()?).graph?, None, None)
        };
        let group = graph
            .partition
            .as_ref()
            .and_then(|partition| partition.group.clone())
            .or_else(|| self.options.group.clone());
        Some(TiaArtifactCandidate {
            attestation,
            graph,
            graph_sha256,
            group: group.map(TiaArtifactId::Str),
            id: TiaArtifactId::Str(path.to_str()?.into()),
        })
    }
}
