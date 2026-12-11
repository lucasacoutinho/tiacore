use std::collections::{HashMap, HashSet};

use tiacore_core::canonical::{cmp_utf16, sort_utf16};
use tiacore_wire::protocol::TiaImpactPlanMode;
use tiacore_wire::verification::{
    RunMode, TiaPhaseSnapshot, TiaVerificationAccuracy, TiaVerificationFallback,
    TiaVerificationIssue, TiaVerificationIssueCode as Code, TiaVerificationPerformance,
    TiaVerificationPhaseResult, TiaVerificationReceipt, TiaVerificationRunnerMetrics,
    TiaVerificationRunnerResult,
};

use super::{
    compare::compare_verification_snapshots, issues::issue,
    protocol_compare::compare_protocol_snapshots, selection_report::ratio,
};

#[derive(Clone, Debug)]
pub struct ExecutedPhase {
    pub duration: f64,
    pub snapshots: Vec<TiaPhaseSnapshot>,
    pub status: i32,
}

pub(super) struct Comparison {
    pub issues: Vec<TiaVerificationIssue>,
    pub runners: Vec<TiaVerificationRunnerResult>,
}

fn snapshot_runner(snapshot: &TiaPhaseSnapshot) -> &str {
    match snapshot {
        TiaPhaseSnapshot::Protocol(snapshot) => &snapshot.runner,
        TiaPhaseSnapshot::Runtime(snapshot) => &snapshot.runner,
    }
}

fn indexed<'a>(
    values: &'a [TiaPhaseSnapshot],
    issues: &mut Vec<TiaVerificationIssue>,
) -> HashMap<&'a str, &'a TiaPhaseSnapshot> {
    let mut by_runner = HashMap::new();
    for snapshot in values {
        let name = snapshot_runner(snapshot);
        match by_runner.entry(name) {
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(snapshot);
            }
            std::collections::hash_map::Entry::Occupied(_) => issues.push(issue(
                Code::DuplicateSnapshot,
                format!("phase produced more than one snapshot for {name}"),
                Some(name),
            )),
        }
    }
    by_runner
}

pub(super) fn compare_phases(
    selective: &[TiaPhaseSnapshot],
    full: &[TiaPhaseSnapshot],
) -> Comparison {
    let mut issues = Vec::new();
    let selective = indexed(selective, &mut issues);
    let full = indexed(full, &mut issues);
    let names: HashSet<_> = selective.keys().chain(full.keys()).copied().collect();
    let mut names: Vec<_> = names.into_iter().collect();
    names.sort_by(|a, b| cmp_utf16(a, b));
    if names.is_empty() {
        issues.push(issue(
            Code::SnapshotInvalid,
            "verification command did not produce any TIA snapshots",
            None,
        ));
    }
    let runners = names
        .into_iter()
        .map(|runner| {
            let result = match (selective.get(runner), full.get(runner)) {
                (Some(TiaPhaseSnapshot::Runtime(left)), Some(TiaPhaseSnapshot::Runtime(right))) => {
                    compare_verification_snapshots(left, right)
                }
                (
                    Some(TiaPhaseSnapshot::Protocol(left)),
                    Some(TiaPhaseSnapshot::Protocol(right)),
                ) => compare_protocol_snapshots(left, right),
                (left, right) => {
                    let (code, message) = match (left, right) {
                        (None, _) => (
                            Code::MissingSelectiveSnapshot,
                            format!("selective phase did not produce a snapshot for {runner}"),
                        ),
                        (_, None) => (
                            Code::MissingFullSnapshot,
                            format!("full phase did not produce a snapshot for {runner}"),
                        ),
                        _ => (
                            Code::SnapshotInvalid,
                            format!("{runner} wrote a different kind of snapshot in each phase"),
                        ),
                    };
                    TiaVerificationRunnerResult {
                        issues: vec![issue(code, message, Some(runner))],
                        runner: runner.into(),
                        selection: None,
                        unit: None,
                        verified: false,
                    }
                }
            };
            issues.extend(result.issues.iter().cloned());
            result
        })
        .collect();
    Comparison { issues, runners }
}

pub fn accuracy_receipt(runners: &[TiaVerificationRunnerResult]) -> TiaVerificationAccuracy {
    let mut executed = 0;
    let mut expected = 0;
    let mut missed = 0;
    let mut unnecessary = 0;
    for selection in runners
        .iter()
        .filter_map(|runner| runner.selection.as_ref())
    {
        executed += selection.executed_test_ids.len() as u64;
        expected += selection.expected_test_ids.len() as u64;
        missed += selection.missed_test_ids.len() as u64;
        unnecessary += selection.unnecessary_test_ids.len() as u64;
    }
    TiaVerificationAccuracy {
        executed_tests: executed,
        expected_tests: expected,
        false_negative_rate: ratio(missed, expected).unwrap_or(0.0),
        missed_tests: missed,
        precision: ratio(executed - unnecessary, executed),
        unnecessary_tests: unnecessary,
    }
}

fn metrics(snapshot: &TiaPhaseSnapshot) -> TiaVerificationRunnerMetrics {
    let (executed_tests, mode, reason, replayed_tests) = match snapshot {
        TiaPhaseSnapshot::Runtime(s) => (
            s.executed_test_ids.len(),
            s.plan.mode,
            &s.plan.reason,
            s.plan.replayed_tests,
        ),
        TiaPhaseSnapshot::Protocol(s) => (
            s.executed_test_ids.len(),
            if s.plan.mode == TiaImpactPlanMode::Full {
                RunMode::Record
            } else {
                RunMode::Replay
            },
            &s.plan.reason,
            s.plan.cached.len() as u64,
        ),
    };
    TiaVerificationRunnerMetrics {
        executed_tests: executed_tests as u64,
        mode,
        reason: reason.clone(),
        replayed_tests,
        runner: snapshot_runner(snapshot).into(),
    }
}

pub fn phase_result(phase: &ExecutedPhase) -> TiaVerificationPhaseResult {
    let metrics: Vec<_> = phase.snapshots.iter().map(metrics).collect();
    let mut runners = metrics.iter().map(|m| m.runner.clone()).collect::<Vec<_>>();
    sort_utf16(&mut runners);
    TiaVerificationPhaseResult {
        duration: phase.duration,
        metrics,
        runners,
        status: phase.status,
    }
}

pub fn performance_receipt(
    selective: &TiaVerificationPhaseResult,
    full: &TiaVerificationPhaseResult,
) -> TiaVerificationPerformance {
    let executed = |phase: &TiaVerificationPhaseResult| {
        phase.metrics.iter().map(|m| m.executed_tests).sum::<u64>()
    };
    let selective_executed_tests = executed(selective);
    let full_executed_tests = executed(full);
    TiaVerificationPerformance {
        duration_saved: full.duration - selective.duration,
        execution_reduction: ratio(selective_executed_tests, full_executed_tests)
            .map(|share| 1.0 - share),
        fallbacks: selective
            .metrics
            .iter()
            .filter(|m| m.mode == RunMode::Record)
            .map(|m| TiaVerificationFallback {
                reason: m.reason.clone(),
                runner: m.runner.clone(),
            })
            .collect(),
        full_executed_tests,
        selective_executed_tests,
        selective_replayed_tests: selective.metrics.iter().map(|m| m.replayed_tests).sum(),
        speedup: (selective.duration != 0.0).then(|| full.duration / selective.duration),
    }
}

pub fn format_summary(receipt: &TiaVerificationReceipt) -> String {
    let mut lines = vec![if receipt.success {
        "TIA verification succeeded".to_owned()
    } else {
        "TIA verification did not succeed".to_owned()
    }];
    lines.extend(receipt.issues.iter().map(|issue| match &issue.runner {
        Some(runner) => format!("{runner}: {}", issue.message),
        None => issue.message.clone(),
    }));
    lines.join("\n")
}
