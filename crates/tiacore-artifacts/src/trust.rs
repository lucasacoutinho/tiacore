use std::collections::BTreeMap;

use base64::{
    alphabet,
    engine::{general_purpose::NO_PAD, GeneralPurpose},
    Engine,
};
use chrono::{DateTime, Timelike};
use ed25519_dalek::{Signature, Signer};
use serde::Serialize;
use tiacore_scalar::{
    artifact_trust_age, artifact_trust_integrity, artifact_trust_validity, artifact_trust_verdict,
    TRUST_BAD_SIGNATURE, TRUST_BAD_WINDOW, TRUST_DIGEST_MISMATCH, TRUST_EXPIRED,
    TRUST_IDENTITY_MISMATCH, TRUST_KEY_INVALID, TRUST_KEY_UNTRUSTED, TRUST_NOT_PROMOTED,
    TRUST_NOT_YET_VALID, TRUST_NO_ATTESTATION, TRUST_OK, TRUST_PREDATES_POLICY,
    TRUST_PRODUCER_UNTRUSTED, TRUST_RUNNER_MISMATCH, TRUST_SOURCE_UNTRUSTED, TRUST_TOO_OLD,
};
use tiacore_wire::{
    artifacts::{
        attestation_payload, is_valid_key_id, AttestationAlgorithm, TiaArtifactAttestationV1,
        TiaArtifactClaimV1, UnsignedAttestationV1, TIA_ARTIFACT_ATTESTATION_VERSION,
    },
    runtime_graph::{BaselineSource, TiaRuntimeGraph},
    TiaError,
};

use crate::{
    keys::{parse_private_key, parse_public_key, KeyError},
    support::now_ms,
};

pub use tiacore_wire::artifacts::parse_artifact_attestation;

const CLOCK_SKEW_MS: u64 = 5 * 60_000;
const SIGNATURE_ENCODING: GeneralPurpose = GeneralPurpose::new(
    &alphabet::URL_SAFE,
    NO_PAD.with_decode_allow_trailing_bits(true),
);

pub struct TiaArtifactSigningOptions {
    pub key_id: String,
    pub private_key: String,
    pub expires_in_seconds: Option<i64>,
}

#[derive(Clone, Default)]
pub struct TiaArtifactTrustPolicy {
    pub allow_unsigned: bool,
    pub allowed_baseline_sources: Option<Vec<BaselineSource>>,
    pub allowed_producers: Option<Vec<String>>,
    pub max_age_seconds: Option<f64>,
    pub not_before: Option<String>,
    pub public_keys: BTreeMap<String, String>,
    pub require_promoted: bool,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaArtifactTrustResult {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key_id: Option<String>,
    pub reason: String,
    pub trusted: bool,
}

pub struct VerifyArtifactInput<'a> {
    pub attestation: Option<&'a TiaArtifactAttestationV1>,
    pub graph: &'a TiaRuntimeGraph,
    pub graph_sha256: Option<&'a str>,
    pub now_ms: Option<i64>,
    pub policy: Option<&'a TiaArtifactTrustPolicy>,
    pub runner: Option<&'a str>,
}

pub fn create_artifact_attestation(
    claim: TiaArtifactClaimV1,
    options: &TiaArtifactSigningOptions,
) -> Result<TiaArtifactAttestationV1, TiaError> {
    if !is_valid_key_id(&options.key_id) {
        return Err(TiaError::Invalid(
            "TIA artifact signing key id is invalid".into(),
        ));
    }
    let key = parse_private_key(&options.private_key).map_err(|error| {
        TiaError::Invalid(
            match error {
                KeyError::Invalid => "TIA artifact signing key is not a valid private key",
                KeyError::WrongAlgorithm => "TIA artifact signing key must be Ed25519",
            }
            .into(),
        )
    })?;
    let unsigned = UnsignedAttestationV1 {
        algorithm: AttestationAlgorithm::Ed25519,
        claim,
        key_id: options.key_id.clone(),
        version: TIA_ARTIFACT_ATTESTATION_VERSION,
    };
    let signature = key.sign(attestation_payload(&unsigned).as_bytes());
    Ok(TiaArtifactAttestationV1 {
        algorithm: unsigned.algorithm,
        claim: unsigned.claim,
        key_id: unsigned.key_id,
        signature: SIGNATURE_ENCODING.encode(signature.to_bytes()),
        version: unsigned.version,
    })
}

fn reason(code: u8, key_id: Option<&str>) -> String {
    match code {
        TRUST_OK if key_id.is_none() => "unsigned artifacts explicitly allowed",
        TRUST_OK => "artifact signature and trust policy verified",
        TRUST_NO_ATTESTATION => "artifact has no valid attestation",
        TRUST_KEY_UNTRUSTED => {
            return format!(
                "artifact key is not trusted: {}",
                key_id.unwrap_or_default()
            )
        }
        TRUST_KEY_INVALID => {
            return format!(
                "trusted artifact key is invalid: {}",
                key_id.unwrap_or_default()
            )
        }
        TRUST_BAD_SIGNATURE => "artifact signature is invalid",
        TRUST_DIGEST_MISMATCH => "artifact graph digest does not match its attestation",
        TRUST_IDENTITY_MISMATCH => "artifact graph identity does not match its attestation",
        TRUST_RUNNER_MISMATCH => "artifact runner does not match its attestation",
        TRUST_NOT_YET_VALID => "artifact attestation is not valid yet",
        TRUST_EXPIRED => "artifact attestation has expired",
        TRUST_BAD_WINDOW => "artifact attestation has an invalid validity window",
        TRUST_TOO_OLD => "artifact attestation exceeds the allowed age",
        TRUST_PREDATES_POLICY => "artifact predates the trust policy",
        TRUST_NOT_PROMOTED => "artifact is not a promoted baseline",
        TRUST_PRODUCER_UNTRUSTED => "artifact producer is not trusted",
        TRUST_SOURCE_UNTRUSTED => "artifact baseline source is not trusted",
        _ => unreachable!("unknown artifact trust verdict"),
    }
    .into()
}

pub(crate) fn timestamp_ms(value: &str) -> Option<i64> {
    DateTime::parse_from_rfc3339(value)
        .ok()
        .filter(|time| time.nanosecond() < 1_000_000_000)
        .map(|time| time.timestamp_millis())
}

// Move the signed epoch to the middle of u64, preserving order and deltas.
fn scalar_time(time: i64) -> u64 {
    (time as u64) ^ (1_u64 << 63)
}

fn integrity(
    attestation: &TiaArtifactAttestationV1,
    input: &VerifyArtifactInput<'_>,
    policy: &TiaArtifactTrustPolicy,
) -> u8 {
    let public_key = policy.public_keys.get(&attestation.key_id);
    let key = public_key.map(|key| parse_public_key(key));
    let signature_ok = if let Some(Ok(key)) = &key {
        SIGNATURE_ENCODING
            .decode(&attestation.signature)
            .ok()
            .and_then(|bytes| Signature::from_slice(&bytes).ok())
            .is_some_and(|signature| {
                let payload = attestation_payload(&attestation.clone().into());
                key.verify_strict(payload.as_bytes(), &signature).is_ok()
            })
    } else {
        false
    };
    let claim = &attestation.claim;
    artifact_trust_integrity(
        public_key.is_some(),
        !matches!(key, Some(Err(KeyError::Invalid))),
        signature_ok,
        input.graph_sha256 == Some(claim.graph_sha256.as_str()),
        claim.fingerprint == input.graph.fingerprint
            && claim.lineage.baseline.sha == input.graph.baseline.sha
            && claim.lineage.baseline.source == input.graph.baseline.source,
        input
            .runner
            .is_none_or(|runner| claim.runner.as_deref() == Some(runner)),
    )
}

fn age(now: u64, issued: u64, policy: &TiaArtifactTrustPolicy) -> u8 {
    let max_ms = policy.max_age_seconds.unwrap_or_default() * 1000.0;
    // For a negative bound, shift the clock forward and compare to zero.
    let age_clock = if max_ms < 0.0 {
        now.checked_add((-max_ms).ceil() as u64)
    } else {
        Some(now)
    };
    let not_before = policy.not_before.as_deref().and_then(timestamp_ms);
    artifact_trust_age(
        age_clock.unwrap_or(now),
        issued,
        max_ms as u64,
        scalar_time(not_before.unwrap_or_default()),
        policy.max_age_seconds.is_some(),
        !max_ms.is_nan() && max_ms != f64::NEG_INFINITY && age_clock.is_some(),
        policy.not_before.is_some(),
        not_before.is_some(),
    )
}

pub fn verify_artifact_attestation(input: VerifyArtifactInput<'_>) -> TiaArtifactTrustResult {
    let default = TiaArtifactTrustPolicy::default();
    let policy = input.policy.unwrap_or(&default);
    // The public wire struct is constructible by host code. Validate it at the
    // trust boundary just as when it arrives in a ZIP.
    let attestation = input
        .attestation
        .and_then(|value| serde_json::to_value(value).ok())
        .and_then(|value| parse_artifact_attestation(&value));
    let Some(attestation) = attestation else {
        let verdict = artifact_trust_verdict(
            false,
            policy.allow_unsigned,
            TRUST_OK,
            TRUST_OK,
            TRUST_OK,
            false,
            false,
            true,
            true,
        );
        return TiaArtifactTrustResult {
            key_id: None,
            reason: reason(verdict, None),
            trusted: verdict == TRUST_OK,
        };
    };
    let claim = &attestation.claim;
    let now = scalar_time(input.now_ms.unwrap_or_else(now_ms));
    let issued = timestamp_ms(&claim.issued_at);
    let expires = timestamp_ms(&claim.expires_at);
    let issued_at = scalar_time(issued.unwrap_or_default());
    let validity = artifact_trust_validity(
        now,
        issued_at,
        scalar_time(expires.unwrap_or_default()),
        CLOCK_SKEW_MS,
        input.now_ms != Some(i64::MIN),
        issued.is_some(),
        expires.is_some(),
    );
    let verdict = artifact_trust_verdict(
        true,
        policy.allow_unsigned,
        integrity(&attestation, &input, policy),
        validity,
        age(now, issued_at, policy),
        policy.require_promoted,
        claim.promoted,
        policy.allowed_producers.as_ref().is_none_or(|allowed| {
            claim
                .lineage
                .producer
                .as_ref()
                .is_some_and(|producer| allowed.contains(producer))
        }),
        policy
            .allowed_baseline_sources
            .as_ref()
            .is_none_or(|allowed| {
                claim
                    .lineage
                    .baseline
                    .source
                    .is_some_and(|source| allowed.contains(&source))
            }),
    );
    TiaArtifactTrustResult {
        reason: reason(verdict, Some(&attestation.key_id)),
        key_id: Some(attestation.key_id),
        trusted: verdict == TRUST_OK,
    }
}
