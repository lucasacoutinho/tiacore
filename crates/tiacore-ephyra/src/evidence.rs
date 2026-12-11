use std::collections::HashSet;

use ephyra::{any, gens, Gen};
use ephyra_macros::Arbitrary;
use tiacore_core::retention::{prune_candidates, ArchiveFile, RetentionPolicy, RETENTION_GRACE_MS};
use tiacore_core::update::{update_partial, FileEvidence, TestEdge};
use tiacore_core::verdict::{compute_verdict, Guards, VerdictInput};

fn dependencies() -> impl Gen<Value = Vec<usize>> {
    gens::vec(gens::int(0..=15)).len(0..=6)
}

fn test_edges() -> impl Gen<Value = Vec<(usize, Vec<usize>)>> {
    gens::vec((gens::int(0..=11), dependencies()))
}

#[derive(Clone, Debug, Arbitrary)]
struct EvidenceCase {
    #[ephyra(gen = dependencies())]
    prior_collection: Vec<usize>,
    #[ephyra(gen = test_edges())]
    prior_tests: Vec<(usize, Vec<usize>)>,
    #[ephyra(gen = dependencies())]
    observed_collection: Vec<usize>,
    #[ephyra(gen = test_edges())]
    executed: Vec<(usize, Vec<usize>)>,
}

#[ephyra::generator(metrics = evidence_metrics)]
fn partial_evidence() -> impl Gen<Value = EvidenceCase> {
    any::<EvidenceCase>()
}

fn evidence_metrics(case: &EvidenceCase, _: usize) -> Vec<(&'static str, f64)> {
    // Retained rows count prior tests with no matching execution ID.
    vec![
        (
            "retained test rows",
            case.prior_tests
                .iter()
                .filter(|(id, _)| !case.executed.iter().any(|(ran, _)| id == ran))
                .count() as f64,
        ),
        ("executed test rows", case.executed.len() as f64),
        (
            "collection observations",
            case.observed_collection.len() as f64,
        ),
    ]
}

fn edges(rows: Vec<(usize, Vec<usize>)>) -> Vec<TestEdge> {
    rows.into_iter()
        .map(|(id, deps)| TestEdge { id, deps })
        .collect()
}

#[ephyra::test(config = crate::coverage_for("tiacore_core"), gen = partial_evidence())]
fn partial_update_preserves_replayed_tests_and_grows_collection(case: EvidenceCase) {
    let previous = FileEvidence {
        collection: case.prior_collection,
        tests: edges(case.prior_tests),
    };
    let executed = edges(case.executed);
    let next = update_partial(&previous, &case.observed_collection, &executed);
    let collection = [previous.collection.as_slice(), &case.observed_collection].concat();
    assert_eq!(next.collection, collection);

    let expected: Vec<_> = previous
        .tests
        .iter()
        .map(|old| {
            executed
                .iter()
                .find(|test| test.id == old.id)
                .unwrap_or(old)
        })
        .chain(
            executed
                .iter()
                .filter(|test| !previous.tests.iter().any(|old| test.id == old.id)),
        )
        .map(|test| TestEdge {
            id: test.id,
            deps: [test.deps.as_slice(), &collection].concat(),
        })
        .collect();
    assert_eq!(next.tests, expected);
    let again = update_partial(&next, &case.observed_collection, &[]);
    assert!(again.collection.starts_with(&next.collection));
    assert_eq!(again.tests.len(), next.tests.len());
    for (retained, prior) in again.tests.iter().zip(&next.tests) {
        assert_eq!(retained.id, prior.id);
        assert!(retained.deps.starts_with(&prior.deps));
    }
}

fn test_names() -> impl Gen<Value = Vec<u8>> {
    gens::vec(gens::int(0..=12))
}

#[derive(Clone, Debug, Arbitrary)]
struct VerdictCase {
    #[ephyra(gen = test_names())]
    expected: Vec<u8>,
    #[ephyra(gen = test_names())]
    executed: Vec<u8>,
    selective_complete: bool,
    full_complete: bool,
    outcomes_equal: bool,
    dependencies_equal: bool,
    coverage_checked: bool,
    coverage_equal: bool,
}

#[ephyra::generator(metrics = verdict_metrics)]
fn verdict_cases() -> impl Gen<Value = VerdictCase> {
    any::<VerdictCase>()
}

fn verdict_metrics(case: &VerdictCase, _: usize) -> Vec<(&'static str, f64)> {
    // Count expected rows and the subset absent from the executed rows.
    vec![
        ("expected tests", case.expected.len() as f64),
        (
            "missing tests",
            case.expected
                .iter()
                .filter(|id| !case.executed.contains(id))
                .count() as f64,
        ),
        ("coverage checked", f64::from(case.coverage_checked)),
    ]
}

#[ephyra::test(config = crate::coverage_for("tiacore_core"), gen = verdict_cases())]
fn computed_verdict_requires_no_misses_and_all_guards(case: VerdictCase) {
    let guards = Guards {
        selective_complete: case.selective_complete,
        full_complete: case.full_complete,
        outcomes_equal: case.outcomes_equal,
        dependencies_equal: case.dependencies_equal,
        coverage_checked: case.coverage_checked,
        coverage_equal: case.coverage_equal,
    };
    let expected: Vec<_> = case
        .expected
        .iter()
        .map(|id| format!("test-{id}"))
        .collect();
    let executed: Vec<_> = case
        .executed
        .iter()
        .map(|id| format!("test-{id}"))
        .collect();
    let guards_pass = case.selective_complete
        && case.full_complete
        && case.outcomes_equal
        && case.dependencies_equal
        && (!case.coverage_checked || case.coverage_equal);

    // Exercise both the drawn execution set and a set that covers every expected test.
    let all = executed.iter().chain(&expected).cloned().collect();
    for executed in [executed, all] {
        let missed: Vec<_> = expected
            .iter()
            .filter(|test| !executed.contains(test))
            .cloned()
            .collect();
        let actual = compute_verdict(&VerdictInput {
            expected: expected.clone(),
            executed,
            guards,
        });
        assert_eq!(actual.missed, missed);
        assert_eq!(actual.verified, missed.is_empty() && guards_pass);
        assert_eq!(actual.verified, actual.issues.is_empty());
    }
}

#[derive(Clone, Debug, Arbitrary)]
struct ArchiveCase {
    #[ephyra(gen = gens::int(0..=6))]
    age_class: u8,
    shielded: bool,
}

impl ArchiveCase {
    fn age(&self) -> Option<f64> {
        match self.age_class {
            0 => Some(-1.0),
            1 => Some(RETENTION_GRACE_MS - 1.0),
            2 => Some(RETENTION_GRACE_MS),
            3 | 4 => Some(RETENTION_GRACE_MS + 1.0),
            5 => Some(RETENTION_GRACE_MS * 2.0),
            _ => None,
        }
    }
}

#[ephyra::generator(metrics = |value, size| retention_metrics(value, size))]
fn archive_cases() -> impl Gen<Value = Vec<ArchiveCase>> {
    gens::vec(any::<ArchiveCase>())
}

fn retention_metrics(cases: &[ArchiveCase], _: usize) -> Vec<(&'static str, f64)> {
    // Count all archives, explicitly protected keys, and timestamps exactly on the grace boundary.
    vec![
        ("archives", cases.len() as f64),
        (
            "protected keys",
            cases.iter().filter(|archive| archive.shielded).count() as f64,
        ),
        (
            "grace boundary",
            cases
                .iter()
                .filter(|archive| archive.age() == Some(RETENTION_GRACE_MS))
                .count() as f64,
        ),
    ]
}

#[ephyra::test(config = crate::coverage_for("tiacore_core"))]
fn pruning_respects_grace_protection_keep_and_utf16_ties(
    #[ephyra(gen = archive_cases())] cases: Vec<ArchiveCase>,
    keep: usize,
    apply_age_limit: bool,
) {
    let now = RETENTION_GRACE_MS * 3.0;
    let keep = (keep % (cases.len() + 1)) as u64;
    let mut protected = HashSet::new();
    let mut archives: Vec<_> = cases
        .iter()
        .enumerate()
        .map(|(index, case)| {
            let prefix = if index.is_multiple_of(2) {
                '\u{e000}'
            } else {
                '\u{10000}'
            };
            let key = format!("{prefix}-{index}.zip");
            if case.shielded {
                protected.insert(key.clone());
            }
            ArchiveFile {
                key,
                modified_ms: case.age().map_or(f64::NAN, |age| now - age),
            }
        })
        .collect();

    let max_age = apply_age_limit.then_some(RETENTION_GRACE_MS + 1.0);
    let policy = RetentionPolicy {
        keep,
        max_age_ms: max_age,
    };
    // Oracle ranks each row by counting how many rows precede it.
    let order_key = |archive: &ArchiveFile| {
        let age = now - archive.modified_ms;
        (
            if age.is_nan() { i64::MAX } else { age as i64 },
            archive.key.encode_utf16().collect::<Vec<_>>(),
        )
    };
    let keys: Vec<_> = archives.iter().map(order_key).collect();
    let mut expected = Vec::new();
    for (archive, key) in archives.iter().zip(&keys) {
        let rank = keys.iter().filter(|other| *other < key).count() as u64;
        let age = now - archive.modified_ms;
        if !protected.contains(&archive.key)
            && age >= RETENTION_GRACE_MS
            && (rank >= keep || max_age.is_some_and(|max| age > max))
        {
            expected.push((rank, archive.key.clone()));
        }
    }
    expected.sort_unstable();
    let expected: Vec<_> = expected.into_iter().map(|(_, key)| key).collect();
    let check = |archives: &[ArchiveFile]| {
        let actual = prune_candidates(archives, policy, now, &protected);
        for archive in &actual {
            assert!(!protected.contains(&archive.key));
            assert!(now - archive.modified_ms >= RETENTION_GRACE_MS);
        }
        assert_eq!(
            actual
                .iter()
                .map(|archive| &archive.key)
                .collect::<Vec<_>>(),
            expected.iter().collect::<Vec<_>>()
        );
    };
    check(&archives);
    archives.reverse();
    check(&archives);
}
