use std::{collections::BTreeMap, path::Path, sync::LazyLock};

use napi::{Env, Result, Unknown};
use napi_derive::napi;
use serde::Deserialize;
use serde_json::Value;
use tiacore_engine::lifecycle::RunObservations;
use tiacore_store::{
    merge, partitions, reconcile, segments,
    update::{self, GraphHeader, GraphUpdateInput},
    FileGraphStore,
};
use tiacore_wire::{
    ports::{GraphCommit, GraphStore},
    runtime_graph::{
        Baseline, CachedTestResult, CoverageRecord, CoverageTemplate, RuntimePartition,
        TestEdgeRecord, TiaRuntimeGraph,
    },
};

use crate::{decode, encode, encode_json, encode_optional_js, invalid, json_to_js, native_error};

pub(crate) static FILE_STORE: LazyLock<FileGraphStore> = LazyLock::new(FileGraphStore::new);

#[napi]
pub fn read_runtime_graph(cache_dir: String) -> Result<String> {
    encode_json(FILE_STORE.read(&cache_dir))
}

#[napi]
pub fn commit_runtime_graph(cache_dir: String, commit: String) -> Result<String> {
    let commit = decode_commit(&commit)?;
    encode_json(
        FILE_STORE
            .commit(&cache_dir, commit)
            .map_err(native_error)?,
    )
}

#[napi]
pub async fn read_runtime_graph_async(cache_dir: String) -> Result<String> {
    crate::blocking(move || encode_json(FILE_STORE.read(&cache_dir))).await
}

#[napi]
pub async fn commit_runtime_graph_async(cache_dir: String, commit: String) -> Result<String> {
    crate::blocking(move || {
        let commit = decode_commit(&commit)?;
        encode_json(
            FILE_STORE
                .commit(&cache_dir, commit)
                .map_err(native_error)?,
        )
    })
    .await
}

fn decode_commit(json: &str) -> Result<GraphCommit> {
    serde_json::from_str(json).map_err(|error| invalid(format!("graph commit: {error}")))
}

#[napi]
pub fn purge_runtime_graph(cache_dir: String) -> Result<()> {
    FILE_STORE.purge(&cache_dir).map_err(native_error)
}

#[napi]
pub fn graph_generation(graph: Value) -> Result<String> {
    segments::graph_generation(&decode(graph, "runtime graph")?).map_err(native_error)
}

#[napi]
pub fn merge_concurrent_graphs(
    env: &Env,
    expected: Option<Value>,
    current: Value,
    proposed: Value,
) -> Result<Option<Unknown<'_>>> {
    let expected = expected
        .map(|graph| decode(graph, "expected graph"))
        .transpose()?;
    encode_optional_js(
        env,
        reconcile::merge_concurrent_graphs(
            expected.as_ref(),
            &decode(current, "current graph")?,
            &decode(proposed, "proposed graph")?,
        ),
    )
}

#[napi]
pub fn merge_partitioned_fragments(env: &Env, fragments: Value) -> Result<Option<Unknown<'_>>> {
    let fragments = decode_partition_fragments(fragments)?;
    merge::merge_partitioned_fragments(&fragments)
        .map_err(native_error)?
        .map(|result| {
            json_to_js(
                env,
                serde_json::json!({ "graph": result.graph, "used": result.used }),
            )
        })
        .transpose()
}

fn decode_partition_fragments(mut fragments: Value) -> Result<Vec<TiaRuntimeGraph>> {
    if let Some(items) = fragments.as_array_mut() {
        for fragment in items {
            if let Some(index) = fragment
                .get_mut("partition")
                .and_then(|partition| partition.get_mut("index"))
                && let Some(number) = index.as_f64()
                && (number.fract() != 0.0 || number.abs() > 9_007_199_254_740_991.0)
            {
                *index = Value::from(0);
            }
        }
    }
    decode(fragments, "partitioned fragments")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ignores_fractional_partition_indexes_without_changing_used_positions() {
        let mut first = update::empty_graph();
        first.complete = false;
        first.partition = Some(RuntimePartition {
            group: None,
            index: 1,
            total: 2,
        });
        let mut second = first.clone();
        second.partition.as_mut().unwrap().index = 2;
        let mut fractional = serde_json::to_value(&first).unwrap();
        fractional["partition"]["index"] = serde_json::json!(1.5);
        let input = serde_json::json!([first, fractional, second]);
        let fragments = decode_partition_fragments(input).unwrap();
        let merged = merge::merge_partitioned_fragments(&fragments)
            .unwrap()
            .unwrap();
        assert_eq!(merged.used, vec![0, 2]);
    }
}

#[napi]
pub fn partition_group(
    baseline: Option<Value>,
    fingerprint: String,
    total: u32,
    requested: Option<String>,
) -> Result<String> {
    let baseline = baseline
        .map(|value| decode(value, "baseline"))
        .transpose()?;
    Ok(partitions::partition_group(
        baseline.as_ref(),
        &fingerprint,
        i64::from(total),
        requested.as_deref(),
    ))
}

#[napi]
pub fn partition_cache_dir(cache_dir: String, partition: Value) -> Result<String> {
    let path = partitions::partition_cache_dir(cache_dir, &decode(partition, "partition")?);
    path.into_os_string()
        .into_string()
        .map_err(|_| invalid("partition cache directory is not UTF-8"))
}

#[napi]
pub fn aggregate_local_partitions(
    env: &Env,
    cache_dir: String,
    partition: Value,
) -> Result<Option<Unknown<'_>>> {
    encode_optional_js(
        env,
        partitions::aggregate_local_partitions(
            &*FILE_STORE,
            &cache_dir,
            &decode(partition, "partition")?,
        )
        .map_err(native_error)?,
    )
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
pub(crate) struct ObservationsInput {
    collection_coverage: Option<BTreeMap<String, CoverageRecord>>,
    collection_files: Option<BTreeMap<String, Vec<String>>>,
    coverage_maps: BTreeMap<String, CoverageTemplate>,
    executed_files: Vec<String>,
    fallback_edges: BTreeMap<String, Vec<String>>,
    fully_executed_files: Vec<String>,
    present_files: Vec<String>,
    results: BTreeMap<String, CachedTestResult>,
    test_coverage: BTreeMap<String, CoverageRecord>,
    test_edges: BTreeMap<String, TestEdgeRecord>,
}

impl From<ObservationsInput> for RunObservations {
    fn from(input: ObservationsInput) -> Self {
        Self {
            collection_coverage: input.collection_coverage,
            collection_files: input.collection_files,
            coverage_maps: input.coverage_maps,
            executed_files: input.executed_files,
            fallback_edges: input.fallback_edges,
            fully_executed_files: input.fully_executed_files,
            present_files: input.present_files,
            results: input.results,
            test_coverage: input.test_coverage,
            test_edges: input.test_edges,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HeaderInput {
    baseline: Baseline,
    complete: bool,
    coverage_complete: bool,
    fingerprint: String,
    partition: Option<RuntimePartition>,
    updated_at: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PreviousGraph {
    baseline: Baseline,
    collection_coverage: BTreeMap<String, CoverageRecord>,
    collection_files: BTreeMap<String, Vec<String>>,
    complete: bool,
    coverage_complete: bool,
    coverage_maps: BTreeMap<String, CoverageTemplate>,
    edges: BTreeMap<String, Vec<String>>,
    fingerprint: String,
    #[serde(default)]
    partition: Option<RuntimePartition>,
    results: BTreeMap<String, CachedTestResult>,
    test_coverage: BTreeMap<String, CoverageRecord>,
    test_edges: BTreeMap<String, TestEdgeRecord>,
    updated_at: String,
}

impl From<PreviousGraph> for TiaRuntimeGraph {
    fn from(previous: PreviousGraph) -> Self {
        Self {
            baseline: previous.baseline,
            collection_coverage: previous.collection_coverage,
            collection_files: previous.collection_files,
            complete: previous.complete,
            coverage_complete: previous.coverage_complete,
            coverage_maps: previous.coverage_maps,
            edges: previous.edges,
            fingerprint: previous.fingerprint,
            partition: previous.partition,
            results: previous.results,
            schema: tiacore_wire::runtime_graph::GRAPH_SCHEMA_VERSION,
            test_coverage: previous.test_coverage,
            test_edges: previous.test_edges,
            updated_at: previous.updated_at,
        }
    }
}

#[derive(Deserialize)]
struct UpdateInput {
    #[serde(flatten)]
    observations: ObservationsInput,
    header: HeaderInput,
    previous: Option<PreviousGraph>,
    root: String,
}

#[napi]
pub fn update_runtime_graph(input: String) -> Result<String> {
    encode_json(update_runtime_graph_input(&input)?)
}

fn update_runtime_graph_input(input: &str) -> Result<TiaRuntimeGraph> {
    let input: UpdateInput = serde_json::from_str(input)
        .map_err(|error| invalid(format!("runtime graph update: {error}")))?;
    let previous = input.previous.map(TiaRuntimeGraph::from);
    let header = input.header;
    let observations = input.observations;
    Ok(update::update_runtime_graph(GraphUpdateInput {
        collection_coverage: observations.collection_coverage,
        collection_files: observations.collection_files,
        coverage_maps: observations.coverage_maps,
        executed_files: observations.executed_files,
        fallback_edges: observations.fallback_edges,
        fully_executed_files: observations.fully_executed_files,
        header: GraphHeader {
            baseline: header.baseline,
            complete: header.complete,
            coverage_complete: header.coverage_complete,
            fingerprint: header.fingerprint,
            partition: header.partition,
            updated_at: header.updated_at,
        },
        present_files: observations.present_files,
        previous: previous.as_ref(),
        results: observations.results,
        root: Path::new(&input.root),
        test_coverage: observations.test_coverage,
        test_edges: observations.test_edges,
    }))
}

#[napi]
pub fn empty_runtime_graph() -> Result<Value> {
    encode(update::empty_graph())
}

#[cfg(test)]
mod store_binding_tests {
    use super::*;
    use napi::bindgen_prelude::block_on;
    use serde_json::json;

    #[test]
    fn json_update_carries_forward_coverage_above_the_addon_value_limit() {
        let mut previous = encode(update::empty_graph()).unwrap();
        previous["schema"] = json!(0);
        previous["coverageMaps"]["map"] = json!({
            "b": {}, "branchMap": {}, "f": {}, "fnMap": {}, "s": {}, "statementMap": {}
        });
        previous["testCoverage"]["__proto__"] = json!({
            "src/a.ts": {"b": {}, "f": {}, "s": {}, "map": "map"}
        });
        let mut request = json!({
            "header": {
                "baseline": {"sha": "head", "workingTree": {}},
                "complete": true, "coverageComplete": true,
                "fingerprint": "coverage", "updatedAt": "2026-01-02T00:00:00.000Z"
            },
            "previous": previous,
            "root": "."
        });
        let count = 1_000_001;
        request["previous"]["coverageMaps"]["map"]["statementMap"]["metadata"] =
            Value::Array(vec![Value::Null; count]);
        let large_json = request.to_string();
        drop(request);

        let graph = update_runtime_graph_input(&large_json).unwrap();
        assert_eq!(graph.fingerprint, "coverage");
        assert_eq!(graph.test_coverage["__proto__"]["src/a.ts"].map, "map");
        assert_eq!(
            graph.coverage_maps["map"].statement_map["metadata"]
                .as_array()
                .unwrap()
                .len(),
            count
        );
    }

    #[test]
    fn asynchronous_store_round_trips_and_rejects_invalid_commits() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().to_str().unwrap().to_owned();
        let mut graph = encode(update::empty_graph()).unwrap();
        graph["edges"]["__proto__"] = json!(["src/a.ts"]);
        let missing: Value =
            serde_json::from_str(&block_on(read_runtime_graph_async(path.clone())).unwrap())
                .unwrap();
        assert_eq!(missing["graph"], Value::Null);
        let commit = json!({ "expected": null, "expectedDigest": null, "graph": graph });
        let result: Value = serde_json::from_str(
            &block_on(commit_runtime_graph_async(path.clone(), commit.to_string())).unwrap(),
        )
        .unwrap();
        assert_eq!(result["status"], "committed");
        let stored: Value =
            serde_json::from_str(&block_on(read_runtime_graph_async(path.clone())).unwrap())
                .unwrap();
        assert_eq!(stored["graph"], graph);
        assert!(stored["digest"].as_str().is_some());
        assert!(block_on(commit_runtime_graph_async(path, "{}".into())).is_err());
    }
}
