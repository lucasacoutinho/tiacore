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

use crate::{decode, encode, encode_js, encode_optional_js, invalid, json_to_js, native_error};

pub(crate) static FILE_STORE: LazyLock<FileGraphStore> = LazyLock::new(FileGraphStore::new);

#[napi]
pub fn read_runtime_graph(env: &Env, cache_dir: String) -> Result<Unknown<'_>> {
    encode_js(env, FILE_STORE.read(&cache_dir))
}

#[napi]
pub fn commit_runtime_graph(env: &Env, cache_dir: String, commit: Value) -> Result<Unknown<'_>> {
    let commit: GraphCommit = decode(commit, "graph commit")?;
    encode_js(
        env,
        FILE_STORE
            .commit(&cache_dir, commit)
            .map_err(native_error)?,
    )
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
    let fragments: Vec<TiaRuntimeGraph> = decode(fragments, "partitioned fragments")?;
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
struct UpdateInput {
    #[serde(flatten)]
    observations: ObservationsInput,
    header: HeaderInput,
    previous: Option<TiaRuntimeGraph>,
    root: String,
}

#[napi]
pub fn update_runtime_graph(env: &Env, input: Value) -> Result<Unknown<'_>> {
    let input: UpdateInput = decode(input, "runtime graph update")?;
    let header = input.header;
    let observations = input.observations;
    encode_js(
        env,
        update::update_runtime_graph(GraphUpdateInput {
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
            previous: input.previous.as_ref(),
            results: observations.results,
            root: Path::new(&input.root),
            test_coverage: observations.test_coverage,
            test_edges: observations.test_edges,
        }),
    )
}

#[napi]
pub fn empty_runtime_graph() -> Result<Value> {
    encode(update::empty_graph())
}
