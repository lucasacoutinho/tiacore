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

#[cfg(test)]
mod tests {
    use super::*;
    use tiacore_wire::{
        ports::{GraphCommit, GraphCommitResult, StoredGraph},
        runtime_graph::{Baseline, TiaRuntimeGraph, GRAPH_SCHEMA_VERSION},
    };

    struct UnusedStore;
    impl GraphStore for UnusedStore {
        fn read(&self, _: &str) -> StoredGraph {
            unreachable!()
        }
        fn commit(&self, _: &str, _: GraphCommit) -> Result<GraphCommitResult, TiaError> {
            unreachable!()
        }
        fn purge(&self, _: &str) -> Result<(), TiaError> {
            unreachable!()
        }
    }

    #[test]
    fn archive_removed_after_listing_is_skipped_while_other_archive_loads() {
        let dir = tempfile::tempdir().unwrap();
        let graph = TiaRuntimeGraph {
            baseline: Baseline {
                sha: "abc".into(),
                source: None,
                working_tree: Default::default(),
            },
            collection_coverage: Default::default(),
            collection_files: Default::default(),
            complete: true,
            coverage_complete: true,
            coverage_maps: Default::default(),
            edges: Default::default(),
            fingerprint: "retention".into(),
            partition: None,
            results: Default::default(),
            schema: GRAPH_SCHEMA_VERSION,
            test_coverage: Default::default(),
            test_edges: Default::default(),
            updated_at: "2026-01-01T00:00:00Z".into(),
        };
        let bytes = serde_json::to_vec(&graph).unwrap();
        let archive = crate::archive::write_artifact_archive(&[("graph.json", bytes)]).unwrap();
        let gone = dir.path().join("a.zip");
        let stays = dir.path().join("b.zip");
        fs::write(&gone, &archive).unwrap();
        fs::write(&stays, &archive).unwrap();
        let mut files = Vec::new();
        collect_files(dir.path().into(), &mut files);
        assert_eq!(files, [gone.clone(), stays.clone()]);
        fs::remove_file(&gone).unwrap();
        let store = UnusedStore;
        let provider = FilesystemArtifactProvider {
            options: TiaFilesystemArtifactOptions::default(),
            store: &store,
        };
        let context = ArtifactProviderContext {
            fingerprint: "retention",
            root: Some(dir.path()),
            runner: None,
        };
        let candidates: Vec<_> = files
            .iter()
            .filter_map(|path| provider.candidate_at(path, context))
            .collect();
        assert_eq!(candidates.len(), 1);
        assert_eq!(
            candidates[0].id,
            TiaArtifactId::Str(stays.to_str().unwrap().into())
        );
    }
}
