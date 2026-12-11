use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
};

use tiacore_artifacts::restore::{
    restore_keeping, ArtifactProvider, PartitionMerge, RestoreArtifactResult,
    RestoreArtifactsInput, RestoredArtifactId,
};
use tiacore_artifacts::trust::TiaArtifactTrustPolicy;
use tiacore_core::canonical::cmp_utf16;
use tiacore_store::{
    merge::merge_partitioned_fragments,
    update::{update_runtime_graph, GraphHeader, GraphUpdateInput},
};
use tiacore_wire::{
    ports::{BaselineBackend, GraphCommit, GraphCommitResult, GraphStore},
    runtime_graph::{
        Baseline, CachedTestResult, CoverageRecord, CoverageTemplate, RuntimePartition,
        TestEdgeRecord, TiaRuntimeGraph,
    },
    verification::{RunMode, RunPlanArtifactId, RunPlanBaseline, RunPlanBaselineOrigin},
    TiaError,
};

use crate::{
    host_path::resolve_path,
    plan::runtime::{
        changes_unavailable_plan, gate_runtime_plan, plan_runtime_changes, RunPlan,
        RuntimePlanInput, RuntimePlanOptions,
    },
    plural, sorted_unique, timestamp,
};

#[derive(Clone, Debug)]
pub struct ProjectSnapshot {
    pub baseline: Option<Baseline>,
    pub fingerprint: String,
}

pub fn snapshot_project(
    baselines: &dyn BaselineBackend,
    root: &str,
    ignored_prefixes: &[String],
    fingerprint: String,
) -> ProjectSnapshot {
    ProjectSnapshot {
        baseline: baselines.capture(root, ignored_prefixes),
        fingerprint,
    }
}

pub struct ArtifactRestoreOptions<'a> {
    pub log: bool,
    pub providers: &'a [&'a dyn ArtifactProvider],
    pub runner: Option<&'a str>,
    pub trust: Option<&'a TiaArtifactTrustPolicy>,
}

pub struct BeginRunInput<'a> {
    pub cache_dir: &'a str,
    pub coverage_requested: bool,
    pub ignored_prefixes: &'a [String],
    pub options: &'a RuntimePlanOptions,
    pub partitioned: bool,
    pub restore: Option<ArtifactRestoreOptions<'a>>,
    pub root: &'a str,
    pub snapshot: ProjectSnapshot,
    pub test_files: Option<&'a [String]>,
    pub write_cache_dir: Option<&'a str>,
}

pub struct BegunRun {
    pub cache_dir: String,
    pub graph: Option<TiaRuntimeGraph>,
    pub graph_digest: Option<String>,
    pub ignored_prefixes: Vec<String>,
    pub plan: RunPlan,
    pub root: String,
    pub snapshot: ProjectSnapshot,
}

fn plan_baseline(
    graph: Option<&TiaRuntimeGraph>,
    restore: Option<RestoreArtifactResult>,
    partitioned: bool,
    fresh: bool,
) -> RunPlanBaseline {
    let mut baseline = RunPlanBaseline {
        artifact_id: None,
        origin: RunPlanBaselineOrigin::None,
        provider: None,
        reason: "no local graph found".into(),
        sha: None,
        source: None,
    };
    if partitioned {
        baseline.reason = "partitioned run records an isolated graph fragment".into();
        return baseline;
    }
    if let Some(reason) = restore
        .as_ref()
        .map(|value| value.reason)
        .or_else(|| fresh.then_some("fresh graph requested"))
    {
        baseline.reason = reason.into();
    } else if graph.is_some() {
        baseline.reason = "local graph loaded".into();
    }
    if let Some(graph) = graph {
        baseline.origin = RunPlanBaselineOrigin::Local;
        baseline.sha = (!graph.baseline.sha.is_empty()).then(|| graph.baseline.sha.clone());
        baseline.source = graph.baseline.source;
        if let Some(restore) = restore {
            if restore.restored {
                baseline.origin = RunPlanBaselineOrigin::Artifact;
            }
            baseline.provider = restore.provider;
            baseline.artifact_id = restore.artifact_id.map(|id| match id {
                RestoredArtifactId::Single(id) => RunPlanArtifactId::Single(id),
                RestoredArtifactId::Merged(ids) => RunPlanArtifactId::Multiple(ids),
            });
        }
    }
    baseline
}

fn merge_artifact_partitions(fragments: &[&TiaRuntimeGraph]) -> Option<PartitionMerge> {
    let fragments: Vec<_> = fragments.iter().map(|graph| (*graph).clone()).collect();
    let merged = merge_partitioned_fragments(&fragments).ok().flatten()?;
    Some(PartitionMerge {
        graph: merged.graph,
        used: merged.used,
    })
}

pub fn begin_run(
    input: BeginRunInput<'_>,
    store: &dyn GraphStore,
    baselines: &dyn BaselineBackend,
) -> Result<BegunRun, TiaError> {
    let write_cache_dir = input.write_cache_dir.unwrap_or(input.cache_dir);
    let mut restore = None;
    let mut kept = None;
    if input.options.fresh {
        store.purge(write_cache_dir)?;
    } else if !input.partitioned
        && let Some(configured) = input.restore
    {
        let outcome = restore_keeping(
            &RestoreArtifactsInput {
                cache_dir: input.cache_dir,
                coverage_requested: input.coverage_requested,
                fingerprint: &input.snapshot.fingerprint,
                root: Some(Path::new(input.root)),
                log: configured.log,
                providers: configured.providers,
                runner: configured.runner,
                trust: configured.trust,
            },
            store,
            baselines,
            &merge_artifact_partitions,
        )?;
        restore = Some(outcome.result);
        if write_cache_dir == input.cache_dir {
            kept = outcome.kept;
        }
    }
    let stored = kept.unwrap_or_else(|| store.read(write_cache_dir));
    let baseline = plan_baseline(
        stored.graph.as_ref(),
        restore,
        input.partitioned,
        input.options.fresh,
    );
    let graph = if input.partitioned {
        None
    } else {
        stored.graph.as_ref()
    };
    let plan_input = RuntimePlanInput {
        baseline: &baseline,
        coverage_requested: input.coverage_requested,
        environment_matches: true,
        fingerprint: &input.snapshot.fingerprint,
        graph,
        options: input.options,
        test_files: input.test_files,
    };
    let plan = match gate_runtime_plan(&plan_input) {
        Some(plan) => plan,
        None => match baselines.changed_since(
            input.root,
            &graph.expect("admitted graph").baseline,
            input.ignored_prefixes,
        ) {
            Some(changes) => plan_runtime_changes(&plan_input, &changes, |file| {
                Path::new(&resolve_path(input.root, file)).exists()
            }),
            None => changes_unavailable_plan(&plan_input),
        },
    };
    Ok(BegunRun {
        cache_dir: write_cache_dir.to_owned(),
        graph: stored.graph,
        graph_digest: stored.digest,
        ignored_prefixes: input.ignored_prefixes.to_vec(),
        plan,
        root: input.root.to_owned(),
        snapshot: input.snapshot,
    })
}

#[derive(Clone, Copy, Debug)]
pub struct RunStamp {
    pub complete: bool,
    pub coverage_complete: bool,
}

impl Default for RunStamp {
    fn default() -> Self {
        Self {
            complete: true,
            coverage_complete: false,
        }
    }
}

#[derive(Default)]
pub struct RunObservations {
    pub collection_coverage: Option<BTreeMap<String, CoverageRecord>>,
    pub collection_files: Option<BTreeMap<String, Vec<String>>>,
    pub coverage_maps: BTreeMap<String, CoverageTemplate>,
    pub executed_files: Vec<String>,
    pub fallback_edges: BTreeMap<String, Vec<String>>,
    pub fully_executed_files: Vec<String>,
    pub present_files: Vec<String>,
    pub results: BTreeMap<String, CachedTestResult>,
    pub test_coverage: BTreeMap<String, CoverageRecord>,
    pub test_edges: BTreeMap<String, TestEdgeRecord>,
}

pub struct CommitRunInput<'a> {
    pub fingerprint: String,
    pub run: &'a BegunRun,
    pub stamp: RunStamp,
    pub partition: Option<RuntimePartition>,
    pub update: RunObservations,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum CommitSkipped {
    FingerprintChanged,
    BaselineUnavailable,
    FilesChanged { changed: Vec<String> },
    SelectionUnobserved { missing: Vec<String> },
    Conflict,
}

#[derive(Debug, PartialEq)]
pub enum CommitOutcome {
    Committed(Box<TiaRuntimeGraph>),
    Skipped(CommitSkipped),
}

pub fn skipped_commit_message(skipped: &CommitSkipped) -> String {
    let listed = |items: &[String]| {
        let mut text = items[..items.len().min(10)].join(", ");
        if items.len() > 10 {
            text.push_str(", …");
        }
        text
    };
    match skipped {
        CommitSkipped::BaselineUnavailable => {
            "TIA graph was not updated because the Git baseline is unavailable.".into()
        }
        CommitSkipped::Conflict => {
            "TIA graph was not updated because another process committed a conflicting graph."
                .into()
        }
        CommitSkipped::FingerprintChanged => {
            "TIA graph was not updated because project structure changed during the run.".into()
        }
        CommitSkipped::FilesChanged { changed } => {
            let mut message =
                "TIA graph was not updated because project files changed during the run."
                    .to_owned();
            if !changed.is_empty() {
                message.push_str(&format!(" Changed: {}.", listed(changed)));
            }
            message
        }
        CommitSkipped::SelectionUnobserved { missing } => {
            let tests = plural(missing.len(), "selected test");
            let object = if missing.len() == 1 { "it" } else { "them" };
            format!("TIA graph was not updated because {tests} reported no result; the next run selects {object} again. Missing: {}.", listed(missing))
        }
    }
}

fn unobserved_selection(plan: &RunPlan, update: &RunObservations) -> Vec<String> {
    let Some(graph) = plan.graph.as_ref().filter(|_| plan.mode == RunMode::Replay) else {
        return Vec::new();
    };
    let affected: HashSet<_> = plan.affected_test_ids.iter().collect();
    let whole: HashSet<_> = plan.whole_test_files.iter().collect();
    let executed: HashSet<_> = update.fully_executed_files.iter().collect();
    let mut missing: Vec<_> = graph
        .results
        .values()
        .filter(|result| {
            (affected.contains(&result.id) || whole.contains(&result.file))
                && !update.results.contains_key(&result.id)
                && !executed.contains(&result.file)
        })
        .collect();
    missing.sort_by(|a, b| cmp_utf16(&a.id, &b.id));
    missing
        .into_iter()
        .map(|result| result.full_name.clone())
        .collect()
}

pub fn commit_run(
    input: CommitRunInput<'_>,
    store: &dyn GraphStore,
    baselines: &dyn BaselineBackend,
) -> Result<CommitOutcome, TiaError> {
    commit_run_with_clock(input, store, baselines, timestamp)
}

pub(crate) fn commit_run_with_clock(
    input: CommitRunInput<'_>,
    store: &dyn GraphStore,
    baselines: &dyn BaselineBackend,
    clock: impl FnOnce() -> String,
) -> Result<CommitOutcome, TiaError> {
    let run = input.run;
    let skip = |reason| Ok(CommitOutcome::Skipped(reason));
    if input.fingerprint != run.snapshot.fingerprint {
        return skip(CommitSkipped::FingerprintChanged);
    }
    let Some(baseline) = baselines.capture(&run.root, &run.ignored_prefixes) else {
        return skip(CommitSkipped::BaselineUnavailable);
    };
    if run.snapshot.baseline.as_ref() != Some(&baseline) {
        let changed = run
            .snapshot
            .baseline
            .as_ref()
            .map_or_else(Vec::new, |before| {
                sorted_unique(
                    before
                        .working_tree
                        .keys()
                        .chain(baseline.working_tree.keys())
                        .filter(|file| {
                            before.working_tree.get(*file) != baseline.working_tree.get(*file)
                        })
                        .cloned(),
                )
            });
        return skip(CommitSkipped::FilesChanged { changed });
    }
    let missing = unobserved_selection(&run.plan, &input.update);
    if !missing.is_empty() {
        return skip(CommitSkipped::SelectionUnobserved { missing });
    }
    let update = input.update;
    let graph = update_runtime_graph(GraphUpdateInput {
        collection_coverage: update.collection_coverage,
        collection_files: update.collection_files,
        coverage_maps: update.coverage_maps,
        executed_files: update.executed_files,
        fallback_edges: update.fallback_edges,
        fully_executed_files: update.fully_executed_files,
        header: GraphHeader {
            baseline,
            complete: input.stamp.complete && input.partition.is_none(),
            coverage_complete: input.stamp.coverage_complete,
            fingerprint: input.fingerprint,
            partition: input.partition,
            updated_at: clock(),
        },
        present_files: update.present_files,
        previous: run
            .plan
            .graph
            .as_ref()
            .filter(|_| run.plan.mode == RunMode::Replay),
        results: update.results,
        root: Path::new(&run.root),
        test_coverage: update.test_coverage,
        test_edges: update.test_edges,
    });
    let outcome = store.commit(
        &run.cache_dir,
        GraphCommit {
            expected: run.graph.clone(),
            expected_digest: run.graph_digest.clone(),
            graph,
            lock_timeout_ms: None,
            stale_lock_ms: None,
        },
    )?;
    match outcome {
        GraphCommitResult::Committed { graph } | GraphCommitResult::Merged { graph } => {
            Ok(CommitOutcome::Committed(Box::new(graph)))
        }
        GraphCommitResult::Conflict { .. } => skip(CommitSkipped::Conflict),
    }
}
