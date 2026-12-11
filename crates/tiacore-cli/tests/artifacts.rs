mod common;

use std::fs;

use common::{invoke_with, read, root};
use ed25519_dalek::SigningKey;
use pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
use serde_json::json;
use tiacore_artifacts::{
    archive::read_artifact_archive,
    trust::{verify_artifact_attestation, TiaArtifactTrustPolicy, VerifyArtifactInput},
};
use tiacore_store::FileGraphStore;
use tiacore_wire::{
    ports::{GraphCommit, GraphStore},
    runtime_graph::{TiaRuntimeGraph, GRAPH_SCHEMA_VERSION},
};

#[test]
fn signs_publishes_and_promotes_a_graph_from_the_store() {
    let root = root();
    let graph: TiaRuntimeGraph = serde_json::from_value(json!({
        "baseline": {"sha":"abc", "source":"git", "workingTree":{}},
        "complete":true, "coverageComplete":true, "collectionCoverage":{}, "collectionFiles":{},
        "coverageMaps":{}, "edges":{}, "fingerprint":"fixture", "results":{}, "schema":GRAPH_SCHEMA_VERSION,
        "testCoverage":{}, "testEdges":{}, "updatedAt":"2026-07-31T00:00:00.000Z",
    })).unwrap();
    let cache = root.path().join(".tia/runner");
    FileGraphStore::new()
        .commit(
            cache.to_str().unwrap(),
            GraphCommit {
                expected: None,
                expected_digest: None,
                graph,
                lock_timeout_ms: None,
                stale_lock_ms: None,
            },
        )
        .unwrap();
    let key = SigningKey::from_bytes(&[19; 32]);
    let pem = key.to_pkcs8_pem(LineEnding::LF).unwrap();
    let options = [
        "--cache-dir",
        ".tia/runner",
        "--output-dir",
        "artifacts",
        "--run-id",
        "run-1",
        "--runner",
        "runner",
        "--signing-key-id",
        "test-key",
        "--signing-key-env",
        "TEST_KEY",
        "--trust-expires-in",
        "3600",
        "--base-url",
        "https://example.invalid/archives",
        "--parent",
        "previous",
        "--no-prune",
    ];
    let publish = [
        &["artifacts", "publish", "--artifact-id", "first"][..],
        &options,
    ]
    .concat();
    let missing_key = invoke_with(root.path(), &publish, |_| {});
    assert_eq!(missing_key.code, 1);
    assert_eq!(
        missing_key.stderr,
        "TIA artifact signing key is missing from TEST_KEY\n"
    );
    let signer = |io: &mut tiacore_cli::CliIo<'_>| {
        io.env.insert("TEST_KEY".into(), pem.as_str().into());
    };
    let published = invoke_with(root.path(), &publish, signer);
    published.ok();
    let published = published.json();
    assert_eq!(published["artifactId"], "first");
    assert_eq!(published["promoted"], false);
    let promote = [
        &[
            "artifacts",
            "promote",
            "--artifact-id",
            "promoted",
            "--require-coverage",
            "--receipt",
            "receipts/promotion.json",
        ][..],
        &options,
    ]
    .concat();
    let promoted = invoke_with(root.path(), &promote, signer);
    promoted.ok();
    assert!(promoted.stdout.is_empty());
    let receipt = read(root.path(), "receipts/promotion.json");
    assert_eq!(receipt["promoted"], true);
    assert_eq!(receipt["baselineSha"], "abc");
    assert_eq!(receipt["keyId"], "test-key");
    assert_eq!(
        receipt["manifestUrl"],
        "https://example.invalid/archives/manifest.json"
    );
    let archive = receipt["artifactUrl"]
        .as_str()
        .unwrap()
        .rsplit('/')
        .next()
        .unwrap();
    let bytes = fs::read(root.path().join("artifacts").join(archive)).unwrap();
    let archive = read_artifact_archive(&bytes, Some("runner")).unwrap();
    let policy = TiaArtifactTrustPolicy {
        require_promoted: true,
        public_keys: [(
            "test-key".into(),
            key.verifying_key()
                .to_public_key_pem(LineEnding::LF)
                .unwrap(),
        )]
        .into(),
        ..Default::default()
    };
    let trust = verify_artifact_attestation(VerifyArtifactInput {
        attestation: archive.attestation.as_ref(),
        graph: &archive.graph,
        graph_sha256: Some(&archive.graph_sha256),
        now_ms: None,
        policy: Some(&policy),
        runner: Some("runner"),
    });
    assert!(trust.trusted, "{}", trust.reason);
    assert_eq!(
        receipt["sha256"],
        tiacore_wire::canonical::sha256_hex(&bytes)
    );
    assert!(root.path().join("artifacts/manifest.json").is_file());
}
