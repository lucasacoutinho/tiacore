use std::{
    collections::VecDeque,
    path::Path,
    sync::{Arc, Mutex},
};

use tiacore_wire::{
    ports::{GraphCommit, GraphCommitResult, GraphStore, StoredGraph},
    runtime_graph::TiaRuntimeGraph,
    TiaError,
};

use crate::{
    commit::{commit_protocol, CommitBackend, CommitTransaction},
    coverage::same_template,
    lock::{LockOptions, StateLock},
    segments::{graph_generation, RuntimeStateManifest, StoredSegments},
    state_files::{self, Snapshot, NO_GRAPH},
};

// A wire graph owns its records and loses some JSON property ordering on
// decode. Keep a bounded history of verified read snapshots so a subsequent
// commit can recognize the original digest even after another writer lands.
const READ_HISTORY: usize = 4;

fn matches_snapshot(snapshot: &TiaRuntimeGraph, graph: &TiaRuntimeGraph) -> bool {
    snapshot == graph
        && snapshot
            .coverage_maps
            .iter()
            .zip(&graph.coverage_maps)
            .all(|((_, left), (_, right))| same_template(left, right))
}

#[derive(Default)]
pub struct FileGraphStore {
    snapshots: Mutex<VecDeque<Arc<Snapshot>>>,
}

impl FileGraphStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn remember(&self, snapshot: Snapshot) -> Arc<Snapshot> {
        let mut snapshots = self
            .snapshots
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        let generation = snapshot.manifest.generation();
        if let Some(position) = snapshots
            .iter()
            .position(|held| held.manifest.generation() == generation)
        {
            snapshots.remove(position);
        }
        let snapshot = Arc::new(snapshot);
        snapshots.push_front(Arc::clone(&snapshot));
        snapshots.truncate(READ_HISTORY);
        snapshot
    }

    fn snapshot(&self, digest: &str) -> Option<Arc<Snapshot>> {
        let snapshots = self
            .snapshots
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        snapshots
            .iter()
            .find(|held| held.manifest.generation() == digest)
            .cloned()
    }
}

impl GraphStore for FileGraphStore {
    fn read(&self, cache_dir: &str) -> StoredGraph {
        state_files::read_snapshot(Path::new(cache_dir))
            .map_or(NO_GRAPH, |snapshot| self.remember(snapshot).stored_graph())
    }

    fn commit(&self, cache_dir: &str, commit: GraphCommit) -> Result<GraphCommitResult, TiaError> {
        commit_protocol(
            &FileCommit {
                store: self,
                cache_dir: Path::new(cache_dir),
            },
            commit,
        )
    }

    fn purge(&self, cache_dir: &str) -> Result<(), TiaError> {
        state_files::purge(cache_dir)
    }
}

struct FileCommit<'a> {
    store: &'a FileGraphStore,
    cache_dir: &'a Path,
}

impl CommitBackend for FileCommit<'_> {
    fn read(&self) -> StoredGraph {
        state_files::read(self.cache_dir)
    }

    fn matches_expected(&self, graph: &TiaRuntimeGraph, digest: &str) -> Result<bool, TiaError> {
        if let Some(snapshot) = self.store.snapshot(digest) {
            if matches_snapshot(&snapshot.graph, graph) {
                return Ok(true);
            }
            return Ok(graph_generation(graph)? == digest);
        }
        if graph_generation(graph)? == digest {
            return Ok(true);
        }
        // Also admit a current snapshot obtained through another store instance.
        if state_files::read_generation(self.cache_dir).as_deref() == Some(digest)
            && let Some(snapshot) = state_files::read_snapshot(self.cache_dir)
            && snapshot.manifest.generation() == digest
            && matches_snapshot(&snapshot.graph, graph)
        {
            self.store.remember(snapshot);
            return Ok(true);
        }
        Ok(false)
    }

    fn locked<R>(
        &self,
        options: LockOptions,
        body: impl FnOnce(&mut dyn CommitTransaction) -> Result<R, TiaError>,
    ) -> Result<Option<R>, TiaError> {
        let Some(_guard) = StateLock::acquire(self.cache_dir, options)? else {
            return Ok(None);
        };
        state_files::clean_abandoned_writes(self.cache_dir);
        body(&mut FileTransaction {
            cache_dir: self.cache_dir,
            manifest: None,
        })
        .map(Some)
    }
}

struct FileTransaction<'a> {
    cache_dir: &'a Path,
    manifest: Option<RuntimeStateManifest>,
}

impl CommitTransaction for FileTransaction<'_> {
    fn read(&self) -> StoredGraph {
        state_files::read(self.cache_dir)
    }

    fn read_generation(&mut self) -> Option<String> {
        self.manifest = state_files::read_manifest(self.cache_dir);
        Some(self.manifest.as_ref()?.generation().to_owned())
    }

    fn write(
        &mut self,
        graph: &TiaRuntimeGraph,
        base: Option<(&TiaRuntimeGraph, &str)>,
    ) -> Result<(), TiaError> {
        let known = base.and_then(|(base, digest)| {
            let manifest = self
                .manifest
                .as_ref()
                .filter(|m| m.generation() == digest)?;
            Some(StoredSegments {
                manifest,
                graph: base,
            })
        });
        state_files::write(self.cache_dir, graph, known)?;
        Ok(())
    }
}
