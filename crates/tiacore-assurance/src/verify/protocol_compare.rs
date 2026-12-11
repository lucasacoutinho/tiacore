use std::collections::HashSet;

use tiacore_core::verdict::{suite_outcomes_equal, Guards, Outcome, SuitePhaseOutcomes};
use tiacore_scalar::{suite_outcome_agree, OUTCOME_FAILED, OUTCOME_PASSED, OUTCOME_UNKNOWN};
use tiacore_wire::{
    canonical::canonical_graph,
    protocol::TiaImpactGraph,
    verification::{
        TiaProtocolVerificationSnapshot, TiaSuiteOutcome, TiaVerificationIssueCode,
        TiaVerificationRunnerResult, VerificationUnit,
    },
};

use super::{
    issues::{listed, missed_failures, plural, verdict_result},
    protocol_selection::{audit_protocol_selection, plan_scope},
};

fn phase_outcomes(snapshot: &TiaProtocolVerificationSnapshot) -> SuitePhaseOutcomes {
    SuitePhaseOutcomes {
        scope: plan_scope(&snapshot.plan),
        executed: snapshot.executed_test_ids.clone(),
        outcomes: snapshot
            .suite_outcomes
            .iter()
            .map(|(id, outcome)| {
                let outcome = match outcome {
                    TiaSuiteOutcome::Failed => Outcome::Failed,
                    TiaSuiteOutcome::Passed => Outcome::Passed,
                    TiaSuiteOutcome::Unknown => Outcome::Unknown,
                };
                (id.clone(), outcome)
            })
            .collect(),
    }
}

fn outcome_code(phase: &SuitePhaseOutcomes, id: &str) -> u8 {
    match phase.outcomes.get(id) {
        Some(Outcome::Failed) => OUTCOME_FAILED,
        Some(Outcome::Passed) => OUTCOME_PASSED,
        Some(Outcome::Unknown) | None => OUTCOME_UNKNOWN,
    }
}

fn outcomes_agree(left: &SuitePhaseOutcomes, right: &SuitePhaseOutcomes) -> bool {
    let scope = |ids: &[String]| ids.iter().cloned().collect::<HashSet<_>>();
    let (left_scope, right_scope) = (scope(&left.scope), scope(&right.scope));
    let (left_ran, right_ran) = (scope(&left.executed), scope(&right.executed));
    let mentioned: HashSet<_> = left_scope
        .iter()
        .chain(&right_scope)
        .chain(&left_ran)
        .chain(&right_ran)
        .collect();
    suite_outcomes_equal(left, right)
        && mentioned.into_iter().all(|id| {
            suite_outcome_agree(
                left_ran.contains(id),
                outcome_code(left, id),
                left_scope.contains(id),
                right_ran.contains(id),
                outcome_code(right, id),
                right_scope.contains(id),
            )
        })
}

fn ordered_dependencies_equal(left: &TiaImpactGraph, right: &TiaImpactGraph) -> bool {
    left.observations == right.observations
        && left.suites.len() == right.suites.len()
        && left.suites.iter().zip(&right.suites).all(|(a, b)| {
            a.id == b.id
                && a.file == b.file
                && a.depends_on.as_deref().unwrap_or_default()
                    == b.depends_on.as_deref().unwrap_or_default()
        })
}

fn dependencies_equal(left: &TiaImpactGraph, right: &TiaImpactGraph) -> bool {
    ordered_dependencies_equal(left, right)
        || ordered_dependencies_equal(
            &canonical_graph(left.clone()),
            &canonical_graph(right.clone()),
        )
}

pub fn compare_protocol_snapshots(
    selective: &TiaProtocolVerificationSnapshot,
    full: &TiaProtocolVerificationSnapshot,
) -> TiaVerificationRunnerResult {
    let selection = audit_protocol_selection(selective, full);
    let left = phase_outcomes(selective);
    let right = phase_outcomes(full);
    let failures = missed_failures(
        &selective.executed_test_ids,
        &full.executed_test_ids,
        |id| full.suite_outcomes.get(id) == Some(&TiaSuiteOutcome::Failed),
    );
    let full_ran: HashSet<_> = full.executed_test_ids.iter().map(String::as_str).collect();
    let unrun: Vec<_> = right
        .scope
        .iter()
        .filter(|id| !full_ran.contains(id.as_str()))
        .cloned()
        .collect();
    let mut result = verdict_result(
        &full.runner,
        selection,
        Guards {
            selective_complete: selective.graph.complete,
            full_complete: full.graph.complete && unrun.is_empty(),
            outcomes_equal: outcomes_agree(&left, &right),
            dependencies_equal: dependencies_equal(&selective.graph, &full.graph),
            coverage_checked: false,
            coverage_equal: true,
        },
        &failures,
    );
    if full.graph.complete
        && !unrun.is_empty()
        && let Some(issue) = result.issues.iter_mut().find(|issue| {
            issue.code == TiaVerificationIssueCode::IncompleteGraph
                && issue.message.starts_with("full")
        })
    {
        issue.message = format!(
            "full phase did not run {} of its plan: {}",
            plural(unrun.len(), "suite"),
            listed(&unrun)
        );
    }
    result.unit = Some(VerificationUnit::Suite);
    result
}
