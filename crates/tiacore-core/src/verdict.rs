use crate::indexed::{contains, Interner};
use std::collections::HashMap;
use vstd::prelude::*;

verus! {

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum Outcome {
    Passed,
    Failed,
    Unknown,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum VerdictIssue {
    SelectionMiss,
    IncompleteSelectiveGraph,
    IncompleteFullGraph,
    OutcomeMismatch,
    DependencyMismatch,
    CoverageMismatch,
}

#[derive(Clone, Copy, Debug)]
pub struct Guards {
    pub selective_complete: bool,
    pub full_complete: bool,
    pub outcomes_equal: bool,
    pub dependencies_equal: bool,
    pub coverage_checked: bool,
    pub coverage_equal: bool,
}

impl Guards {
    pub open spec fn pass(self) -> bool {
        self.selective_complete && self.full_complete && self.outcomes_equal
            && self.dependencies_equal && (!self.coverage_checked || self.coverage_equal)
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct Verdict<T = String> {
    /// The selection-miss issue uses this list as its payload.
    pub missed: Vec<T>,
    pub issues: Vec<VerdictIssue>,
    pub verified: bool,
}

pub open spec fn absent_from(executed: Seq<usize>) -> spec_fn(usize) -> bool {
    |id: usize| !executed.contains(id)
}

pub open spec fn ran_every_expected(expected: Seq<usize>, executed: Seq<usize>) -> bool {
    forall |id: usize| #[trigger] expected.contains(id) ==> executed.contains(id)
}

pub proof fn missed_iff(expected: Seq<usize>, executed: Seq<usize>)
    ensures (expected.filter(absent_from(executed)).len() == 0)
        == ran_every_expected(expected, executed)
{
    let predicate = absent_from(executed);
    let missed = expected.filter(predicate);
    if missed.len() == 0 {
        assert forall |id: usize| #[trigger] expected.contains(id) implies executed.contains(id) by {
            if !executed.contains(id) {
                let i = choose |i: int| 0 <= i < expected.len() && expected[i] == id;
                expected.lemma_filter_contains(predicate, i);
            }
        }
    } else {
        assert(missed.contains(missed[0]));
        expected.lemma_filter_contains_rev(predicate, missed[0]);
        expected.lemma_filter_pred(predicate, 0);
        assert(!ran_every_expected(expected, executed));
    }
}

pub proof fn verified_iff(
    expected: Seq<usize>, executed: Seq<usize>, guards: Guards, verdict: &Verdict<usize>,
)
    requires
        verdict.missed@ == expected.filter(absent_from(executed)),
        verdict.verified == (verdict.missed@.len() == 0 && guards.pass()),
    ensures verdict.verified == (ran_every_expected(expected, executed)
        && guards.selective_complete && guards.full_complete && guards.outcomes_equal
        && guards.dependencies_equal && (guards.coverage_checked ==> guards.coverage_equal))
{
    missed_iff(expected, executed);
}

pub proof fn miss_fails(
    expected: Seq<usize>, executed: Seq<usize>, guards: Guards, verdict: &Verdict<usize>, id: usize,
)
    requires
        verdict.missed@ == expected.filter(absent_from(executed)),
        verdict.verified == (verdict.missed@.len() == 0 && guards.pass()),
        expected.contains(id), !executed.contains(id),
    ensures !verdict.verified
{
    verified_iff(expected, executed, guards, verdict);
}

pub fn compute_indexed_verdict(
    expected: &[usize], executed: &[usize], guards: Guards,
) -> (verdict: Verdict<usize>)
    ensures
        verdict.missed@ == expected@.filter(absent_from(executed@)),
        verdict.verified == (verdict.missed@.len() == 0 && guards.pass()),
        verdict.verified == (verdict.issues@.len() == 0),
        verdict.verified == (ran_every_expected(expected@, executed@) && guards.pass()),
{
    let mut missed = Vec::new();
    let mut i = 0;
    while i < expected.len()
        invariant
            i <= expected@.len(),
            missed@ == expected@.take(i as int).filter(absent_from(executed@)),
        decreases expected.len() - i,
    {
        let ghost previous = missed@;
        let id = expected[i];
        let omitted = !contains(executed, id);
        assert(omitted == !executed@.contains(id));
        if omitted {
            missed.push(id);
            assert(missed@ == previous.push(id));
        } else {
            assert(missed@ == previous);
        }
        proof {
            let prefix = expected@.take(i as int + 1);
            assert(prefix.drop_last() =~= expected@.take(i as int));
            assert(prefix.last() == expected@[i as int]);
            reveal(Seq::filter);
            assert(prefix.filter(absent_from(executed@)) ==
                if !executed@.contains(prefix.last()) {
                    prefix.drop_last().filter(absent_from(executed@)).push(prefix.last())
                } else {
                    prefix.drop_last().filter(absent_from(executed@))
                });
            assert(missed@ == if omitted { previous.push(id) } else { previous });
        }
        i += 1;
    }
    assert(expected@.take(i as int) =~= expected@);
    let mut issues = Vec::new();
    if !missed.is_empty() {
        issues.push(VerdictIssue::SelectionMiss);
    }
    if !guards.selective_complete {
        issues.push(VerdictIssue::IncompleteSelectiveGraph);
    }
    if !guards.full_complete {
        issues.push(VerdictIssue::IncompleteFullGraph);
    }
    if !guards.outcomes_equal {
        issues.push(VerdictIssue::OutcomeMismatch);
    }
    if !guards.dependencies_equal {
        issues.push(VerdictIssue::DependencyMismatch);
    }
    if guards.coverage_checked && !guards.coverage_equal {
        issues.push(VerdictIssue::CoverageMismatch);
    }
    let verdict = Verdict { verified: issues.is_empty(), issues, missed };
    proof { verified_iff(expected@, executed@, guards, &verdict); }
    verdict
}

#[derive(Clone, Copy, Debug, Default)]
pub struct SuiteObservation {
    pub in_scope: bool,
    /// Executed suites with a missing outcome use `Some(Outcome::Unknown)`.
    pub ran: Option<Outcome>,
}

impl SuiteObservation {
    pub open spec fn effective(self) -> Option<Outcome> {
        if self.ran is Some {
            self.ran
        } else if self.in_scope {
            Some(Outcome::Passed)
        } else {
            None
        }
    }

    fn effective_outcome(self) -> (result: Option<Outcome>)
        ensures result == self.effective()
    {
        match self.ran {
            Some(outcome) => Some(outcome),
            None if self.in_scope => Some(Outcome::Passed),
            None => None,
        }
    }
}

pub open spec fn outcomes_agree(left: SuiteObservation, right: SuiteObservation) -> bool {
    &&& left.effective() == right.effective()
    &&& left.effective() != Some(Outcome::Unknown)
}

pub open spec fn phase_outcomes_agree(phases: Seq<(SuiteObservation, SuiteObservation)>) -> bool {
    forall |i: int| 0 <= i < phases.len() ==> outcomes_agree((#[trigger] phases[i]).0, phases[i].1)
}

pub proof fn verified_unselected_passes(
    verdict: &Verdict<usize>, guards: Guards, phases: Seq<(SuiteObservation, SuiteObservation)>, i: int,
)
    requires
        verdict.verified == (verdict.missed@.len() == 0 && guards.pass()), verdict.verified,
        guards.outcomes_equal == phase_outcomes_agree(phases),
        0 <= i < phases.len(), phases[i].0.ran is None,
        phases[i].0.in_scope || phases[i].1.in_scope || phases[i].1.ran is Some,
    ensures phases[i].0.in_scope, phases[i].1.effective() == Some(Outcome::Passed)
{
    assert(outcomes_agree(phases[i].0, phases[i].1));
}

pub proof fn unknown_never_agrees(left: SuiteObservation, right: SuiteObservation)
    requires left.effective() == Some(Outcome::Unknown) || right.effective() == Some(Outcome::Unknown)
    ensures !outcomes_agree(left, right)
{}

pub proof fn unselected_failure_detected(selective: SuiteObservation, full: SuiteObservation)
    requires selective.ran is None, full.effective() == Some(Outcome::Failed)
    ensures !outcomes_agree(selective, full)
{}

pub fn indexed_suite_outcomes_equal(phases: &[(SuiteObservation, SuiteObservation)]) -> (equal: bool)
    ensures equal == phase_outcomes_agree(phases@)
{
    let mut i = 0;
    while i < phases.len()
        invariant
            i <= phases@.len(),
            forall |j: int| 0 <= j < i ==> outcomes_agree((#[trigger] phases@[j]).0, phases@[j].1),
        decreases phases.len() - i,
    {
        let (left, right) = phases[i];
        let a = left.effective_outcome();
        let b = right.effective_outcome();
        if !matches!((a, b), (None, None)
            | (Some(Outcome::Passed), Some(Outcome::Passed))
            | (Some(Outcome::Failed), Some(Outcome::Failed))) {
            assert(!outcomes_agree(phases@[i as int].0, phases@[i as int].1));
            return false;
        }
        i += 1;
    }
    true
}

} // verus!

#[derive(Debug)]
pub struct VerdictInput {
    pub expected: Vec<String>,
    pub executed: Vec<String>,
    pub guards: Guards,
}

pub fn compute_verdict(input: &VerdictInput) -> Verdict {
    let mut ids = Interner::default();
    let expected: Vec<_> = input.expected.iter().map(|id| ids.id(id)).collect();
    let executed: Vec<_> = input.executed.iter().map(|id| ids.id(id)).collect();
    let verdict = compute_indexed_verdict(&expected, &executed, input.guards);
    Verdict {
        missed: verdict
            .missed
            .into_iter()
            .map(|id| ids.names[id].to_owned())
            .collect(),
        issues: verdict.issues,
        verified: verdict.verified,
    }
}

#[derive(Debug, Default)]
pub struct SuitePhaseOutcomes {
    pub scope: Vec<String>,
    pub executed: Vec<String>,
    pub outcomes: HashMap<String, Outcome>,
}

pub fn suite_outcomes_equal(selective: &SuitePhaseOutcomes, full: &SuitePhaseOutcomes) -> bool {
    fn observations(phase: &SuitePhaseOutcomes) -> HashMap<&str, SuiteObservation> {
        let mut result = HashMap::<_, SuiteObservation>::new();
        for id in &phase.scope {
            result.entry(id.as_str()).or_default().in_scope = true;
        }
        for id in &phase.executed {
            result.entry(id.as_str()).or_default().ran =
                Some(phase.outcomes.get(id).copied().unwrap_or(Outcome::Unknown));
        }
        result
    }

    let mut left = observations(selective);
    let right = observations(full);
    let mut phases = Vec::new();
    for (id, observation) in right {
        phases.push((left.remove(id).unwrap_or_default(), observation));
    }
    phases.extend(
        left.into_values()
            .map(|observation| (observation, SuiteObservation::default())),
    );
    indexed_suite_outcomes_equal(&phases)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reports_every_failed_guard_in_order() {
        let verdict = compute_indexed_verdict(
            &[3, 2, 4, 3],
            &[2],
            Guards {
                selective_complete: false,
                full_complete: false,
                outcomes_equal: false,
                dependencies_equal: false,
                coverage_checked: true,
                coverage_equal: false,
            },
        );
        assert_eq!(verdict.missed, [3, 4, 3]);
        assert!(!verdict.verified);
        assert_eq!(
            verdict.issues,
            [
                VerdictIssue::SelectionMiss,
                VerdictIssue::IncompleteSelectiveGraph,
                VerdictIssue::IncompleteFullGraph,
                VerdictIssue::OutcomeMismatch,
                VerdictIssue::DependencyMismatch,
                VerdictIssue::CoverageMismatch,
            ]
        );
    }

    #[test]
    fn catches_unselected_failures_and_missing_executed_outcomes() {
        let selective = SuitePhaseOutcomes {
            scope: vec!["suite".into()],
            ..Default::default()
        };
        let mut full = SuitePhaseOutcomes {
            executed: vec!["suite".into()],
            ..Default::default()
        };
        assert!(!suite_outcomes_equal(&selective, &full));
        assert!(!suite_outcomes_equal(&full, &full));
        full.outcomes.insert("suite".into(), Outcome::Failed);
        assert!(!suite_outcomes_equal(&selective, &full));
        full.outcomes.insert("suite".into(), Outcome::Passed);
        assert!(suite_outcomes_equal(&selective, &full));
    }
}
