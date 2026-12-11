use std::{
    collections::{HashMap, HashSet},
    path::Path,
};

use indexmap::IndexMap;
use serde::Serialize;
use tiacore_core::path::is_safe_runner;
use tiacore_wire::{
    artifacts::{TiaArtifactAttestationV1, TiaArtifactId},
    ports::{BaselineBackend, GraphCommit, GraphCommitResult, GraphStore, StoredGraph},
    runtime_graph::{parse_runtime_graph, BaselineSource, TiaRuntimeGraph},
    TiaError,
};

use crate::{
    archive::read_artifact_archive,
    support::{id_text, io_error, now_ms, resolve},
    trust::{
        verify_artifact_attestation, TiaArtifactTrustPolicy, TiaArtifactTrustResult,
        VerifyArtifactInput,
    },
};

#[derive(Clone, Copy)]
pub struct ArtifactProviderContext<'a> {
    pub fingerprint: &'a str,
    pub root: Option<&'a Path>,
    pub runner: Option<&'a str>,
}

#[derive(Clone, Debug)]
pub struct TiaArtifactCandidate {
    pub attestation: Option<TiaArtifactAttestationV1>,
    pub graph: TiaRuntimeGraph,
    pub graph_sha256: Option<String>,
    pub group: Option<TiaArtifactId>,
    pub id: TiaArtifactId,
}

impl TiaArtifactCandidate {
    pub(crate) fn from_download(
        bytes: &[u8],
        context: ArtifactProviderContext<'_>,
        id: TiaArtifactId,
        group: Option<TiaArtifactId>,
    ) -> Option<Self> {
        let artifact = read_artifact_archive(bytes, context.runner)?;
        (artifact.graph.fingerprint == context.fingerprint).then_some(Self {
            attestation: artifact.attestation,
            graph: artifact.graph,
            graph_sha256: Some(artifact.graph_sha256),
            group,
            id,
        })
    }
}

pub trait ArtifactProvider {
    fn name(&self) -> &str;
    fn load(
        &self,
        context: ArtifactProviderContext<'_>,
    ) -> Result<Vec<TiaArtifactCandidate>, TiaError>;
}

pub struct PartitionMerge {
    pub graph: TiaRuntimeGraph,
    /// Positions of the fragments selected from the input slice.
    pub used: Vec<usize>,
}

/// The store or host supplies its graph-family merge using this port.
pub trait PartitionMerger {
    fn merge(&self, fragments: &[&TiaRuntimeGraph]) -> Option<PartitionMerge>;
}

impl<F> PartitionMerger for F
where
    F: Fn(&[&TiaRuntimeGraph]) -> Option<PartitionMerge>,
{
    fn merge(&self, fragments: &[&TiaRuntimeGraph]) -> Option<PartitionMerge> {
        self(fragments)
    }
}

pub struct RestoreArtifactsInput<'a> {
    pub cache_dir: &'a str,
    pub coverage_requested: bool,
    pub fingerprint: &'a str,
    pub log: bool,
    pub providers: &'a [&'a dyn ArtifactProvider],
    pub root: Option<&'a Path>,
    pub runner: Option<&'a str>,
    pub trust: Option<&'a TiaArtifactTrustPolicy>,
}

#[derive(Debug)]
pub struct RestoreKeeping {
    /// The local read can be reused when the restore did not try a commit.
    pub kept: Option<StoredGraph>,
    pub result: RestoreArtifactResult,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum RestoredArtifactId {
    Single(TiaArtifactId),
    Merged(Vec<TiaArtifactId>),
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoredArtifactTrust {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    pub reason: String,
}

#[derive(Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RestoreArtifactResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<RestoredArtifactId>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub reason: &'static str,
    pub restored: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub trust: Option<RestoredArtifactTrust>,
}

impl RestoreArtifactResult {
    fn skipped(reason: &'static str) -> Self {
        Self {
            artifact_id: None,
            provider: None,
            reason,
            restored: false,
            trust: None,
        }
    }
}

struct Trusted {
    candidate: TiaArtifactCandidate,
    trust: TiaArtifactTrustResult,
}

struct Chosen {
    graph: TiaRuntimeGraph,
    ids: RestoredArtifactId,
    trust: TiaArtifactTrustResult,
}

fn usable(graph: &TiaRuntimeGraph, input: &RestoreArtifactsInput<'_>) -> bool {
    graph.fingerprint == input.fingerprint
        && graph.complete
        && (!input.coverage_requested || graph.coverage_complete)
}

type MergeKey<'a> = (Option<&'a str>, i64, String, &'a str);

fn merge_sets<'a>(
    trusted: &'a [Trusted],
    mut reachable: impl FnMut(&TiaRuntimeGraph) -> bool,
) -> impl Iterator<Item = Vec<&'a Trusted>> {
    let mut groups: IndexMap<_, IndexMap<MergeKey<'a>, Vec<&'a Trusted>>> = IndexMap::new();
    for item in trusted {
        let graph = &item.candidate.graph;
        let Some(partition) = graph.partition.as_ref().filter(|_| reachable(graph)) else {
            continue;
        };
        let baseline = serde_json::to_string(&graph.baseline).expect("baseline is JSON data");
        let key = (
            partition.group.as_deref(),
            partition.total,
            baseline,
            graph.fingerprint.as_str(),
        );
        groups
            .entry(item.candidate.group.as_ref())
            .or_default()
            .entry(key)
            .or_default()
            .push(item);
    }
    groups.into_values().flat_map(IndexMap::into_values)
}

fn choose(
    trusted: Vec<Trusted>,
    input: &RestoreArtifactsInput<'_>,
    merger: &dyn PartitionMerger,
    mut reachable: impl FnMut(&TiaRuntimeGraph) -> bool,
) -> Option<Chosen> {
    if let Some(index) = trusted
        .iter()
        .position(|item| usable(&item.candidate.graph, input) && reachable(&item.candidate.graph))
    {
        let chosen = trusted.into_iter().nth(index)?;
        return Some(Chosen {
            graph: chosen.candidate.graph,
            ids: RestoredArtifactId::Single(chosen.candidate.id),
            trust: chosen.trust,
        });
    }
    for set in merge_sets(&trusted, reachable) {
        let fragments: Vec<_> = set.iter().map(|item| &item.candidate.graph).collect();
        let Some(merged) = merger
            .merge(&fragments)
            .filter(|merged| usable(&merged.graph, input))
        else {
            continue;
        };
        let used: HashSet<_> = merged.used.into_iter().collect();
        if used.is_empty() || used.iter().any(|index| *index >= set.len()) {
            continue;
        }
        let mut merged_items = set
            .iter()
            .enumerate()
            .filter(|(position, _)| used.contains(position))
            .map(|(_, item)| item);
        if let Some(first) = merged_items.next() {
            let ids = std::iter::once(first)
                .chain(merged_items)
                .map(|item| item.candidate.id.clone())
                .collect();
            return Some(Chosen {
                graph: merged.graph,
                ids: RestoredArtifactId::Merged(ids),
                trust: first.trust.clone(),
            });
        }
    }
    None
}

pub fn restore_graph(
    input: &RestoreArtifactsInput<'_>,
    store: &dyn GraphStore,
    baselines: &dyn BaselineBackend,
    merger: &dyn PartitionMerger,
) -> Result<RestoreArtifactResult, TiaError> {
    restore_graph_at(input, store, baselines, merger, now_ms())
}

/// Restores a graph using the supplied Unix time in milliseconds for trust decisions.
pub fn restore_graph_at(
    input: &RestoreArtifactsInput<'_>,
    store: &dyn GraphStore,
    baselines: &dyn BaselineBackend,
    merger: &dyn PartitionMerger,
    now: i64,
) -> Result<RestoreArtifactResult, TiaError> {
    Ok(restore_keeping_at(input, store, baselines, merger, now)?.result)
}

pub fn restore_keeping(
    input: &RestoreArtifactsInput<'_>,
    store: &dyn GraphStore,
    baselines: &dyn BaselineBackend,
    merger: &dyn PartitionMerger,
) -> Result<RestoreKeeping, TiaError> {
    restore_keeping_at(input, store, baselines, merger, now_ms())
}

fn restore_keeping_at(
    input: &RestoreArtifactsInput<'_>,
    store: &dyn GraphStore,
    baselines: &dyn BaselineBackend,
    merger: &dyn PartitionMerger,
    now: i64,
) -> Result<RestoreKeeping, TiaError> {
    if input.runner.is_some_and(|runner| !is_safe_runner(runner)) {
        return Err(TiaError::Invalid(
            "TIA artifact runner must be a safe relative path".into(),
        ));
    }
    let root = resolve(input.root, Path::new("")).map_err(|error| io_error(error.to_string()))?;
    let root = root
        .to_str()
        .ok_or_else(|| TiaError::Invalid("TIA artifact root is not UTF-8".into()))?;
    let local = store.read(input.cache_dir);
    if local
        .graph
        .as_ref()
        .is_some_and(|graph| usable(graph, input))
    {
        return Ok(RestoreKeeping {
            kept: Some(local),
            result: RestoreArtifactResult::skipped("compatible local graph exists"),
        });
    }

    let head = baselines.current_sha(root);
    let mut ancestry = HashMap::new();
    let mut reachable = |graph: &TiaRuntimeGraph| {
        graph.baseline.source == Some(BaselineSource::Filesystem)
            || head.as_ref().is_some_and(|head| {
                *ancestry
                    .entry(graph.baseline.sha.clone())
                    .or_insert_with(|| baselines.is_ancestor(root, &graph.baseline.sha, head))
            })
    };
    let context = ArtifactProviderContext {
        fingerprint: input.fingerprint,
        root: input.root,
        runner: input.runner,
    };
    let mut rejected_for_trust = false;
    let mut committing = false;
    for provider in input.providers {
        let Ok(candidates) = provider.load(context) else {
            continue;
        };
        let mut trusted = Vec::new();
        for candidate in candidates {
            // Providers can also construct graphs directly from host data.
            let valid = serde_json::to_value(&candidate.graph)
                .ok()
                .and_then(|value| parse_runtime_graph(&value))
                .is_some();
            if !valid {
                continue;
            }
            let trust = verify_artifact_attestation(VerifyArtifactInput {
                attestation: candidate.attestation.as_ref(),
                graph: &candidate.graph,
                graph_sha256: candidate.graph_sha256.as_deref(),
                now_ms: Some(now),
                policy: input.trust,
                runner: input.runner,
            });
            if !trust.trusted {
                rejected_for_trust = true;
                if input.log {
                    eprintln!(
                        "TIA rejected artifact {} from {}: {}.",
                        id_text(&candidate.id),
                        provider.name(),
                        trust.reason
                    );
                }
                continue;
            }
            if candidate.graph.fingerprint == input.fingerprint {
                trusted.push(Trusted { candidate, trust });
            }
        }
        let Some(chosen) = choose(trusted, input, merger, &mut reachable) else {
            continue;
        };
        committing = true;
        let Ok(commit) = store.commit(
            input.cache_dir,
            GraphCommit {
                expected: local.graph.clone(),
                expected_digest: local.digest.clone(),
                graph: chosen.graph,
                lock_timeout_ms: None,
                stale_lock_ms: None,
            },
        ) else {
            continue;
        };
        let result = match commit {
            GraphCommitResult::Conflict { graph } => RestoreArtifactResult::skipped(
                if graph.as_ref().is_some_and(|graph| usable(graph, input)) {
                    "compatible local graph won artifact restore race"
                } else {
                    "concurrent graph update prevented artifact restore"
                },
            ),
            GraphCommitResult::Committed { .. } | GraphCommitResult::Merged { .. } => {
                if input.log {
                    let ids = match &chosen.ids {
                        RestoredArtifactId::Single(id) => id_text(id),
                        RestoredArtifactId::Merged(ids) => {
                            ids.iter().map(id_text).collect::<Vec<_>>().join(", ")
                        }
                    };
                    println!("TIA restored artifact {ids} from {}.", provider.name());
                }
                RestoreArtifactResult {
                    artifact_id: Some(chosen.ids),
                    provider: Some(provider.name().to_owned()),
                    reason: "compatible artifact restored",
                    restored: true,
                    trust: Some(RestoredArtifactTrust {
                        key_id: chosen.trust.key_id,
                        reason: chosen.trust.reason,
                    }),
                }
            }
        };
        return Ok(RestoreKeeping { kept: None, result });
    }

    Ok(RestoreKeeping {
        kept: (!committing).then_some(local),
        result: RestoreArtifactResult::skipped(if rejected_for_trust {
            "no provider returned a trusted compatible artifact"
        } else {
            "no provider returned a compatible artifact"
        }),
    })
}
