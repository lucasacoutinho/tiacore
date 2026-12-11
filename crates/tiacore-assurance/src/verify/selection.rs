use std::collections::HashSet;

use tiacore_engine::plan::{
    protocol::UnknownChange,
    runtime::{plan_runtime_changes, RuntimePlanInput, RuntimePlanOptions},
};
use tiacore_wire::{
    runtime_graph::{CachedTestResult, CachedTestState, TiaRuntimeGraph},
    verification::{
        RunMode, RunPlanBaseline, RunPlanBaselineOrigin, TiaVerificationSelection,
        TiaVerificationSnapshot,
    },
};

use super::selection_report::selection_report;
use crate::sorted_unique;

fn runnable(result: &CachedTestResult) -> bool {
    result.state != CachedTestState::Skipped && !result.id.starts_with("module:")
}

fn evidence_graph(selective: &TiaRuntimeGraph, full: &TiaRuntimeGraph) -> TiaRuntimeGraph {
    let mut graph = full.clone();
    for (file, sources) in &selective.edges {
        let current = graph.edges.entry(file.clone()).or_default();
        *current = sorted_unique(current.drain(..).chain(sources.iter().cloned()));
    }
    for (id, edge) in &selective.test_edges {
        graph
            .test_edges
            .entry(id.clone())
            .and_modify(|current| {
                current.files =
                    sorted_unique(current.files.drain(..).chain(edge.files.iter().cloned()));
            })
            .or_insert_with(|| edge.clone());
    }
    for (id, result) in &mut graph.results {
        if runnable(result)
            && selective
                .results
                .get(id)
                .is_some_and(|test| test.state == CachedTestState::Failed)
        {
            result.state = CachedTestState::Failed;
        } else if result.state == CachedTestState::Failed {
            result.state = CachedTestState::Passed;
        }
    }
    graph
}

pub fn audit_verification_selection(
    selective: &TiaVerificationSnapshot,
    full: &TiaVerificationSnapshot,
) -> TiaVerificationSelection {
    let runnable: Vec<_> = full
        .graph
        .results
        .values()
        .filter(|test| runnable(test))
        .collect();
    let universe: HashSet<_> = runnable.iter().map(|test| test.id.as_str()).collect();
    let files: HashSet<_> = full
        .graph
        .results
        .values()
        .map(|test| test.file.as_str())
        .collect();
    let graph = evidence_graph(&selective.graph, &full.graph);
    let plan = plan_runtime_changes(
        &RuntimePlanInput {
            baseline: &RunPlanBaseline {
                artifact_id: None,
                origin: RunPlanBaselineOrigin::None,
                provider: None,
                reason: "verification".into(),
                sha: None,
                source: None,
            },
            coverage_requested: false,
            environment_matches: true,
            fingerprint: &full.graph.fingerprint,
            graph: Some(&graph),
            options: &RuntimePlanOptions {
                on_unknown_change: UnknownChange::Full,
                ..RuntimePlanOptions::default()
            },
            test_files: None,
        },
        &selective.plan.changed_files,
        |file| files.contains(file),
    );
    let executed = selective
        .executed_test_ids
        .iter()
        .map(String::as_str)
        .filter(|id| universe.contains(id))
        .collect();
    let expected = if selective.plan.mode == RunMode::Record || plan.mode == RunMode::Record {
        universe
    } else {
        let whole_files: HashSet<_> = plan
            .whole_test_files
            .iter()
            .chain(&selective.plan.whole_test_files)
            .map(String::as_str)
            .collect();
        plan.affected_test_ids
            .iter()
            .map(String::as_str)
            .filter(|id| universe.contains(id))
            .chain(
                runnable
                    .into_iter()
                    .filter(|test| whole_files.contains(test.file.as_str()))
                    .map(|test| test.id.as_str()),
            )
            .collect()
    };
    selection_report(&selective.plan.changed_files, &expected, &executed)
}
