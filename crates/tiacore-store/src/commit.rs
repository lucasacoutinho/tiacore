//! Optimistic transactions shared by the file and memory stores.

use tiacore_wire::{
    ports::{GraphCommit, GraphCommitResult, StoredGraph},
    runtime_graph::TiaRuntimeGraph,
    TiaError,
};

use crate::{lock::LockOptions, reconcile::merge_concurrent_graphs, segments::graph_generation};

pub trait CommitTransaction {
    fn read(&self) -> StoredGraph;
    fn read_generation(&mut self) -> Option<String>;
    fn write(
        &mut self,
        graph: &TiaRuntimeGraph,
        base: Option<(&TiaRuntimeGraph, &str)>,
    ) -> Result<(), TiaError>;
}

pub trait CommitBackend {
    fn read(&self) -> StoredGraph;

    fn locked<R>(
        &self,
        options: LockOptions,
        body: impl FnOnce(&mut dyn CommitTransaction) -> Result<R, TiaError>,
    ) -> Result<Option<R>, TiaError>;

    fn matches_expected(&self, graph: &TiaRuntimeGraph, digest: &str) -> Result<bool, TiaError> {
        Ok(graph_generation(graph)? == digest)
    }
}

pub fn commit_protocol(
    backend: &impl CommitBackend,
    commit: GraphCommit,
) -> Result<GraphCommitResult, TiaError> {
    let base = commit
        .expected
        .as_ref()
        .zip(commit.expected_digest.as_deref());
    let valid = match (&commit.expected, commit.expected_digest.as_deref()) {
        (Some(graph), Some(digest)) => backend.matches_expected(graph, digest)?,
        (None, None) => true,
        _ => false,
    };
    let conflict = || GraphCommitResult::Conflict {
        graph: backend.read().graph,
    };
    if !valid {
        return Ok(conflict());
    }

    let defaults = LockOptions::default();
    let options = LockOptions {
        timeout_ms: commit.lock_timeout_ms.unwrap_or(defaults.timeout_ms),
        stale_lock_ms: commit.stale_lock_ms.unwrap_or(defaults.stale_lock_ms),
    };
    let outcome = backend.locked(options, |transaction| {
        // A matching manifest is enough to replace the graph. The write checks
        // reused objects and can restore an object that vanished after planning.
        if commit.expected_digest.is_some()
            && transaction.read_generation() == commit.expected_digest
        {
            transaction.write(&commit.graph, base)?;
            return Ok(GraphCommitResult::Committed {
                graph: commit.graph,
            });
        }
        let current = transaction.read();
        if current.digest == commit.expected_digest {
            transaction.write(&commit.graph, base)?;
            return Ok(GraphCommitResult::Committed {
                graph: commit.graph,
            });
        }
        if let Some(current_graph) = &current.graph
            && let Some(graph) =
                merge_concurrent_graphs(commit.expected.as_ref(), current_graph, &commit.graph)
        {
            transaction.write(&graph, None)?;
            return Ok(GraphCommitResult::Merged { graph });
        }
        Ok(GraphCommitResult::Conflict {
            graph: current.graph,
        })
    })?;
    Ok(outcome.unwrap_or_else(conflict))
}
