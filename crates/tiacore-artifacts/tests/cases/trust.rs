use base64::{
    engine::general_purpose::{STANDARD, URL_SAFE_NO_PAD},
    Engine,
};
use pkcs8::{EncodePrivateKey, EncodePublicKey};
use tiacore_artifacts::trust::{
    create_artifact_attestation, verify_artifact_attestation, TiaArtifactSigningOptions,
    TiaArtifactTrustPolicy, VerifyArtifactInput,
};
use tiacore_wire::{
    artifacts::TiaArtifactAttestationV1,
    runtime_graph::{BaselineSource, TiaRuntimeGraph},
};

use crate::common::{self, claim, graph, key, milliseconds, public_key, signing, DIGEST};

fn policy() -> TiaArtifactTrustPolicy {
    let mut policy = TiaArtifactTrustPolicy::default();
    policy.public_keys.insert("k".into(), public_key());
    policy
}

fn input<'a>(
    attestation: Option<&'a TiaArtifactAttestationV1>,
    graph: &'a TiaRuntimeGraph,
    policy: &'a TiaArtifactTrustPolicy,
) -> VerifyArtifactInput<'a> {
    VerifyArtifactInput {
        attestation,
        graph,
        graph_sha256: Some(DIGEST),
        now_ms: Some(milliseconds("2026-08-01T00:00:00Z")),
        policy: Some(policy),
        runner: None,
    }
}

#[test]
fn key_encodings_match_node_ed25519_signature() {
    let private_pem = signing().private_key;
    let public_pem = public_key();
    let key = key();
    let private_der = key.to_pkcs8_der().unwrap();
    let public_der = key.verifying_key().to_public_key_der().unwrap();
    let private = [
        private_pem.clone(),
        private_pem.trim().replace('\n', "\\n"),
        format!("  {}\n", STANDARD.encode(private_der.as_bytes())),
        URL_SAFE_NO_PAD.encode(private_der.as_bytes()),
    ];
    let public = [
        public_pem.clone(),
        public_pem.trim().replace('\n', "\\n"),
        STANDARD.encode(public_der.as_bytes()),
        URL_SAFE_NO_PAD.encode(public_der.as_bytes()),
    ];
    let graph = graph("fp");
    for (private_key, public_key) in private.into_iter().zip(public) {
        let attestation = create_artifact_attestation(
            claim(),
            &TiaArtifactSigningOptions {
                private_key,
                ..signing()
            },
        )
        .unwrap();
        assert_eq!(attestation.signature.len(), 86);
        assert_eq!(
            attestation.signature,
            "om69qh6w3wUF7G0yWPDRLEd4V9Xito477t7AFSX5EbLXPyO2uoALG4uYWxEcjq-XbfIhHkozEalpvxEqy6Z6CQ"
        );
        let mut trust = policy();
        trust.public_keys.insert("k".into(), public_key);
        let result = verify_artifact_attestation(input(Some(&attestation), &graph, &trust));
        assert!(result.trusted);
        assert_eq!(result.key_id.as_deref(), Some("k"));
        assert_eq!(
            result.reason,
            "artifact signature and trust policy verified"
        );
    }
}

#[test]
fn unsigned_and_malformed_attestations_are_subject_to_unsigned_policy() {
    let graph = graph("fp");
    let mut trust = policy();
    let mut malformed = create_artifact_attestation(claim(), &signing()).unwrap();
    malformed.version = 2;
    for attestation in [None, Some(&malformed)] {
        let result = verify_artifact_attestation(input(attestation, &graph, &trust));
        assert!(!result.trusted);
        assert_eq!(result.reason, "artifact has no valid attestation");
    }
    trust.allow_unsigned = true;
    let result = verify_artifact_attestation(input(Some(&malformed), &graph, &trust));
    assert!(result.trusted);
    assert_eq!(result.reason, "unsigned artifacts explicitly allowed");
}

#[test]
fn verdict_priority_selects_the_first_of_overlapping_failures() {
    let mut graph = graph("wrong");
    let mut claim = claim();
    claim.issued_at = "2026-08-01T00:06:00Z".into();
    claim.expires_at = "2026-07-31T00:00:00Z".into();
    claim.promoted = false;
    let mut trust = TiaArtifactTrustPolicy {
        allow_unsigned: true,
        max_age_seconds: Some(f64::NAN),
        not_before: Some("2026-08-03T00:00:00Z".into()),
        require_promoted: true,
        allowed_baseline_sources: Some(vec![BaselineSource::Filesystem]),
        allowed_producers: Some(vec!["ci".into()]),
        ..Default::default()
    };
    let sign = |claim| create_artifact_attestation(claim, &signing()).unwrap();
    let mut attestation = sign(claim.clone());
    attestation.signature = "A".repeat(86);
    let check = |expected: &str,
                 attestation: &TiaArtifactAttestationV1,
                 graph: &TiaRuntimeGraph,
                 trust: &TiaArtifactTrustPolicy,
                 digest: Option<&str>,
                 runner: Option<&str>| {
        let result = verify_artifact_attestation(VerifyArtifactInput {
            graph_sha256: digest,
            runner,
            ..input(Some(attestation), graph, trust)
        });
        assert!(!result.trusted);
        assert_eq!(result.reason, expected);
    };
    let wrong_digest = Some("wrong");
    let runner = Some("node");
    check(
        "artifact key is not trusted: k",
        &attestation,
        &graph,
        &trust,
        wrong_digest,
        runner,
    );
    trust.public_keys.insert("k".into(), "bad material".into());
    check(
        "trusted artifact key is invalid: k",
        &attestation,
        &graph,
        &trust,
        wrong_digest,
        runner,
    );
    trust.public_keys.insert("k".into(), public_key());
    check(
        "artifact signature is invalid",
        &attestation,
        &graph,
        &trust,
        wrong_digest,
        runner,
    );
    attestation = sign(claim.clone());
    check(
        "artifact graph digest does not match its attestation",
        &attestation,
        &graph,
        &trust,
        wrong_digest,
        runner,
    );
    check(
        "artifact graph identity does not match its attestation",
        &attestation,
        &graph,
        &trust,
        Some(DIGEST),
        runner,
    );
    graph.fingerprint = "fp".into();
    check(
        "artifact runner does not match its attestation",
        &attestation,
        &graph,
        &trust,
        Some(DIGEST),
        runner,
    );
    check(
        "artifact attestation is not valid yet",
        &attestation,
        &graph,
        &trust,
        Some(DIGEST),
        None,
    );
    claim.issued_at = "2026-08-01T00:05:00Z".into();
    check(
        "artifact attestation has expired",
        &sign(claim.clone()),
        &graph,
        &trust,
        Some(DIGEST),
        None,
    );
    claim.expires_at = "2026-08-01T00:01:00Z".into();
    check(
        "artifact attestation has an invalid validity window",
        &sign(claim.clone()),
        &graph,
        &trust,
        Some(DIGEST),
        None,
    );
    claim.issued_at = common::ISSUED.into();
    check(
        "artifact attestation exceeds the allowed age",
        &sign(claim.clone()),
        &graph,
        &trust,
        Some(DIGEST),
        None,
    );
    trust.max_age_seconds = Some(86_399.999);
    check(
        "artifact attestation exceeds the allowed age",
        &sign(claim.clone()),
        &graph,
        &trust,
        Some(DIGEST),
        None,
    );
    trust.max_age_seconds = Some(86_400.0);
    check(
        "artifact predates the trust policy",
        &sign(claim.clone()),
        &graph,
        &trust,
        Some(DIGEST),
        None,
    );
    trust.not_before = Some("invalid".into());
    check(
        "artifact predates the trust policy",
        &sign(claim.clone()),
        &graph,
        &trust,
        Some(DIGEST),
        None,
    );
    trust.not_before = Some(common::ISSUED.into());
    check(
        "artifact is not a promoted baseline",
        &sign(claim.clone()),
        &graph,
        &trust,
        Some(DIGEST),
        None,
    );
    claim.promoted = true;
    check(
        "artifact producer is not trusted",
        &sign(claim.clone()),
        &graph,
        &trust,
        Some(DIGEST),
        None,
    );
    claim.lineage.producer = Some("ci".into());
    check(
        "artifact baseline source is not trusted",
        &sign(claim.clone()),
        &graph,
        &trust,
        Some(DIGEST),
        None,
    );
    trust.allowed_baseline_sources = Some(vec![BaselineSource::Git]);
    assert!(verify_artifact_attestation(input(Some(&sign(claim)), &graph, &trust)).trusted);
}

#[test]
fn digest_failure_precedes_expiry_and_errors_exclude_private_material() {
    let graph = graph("fp");
    let trust = policy();
    let attestation = create_artifact_attestation(claim(), &signing()).unwrap();
    let result = verify_artifact_attestation(VerifyArtifactInput {
        now_ms: Some(milliseconds(common::EXPIRES)),
        graph_sha256: None,
        ..input(Some(&attestation), &graph, &trust)
    });
    assert_eq!(
        result.reason,
        "artifact graph digest does not match its attestation"
    );
    for (key_id, reason) in [
        ("wrong key", "TIA artifact signing key id is invalid"),
        ("k", "TIA artifact signing key is not a valid private key"),
    ] {
        let error = create_artifact_attestation(
            claim(),
            &TiaArtifactSigningOptions {
                key_id: key_id.into(),
                private_key: "private material".into(),
                expires_in_seconds: None,
            },
        )
        .unwrap_err();
        assert_eq!(error.to_string(), reason);
    }
}

#[test]
fn invalid_clock_and_nonfinite_age_preserve_trust_verdicts() {
    let graph = graph("fp");
    let mut trust = policy();
    let attestation = create_artifact_attestation(claim(), &signing()).unwrap();
    let invalid = verify_artifact_attestation(VerifyArtifactInput {
        now_ms: Some(i64::MIN),
        ..input(Some(&attestation), &graph, &trust)
    });
    assert!(!invalid.trusted);
    assert_eq!(invalid.reason, "artifact attestation is not valid yet");
    for (age, trusted) in [
        (f64::NAN, false),
        (f64::NEG_INFINITY, false),
        (f64::INFINITY, true),
    ] {
        trust.max_age_seconds = Some(age);
        let result = verify_artifact_attestation(input(Some(&attestation), &graph, &trust));
        assert_eq!(result.trusted, trusted);
        if !trusted {
            assert_eq!(
                result.reason,
                "artifact attestation exceeds the allowed age"
            );
        }
    }
}
