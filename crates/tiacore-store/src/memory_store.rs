use std::{
    collections::HashMap,
    sync::{Arc, Mutex},
};

use tiacore_wire::{
    ports::{GraphCommit, GraphCommitResult, GraphStore, StoredGraph},
    runtime_graph::{parse_runtime_graph, TiaRuntimeGraph},
    TiaError,
};

use crate::{
    commit::{commit_protocol, CommitBackend, CommitTransaction},
    io_error,
    lock::LockOptions,
    segments::graph_generation,
    state_files::NO_GRAPH,
};

struct Held {
    graph: TiaRuntimeGraph,
    digest: String,
    valid: bool,
}

impl Held {
    fn stored_graph(held: Option<&Self>) -> StoredGraph {
        held.filter(|entry| entry.valid)
            .map_or(NO_GRAPH, |entry| StoredGraph {
                graph: Some(entry.graph.clone()),
                digest: Some(entry.digest.clone()),
            })
    }
}

type Slot = Arc<Mutex<Option<Held>>>;

#[derive(Default)]
pub struct MemoryGraphStore {
    directories: Mutex<HashMap<String, Slot>>,
}

impl MemoryGraphStore {
    pub fn new() -> Self {
        Self::default()
    }

    fn slot(&self, cache_dir: &str) -> Option<Slot> {
        self.directories
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .get(cache_dir)
            .cloned()
    }
}

impl GraphStore for MemoryGraphStore {
    fn read(&self, cache_dir: &str) -> StoredGraph {
        self.slot(cache_dir)
            .map_or(NO_GRAPH, |slot| MemoryCommit(&slot).read())
    }

    fn commit(&self, cache_dir: &str, commit: GraphCommit) -> Result<GraphCommitResult, TiaError> {
        let slot = self
            .directories
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .entry(cache_dir.to_owned())
            .or_default()
            .clone();
        commit_protocol(&MemoryCommit(&slot), commit)
    }

    fn purge(&self, cache_dir: &str) -> Result<(), TiaError> {
        let mut directories = self
            .directories
            .lock()
            .unwrap_or_else(|error| error.into_inner());
        if let Some(slot) = directories.get(cache_dir) {
            if Arc::strong_count(slot) == 1 {
                directories.remove(cache_dir);
            } else {
                *slot.lock().unwrap_or_else(|error| error.into_inner()) = None;
            }
        }
        Ok(())
    }
}

struct MemoryCommit<'a>(&'a Mutex<Option<Held>>);

impl CommitBackend for MemoryCommit<'_> {
    fn read(&self) -> StoredGraph {
        Held::stored_graph(
            self.0
                .lock()
                .unwrap_or_else(|error| error.into_inner())
                .as_ref(),
        )
    }

    fn locked<R>(
        &self,
        _options: LockOptions,
        body: impl FnOnce(&mut dyn CommitTransaction) -> Result<R, TiaError>,
    ) -> Result<Option<R>, TiaError> {
        let mut held = self.0.lock().unwrap_or_else(|error| error.into_inner());
        body(&mut MemoryTransaction(&mut held)).map(Some)
    }
}

struct MemoryTransaction<'a>(&'a mut Option<Held>);

impl CommitTransaction for MemoryTransaction<'_> {
    fn read(&self) -> StoredGraph {
        Held::stored_graph(self.0.as_ref())
    }

    fn read_generation(&mut self) -> Option<String> {
        self.0
            .as_ref()
            .filter(|entry| entry.valid)
            .map(|entry| entry.digest.clone())
    }

    fn write(
        &mut self,
        graph: &TiaRuntimeGraph,
        _base: Option<(&TiaRuntimeGraph, &str)>,
    ) -> Result<(), TiaError> {
        let digest = graph_generation(graph)?;
        let valid = parse_runtime_graph(&serde_json::to_value(graph).map_err(io_error)?).is_some();
        *self.0 = Some(Held {
            graph: graph.clone(),
            digest,
            valid,
        });
        Ok(())
    }
}
