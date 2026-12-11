use tiacore_core::verdict::{compute_verdict, Guards, VerdictInput, VerdictIssue};
use tiacore_scalar::verdict_verified;
use tiacore_wire::verification::{
    TiaVerificationIssue, TiaVerificationIssueCode as Code, TiaVerificationRunnerResult,
    TiaVerificationSelection,
};

pub(super) fn issue(
    code: Code,
    message: impl Into<String>,
    runner: Option<&str>,
) -> TiaVerificationIssue {
    TiaVerificationIssue {
        code,
        differences: None,
        message: message.into(),
        runner: runner.map(str::to_owned),
    }
}

pub(super) fn listed(ids: &[String]) -> String {
    let mut list = ids[..ids.len().min(3)].join(", ");
    if ids.len() > 3 {
        list.push_str(&format!(" and {} more", ids.len() - 3));
    }
    list
}

pub(super) fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

pub(super) fn verdict_result(
    runner: &str,
    selection: TiaVerificationSelection,
    guards: Guards,
) -> TiaVerificationRunnerResult {
    let verdict = compute_verdict(&VerdictInput {
        expected: selection.expected_test_ids.clone(),
        executed: selection.executed_test_ids.clone(),
        guards,
    });
    let verified = verdict.verified
        && verdict_verified(
            verdict.missed.len() as u64,
            guards.selective_complete,
            guards.full_complete,
            guards.outcomes_equal,
            guards.dependencies_equal,
            guards.coverage_checked,
            guards.coverage_equal,
        );
    let issues = verdict
        .issues
        .into_iter()
        .map(|item| {
            let (code, message) = match item {
                VerdictIssue::SelectionMiss => (
                    Code::SelectionMiss,
                    format!(
                        "selective phase missed {}: {}",
                        plural(verdict.missed.len(), "required test"),
                        listed(&verdict.missed),
                    ),
                ),
                VerdictIssue::IncompleteSelectiveGraph => (
                    Code::IncompleteGraph,
                    "selective phase produced an incomplete graph".into(),
                ),
                VerdictIssue::IncompleteFullGraph => (
                    Code::IncompleteGraph,
                    "full phase produced an incomplete graph".into(),
                ),
                VerdictIssue::OutcomeMismatch => (
                    Code::OutcomeMismatch,
                    "selective and full phases produced different test outcomes".into(),
                ),
                VerdictIssue::DependencyMismatch => (
                    Code::DependencyMismatch,
                    "selective and full phases produced different dependency evidence".into(),
                ),
                VerdictIssue::CoverageMismatch => (
                    Code::CoverageMismatch,
                    "selective and full phases produced different reconstructed coverage evidence"
                        .into(),
                ),
            };
            issue(code, message, Some(runner))
        })
        .collect();
    TiaVerificationRunnerResult {
        issues,
        runner: runner.into(),
        selection: Some(selection),
        unit: None,
        verified,
    }
}
