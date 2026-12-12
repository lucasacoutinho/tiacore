use ephyra::{any, gens, Gen};
use tiacore_scalar::*;

fn first_failure(guards: &[(bool, u8)], admitted: u8) -> u8 {
    guards
        .iter()
        .find_map(|&(passes, code)| (!passes).then_some(code))
        .unwrap_or(admitted)
}

#[ephyra::test(config = crate::coverage_for("tiacore_scalar"))]
fn gate_returns_first_denial(
    fresh: bool,
    baseline: bool,
    complete: bool,
    coverage: (bool, bool),
    fingerprint: bool,
    environment: bool,
    changes: bool,
) {
    let (coverage_requested, coverage_complete) = coverage;
    let guards = [
        (!fresh, GATE_FRESH),
        (baseline, GATE_NO_GRAPH),
        (complete, GATE_INCOMPLETE),
        (
            !coverage_requested || coverage_complete,
            GATE_COVERAGE_INCOMPLETE,
        ),
        (fingerprint, GATE_FINGERPRINT),
        (environment, GATE_ENVIRONMENT),
        (changes, GATE_CHANGES_UNAVAILABLE),
    ];
    let actual = gate_denial(
        fresh,
        baseline,
        complete,
        coverage_requested,
        coverage_complete,
        fingerprint,
        environment,
        changes,
    );
    assert_eq!(actual, first_failure(&guards, GATE_ADMITTED));
    assert_eq!(
        actual == GATE_ADMITTED,
        guards.iter().all(|&(passes, _)| passes)
    );
}

#[ephyra::test(config = crate::coverage_for("tiacore_scalar"))]
fn promotion_requires_publishability(
    require_coverage: bool,
    complete: bool,
    partition: bool,
    coverage_complete: bool,
) {
    let publishable = artifact_publishable(complete, partition);
    let promotable = artifact_promotable(require_coverage, complete, partition, coverage_complete);
    assert_eq!(publishable, complete || partition);
    assert_eq!(
        promotable,
        complete && !partition && (!require_coverage || coverage_complete)
    );
    assert!(!promotable || publishable);
    assert!(!partition || !promotable);
}

#[ephyra::test(config = crate::coverage_for("tiacore_scalar"))]
fn integrity_returns_first_failure(
    key_known: bool,
    key_usable: bool,
    signature: bool,
    digest: bool,
    identity: bool,
    runner: bool,
) {
    assert_eq!(
        artifact_trust_integrity(key_known, key_usable, signature, digest, identity, runner),
        first_failure(
            &[
                (key_known, TRUST_KEY_UNTRUSTED),
                (key_usable, TRUST_KEY_INVALID),
                (signature, TRUST_BAD_SIGNATURE),
                (digest, TRUST_DIGEST_MISMATCH),
                (identity, TRUST_IDENTITY_MISMATCH),
                (runner, TRUST_RUNNER_MISMATCH),
            ],
            TRUST_OK
        ),
    );
}

#[ephyra::generator(metrics = counter_metrics)]
fn wide_counter() -> impl Gen<Value = u64> {
    // Arbitrary mixes boundary values with uniform draws across the full width.
    any::<u64>()
}

fn counter_metrics(value: &u64, _: usize) -> Vec<(&'static str, f64)> {
    // Indicators for zero and the exact upper boundary, plus bits needed to store the value.
    vec![
        ("zero", f64::from(*value == 0)),
        ("max", f64::from(*value == u64::MAX)),
        (
            "significant bits",
            f64::from(u64::BITS - value.leading_zeros()),
        ),
    ]
}

#[ephyra::test(config = crate::coverage_for("tiacore_scalar"))]
fn trust_validity_uses_widened_window_math(
    #[ephyra(gen = wide_counter())] now: u64,
    #[ephyra(gen = wide_counter())] issued: u64,
    #[ephyra(gen = wide_counter())] expires: u64,
    #[ephyra(gen = wide_counter())] skew: u64,
    now_valid: bool,
    issued_valid: bool,
    expires_valid: bool,
) {
    // Include equality at both the skew and expiry boundaries on every draw.
    for (expires, skew) in [
        (expires, skew),
        (expires, issued.saturating_sub(now)),
        (now, skew),
    ] {
        let expected = first_failure(
            &[
                (
                    now_valid
                        && issued_valid
                        && u128::from(issued) <= u128::from(now) + u128::from(skew),
                    TRUST_NOT_YET_VALID,
                ),
                (expires_valid && now < expires, TRUST_EXPIRED),
                (issued < expires, TRUST_BAD_WINDOW),
            ],
            TRUST_OK,
        );
        assert_eq!(
            artifact_trust_validity(
                now,
                issued,
                expires,
                skew,
                now_valid,
                issued_valid,
                expires_valid
            ),
            expected,
        );
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_scalar"))]
fn trust_age_uses_widened_policy_math(
    #[ephyra(gen = wide_counter())] now: u64,
    #[ephyra(gen = wide_counter())] issued: u64,
    #[ephyra(gen = wide_counter())] max_age: u64,
    #[ephyra(gen = wide_counter())] not_before: u64,
    max_age_policy: (bool, bool),
    not_before_policy: (bool, bool),
) {
    let (has_max_age, max_age_valid) = max_age_policy;
    let (has_not_before, not_before_valid) = not_before_policy;
    for (max_age, not_before) in [(max_age, not_before), (now.saturating_sub(issued), issued)] {
        let expected = first_failure(
            &[
                (
                    !has_max_age
                        || (max_age_valid
                            && u128::from(now) <= u128::from(issued) + u128::from(max_age)),
                    TRUST_TOO_OLD,
                ),
                (
                    !has_not_before || (not_before_valid && issued >= not_before),
                    TRUST_PREDATES_POLICY,
                ),
            ],
            TRUST_OK,
        );
        assert_eq!(
            artifact_trust_age(
                now,
                issued,
                max_age,
                not_before,
                has_max_age,
                max_age_valid,
                has_not_before,
                not_before_valid
            ),
            expected,
        );
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_scalar"))]
fn trust_verdict_prioritizes_unsigned_and_earlier_stages(
    #[ephyra(gen = (
        gens::int(TRUST_KEY_UNTRUSTED..=TRUST_RUNNER_MISMATCH),
        gens::int(TRUST_NOT_YET_VALID..=TRUST_BAD_WINDOW),
        gens::int(TRUST_TOO_OLD..=TRUST_PREDATES_POLICY),
    ))]
    failures: (u8, u8, u8),
    allow_unsigned: bool,
    require_promoted: bool,
    promoted: bool,
    producer: bool,
    source: bool,
) {
    let (integrity, validity, age) = failures;
    // Inject competing failures even when an earlier stage already denies trust.
    for (integrity, validity, age) in [
        (integrity, validity, age),
        (TRUST_OK, validity, age),
        (TRUST_OK, TRUST_OK, age),
        (TRUST_OK, TRUST_OK, TRUST_OK),
    ] {
        let expected = first_failure(
            &[
                (integrity == TRUST_OK, integrity),
                (validity == TRUST_OK, validity),
                (age == TRUST_OK, age),
                (!require_promoted || promoted, TRUST_NOT_PROMOTED),
                (producer, TRUST_PRODUCER_UNTRUSTED),
                (source, TRUST_SOURCE_UNTRUSTED),
            ],
            TRUST_OK,
        );
        let verdict = |attested| {
            artifact_trust_verdict(
                attested,
                allow_unsigned,
                integrity,
                validity,
                age,
                require_promoted,
                promoted,
                producer,
                source,
            )
        };
        assert_eq!(verdict(true), expected);
        assert_eq!(
            verdict(false),
            if allow_unsigned {
                TRUST_OK
            } else {
                TRUST_NO_ATTESTATION
            }
        );
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_scalar"))]
fn replay_is_the_negation_of_execution(state: u8) {
    for item in [false, true] {
        for group in [false, true] {
            assert_eq!(
                replayable(state, item, group),
                !must_run(state, item, group)
            );
            assert_eq!(
                must_run(state, item, group),
                state == STATE_FAILED || item || group
            );
            assert!(!replayable(STATE_FAILED, item, group));
        }
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_scalar"))]
fn suite_agreement_is_symmetric_and_requires_known_outcomes(
    #[ephyra(gen = gens::int(OUTCOME_PASSED..=OUTCOME_UNKNOWN))] left_outcome: u8,
    #[ephyra(gen = gens::int(OUTCOME_PASSED..=OUTCOME_UNKNOWN))] right_outcome: u8,
    left_ran: bool,
    right_ran: bool,
    left_in_scope: bool,
    right_in_scope: bool,
) {
    let agrees = suite_outcome_agree(
        left_ran,
        left_outcome,
        left_in_scope,
        right_ran,
        right_outcome,
        right_in_scope,
    );
    let observation = |ran, outcome, in_scope| match (ran, outcome, in_scope) {
        (true, OUTCOME_PASSED | OUTCOME_FAILED, _) => Some(outcome),
        (false, _, true) => Some(OUTCOME_PASSED),
        _ => None,
    };
    let left = observation(left_ran, left_outcome, left_in_scope);
    let right = observation(right_ran, right_outcome, right_in_scope);
    assert_eq!(agrees, left.is_some() && left == right);
    assert_eq!(
        agrees,
        suite_outcome_agree(
            right_ran,
            right_outcome,
            right_in_scope,
            left_ran,
            left_outcome,
            left_in_scope
        )
    );
    assert!(!suite_outcome_agree(
        false,
        left_outcome,
        left_in_scope,
        true,
        OUTCOME_FAILED,
        right_in_scope
    ));
    assert!(!suite_outcome_agree(
        true,
        OUTCOME_UNKNOWN,
        left_in_scope,
        true,
        OUTCOME_UNKNOWN,
        right_in_scope
    ));
}

#[ephyra::test(config = crate::coverage_for("tiacore_scalar"))]
fn scalar_verdict_is_an_exact_biconditional(
    #[ephyra(gen = wide_counter())] missed: u64,
    selective_complete: bool,
    full_complete: bool,
    outcomes_equal: bool,
    deps_equal: bool,
    coverage_checked: bool,
    coverage_equal: bool,
) {
    assert_eq!(
        verdict_verified(
            missed,
            selective_complete,
            full_complete,
            outcomes_equal,
            deps_equal,
            coverage_checked,
            coverage_equal
        ),
        missed == 0
            && selective_complete
            && full_complete
            && outcomes_equal
            && deps_equal
            && (!coverage_checked || coverage_equal),
    );
}

#[ephyra::test(config = crate::coverage_for("tiacore_scalar"))]
fn counter_deltas_are_monotone_without_wrap(
    #[ephyra(gen = wide_counter())] before: u64,
    #[ephyra(gen = wide_counter())] a: u64,
    #[ephyra(gen = wide_counter())] b: u64,
) {
    for after in [a, b, 0, before, u64::MAX] {
        let exact = (i128::from(after) - i128::from(before)).max(0);
        assert_eq!(i128::from(counter_delta(before, after)), exact);
    }
    assert!(counter_delta(before, a.min(b)) <= counter_delta(before, a.max(b)));
    assert!(counter_delta(a.min(b), before) >= counter_delta(a.max(b), before));
}

#[ephyra::test(config = crate::coverage_for("tiacore_scalar"))]
fn archive_admission_uses_widened_budget_and_ratio_checks(
    #[ephyra(gen = (wide_counter(), wide_counter()))] sizes: (u64, u64),
    #[ephyra(gen = wide_counter())] used: u64,
    #[ephyra(gen = wide_counter())] budget: u64,
    #[ephyra(gen = wide_counter())] entry_limit: u64,
    #[ephyra(gen = wide_counter())] floor: u64,
    #[ephyra(gen = wide_counter())] ratio: u64,
    over_count: bool,
) {
    let (compressed, declared) = sizes;
    let listed = if over_count { 2 } else { 1 };
    let charge = compressed.max(declared);
    let expected = !over_count
        && charge <= entry_limit
        && u128::from(used) + u128::from(charge) <= u128::from(budget)
        && (declared <= floor
            || u128::from(declared) <= u128::from(compressed) * u128::from(ratio));
    assert_eq!(
        archive_entry_allowed(
            listed,
            1,
            compressed,
            declared,
            entry_limit,
            used,
            budget,
            floor,
            ratio
        ),
        expected
    );

    let oversized = entry_limit.min(u64::MAX - 1) + 1;
    assert!(!archive_entry_allowed(
        1,
        1,
        oversized,
        0,
        oversized - 1,
        0,
        u64::MAX,
        floor,
        ratio
    ));
    assert!(!archive_entry_allowed(
        1,
        1,
        u64::MAX,
        0,
        u64::MAX,
        used.max(1),
        u64::MAX,
        0,
        ratio
    ));

    // Choose a ratio whose exact boundary and first over-limit value both fit.
    let compressed = 1 + compressed % u64::from(u32::MAX);
    let ratio = 1 + ratio % u64::from(u32::MAX);
    let limit = compressed * ratio;
    assert!(archive_entry_allowed(
        1,
        1,
        compressed,
        limit,
        u64::MAX,
        0,
        u64::MAX,
        limit - 1,
        ratio
    ));
    assert!(!archive_entry_allowed(
        1,
        1,
        compressed,
        limit + 1,
        u64::MAX,
        0,
        u64::MAX,
        limit,
        ratio
    ));
    assert!(archive_entry_allowed(
        1,
        1,
        compressed,
        limit + 1,
        u64::MAX,
        0,
        u64::MAX,
        limit + 1,
        ratio
    ));
}
