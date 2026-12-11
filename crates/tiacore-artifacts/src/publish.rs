use std::{
    collections::HashSet,
    path::{Path, PathBuf},
};

use chrono::{DateTime, SecondsFormat};
use serde::Serialize;
use tiacore_core::{
    path::is_safe_runner,
    retention::{archive_key, retention_problem, Retention, MANIFEST_KEY},
};
use tiacore_scalar::{artifact_promotable, artifact_publishable};
use tiacore_wire::{
    artifacts::{
        ManifestEntryV1, TiaArtifactBaseline, TiaArtifactClaimV1, TiaArtifactId,
        TiaArtifactLineage, TiaArtifactManifestV1, MAX_ARTIFACT_ARCHIVE_BYTES,
        MAX_ARTIFACT_GRAPH_BYTES, MAX_ARTIFACT_LIST, MAX_ARTIFACT_TEXT,
        TIA_ARTIFACT_MANIFEST_VERSION,
    },
    canonical::sha256_hex,
    ports::GraphStore,
    TiaError,
};

use crate::{
    archive::write_artifact_archive,
    portable_graph::portable_graph_bytes,
    sink::{ArtifactSink, ArtifactSinkInput, FilesystemArtifactSink, TimedFilesystemArtifactSink},
    support::{io_error, now_ms, resolve},
    trust::{create_artifact_attestation, TiaArtifactSigningOptions},
};

const DEFAULT_EXPIRY_SECONDS: i64 = 7 * 24 * 60 * 60;
const MAX_EXPIRY_SECONDS: i64 = 365 * 24 * 60 * 60;

#[derive(Default)]
pub struct TiaFilesystemArtifactSinkOptions {
    pub base_url: Option<String>,
    pub directory: Option<PathBuf>,
    pub retention: Retention,
}

pub struct TiaArtifactPublisherOptions<'a> {
    pub artifact_id: TiaArtifactId,
    pub cache_dir: Option<PathBuf>,
    pub filesystem: TiaFilesystemArtifactSinkOptions,
    pub group: Option<TiaArtifactId>,
    pub parents: Vec<TiaArtifactId>,
    pub producer: Option<String>,
    pub require_coverage: bool,
    pub root: Option<PathBuf>,
    pub run_id: String,
    pub runner: Option<String>,
    pub sink: Option<&'a dyn ArtifactSink>,
    pub signing: TiaArtifactSigningOptions,
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaArtifactPublishReceipt {
    pub artifact_id: TiaArtifactId,
    pub artifact_url: String,
    pub baseline_sha: String,
    pub bytes: u64,
    pub fingerprint: String,
    pub key_id: String,
    pub manifest_url: String,
    pub promoted: bool,
    pub sha256: String,
    pub sink: String,
    pub trust_expires_at: String,
}

fn too_long(value: &str) -> bool {
    value.encode_utf16().count() > MAX_ARTIFACT_TEXT
}

fn valid_id(id: &TiaArtifactId) -> bool {
    match id {
        TiaArtifactId::Int(value) => value.unsigned_abs() <= 9_007_199_254_740_991,
        TiaArtifactId::Str(value) => !value.is_empty() && !too_long(value),
    }
}

pub fn options_problem(options: &TiaArtifactPublisherOptions<'_>) -> Option<&'static str> {
    if matches!(&options.artifact_id, TiaArtifactId::Str(id) if id.trim().is_empty()) {
        return Some("TIA artifact id cannot be empty");
    }
    if !valid_id(&options.artifact_id) {
        return Some("TIA artifact id must be a safe integer or text of at most 8192 characters");
    }
    if options.run_id.trim().is_empty() {
        return Some("TIA artifact run id cannot be empty");
    }
    if too_long(&options.run_id) {
        return Some("TIA artifact run id is too long");
    }
    if let Some(runner) = &options.runner {
        if !is_safe_runner(runner) {
            return Some("TIA artifact runner must be a safe relative path");
        }
        if too_long(runner) {
            return Some("TIA artifact runner is too long");
        }
    }
    if !(1..=MAX_EXPIRY_SECONDS).contains(&expiry_seconds(options)) {
        return Some("TIA artifact signing expiry must be between 1 second and 1 year");
    }
    if let Some(problem) = retention_problem(options.filesystem.retention) {
        return Some(problem);
    }
    if !options.group.iter().chain(&options.parents).all(valid_id) {
        return Some("TIA artifact group and parent ids must be safe integers or text of at most 8192 characters");
    }
    if options.parents.iter().collect::<HashSet<_>>().len() > MAX_ARTIFACT_LIST {
        return Some("TIA artifact lineage names more than 100 parents");
    }
    if options
        .producer
        .as_ref()
        .is_some_and(|name| name.is_empty() || too_long(name))
    {
        return Some("TIA artifact producer must be between 1 and 8192 characters");
    }
    None
}

fn expiry_seconds(options: &TiaArtifactPublisherOptions<'_>) -> i64 {
    options
        .signing
        .expires_in_seconds
        .unwrap_or(DEFAULT_EXPIRY_SECONDS)
}

fn date(time: Option<i64>) -> Result<String, TiaError> {
    time.and_then(DateTime::from_timestamp_millis)
        .map(|date| date.to_rfc3339_opts(SecondsFormat::Millis, true))
        .ok_or_else(|| TiaError::Invalid("TIA artifact signing time is invalid".into()))
}

pub fn publish_graph(
    options: &TiaArtifactPublisherOptions<'_>,
    promoted: bool,
    store: &dyn GraphStore,
) -> Result<TiaArtifactPublishReceipt, TiaError> {
    publish_graph_at(options, promoted, store, now_ms())
}

/// Publishes a graph using the supplied Unix time in milliseconds for signing and filesystem retention.
pub fn publish_graph_at(
    options: &TiaArtifactPublisherOptions<'_>,
    promoted: bool,
    store: &dyn GraphStore,
    issued_ms: i64,
) -> Result<TiaArtifactPublishReceipt, TiaError> {
    let invalid = |message: &str| TiaError::Invalid(message.into());
    if let Some(problem) = options_problem(options) {
        return Err(invalid(problem));
    }
    let resolve_path = |path: Option<&Path>, default| {
        resolve(
            options.root.as_deref(),
            path.unwrap_or_else(|| Path::new(default)),
        )
        .map_err(|error| io_error(error.to_string()))
    };
    let cache_dir = resolve_path(options.cache_dir.as_deref(), ".tia")?;
    let path = cache_dir
        .to_str()
        .ok_or_else(|| invalid("TIA artifact cache directory is not UTF-8"))?;
    let graph = store
        .read(path)
        .graph
        .ok_or_else(|| invalid(&format!("no valid TIA graph exists in {path}")))?;
    let partition = graph.partition.is_some();
    if !artifact_publishable(graph.complete, partition) {
        return Err(invalid(
            "TIA refuses to publish an incomplete non-partition graph",
        ));
    }
    if promoted
        && !artifact_promotable(
            options.require_coverage,
            graph.complete,
            partition,
            graph.coverage_complete,
        )
    {
        let message =
            if !artifact_promotable(false, graph.complete, partition, graph.coverage_complete) {
                "TIA refuses to promote a partial graph"
            } else {
                "TIA refuses to promote a graph without complete coverage"
            };
        return Err(invalid(message));
    }
    if graph.baseline.sha.is_empty() {
        return Err(invalid(
            "TIA refuses to publish a graph without baseline lineage",
        ));
    }

    let graph_bytes = portable_graph_bytes(&graph, MAX_ARTIFACT_GRAPH_BYTES)?;
    let produced_at = date(Some(issued_ms))?;
    let expires_at = date(issued_ms.checked_add(expiry_seconds(options) * 1_000))?;
    let mut parents = HashSet::new();
    let lineage = TiaArtifactLineage {
        baseline: TiaArtifactBaseline {
            sha: graph.baseline.sha.clone(),
            source: graph.baseline.source,
        },
        parents: options
            .parents
            .iter()
            .filter(|id| parents.insert(*id))
            .cloned()
            .collect(),
        produced_at: produced_at.clone(),
        producer: options.producer.clone(),
        run_id: options.run_id.clone(),
    };
    let claim = TiaArtifactClaimV1 {
        expires_at: expires_at.clone(),
        fingerprint: graph.fingerprint.clone(),
        graph_sha256: sha256_hex(&graph_bytes),
        issued_at: produced_at.clone(),
        lineage: lineage.clone(),
        promoted,
        runner: options.runner.clone(),
    };
    let attestation = create_artifact_attestation(claim, &options.signing)?;
    let json_error = |_| invalid("TIA artifact metadata could not be serialized");
    let mut attestation_bytes = serde_json::to_vec(&attestation).map_err(json_error)?;
    attestation_bytes.push(b'\n');
    let mut entries = vec![
        ("attestation.json".to_owned(), attestation_bytes.as_slice()),
        ("graph.json".to_owned(), graph_bytes.as_slice()),
    ];
    if let Some(runner) = &options.runner {
        entries.extend([
            (
                format!("{runner}/attestation.json"),
                attestation_bytes.as_slice(),
            ),
            (format!("{runner}/graph.json"), graph_bytes.as_slice()),
        ]);
    }
    let archive = write_artifact_archive(&entries)?;
    let size = archive.len() as u64;
    if size > MAX_ARTIFACT_ARCHIVE_BYTES {
        return Err(invalid(
            "TIA graph archive exceeds the artifact archive limit",
        ));
    }

    let directory_sink;
    let sink = if let Some(sink) = options.sink {
        sink
    } else {
        directory_sink = TimedFilesystemArtifactSink {
            sink: FilesystemArtifactSink {
                directory: resolve_path(options.filesystem.directory.as_deref(), ".tia-artifacts")?,
                base_url: options.filesystem.base_url.clone(),
                retention: options.filesystem.retention,
            },
            issued_ms,
        };
        &directory_sink
    };
    let sha256 = sha256_hex(&archive);
    let put = |key, content_type, body: &[u8], digest| {
        sink.put(ArtifactSinkInput {
            key,
            content_type,
            body,
            sha256: digest,
        })
    };
    let key = archive_key(&sha256);
    let artifact = put(&key, "application/zip", &archive, &sha256)?;
    let artifact_id = artifact.id.unwrap_or_else(|| options.artifact_id.clone());
    if !valid_id(&artifact_id) || too_long(&artifact.url) {
        return Err(invalid("TIA artifact sink returned an invalid id or url"));
    }
    let manifest = TiaArtifactManifestV1 {
        artifacts: vec![ManifestEntryV1 {
            fingerprint: Some(graph.fingerprint.clone()),
            group: options.group.clone(),
            id: artifact_id.clone(),
            lineage: Some(lineage),
            promoted: Some(promoted),
            runner: options.runner.clone(),
            sha256: Some(sha256.clone()),
            size: Some(size),
            url: artifact.url.clone(),
        }],
        generated_at: Some(produced_at),
        version: TIA_ARTIFACT_MANIFEST_VERSION,
    };
    let mut manifest_bytes = serde_json::to_vec_pretty(&manifest).map_err(json_error)?;
    manifest_bytes.push(b'\n');
    let manifest = put(
        MANIFEST_KEY,
        "application/json",
        &manifest_bytes,
        &sha256_hex(&manifest_bytes),
    )?;
    Ok(TiaArtifactPublishReceipt {
        artifact_id,
        artifact_url: artifact.url,
        baseline_sha: graph.baseline.sha,
        bytes: size,
        fingerprint: graph.fingerprint,
        key_id: options.signing.key_id.clone(),
        manifest_url: manifest.url,
        promoted,
        sha256,
        sink: sink.name().into(),
        trust_expires_at: expires_at,
    })
}
