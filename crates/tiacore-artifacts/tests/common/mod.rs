use chrono::DateTime;
use ed25519_dalek::SigningKey;
use pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
use tiacore_artifacts::trust::TiaArtifactSigningOptions;
use tiacore_wire::{
    artifacts::{TiaArtifactBaseline, TiaArtifactClaimV1, TiaArtifactId, TiaArtifactLineage},
    runtime_graph::{Baseline, BaselineSource, TiaRuntimeGraph, GRAPH_SCHEMA_VERSION},
};

pub const ISSUED: &str = "2026-07-31T00:00:00.000Z";
pub const EXPIRES: &str = "2026-08-02T00:00:00.000Z";
pub const DIGEST: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

pub fn graph(fingerprint: &str) -> TiaRuntimeGraph {
    TiaRuntimeGraph {
        baseline: Baseline {
            sha: "s".into(),
            source: Some(BaselineSource::Git),
            working_tree: Default::default(),
        },
        collection_coverage: Default::default(),
        collection_files: Default::default(),
        complete: true,
        coverage_complete: true,
        coverage_maps: Default::default(),
        edges: Default::default(),
        fingerprint: fingerprint.into(),
        partition: None,
        results: Default::default(),
        schema: GRAPH_SCHEMA_VERSION,
        test_coverage: Default::default(),
        test_edges: Default::default(),
        updated_at: ISSUED.into(),
    }
}

pub fn claim() -> TiaArtifactClaimV1 {
    TiaArtifactClaimV1 {
        expires_at: EXPIRES.into(),
        fingerprint: "fp".into(),
        graph_sha256: DIGEST.into(),
        issued_at: ISSUED.into(),
        lineage: TiaArtifactLineage {
            baseline: TiaArtifactBaseline {
                sha: "s".into(),
                source: Some(BaselineSource::Git),
            },
            parents: vec![TiaArtifactId::Str("p".into())],
            produced_at: ISSUED.into(),
            producer: None,
            run_id: "r".into(),
        },
        promoted: true,
        runner: None,
    }
}

pub fn key() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

pub fn signing() -> TiaArtifactSigningOptions {
    TiaArtifactSigningOptions {
        key_id: "k".into(),
        private_key: key().to_pkcs8_pem(LineEnding::LF).unwrap().to_string(),
        expires_in_seconds: None,
    }
}

pub fn public_key() -> String {
    key()
        .verifying_key()
        .to_public_key_pem(LineEnding::LF)
        .unwrap()
}

pub fn milliseconds(time: &str) -> i64 {
    DateTime::parse_from_rfc3339(time)
        .unwrap()
        .timestamp_millis()
}
