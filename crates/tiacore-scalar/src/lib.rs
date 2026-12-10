#![no_std]

//! Zero-dependency scalar decision kernels for tiacore.
//!
//! Every public function here stays inside Anneal's scalar MIR profile
//! (pointer-free, panic-free, overflow-free, no heap allocation, no returning
//! function calls) so `cargo anneal verify` can check the compiled `rustc` MIR
//! directly in Lean 4.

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
    if fresh {
        GATE_FRESH
    } else if !has_baseline {
        GATE_NO_GRAPH
    } else if !complete {
        GATE_INCOMPLETE
    } else if coverage_requested && !coverage_complete {
        GATE_COVERAGE_INCOMPLETE
    } else if !fingerprint_match {
        GATE_FINGERPRINT
    } else if !environment_match {
        GATE_ENVIRONMENT
    } else if !changes_available {
        GATE_CHANGES_UNAVAILABLE
    } else {
        GATE_ADMITTED
    }
}

/// Whether a graph may be published (`proofs/Tia/Artifact.lean`: `publishable`).
pub fn artifact_publishable(complete: bool, partition: bool) -> bool {
    complete || partition
}

/// Whether a graph may be promoted as a trusted baseline
/// (`proofs/Tia/Artifact.lean`: `promotable`).
pub fn artifact_promotable(
    require_coverage: bool,
    complete: bool,
    partition: bool,
    coverage_complete: bool,
) -> bool {
    complete && !partition && (!require_coverage || coverage_complete)
}

/// Artifact trust verdict matching `proofs/Tia/Artifact.lean` (`Trust.verdict`)
/// and `src/engine/artifacts/trust.ts`.
///
/// All timestamp checks are written in overflow-free difference form so any
/// `u64` timestamp combination is safe without wrapping or panicking.
/// `timestamps_valid` is false whenever `now`, `issued_at`, `expires_at`,
/// `max_age_ms`, or `not_before_ms` failed to parse (mirroring JS `NaN`).
#[allow(clippy::too_many_arguments)]
pub fn artifact_trust_verdict(
    has_attestation: bool,
    allow_unsigned: bool,
    key_known: bool,
    key_usable: bool,
    signature_ok: bool,
    digest_ok: bool,
    identity_ok: bool,
    runner_ok: bool,
    now_ms: u64,
    issued_at_ms: u64,
    expires_at_ms: u64,
    skew_ms: u64,
    now_valid: bool,
    issued_valid: bool,
    expires_valid: bool,
    has_max_age: bool,
    max_age_valid: bool,
    max_age_ms: u64,
    has_not_before: bool,
    not_before_valid: bool,
    not_before_ms: u64,
    require_promoted: bool,
    promoted: bool,
    producer_ok: bool,
    source_ok: bool,
) -> u8 {
    if !has_attestation {
        if allow_unsigned {
            TRUST_OK
        } else {
            TRUST_NO_ATTESTATION
        }
    } else if !key_known {
        TRUST_KEY_UNTRUSTED
    } else if !key_usable {
        TRUST_KEY_INVALID
    } else if !signature_ok {
        TRUST_BAD_SIGNATURE
    } else if !digest_ok {
        TRUST_DIGEST_MISMATCH
    } else if !identity_ok {
        TRUST_IDENTITY_MISMATCH
    } else if !runner_ok {
        TRUST_RUNNER_MISMATCH
    } else if !now_valid
        || !issued_valid
        || (issued_at_ms > now_ms && issued_at_ms - now_ms > skew_ms)
    {
        TRUST_NOT_YET_VALID
    } else if !expires_valid || now_ms >= expires_at_ms {
        TRUST_EXPIRED
    } else if issued_at_ms >= expires_at_ms {
        TRUST_BAD_WINDOW
    } else if has_max_age
        && (!max_age_valid || (now_ms > issued_at_ms && now_ms - issued_at_ms > max_age_ms))
    {
        TRUST_TOO_OLD
    } else if has_not_before && (!not_before_valid || issued_at_ms < not_before_ms) {
        TRUST_PREDATES_POLICY
    } else if require_promoted && !promoted {
        TRUST_NOT_PROMOTED
    } else if !producer_ok {
        TRUST_PRODUCER_UNTRUSTED
    } else if !source_ok {
        TRUST_SOURCE_UNTRUSTED
    } else {
        TRUST_OK
    }
}

/// Whether a cached test outcome may be replayed (`proofs/Tia/Replay.lean`).
pub fn replayable(state: u8, selected_item: bool, selected_group: bool) -> bool {
    state != STATE_FAILED && !selected_item && !selected_group
}

/// Whether a cached test must execute (`proofs/Tia/Replay.lean`).
/// Always exact logical negation of `replayable`.
pub fn must_run(state: u8, selected_item: bool, selected_group: bool) -> bool {
    state == STATE_FAILED || selected_item || selected_group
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
    let sel_has = sel_ran || sel_in_scope;
    let full_has = full_ran || full_in_scope;
    if !sel_has || !full_has {
        return false;
    }
    let sel_eff = if sel_ran { sel_outcome } else { OUTCOME_PASSED };
    let full_eff = if full_ran {
        full_outcome
    } else {
        OUTCOME_PASSED
    };
    sel_eff == full_eff && (sel_eff == OUTCOME_PASSED || sel_eff == OUTCOME_FAILED)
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
    missed_count == 0
        && sel_complete
        && full_complete
        && outcomes_eq
        && deps_eq
        && (!coverage_checked || coverage_eq)
}

/// Coarse group residue predicate (`proofs/Tia/Model.lean`: `Problem.residue`).
pub fn is_residue(in_coarse: bool, exact: bool, any_member_has_dep: bool) -> bool {
    in_coarse && (!exact || !any_member_has_dep)
}

/// Selection trip-wire classification for one changed path (`proofs/Tia/Model.lean`).
pub fn change_trip_kind(is_structural: bool, on_unknown_full: bool, is_known: bool) -> u8 {
    if is_structural {
        TRIP_STRUCTURAL
    } else if on_unknown_full && !is_known {
        TRIP_UNKNOWN
    } else {
        TRIP_NONE
    }
}

/// Single-counter monotonic delta step (`proofs/Tia/Window.lean`: `Cov.delta`).
/// Written without `saturating_sub` to keep MIR call-free for Anneal Profile v1.
#[allow(clippy::implicit_saturating_sub)]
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
/// `ratio_floor` whose `declared > compressed * max_ratio` without ever
/// overflowing `u64` multiplication.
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
    if listed > max_entries {
        return false;
    }
    let charged = if compressed >= declared {
        compressed
    } else {
        declared
    };
    if charged > entry_limit {
        return false;
    }
    if used_expanded > max_expanded || charged > max_expanded - used_expanded {
        return false;
    }
    if declared > ratio_floor {
        if max_ratio == 0 || compressed == 0 {
            return false;
        }
        let q = declared / max_ratio;
        let r = declared % max_ratio;
        if q > compressed || (q == compressed && r != 0) {
            return false;
        }
    }
    true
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
        // Stored entry with declared=0, compressed=25MiB exceeds 20MiB cap.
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
        // Ratio 501x above 1MiB floor rejected without u64 overflow even near u64::MAX.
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
        // Extreme u64::MAX inputs do not panic or wrap.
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
                false, false, false, false, false, false, false, false, 10, 5, 20, 3, true, true,
                true, false, true, 0, false, true, 0, true, true, true, true,
            ),
            TRUST_NO_ATTESTATION
        );
        assert_eq!(
            artifact_trust_verdict(
                true, false, true, true, true, false, true, true, 25, 5, 20, 3, true, true, true,
                false, true, 0, false, true, 0, true, true, true, true,
            ),
            TRUST_DIGEST_MISMATCH
        );
        assert_eq!(
            artifact_trust_verdict(
                true, false, true, true, true, true, true, true, 10, 5, 20, 3, true, true, true,
                false, true, 0, false, true, 0, true, true, true, true,
            ),
            TRUST_OK
        );
    }
}
