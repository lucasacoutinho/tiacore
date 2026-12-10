#![no_std]
// Guarded subtractions stay call-free in MIR for Anneal Profile v1.
#![allow(clippy::implicit_saturating_sub)]

//! Zero-dependency scalar decision kernels for tiacore.
//!
//! Every public function here stays inside Anneal's scalar MIR profile
//! (pointer-free, panic-free, overflow-free, no heap allocation, no returning
//! function calls) with compact acyclic MIR so `cargo anneal verify` proves
//! whole-crate UB-freedom, termination, and functional contracts in Lean 4.

// Admission gate denial codes (mirrors `proofs/Tia/Gate.lean`).
pub const GATE_ADMITTED: u8 = 0;
pub const GATE_FRESH: u8 = 1;
pub const GATE_NO_GRAPH: u8 = 2;
pub const GATE_INCOMPLETE: u8 = 3;
pub const GATE_COVERAGE_INCOMPLETE: u8 = 4;
pub const GATE_FINGERPRINT: u8 = 5;
pub const GATE_ENVIRONMENT: u8 = 6;
pub const GATE_CHANGES_UNAVAILABLE: u8 = 7;

// Artifact trust verdict codes (mirrors `proofs/Tia/Artifact.lean` & `trust.ts`).
pub const TRUST_OK: u8 = 0;
pub const TRUST_NO_ATTESTATION: u8 = 1;
pub const TRUST_KEY_UNTRUSTED: u8 = 2;
pub const TRUST_KEY_INVALID: u8 = 3;
pub const TRUST_BAD_SIGNATURE: u8 = 4;
pub const TRUST_DIGEST_MISMATCH: u8 = 5;
pub const TRUST_IDENTITY_MISMATCH: u8 = 6;
pub const TRUST_RUNNER_MISMATCH: u8 = 7;
pub const TRUST_NOT_YET_VALID: u8 = 8;
pub const TRUST_EXPIRED: u8 = 9;
pub const TRUST_BAD_WINDOW: u8 = 10;
pub const TRUST_TOO_OLD: u8 = 11;
pub const TRUST_PREDATES_POLICY: u8 = 12;
pub const TRUST_NOT_PROMOTED: u8 = 13;
pub const TRUST_PRODUCER_UNTRUSTED: u8 = 14;
pub const TRUST_SOURCE_UNTRUSTED: u8 = 15;

// Cached test state codes (mirrors `proofs/Tia/Replay.lean`).
pub const STATE_PASSED: u8 = 0;
pub const STATE_FAILED: u8 = 1;
pub const STATE_SKIPPED: u8 = 2;

// Suite outcome codes (mirrors `proofs/Tia/Verdict.lean`).
pub const OUTCOME_PASSED: u8 = 0;
pub const OUTCOME_FAILED: u8 = 1;
pub const OUTCOME_UNKNOWN: u8 = 2;

// Selection trip wire codes (mirrors `proofs/Tia/Model.lean`).
pub const TRIP_NONE: u8 = 0;
pub const TRIP_STRUCTURAL: u8 = 1;
pub const TRIP_UNKNOWN: u8 = 2;

/// Admission gate matching `proofs/Tia/Gate.lean` (`Admission2.denial`).
///
/// Returns `GATE_ADMITTED` (0) if and only if every guard holds; otherwise
/// returns the first failing guard code in priority order `1..=7`.
#[allow(clippy::too_many_arguments)]
pub fn gate_denial(
    fresh: bool,
    has_baseline: bool,
    complete: bool,
    coverage_requested: bool,
    coverage_complete: bool,
    fingerprint_match: bool,
    environment_match: bool,
    changes_available: bool,
) -> u8 {
    let cov_missing = (coverage_requested as u8) * ((!coverage_complete) as u8);
    let mut code = GATE_ADMITTED;
    let b7 = (!changes_available) as u8;
    code = b7 * GATE_CHANGES_UNAVAILABLE + (1 - b7) * code;
    let b6 = (!environment_match) as u8;
    code = b6 * GATE_ENVIRONMENT + (1 - b6) * code;
    let b5 = (!fingerprint_match) as u8;
    code = b5 * GATE_FINGERPRINT + (1 - b5) * code;
    code = cov_missing * GATE_COVERAGE_INCOMPLETE + (1 - cov_missing) * code;
    let b3 = (!complete) as u8;
    code = b3 * GATE_INCOMPLETE + (1 - b3) * code;
    let b2 = (!has_baseline) as u8;
    code = b2 * GATE_NO_GRAPH + (1 - b2) * code;
    let b1 = fresh as u8;
    b1 * GATE_FRESH + (1 - b1) * code
}

/// Whether a graph may be published (`proofs/Tia/Artifact.lean`: `publishable`).
pub fn artifact_publishable(complete: bool, partition: bool) -> bool {
    ((complete as u8) | (partition as u8)) != 0
}

/// Whether a graph may be promoted as a trusted baseline
/// (`proofs/Tia/Artifact.lean`: `promotable`).
pub fn artifact_promotable(
    require_coverage: bool,
    complete: bool,
    partition: bool,
    coverage_complete: bool,
) -> bool {
    let cov_ok = ((!require_coverage) as u8) | (coverage_complete as u8);
    ((complete as u8) & ((!partition) as u8) & cov_ok) != 0
}

/// Evaluates cryptographic and identity binding of an attested artifact in exact
/// priority order (`TRUST_KEY_UNTRUSTED`..=`TRUST_RUNNER_MISMATCH`, or `TRUST_OK`).
pub fn artifact_trust_integrity(
    key_known: bool,
    key_usable: bool,
    signature_ok: bool,
    digest_ok: bool,
    identity_ok: bool,
    runner_ok: bool,
) -> u8 {
    let mut code = TRUST_OK;
    let b7 = (!runner_ok) as u8;
    code = b7 * TRUST_RUNNER_MISMATCH + (1 - b7) * code;
    let b6 = (!identity_ok) as u8;
    code = b6 * TRUST_IDENTITY_MISMATCH + (1 - b6) * code;
    let b5 = (!digest_ok) as u8;
    code = b5 * TRUST_DIGEST_MISMATCH + (1 - b5) * code;
    let b4 = (!signature_ok) as u8;
    code = b4 * TRUST_BAD_SIGNATURE + (1 - b4) * code;
    let b3 = (!key_usable) as u8;
    code = b3 * TRUST_KEY_INVALID + (1 - b3) * code;
    let b2 = (!key_known) as u8;
    b2 * TRUST_KEY_UNTRUSTED + (1 - b2) * code
}

/// Evaluates the primary validity window of an artifact attestation in exact priority order
/// (`TRUST_NOT_YET_VALID`, `TRUST_EXPIRED`, `TRUST_BAD_WINDOW`, or `TRUST_OK`).
///
/// Overflow-free for all `u64` timestamps; invalid/NaN timestamps fail closed.
#[allow(clippy::too_many_arguments)]
pub fn artifact_trust_validity(
    now_ms: u64,
    issued_at_ms: u64,
    expires_at_ms: u64,
    skew_ms: u64,
    now_valid: bool,
    issued_valid: bool,
    expires_valid: bool,
) -> u8 {
    let future_delta = if issued_at_ms >= now_ms {
        issued_at_ms - now_ms
    } else {
        0
    };
    let not_yet = ((!now_valid) as u8) | ((!issued_valid) as u8) | ((future_delta > skew_ms) as u8);
    let expired = ((!expires_valid) as u8) | ((now_ms >= expires_at_ms) as u8);
    let bad_win = (issued_at_ms >= expires_at_ms) as u8;

    let mut code = TRUST_OK;
    code = bad_win * TRUST_BAD_WINDOW + (1 - bad_win) * code;
    code = expired * TRUST_EXPIRED + (1 - expired) * code;
    not_yet * TRUST_NOT_YET_VALID + (1 - not_yet) * code
}

/// Evaluates policy age and not-before bounds of an artifact attestation in exact priority order
/// (`TRUST_TOO_OLD`, `TRUST_PREDATES_POLICY`, or `TRUST_OK`).
///
/// Overflow-free for all `u64` timestamps; invalid policy bounds fail closed when enabled.
#[allow(clippy::too_many_arguments)]
pub fn artifact_trust_age(
    now_ms: u64,
    issued_at_ms: u64,
    max_age_ms: u64,
    not_before_ms: u64,
    has_max_age: bool,
    max_age_valid: bool,
    has_not_before: bool,
    not_before_valid: bool,
) -> u8 {
    let age_delta = if now_ms >= issued_at_ms {
        now_ms - issued_at_ms
    } else {
        0
    };
    let too_old =
        (has_max_age as u8) & (((!max_age_valid) as u8) | ((age_delta > max_age_ms) as u8));
    let predates = (has_not_before as u8)
        & (((!not_before_valid) as u8) | ((issued_at_ms < not_before_ms) as u8));

    let code = predates * TRUST_PREDATES_POLICY;
    too_old * TRUST_TOO_OLD + (1 - too_old) * code
}

/// Combines unsigned policy, `integrity_code` (from `artifact_trust_integrity`),
/// `validity_code` (from `artifact_trust_validity`), `age_code` (from `artifact_trust_age`),
/// and promotion/producer/source checks into the final trust verdict
/// (`proofs/Tia/Artifact.lean`: `Trust.verdict`).
#[allow(clippy::too_many_arguments)]
pub fn artifact_trust_verdict(
    has_attestation: bool,
    allow_unsigned: bool,
    integrity_code: u8,
    validity_code: u8,
    age_code: u8,
    require_promoted: bool,
    promoted: bool,
    producer_ok: bool,
    source_ok: bool,
) -> u8 {
    let mut policy_code = TRUST_OK;
    let b_src = (!source_ok) as u8;
    policy_code = b_src * TRUST_SOURCE_UNTRUSTED + (1 - b_src) * policy_code;
    let b_prod = (!producer_ok) as u8;
    policy_code = b_prod * TRUST_PRODUCER_UNTRUSTED + (1 - b_prod) * policy_code;
    let b_prom = (require_promoted as u8) * ((!promoted) as u8);
    policy_code = b_prom * TRUST_NOT_PROMOTED + (1 - b_prom) * policy_code;

    let after_age = if age_code != TRUST_OK {
        age_code
    } else {
        policy_code
    };
    let after_val = if validity_code != TRUST_OK {
        validity_code
    } else {
        after_age
    };
    let after_int = if integrity_code != TRUST_OK {
        integrity_code
    } else {
        after_val
    };
    if !has_attestation {
        (!allow_unsigned) as u8
    } else {
        after_int
    }
}

/// Whether a cached test outcome may be replayed (`proofs/Tia/Replay.lean`).
pub fn replayable(state: u8, selected_item: bool, selected_group: bool) -> bool {
    (((state != STATE_FAILED) as u8) & ((!selected_item) as u8) & ((!selected_group) as u8)) != 0
}

/// Whether a cached test must execute (`proofs/Tia/Replay.lean`).
/// Always exact logical negation of `replayable`.
pub fn must_run(state: u8, selected_item: bool, selected_group: bool) -> bool {
    (((state == STATE_FAILED) as u8) | (selected_item as u8) | (selected_group as u8)) != 0
}

/// Suite-granular outcome agreement for one suite (`proofs/Tia/Verdict.lean`).
///
/// An unexecuted suite in scope carries over as `OUTCOME_PASSED`.
/// An unknown outcome never agrees, not even with itself.
pub fn suite_outcome_agree(
    sel_ran: bool,
    sel_outcome: u8,
    sel_in_scope: bool,
    full_ran: bool,
    full_outcome: u8,
    full_in_scope: bool,
) -> bool {
    let sel_has = (sel_ran as u8) | (sel_in_scope as u8);
    let full_has = (full_ran as u8) | (full_in_scope as u8);
    let sel_eff = if sel_ran { sel_outcome } else { OUTCOME_PASSED };
    let full_eff = if full_ran {
        full_outcome
    } else {
        OUTCOME_PASSED
    };
    let known = ((sel_eff == OUTCOME_PASSED) as u8) | ((sel_eff == OUTCOME_FAILED) as u8);
    (sel_has & full_has & ((sel_eff == full_eff) as u8) & known) != 0
}

/// Overall verification verdict (`proofs/Tia/Verdict.lean`: `Compare.verified`).
pub fn verdict_verified(
    missed_count: u64,
    sel_complete: bool,
    full_complete: bool,
    outcomes_eq: bool,
    deps_eq: bool,
    coverage_checked: bool,
    coverage_eq: bool,
) -> bool {
    let cov_ok = ((!coverage_checked) as u8) | (coverage_eq as u8);
    (((missed_count == 0) as u8)
        & (sel_complete as u8)
        & (full_complete as u8)
        & (outcomes_eq as u8)
        & (deps_eq as u8)
        & cov_ok)
        != 0
}

/// Coarse group residue predicate (`proofs/Tia/Model.lean`: `Problem.residue`).
pub fn is_residue(in_coarse: bool, exact: bool, any_member_has_dep: bool) -> bool {
    ((in_coarse as u8) & (((!exact) as u8) | ((!any_member_has_dep) as u8))) != 0
}

/// Selection trip-wire classification for one changed path (`proofs/Tia/Model.lean`).
pub fn change_trip_kind(is_structural: bool, on_unknown_full: bool, is_known: bool) -> u8 {
    let unknown_trip = (on_unknown_full as u8) & ((!is_known) as u8);
    let s = is_structural as u8;
    s * TRIP_STRUCTURAL + (1 - s) * (unknown_trip * TRIP_UNKNOWN)
}

/// Single-counter monotonic delta step (`proofs/Tia/Window.lean`: `Cov.delta`).
pub fn counter_delta(prev: u64, next: u64) -> u64 {
    if next >= prev {
        next - prev
    } else {
        0
    }
}

/// Overflow-free archive entry admission check matching `src/engine/artifacts/archive.ts`.
///
/// Charges `max(compressed, declared)` against both `entry_limit` and the
/// remaining `max_expanded - used_expanded` budget, and rejects entries above
/// `ratio_floor` whose `declared > compressed * max_ratio` using exact `u128`
/// widening multiplication (zero overflow, zero division).
#[allow(clippy::too_many_arguments)]
pub fn archive_entry_allowed(
    listed: u64,
    max_entries: u64,
    compressed: u64,
    declared: u64,
    entry_limit: u64,
    used_expanded: u64,
    max_expanded: u64,
    ratio_floor: u64,
    max_ratio: u64,
) -> bool {
    let charged = if compressed >= declared {
        compressed
    } else {
        declared
    };
    let remaining = if max_expanded >= used_expanded {
        max_expanded - used_expanded
    } else {
        0
    };
    let basic_ok = ((listed <= max_entries) as u8)
        & ((charged <= entry_limit) as u8)
        & ((used_expanded <= max_expanded) as u8)
        & ((charged <= remaining) as u8);
    let ratio_limit = (compressed as u128) * (max_ratio as u128);
    let ratio_ok = ((declared <= ratio_floor) as u8) | (((declared as u128) <= ratio_limit) as u8);
    (basic_ok & ratio_ok) != 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gate_priority_matches_lean_model() {
        assert_eq!(
            gate_denial(true, false, false, true, false, false, false, false),
            GATE_FRESH
        );
        assert_eq!(
            gate_denial(false, false, false, true, false, false, false, false),
            GATE_NO_GRAPH
        );
        assert_eq!(
            gate_denial(false, true, false, true, false, false, false, false),
            GATE_INCOMPLETE
        );
        assert_eq!(
            gate_denial(false, true, true, true, false, false, false, false),
            GATE_COVERAGE_INCOMPLETE
        );
        assert_eq!(
            gate_denial(false, true, true, false, false, true, true, true),
            GATE_ADMITTED
        );
    }

    #[test]
    fn replayable_is_exact_negation_of_must_run() {
        for state in 0u8..=3 {
            for sel_item in [false, true] {
                for sel_group in [false, true] {
                    assert_eq!(
                        replayable(state, sel_item, sel_group),
                        !must_run(state, sel_item, sel_group)
                    );
                }
            }
        }
    }

    #[test]
    fn archive_budget_blocks_forged_zero_declared_and_high_ratio() {
        assert!(!archive_entry_allowed(
            1,
            10_000,
            25 * 1024 * 1024,
            0,
            20 * 1024 * 1024,
            0,
            64 * 1024 * 1024,
            1024 * 1024,
            500,
        ));
        assert!(!archive_entry_allowed(
            1,
            10_000,
            4096,
            4096 * 500 + 1,
            20 * 1024 * 1024,
            0,
            64 * 1024 * 1024,
            1024 * 1024,
            500,
        ));
        assert!(archive_entry_allowed(
            1,
            10_000,
            4096,
            4096 * 500,
            20 * 1024 * 1024,
            0,
            64 * 1024 * 1024,
            1024 * 1024,
            500,
        ));
        assert!(!archive_entry_allowed(
            1,
            u64::MAX,
            u64::MAX,
            u64::MAX,
            u64::MAX,
            1,
            u64::MAX,
            0,
            500,
        ));
    }

    #[test]
    fn trust_verdict_enforces_unsigned_and_digest_before_expiry() {
        assert_eq!(
            artifact_trust_verdict(
                false, false, TRUST_OK, TRUST_OK, TRUST_OK, false, false, false, false
            ),
            TRUST_NO_ATTESTATION
        );
        assert_eq!(
            artifact_trust_verdict(
                false, true, TRUST_OK, TRUST_OK, TRUST_OK, false, false, false, false
            ),
            TRUST_OK
        );
        let bad_digest = artifact_trust_integrity(true, true, true, false, true, true);
        assert_eq!(bad_digest, TRUST_DIGEST_MISMATCH);
        let expired_val = artifact_trust_validity(25, 5, 20, 3, true, true, true);
        assert_eq!(expired_val, TRUST_EXPIRED);
        let age_too_old = artifact_trust_age(100, 10, 50, 0, true, true, false, false);
        assert_eq!(age_too_old, TRUST_TOO_OLD);
        assert_eq!(
            artifact_trust_verdict(
                true,
                false,
                bad_digest,
                expired_val,
                age_too_old,
                true,
                true,
                true,
                true
            ),
            TRUST_DIGEST_MISMATCH
        );
        assert_eq!(
            artifact_trust_verdict(
                true,
                false,
                TRUST_OK,
                expired_val,
                age_too_old,
                true,
                true,
                true,
                true
            ),
            TRUST_EXPIRED
        );
        let good_val = artifact_trust_validity(10, 5, 20, 3, true, true, true);
        let good_age = artifact_trust_age(10, 5, 0, 0, false, false, false, false);
        assert_eq!(good_val, TRUST_OK);
        assert_eq!(good_age, TRUST_OK);
        assert_eq!(
            artifact_trust_verdict(
                true, false, TRUST_OK, good_val, good_age, true, true, true, true
            ),
            TRUST_OK
        );
    }
}
