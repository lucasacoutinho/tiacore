use std::{
    collections::BTreeMap,
    io::{Cursor, Write},
    ops::ControlFlow,
};

use ed25519_dalek::SigningKey;
use ephyra::{Gen, GenExt, Source};
use pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
use serde_json::json;
use tiacore_artifacts::{
    archive::{
        read_artifact_archive, write_artifact_archive, MAX_ARTIFACT_GRAPH_BYTES,
        MAX_COMPRESSION_RATIO, RATIO_FLOOR_BYTES,
    },
    portable_graph::portable_graph_bytes,
    trust::{
        create_artifact_attestation, verify_artifact_attestation, TiaArtifactSigningOptions,
        TiaArtifactTrustPolicy, VerifyArtifactInput,
    },
};
use tiacore_core::path::is_safe_runner;
use tiacore_store::coverage::empty_graph;
use tiacore_wire::{
    artifacts::{
        parse_artifact_attestation, TiaArtifactAttestationV1, TiaArtifactBaseline,
        TiaArtifactClaimV1, TiaArtifactId, TiaArtifactLineage,
    },
    canonical::sha256_hex,
    runtime_graph::TiaRuntimeGraph,
};
use zip::{write::SimpleFileOptions, CompressionMethod, ZipArchive, ZipWriter};

use crate::wire::runtime::{runtime_graphs, UPDATED_AT};

#[derive(Clone, Debug, PartialEq)]
struct ArchiveLayout {
    runner: Option<String>,
    hidden: bool,
}

impl ArchiveLayout {
    fn path(&self, file: &str) -> String {
        let directory = if self.hidden { ".tia/" } else { "" };
        match &self.runner {
            Some(runner) => format!("{directory}{runner}/{file}"),
            None => format!("{directory}{file}"),
        }
    }
}

#[ephyra::generator]
fn valid_archive_layout(layout: &ArchiveLayout) -> bool {
    layout.runner.as_deref().is_none_or(is_safe_runner)
}

fn archive_layout_metrics(layout: &ArchiveLayout, _: usize) -> Vec<(&'static str, f64)> {
    // Zero runner components indicates the default graph path.
    vec![
        (
            "runner components",
            layout
                .runner
                .as_ref()
                .map_or(0, |runner| runner.split('/').count()) as f64,
        ),
        ("hidden directory", u8::from(layout.hidden) as f64),
    ]
}

fn runner(source: &mut Source) -> String {
    let suffix: u32 = source.int(..);
    let name = source.pick(&["node", "vitest", "bun", "\u{10000}", "\u{e000}"]);
    if source.bool() {
        format!("{name}/r{suffix}")
    } else {
        format!("{name}-{suffix}")
    }
}

#[ephyra::generator(valid_archive_layout, metrics = archive_layout_metrics)]
fn archive_layouts() -> impl Gen<Value = ArchiveLayout> {
    (|source: &mut Source| ArchiveLayout {
        hidden: source.bool(),
        runner: source.bool().then(|| runner(source)),
    })
    .with_shrink(|layout, visit| {
        // Removing the runner or hidden prefix shortens the path.
        if layout.runner.is_some() {
            visit(ArchiveLayout {
                runner: None,
                ..layout.clone()
            })?;
        }
        if layout.hidden {
            visit(ArchiveLayout {
                hidden: false,
                ..layout.clone()
            })?;
        }
        ControlFlow::Continue(())
    })
    .with_mutate(|layout, source| {
        let mut layout = layout.clone();
        if source.bool() {
            layout.hidden = !layout.hidden;
        } else {
            layout.runner = source.bool().then(|| runner(source));
        }
        layout
    })
}

#[ephyra::test(config = crate::coverage_for("tiacore_artifacts"))]
fn archive_is_byte_deterministic_and_roundtrips_default_and_scoped_paths(
    #[ephyra(gen = runtime_graphs())] graph: TiaRuntimeGraph,
    #[ephyra(gen = archive_layouts())] layout: ArchiveLayout,
    metadata: u32,
) {
    let graph_bytes = serde_json::to_vec(&graph).unwrap();
    let entries = [
        (layout.path("graph.json"), graph_bytes.clone()),
        (layout.path("notes.txt"), metadata.to_string().into_bytes()),
    ];
    let first = write_artifact_archive(&entries).unwrap();
    assert_eq!(write_artifact_archive(&entries).unwrap(), first);

    let parsed = read_artifact_archive(&first, layout.runner.as_deref()).unwrap();
    assert_eq!(parsed.graph, graph);
    assert_eq!(parsed.graph_sha256, sha256_hex(&graph_bytes));
    assert_eq!(parsed.attestation, None);
    if layout.runner.is_some() {
        assert!(read_artifact_archive(&first, None).is_none());
    }
    assert!(read_artifact_archive(&first, Some("different-runner")).is_none());
}

fn fixture_graph() -> TiaRuntimeGraph {
    TiaRuntimeGraph {
        fingerprint: "fixture".into(),
        ..empty_graph()
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_artifacts"))]
fn archive_rejects_unsafe_and_duplicate_entry_names(
    #[ephyra(gen = archive_layouts())] layout: ArchiveLayout,
    suffix: u16,
) {
    let graph = portable_graph_bytes(&fixture_graph(), MAX_ARTIFACT_GRAPH_BYTES).unwrap();
    let graph_path = layout.path("graph.json");
    let original_name = format!("notes-a-{suffix}.txt");
    let duplicate_name = format!("notes-b-{suffix}.txt");
    let control = write_artifact_archive(&[
        (graph_path.as_str(), graph.as_slice()),
        (&original_name, b"one"),
        (&duplicate_name, b"two"),
    ])
    .unwrap();
    assert_eq!(
        read_artifact_archive(&control, layout.runner.as_deref())
            .unwrap()
            .graph,
        fixture_graph()
    );

    for name in [
        format!("../ignored-{suffix}"),
        format!("nested/../ignored-{suffix}"),
        format!("/ignored-{suffix}"),
        format!("C:ignored-{suffix}"),
        format!("nested\\ignored-{suffix}"),
    ] {
        let zip =
            write_artifact_archive(&[(graph_path.as_str(), graph.as_slice()), (&name, b"ignored")])
                .unwrap();
        assert!(
            read_artifact_archive(&zip, layout.runner.as_deref()).is_none(),
            "{name:?}"
        );
    }

    // The writer refuses duplicate names, so alias the two equal-length labels
    // in the local header and central directory of the otherwise valid ZIP.
    let mut duplicate = control;
    let positions: Vec<_> = duplicate
        .windows(duplicate_name.len())
        .enumerate()
        .filter_map(|(index, bytes)| (bytes == duplicate_name.as_bytes()).then_some(index))
        .collect();
    assert_eq!(positions.len(), 2);
    for index in positions {
        duplicate[index..index + original_name.len()].copy_from_slice(original_name.as_bytes());
    }
    assert!(read_artifact_archive(&duplicate, layout.runner.as_deref()).is_none());
}

fn stored_graph_zip(graph: &[u8]) -> Vec<u8> {
    let mut archive = ZipWriter::new(Cursor::new(Vec::new()));
    let options = SimpleFileOptions::default().compression_method(CompressionMethod::Stored);
    archive.start_file("graph.json", options).unwrap();
    archive.write_all(graph).unwrap();
    archive.finish().unwrap().into_inner()
}

#[test]
fn archive_rejects_graphs_over_size_and_inflation_limits() {
    // Whitespace leaves the JSON valid on both sides of each limit.
    let mut graph = portable_graph_bytes(&fixture_graph(), MAX_ARTIFACT_GRAPH_BYTES).unwrap();
    graph.resize(RATIO_FLOOR_BYTES as usize, b' ');
    let allowed = write_artifact_archive(&[("graph.json", graph.as_slice())]).unwrap();
    assert!(read_artifact_archive(&allowed, None).is_some());

    graph.push(b' ');
    let over_ratio = write_artifact_archive(&[("graph.json", graph.as_slice())]).unwrap();
    let mut zip = ZipArchive::new(Cursor::new(&over_ratio)).unwrap();
    let entry = zip.by_index_raw(0).unwrap();
    assert!(entry.size() > entry.compressed_size() * MAX_COMPRESSION_RATIO);
    assert!(read_artifact_archive(&over_ratio, None).is_none());

    graph.resize(MAX_ARTIFACT_GRAPH_BYTES as usize, b' ');
    assert!(read_artifact_archive(&stored_graph_zip(&graph), None).is_some());
    graph.push(b' ');
    assert!(read_artifact_archive(&stored_graph_zip(&graph), None).is_none());
}

const EXPIRES_AT: &str = "2026-12-11T00:00:00.000Z";
const VALID_NOW_MS: i64 = 1_796_904_000_000;
const EXPIRED_NOW_MS: i64 = 1_797_033_600_000;

fn signing_coverage() -> ephyra::Config {
    let mut config = crate::coverage_for("tiacore_artifacts");
    // Each case signs once and performs five real Ed25519 verifications.
    config.tests = 512;
    config
}

#[ephyra::test(config = signing_coverage())]
fn signed_artifact_verifies_and_integrity_precedes_expiry(
    #[ephyra(gen = runtime_graphs())] graph: TiaRuntimeGraph,
    #[ephyra(gen = archive_layouts())] layout: ArchiveLayout,
    seed: [u8; 32],
    parent: i32,
) {
    let key = SigningKey::from_bytes(&seed);
    let key_id = "test-ed25519";
    let signing = TiaArtifactSigningOptions {
        key_id: key_id.into(),
        private_key: key.to_pkcs8_pem(LineEnding::LF).unwrap().to_string(),
        expires_in_seconds: None,
    };
    let producer = format!("producer-{parent}");
    let policy = TiaArtifactTrustPolicy {
        require_promoted: true,
        allowed_producers: Some(vec![producer.clone()]),
        public_keys: BTreeMap::from([(
            key_id.into(),
            key.verifying_key()
                .to_public_key_pem(LineEnding::LF)
                .unwrap(),
        )]),
        ..TiaArtifactTrustPolicy::default()
    };

    let mut graph_bytes = serde_json::to_vec(&graph).unwrap();
    let digest = sha256_hex(&graph_bytes);
    let claim = TiaArtifactClaimV1 {
        expires_at: EXPIRES_AT.into(),
        fingerprint: graph.fingerprint.clone(),
        graph_sha256: digest.clone(),
        issued_at: UPDATED_AT.into(),
        lineage: TiaArtifactLineage {
            baseline: TiaArtifactBaseline {
                sha: graph.baseline.sha.clone(),
                source: graph.baseline.source,
            },
            parents: vec![
                TiaArtifactId::Int(i64::from(parent)),
                TiaArtifactId::Str(format!("ref-{parent}")),
            ],
            produced_at: UPDATED_AT.into(),
            producer: Some(producer),
            run_id: format!("run-{parent}"),
        },
        promoted: true,
        runner: layout.runner.clone(),
    };
    let signed = create_artifact_attestation(claim, &signing).unwrap();
    let decoded = parse_artifact_attestation(&json!(signed)).unwrap();
    assert_eq!(decoded, signed);

    let archive = write_artifact_archive(&[
        (layout.path("graph.json"), graph_bytes.clone()),
        (
            layout.path("attestation.json"),
            serde_json::to_vec(&signed).unwrap(),
        ),
    ])
    .unwrap();
    let parsed = read_artifact_archive(&archive, layout.runner.as_deref()).unwrap();
    assert_eq!(parsed.attestation.as_ref(), Some(&signed));
    assert_eq!(parsed.graph, graph);
    assert_eq!(parsed.graph_sha256, digest);

    let verify = |attestation: &TiaArtifactAttestationV1, digest: &str, now| {
        verify_artifact_attestation(VerifyArtifactInput {
            attestation: Some(attestation),
            graph: &parsed.graph,
            graph_sha256: Some(digest),
            now_ms: Some(now),
            policy: Some(&policy),
            runner: layout.runner.as_deref(),
        })
    };
    let trusted = verify(
        parsed.attestation.as_ref().unwrap(),
        &parsed.graph_sha256,
        VALID_NOW_MS,
    );
    assert!(trusted.trusted, "{}", trusted.reason);
    assert_eq!(trusted.key_id.as_deref(), Some(key_id));

    graph_bytes.push(b' ');
    let tampered_digest = sha256_hex(&graph_bytes);
    assert_ne!(tampered_digest, digest);
    let mismatch = verify(&signed, &tampered_digest, VALID_NOW_MS);
    assert!(!mismatch.trusted);
    assert_eq!(
        mismatch.reason,
        "artifact graph digest does not match its attestation"
    );

    let mut mutated = signed.clone();
    mutated.claim.lineage.run_id.push('!');
    let bad_signature = verify(&mutated, &digest, VALID_NOW_MS);
    assert!(!bad_signature.trusted);
    assert_eq!(bad_signature.reason, "artifact signature is invalid");

    let expired = verify(&signed, &digest, EXPIRED_NOW_MS);
    assert!(!expired.trusted);
    assert_eq!(expired.reason, "artifact attestation has expired");
    assert_eq!(verify(&signed, &tampered_digest, EXPIRED_NOW_MS), mismatch);
}
