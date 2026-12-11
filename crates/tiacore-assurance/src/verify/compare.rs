use std::collections::{BTreeMap, HashSet};

use tiacore_core::{canonical::cmp_utf16, verdict::Guards};
use tiacore_wire::{
    runtime_graph::{CachedTestState, CoverageRecord, TiaRuntimeGraph},
    verification::{
        TiaCoverageCounterKind as Kind, TiaCoverageDifference, TiaVerificationIssueCode,
        TiaVerificationRunnerResult, TiaVerificationSnapshot,
    },
};

use super::{
    issues::{missed_failures, verdict_result},
    selection::audit_verification_selection,
};

type CoverageEvidence = BTreeMap<String, CoverageRecord>;
const COVERAGE_DIFFERENCE_LIMIT: usize = 8;

fn outcomes(graph: &TiaRuntimeGraph) -> BTreeMap<&str, (&str, &str, CachedTestState)> {
    graph
        .results
        .values()
        .map(|test| {
            (
                test.id.as_str(),
                (test.file.as_str(), test.full_name.as_str(), test.state),
            )
        })
        .collect()
}

fn same_paths(left: &[String], right: &[String]) -> bool {
    if left == right {
        return true;
    }
    if left.len() != right.len() {
        return false;
    }
    let mut left: Vec<_> = left.iter().collect();
    let mut right: Vec<_> = right.iter().collect();
    left.sort_unstable();
    right.sort_unstable();
    left == right
}

fn dependencies_equal(left: &TiaRuntimeGraph, right: &TiaRuntimeGraph) -> bool {
    left.edges.len() == right.edges.len()
        && left.edges.iter().all(|(file, sources)| {
            right
                .edges
                .get(file)
                .is_some_and(|other| same_paths(sources, other))
        })
        && left.test_edges.len() == right.test_edges.len()
        && left.test_edges.iter().all(|(id, edge)| {
            right.test_edges.get(id).is_some_and(|other| {
                edge.file == other.file && same_paths(&edge.files, &other.files)
            })
        })
}

fn coverage_evidence(graph: &TiaRuntimeGraph) -> CoverageEvidence {
    let mut evidence = graph.collection_coverage.clone();
    for hit in evidence.values_mut().flat_map(BTreeMap::values_mut) {
        for count in hit
            .b
            .values_mut()
            .flatten()
            .chain(hit.f.values_mut())
            .chain(hit.s.values_mut())
        {
            *count = i64::from(*count != 0);
        }
    }
    evidence
}

fn keys<'a, V>(left: &'a BTreeMap<String, V>, right: &'a BTreeMap<String, V>) -> Vec<&'a str> {
    let keys: HashSet<_> = left
        .keys()
        .chain(right.keys())
        .map(String::as_str)
        .collect();
    let mut keys: Vec<_> = keys.into_iter().collect();
    keys.sort_by(|a, b| cmp_utf16(a, b));
    keys
}

fn coverage_differences(
    left: &CoverageEvidence,
    right: &CoverageEvidence,
) -> Vec<TiaCoverageDifference> {
    let mut differences = Vec::new();
    let empty = BTreeMap::new();
    let empty_hits = tiacore_wire::runtime_graph::CoverageHits {
        b: BTreeMap::new(),
        f: BTreeMap::new(),
        s: BTreeMap::new(),
        map: String::new(),
    };
    for test_file in keys(left, right) {
        let left_files = left.get(test_file).unwrap_or(&empty);
        let right_files = right.get(test_file).unwrap_or(&empty);
        for source_file in keys(left_files, right_files) {
            let a = left_files.get(source_file).unwrap_or(&empty_hits);
            let b = right_files.get(source_file).unwrap_or(&empty_hits);
            for (kind, differs) in [
                (Kind::Branch, a.b != b.b),
                (Kind::Function, a.f != b.f),
                (Kind::Statement, a.s != b.s),
            ] {
                if differs {
                    differences.push(TiaCoverageDifference {
                        kind,
                        source_file: source_file.into(),
                        test_file: test_file.into(),
                    });
                    if differences.len() == COVERAGE_DIFFERENCE_LIMIT {
                        return differences;
                    }
                }
            }
        }
    }
    differences
}

pub fn compare_verification_snapshots(
    selective: &TiaVerificationSnapshot,
    full: &TiaVerificationSnapshot,
) -> TiaVerificationRunnerResult {
    let selection = audit_verification_selection(selective, full);
    let (left, right) = (&selective.graph, &full.graph);
    let full_outcomes = outcomes(right);
    let failures = missed_failures(
        &selective.executed_test_ids,
        &full.executed_test_ids,
        |id| {
            full_outcomes
                .get(id)
                .is_some_and(|(_, _, state)| *state == CachedTestState::Failed)
        },
    );
    let coverage_checked = left.coverage_complete || right.coverage_complete;
    let coverage = coverage_checked.then(|| (coverage_evidence(left), coverage_evidence(right)));
    let coverage_equal = coverage
        .as_ref()
        .is_none_or(|(a, b)| a == b && left.coverage_complete == right.coverage_complete);
    let mut result = verdict_result(
        &full.runner,
        selection,
        Guards {
            selective_complete: left.complete,
            full_complete: right.complete,
            outcomes_equal: outcomes(left) == full_outcomes,
            dependencies_equal: dependencies_equal(left, right),
            coverage_checked,
            coverage_equal,
        },
        &failures,
    );
    if let Some((left, right)) = coverage
        && let Some(issue) = result
            .issues
            .iter_mut()
            .find(|issue| issue.code == TiaVerificationIssueCode::CoverageMismatch)
    {
        issue.differences = Some(coverage_differences(&left, &right));
    }
    result
}
