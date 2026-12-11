use std::{fmt::Display, path::Path};

use tear_host::Failure;
use tiacore_store::coverage::empty_graph;
use tiacore_wire::{
    ports::{GraphCommit, StoredGraph},
    runtime_graph::{BaselineSource, CachedTestResult, CachedTestState, TiaRuntimeGraph},
};

pub fn graph(sha: String, fingerprint: String, revision: u64) -> TiaRuntimeGraph {
    let mut graph = empty_graph();
    graph.baseline.sha = sha;
    graph.baseline.source = Some(BaselineSource::Git);
    graph.fingerprint = fingerprint;
    graph.complete = true;
    graph.coverage_complete = true;
    graph.updated_at = timestamp(revision);
    graph
}

pub fn timestamp(revision: u64) -> String {
    format!(
        "2020-01-01T00:00:{:02}.{:03}Z",
        revision / 1000,
        revision % 1000
    )
}

pub fn result(id: &str, state: CachedTestState, duration: u64) -> CachedTestResult {
    CachedTestResult {
        duration: Some(duration as f64),
        file: format!("test/{id}.ts"),
        full_name: id.into(),
        id: id.into(),
        state,
    }
}

pub fn offer(expected: &StoredGraph, graph: TiaRuntimeGraph) -> GraphCommit {
    GraphCommit {
        expected: expected.graph.clone(),
        expected_digest: expected.digest.clone(),
        graph,
        lock_timeout_ms: None,
        stale_lock_ms: None,
    }
}

pub fn cache_path(path: &Path) -> &str {
    path.to_str().expect("trial cache path must be UTF-8")
}

pub fn checked<T, E: Display>(label: &str, result: Result<T, E>) -> Result<T, Failure> {
    result.map_err(|error| Failure::assert(label, error.to_string()))
}
