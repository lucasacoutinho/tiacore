use serde::{Deserialize, Serialize};

use crate::{
    runtime_graph::{Baseline, TiaRuntimeGraph},
    TiaError,
};

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct StoredGraph {
    pub graph: Option<TiaRuntimeGraph>,
    pub digest: Option<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GraphCommit {
    pub expected: Option<TiaRuntimeGraph>,
    pub expected_digest: Option<String>,
    pub graph: TiaRuntimeGraph,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub lock_timeout_ms: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stale_lock_ms: Option<u64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(tag = "status", rename_all = "lowercase")]
pub enum GraphCommitResult {
    Committed { graph: TiaRuntimeGraph },
    Merged { graph: TiaRuntimeGraph },
    Conflict { graph: Option<TiaRuntimeGraph> },
}

pub trait GraphStore {
    /// Missing, unreadable, or stale data is reported as a cache miss.
    fn read(&self, cache_dir: &str) -> StoredGraph;
    fn commit(&self, cache_dir: &str, commit: GraphCommit) -> Result<GraphCommitResult, TiaError>;
    fn purge(&self, cache_dir: &str) -> Result<(), TiaError>;
}

pub trait BaselineBackend {
    fn capture(&self, root: &str, ignored_prefixes: &[String]) -> Option<Baseline>;
    fn changed_since(
        &self,
        root: &str,
        baseline: &Baseline,
        ignored_prefixes: &[String],
    ) -> Option<Vec<String>>;
    fn current_sha(&self, root: &str) -> Option<String>;
    fn is_ancestor(&self, root: &str, ancestor: &str, head: &str) -> bool;
}
