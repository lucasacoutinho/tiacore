use std::collections::HashSet;

use tiacore_engine::plan::protocol::{create_impact_plan, ExecutionPolicy, ImpactPlanInput};
use tiacore_wire::{
    canonical::{canonical_graph, invalidator_key, observation_key},
    protocol::{TiaImpactGraph, TiaImpactPlan, TiaImpactPlanMode},
    verification::{TiaProtocolVerificationSnapshot, TiaVerificationSelection},
};

use super::selection_report::selection_report;
use crate::sorted_unique;

pub fn plan_scope(plan: &TiaImpactPlan) -> Vec<String> {
    sorted_unique(plan.selected.iter().chain(&plan.cached).cloned())
}

fn union_by<'a, T: Clone + 'a>(
    items: impl IntoIterator<Item = &'a T>,
    key: impl Fn(&T) -> String,
) -> Vec<T> {
    let mut seen = HashSet::new();
    items
        .into_iter()
        .filter(|item| seen.insert(key(item)))
        .cloned()
        .collect()
}

fn evidence_graph(selective: &TiaImpactGraph, full: &TiaImpactGraph) -> TiaImpactGraph {
    let known: HashSet<_> = full.suites.iter().map(|suite| suite.id.as_str()).collect();
    canonical_graph(TiaImpactGraph {
        invalidators: Some(union_by(
            selective
                .invalidators
                .iter()
                .flatten()
                .chain(full.invalidators.iter().flatten()),
            invalidator_key,
        )),
        known_sources: Some(sorted_unique(
            selective
                .known_sources
                .iter()
                .flatten()
                .chain(full.known_sources.iter().flatten())
                .cloned(),
        )),
        observations: union_by(
            selective
                .observations
                .iter()
                .filter(|item| known.contains(item.suite_id.as_str()))
                .chain(&full.observations),
            observation_key,
        ),
        ..full.clone()
    })
}

fn expected_suites(
    selective: &TiaProtocolVerificationSnapshot,
    full: &TiaProtocolVerificationSnapshot,
    scope: &[String],
) -> Vec<String> {
    if selective.plan.mode == TiaImpactPlanMode::Full {
        return scope.to_vec();
    }
    let graph = serde_json::to_value(evidence_graph(&selective.graph, &full.graph))
        .expect("protocol graph is JSON data");
    create_impact_plan(ImpactPlanInput {
        catalog: &full.graph.suites,
        changes: &selective.plan.changed_files,
        current_environment_fingerprint: &full.graph.environment_fingerprint,
        current_fingerprint: &full.graph.fingerprint,
        graph: Some(&graph),
        policy: &ExecutionPolicy {
            allowed_suites: Some(scope.to_vec()),
            ..ExecutionPolicy::default()
        },
    })
    .map_or_else(|_| scope.to_vec(), |plan| plan.selected)
}

pub fn audit_protocol_selection(
    selective: &TiaProtocolVerificationSnapshot,
    full: &TiaProtocolVerificationSnapshot,
) -> TiaVerificationSelection {
    let scope = plan_scope(&full.plan);
    let in_scope: HashSet<_> = scope.iter().map(String::as_str).collect();
    let expected = expected_suites(selective, full, &scope);
    let expected = expected
        .iter()
        .map(String::as_str)
        .filter(|id| in_scope.contains(id))
        .collect();
    let executed = selective
        .executed_test_ids
        .iter()
        .map(String::as_str)
        .filter(|id| in_scope.contains(id))
        .collect();
    selection_report(&selective.plan.changed_files, &expected, &executed)
}
