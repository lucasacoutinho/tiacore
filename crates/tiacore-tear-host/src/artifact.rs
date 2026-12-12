use std::{
    collections::{BTreeMap, BTreeSet},
    fs,
    path::PathBuf,
    time::{Duration, UNIX_EPOCH},
};

use ed25519_dalek::SigningKey;
use pkcs8::{EncodePrivateKey, EncodePublicKey, LineEnding};
use serde::{Deserialize, Serialize};
use tear_host::{expect_eq, g, Choice, Failure};
use tempfile::TempDir;
use tiacore_artifacts::{
    archive::{read_artifact_archive, write_artifact_archive, MAX_ARTIFACT_GRAPH_BYTES},
    filesystem::{FilesystemArtifactProvider, TiaFilesystemArtifactOptions},
    portable_graph::portable_graph_bytes,
    publish::{publish_graph_at, TiaArtifactPublisherOptions, TiaFilesystemArtifactSinkOptions},
    restore::{restore_graph_at, PartitionMerge, RestoreArtifactsInput, RestoredArtifactId},
    retention::prune_artifact_directory_at,
    trust::{
        verify_artifact_attestation, TiaArtifactSigningOptions, TiaArtifactTrustPolicy,
        VerifyArtifactInput,
    },
};
use tiacore_core::retention::{
    archive_key, Retention, RetentionOptions, RetentionPolicy, MANIFEST_KEY,
};
use tiacore_store::{merge::merge_partitioned_fragments, state_files::NO_GRAPH, FileGraphStore};
use tiacore_wire::{
    artifacts::{TiaArtifactId, TiaArtifactManifestV1},
    canonical::sha256_hex,
    ports::{BaselineBackend, GraphCommitResult, GraphStore},
    runtime_graph::{Baseline, CachedTestState::Passed, RuntimePartition, TiaRuntimeGraph},
    TiaError,
};

use crate::{
    graph_fixture::{cache_path, checked, graph, offer, result},
    lifecycle::{generated, Lifecycle},
};

const START_MS: i64 = 1_577_836_800_000;
const GRACE_MS: i64 = 600_000;
const LIFETIME_MS: i64 = 3_600_000;
const KEY_ID: &str = "tear";
const BASELINES: &str = "baselines";
const FRAGMENTS: &str = "fragments";

pub struct Artifacts;

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Publish {
        shape: Shape,
        promote: bool,
        require_coverage: bool,
        keep: Option<u64>,
    },
    Advance {
        millis: i64,
    },
    Prune {
        keep: u64,
        max_age: Option<i64>,
        reference: u64,
    },
    Restore {
        scope: Scope,
        coverage: bool,
    },
    Tamper {
        id: u64,
        fault: Tamper,
    },
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Shape {
    Complete,
    Uncovered,
    Incomplete,
    CompletePartition,
    FirstShard,
    SecondShard,
    Unreachable,
    OtherFingerprint,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Scope {
    Promoted,
    Fragments,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Tamper {
    Bytes,
    Signature,
    GraphDigest,
}

#[derive(Serialize)]
struct Entry {
    shape: Shape,
    promoted: bool,
    issued: i64,
}

impl Shape {
    fn slot(self) -> Option<i64> {
        match self {
            Self::FirstShard | Self::CompletePartition => Some(1),
            Self::SecondShard => Some(2),
            _ => None,
        }
    }

    fn fingerprint(self) -> &'static str {
        match self {
            Self::FirstShard | Self::SecondShard => FRAGMENTS,
            Self::CompletePartition => "partition-probe",
            Self::OtherFingerprint => "other",
            _ => BASELINES,
        }
    }
}

fn specimen(shape: Shape, id: u64) -> TiaRuntimeGraph {
    let shard = shape.slot();
    let sha = match shape {
        Shape::FirstShard | Shape::SecondShard | Shape::CompletePartition => "sharded".into(),
        Shape::Unreachable => format!("unreachable-{id}"),
        _ => format!("baseline-{id}"),
    };
    let mut graph = graph(
        sha,
        shape.fingerprint().into(),
        shard.map_or(id, |slot| slot as u64),
    );
    graph.complete = !matches!(
        shape,
        Shape::Incomplete | Shape::FirstShard | Shape::SecondShard
    );
    graph.coverage_complete = shape != Shape::Uncovered;
    graph.partition = shard.map(|index| RuntimePartition {
        index,
        total: 2,
        group: Some("tear-shards".into()),
    });
    let test = shard.map_or_else(|| format!("case-{id}"), |slot| format!("shard-{slot}"));
    graph.results.insert(test.clone(), result(&test, Passed, 1));
    graph
}

#[derive(Serialize)]
pub struct Model {
    now: i64,
    attempt: u64,
    entries: BTreeMap<u64, Entry>,
    latest: Option<u64>,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            now: START_MS,
            attempt: 0,
            entries: BTreeMap::new(),
            latest: None,
        }
    }
}

struct Published {
    key: String,
    manifest: Vec<u8>,
}

pub struct App {
    root: TempDir,
    store: FileGraphStore,
    now: i64,
    attempt: u64,
    index: BTreeMap<u64, Published>,
    private_key: String,
    trust: TiaArtifactTrustPolicy,
}

impl Default for App {
    fn default() -> Self {
        let key = SigningKey::from_bytes(&[7; 32]);
        Self {
            root: tempfile::tempdir().expect("create artifact trial directory"),
            store: FileGraphStore::new(),
            now: START_MS,
            attempt: 0,
            index: BTreeMap::new(),
            private_key: key.to_pkcs8_pem(LineEnding::LF).unwrap().to_string(),
            trust: TiaArtifactTrustPolicy {
                public_keys: [(
                    KEY_ID.into(),
                    key.verifying_key()
                        .to_public_key_pem(LineEnding::LF)
                        .unwrap(),
                )]
                .into(),
                ..Default::default()
            },
        }
    }
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
pub struct Observation {
    now: i64,
    archives: BTreeSet<u64>,
    manifest: Option<u64>,
    effect: Effect,
    graph: Option<TiaRuntimeGraph>,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Effect {
    Published(u64),
    Refused(String),
    Advanced,
    Pruned,
    Restored(Vec<u64>),
    RejectedTamper,
}

impl Model {
    fn prune(&mut self, keep: u64, max_age: Option<i64>, reference: u64) {
        let mut retained_lines = BTreeSet::new();
        // Each publication gets its own millisecond, so reverse IDs are newest first.
        let deleted: Vec<_> = self
            .entries
            .iter()
            .rev()
            .enumerate()
            .filter_map(|(rank, (&id, entry))| {
                let age = self.now - entry.issued;
                let outside_policy =
                    rank as u64 >= keep || max_age.is_some_and(|limit| age > limit);
                if Some(id) == self.latest || id == reference || age < GRACE_MS || !outside_policy {
                    return None;
                }
                if entry.promoted
                    && age < LIFETIME_MS
                    && retained_lines.insert(entry.shape.fingerprint())
                {
                    return None;
                }
                Some(id)
            })
            .collect();
        for id in deleted {
            self.entries.remove(&id);
        }
    }

    fn restore(&self, scope: Scope, coverage: bool) -> (Vec<u64>, Option<TiaRuntimeGraph>) {
        let fresh = |entry: &Entry| self.now - entry.issued < LIFETIME_MS;
        match scope {
            Scope::Promoted => self
                .entries
                .iter()
                .rev()
                .find(|(_, entry)| {
                    fresh(entry)
                        && entry.promoted
                        && entry.shape.fingerprint() == BASELINES
                        && entry.shape != Shape::Unreachable
                        && (!coverage || entry.shape != Shape::Uncovered)
                })
                .map_or((vec![], None), |(&id, entry)| {
                    (vec![id], Some(specimen(entry.shape, id)))
                }),
            Scope::Fragments => {
                let find = |shape| {
                    self.entries
                        .iter()
                        .find(|(_, entry)| entry.shape == shape && fresh(entry))
                };
                if let (Some((&first, _)), Some((&second, _))) =
                    (find(Shape::FirstShard), find(Shape::SecondShard))
                {
                    let mut graph = specimen(Shape::SecondShard, second);
                    graph.complete = true;
                    graph.partition = None;
                    graph
                        .results
                        .extend(specimen(Shape::FirstShard, first).results);
                    let mut ids = vec![first, second];
                    ids.sort_unstable();
                    (ids, Some(graph))
                } else {
                    (vec![], None)
                }
            }
        }
    }
}

struct History;

impl BaselineBackend for History {
    fn capture(&self, _: &str, _: &[String]) -> Option<Baseline> {
        None
    }
    fn changed_since(&self, _: &str, _: &Baseline, _: &[String]) -> Option<Vec<String>> {
        None
    }
    fn current_sha(&self, _: &str) -> Option<String> {
        Some("head".into())
    }
    fn is_ancestor(&self, _: &str, ancestor: &str, _: &str) -> bool {
        !ancestor.starts_with("unreachable-")
    }
}

fn merge(fragments: &[&TiaRuntimeGraph]) -> Option<PartitionMerge> {
    let fragments: Vec<_> = fragments.iter().map(|&graph| graph.clone()).collect();
    let result = merge_partitioned_fragments(&fragments).expect("well-formed shard fixtures")?;
    Some(PartitionMerge {
        graph: result.graph,
        used: result.used,
    })
}

impl App {
    fn directory(&self) -> PathBuf {
        self.root.path().join("artifacts")
    }

    fn archives(&self) -> Result<BTreeSet<u64>, Failure> {
        let directory = self.directory();
        let mut found = BTreeSet::new();
        if directory.is_dir() {
            for file in checked("list artifact directory", fs::read_dir(directory))? {
                let name = checked("read artifact entry", file)?.file_name();
                if name == MANIFEST_KEY {
                    continue;
                }
                let id = self
                    .index
                    .iter()
                    .find_map(|(&id, publication)| (name == publication.key.as_str()).then_some(id))
                    .ok_or_else(|| {
                        Failure::assert("artifact directory", format!("unexpected entry {name:?}"))
                    })?;
                found.insert(id);
            }
        }
        Ok(found)
    }

    fn manifest(&self) -> Result<Option<Vec<u8>>, Failure> {
        match fs::read(self.directory().join(MANIFEST_KEY)) {
            Ok(bytes) => Ok(Some(bytes)),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(error) => Err(Failure::assert("read artifact manifest", error.to_string())),
        }
    }

    fn manifest_id(&self) -> Result<Option<u64>, Failure> {
        let Some(body) = self.manifest()? else {
            return Ok(None);
        };
        let manifest: TiaArtifactManifestV1 =
            checked("decode artifact manifest", serde_json::from_slice(&body))?;
        match manifest.artifacts.as_slice() {
            [entry] => match entry.id {
                TiaArtifactId::Int(id) if id > 0 => {
                    let id = id as u64;
                    expect_eq!(
                        "current manifest is the published manifest",
                        self.index.get(&id).map(|entry| &entry.manifest),
                        Some(&body)
                    );
                    Ok(Some(id))
                }
                _ => Err(Failure::assert(
                    "artifact manifest",
                    "unexpected publication id",
                )),
            },
            _ => Err(Failure::assert(
                "artifact manifest",
                "expected one artifact entry",
            )),
        }
    }

    fn publish(
        &mut self,
        shape: Shape,
        promote: bool,
        require_coverage: bool,
        keep: Option<u64>,
    ) -> Result<Effect, Failure> {
        self.attempt += 1;
        self.now += 1;
        let id = self.attempt;
        let graph = specimen(shape, id);
        let root = self.root.path();
        let cache = root.join("publish-cache");
        let cache = cache_path(&cache);
        let expected = self.store.read(cache);
        let commit = checked(
            "commit graph for publication",
            self.store.commit(cache, offer(&expected, graph.clone())),
        )?;
        expect_eq!(
            "publish source committed",
            commit,
            GraphCommitResult::Committed {
                graph: graph.clone()
            }
        );
        let directory = self.directory();
        let options = TiaArtifactPublisherOptions {
            artifact_id: TiaArtifactId::Int(id as i64),
            cache_dir: Some(cache.into()),
            filesystem: TiaFilesystemArtifactSinkOptions {
                directory: Some(directory.clone()),
                retention: keep.map_or(Retention::Disabled, |keep| {
                    Retention::Options(RetentionOptions {
                        keep: Some(keep as f64),
                        max_age_days: None,
                    })
                }),
                ..Default::default()
            },
            group: graph
                .partition
                .as_ref()
                .and_then(|partition| partition.group.clone())
                .map(TiaArtifactId::Str),
            parents: vec![],
            producer: Some("tear".into()),
            require_coverage,
            root: Some(root.into()),
            run_id: format!("run-{id}"),
            runner: None,
            sink: None,
            signing: TiaArtifactSigningOptions {
                key_id: KEY_ID.into(),
                private_key: self.private_key.clone(),
                expires_in_seconds: Some(LIFETIME_MS / 1000),
            },
        };
        let manifest_before = self.manifest()?;
        let archives_before = self.archives()?;
        let receipt = match publish_graph_at(&options, promote, &self.store, self.now) {
            Ok(receipt) => receipt,
            Err(TiaError::Invalid(reason)) => {
                expect_eq!(
                    "refusal preserves manifest bytes",
                    self.manifest()?,
                    manifest_before
                );
                expect_eq!(
                    "refusal preserves archives",
                    self.archives()?,
                    archives_before
                );
                return Ok(Effect::Refused(reason));
            }
            Err(error) => return Err(Failure::assert("publish artifact", error.to_string())),
        };
        expect_eq!("receipt id", receipt.artifact_id, options.artifact_id);
        expect_eq!("receipt promoted", receipt.promoted, promote);
        expect_eq!("receipt baseline", receipt.baseline_sha, graph.baseline.sha);
        expect_eq!(
            "receipt fingerprint",
            receipt.fingerprint,
            graph.fingerprint
        );
        expect_eq!("receipt signing key", receipt.key_id.as_str(), KEY_ID);
        let key = archive_key(&receipt.sha256);
        let path = directory.join(&key);
        let bytes = checked("read published archive", fs::read(&path))?;
        expect_eq!("receipt archive digest", receipt.sha256, sha256_hex(&bytes));
        expect_eq!("receipt archive size", receipt.bytes, bytes.len() as u64);
        let modified = checked(
            "archive mtime",
            checked("archive metadata", fs::metadata(path))?.modified(),
        )?;
        expect_eq!(
            "archive publication time",
            modified,
            UNIX_EPOCH + Duration::from_millis(self.now as u64)
        );
        let archive = read_artifact_archive(&bytes, None)
            .ok_or_else(|| Failure::assert("publish artifact", "archive could not be read"))?;
        expect_eq!("published graph", archive.graph, graph);
        let trust = verify_artifact_attestation(VerifyArtifactInput {
            attestation: archive.attestation.as_ref(),
            graph: &archive.graph,
            graph_sha256: Some(&archive.graph_sha256),
            now_ms: Some(self.now),
            policy: Some(&self.trust),
            runner: None,
        });
        expect_eq!("published archive signed", trust.trusted, true);
        let manifest = self
            .manifest()?
            .ok_or_else(|| Failure::assert("publish artifact", "missing manifest"))?;
        self.index.insert(id, Published { key, manifest });
        Ok(Effect::Published(id))
    }

    fn prune(&self, keep: u64, max_age: Option<i64>, reference: u64) -> Result<Effect, Failure> {
        let written = &self.index[&reference].manifest;
        let before = self.manifest()?;
        checked(
            "prune artifact directory",
            prune_artifact_directory_at(
                &self.directory(),
                RetentionPolicy {
                    keep,
                    max_age_ms: max_age.map(|age| age as f64),
                },
                written,
                self.now,
            ),
        )?;
        expect_eq!(
            "retention preserves current manifest",
            self.manifest()?,
            before
        );
        Ok(Effect::Pruned)
    }

    fn restore(
        &self,
        scope: Scope,
        coverage: bool,
    ) -> Result<(Effect, Option<TiaRuntimeGraph>), Failure> {
        let mut paths = Vec::new();
        for id in self.archives()? {
            let path = self.directory().join(&self.index[&id].key);
            let modified = checked(
                "archive mtime",
                checked("archive metadata", fs::metadata(&path))?.modified(),
            )?;
            paths.push((modified, path));
        }
        // Restore honors provider order. Offer the newest on-disk archive first.
        paths.sort_unstable_by(|first, second| second.cmp(first));
        let paths = paths.into_iter().map(|(_, path)| path).collect();
        let (ids, graph, _) = self.restore_paths(scope, coverage, paths)?;
        let mut ids = ids
            .into_iter()
            .map(|path| {
                self.index
                    .iter()
                    .find_map(|(&id, published)| {
                        (path
                            .file_name()
                            .is_some_and(|name| name == published.key.as_str()))
                        .then_some(id)
                    })
                    .ok_or_else(|| {
                        Failure::assert("restore artifact id", "restored an unknown archive")
                    })
            })
            .collect::<Result<Vec<_>, _>>()?;
        ids.sort_unstable();
        Ok((Effect::Restored(ids), graph))
    }

    fn restore_paths(
        &self,
        scope: Scope,
        coverage: bool,
        paths: Vec<PathBuf>,
    ) -> Result<(Vec<PathBuf>, Option<TiaRuntimeGraph>, &'static str), Failure> {
        let cache = self.root.path().join("restore-cache");
        let cache = cache_path(&cache);
        checked("purge restore cache", self.store.purge(cache))?;
        let promoted = matches!(scope, Scope::Promoted);
        let trust = TiaArtifactTrustPolicy {
            require_promoted: promoted,
            ..self.trust.clone()
        };
        let provider = FilesystemArtifactProvider {
            options: TiaFilesystemArtifactOptions {
                paths: Some(paths),
                group: None,
            },
            store: &self.store,
        };
        let reply = checked(
            "restore artifact",
            restore_graph_at(
                &RestoreArtifactsInput {
                    cache_dir: cache,
                    coverage_requested: coverage,
                    fingerprint: if promoted { BASELINES } else { FRAGMENTS },
                    log: false,
                    providers: &[&provider],
                    root: Some(self.root.path()),
                    runner: None,
                    trust: Some(&trust),
                },
                &self.store,
                &History,
                &merge,
                self.now,
            ),
        )?;
        let stored = self.store.read(cache);
        expect_eq!(
            "restore status matches cache",
            reply.restored,
            stored.graph.is_some()
        );
        if !reply.restored {
            expect_eq!("rejected artifact left an empty cache", stored, NO_GRAPH);
            expect_eq!(
                "rejected artifact wrote no manifest",
                tiacore_store::state_files::state_path(cache).exists(),
                false
            );
            expect_eq!(
                "rejected artifact has no source",
                reply.artifact_id.is_none(),
                true
            );
            return Ok((vec![], None, reply.reason));
        }
        expect_eq!(
            "restore reports verified key",
            reply.trust.and_then(|trust| trust.key_id).as_deref(),
            Some(KEY_ID)
        );
        let ids = match (scope, reply.artifact_id) {
            (Scope::Promoted, Some(RestoredArtifactId::Single(id))) => vec![id],
            (Scope::Fragments, Some(RestoredArtifactId::Merged(ids))) => ids,
            _ => {
                return Err(Failure::assert(
                    "restore artifact id",
                    "unexpected source shape",
                ))
            }
        };
        let paths = ids
            .into_iter()
            .map(|id| match id {
                TiaArtifactId::Str(path) => Ok(PathBuf::from(path)),
                _ => Err(Failure::assert(
                    "restore artifact id",
                    "expected a filesystem path",
                )),
            })
            .collect::<Result<_, _>>()?;
        Ok((paths, stored.graph, reply.reason))
    }

    fn tamper(&self, id: u64, fault: Tamper) -> Result<Effect, Failure> {
        let source = self.directory().join(&self.index[&id].key);
        let (ids, graph, _) = self.restore_paths(Scope::Promoted, false, vec![source.clone()])?;
        expect_eq!(
            "positive control restores original",
            ids,
            vec![source.clone()]
        );
        let graph = graph.expect("positive control stored a graph");
        let mut body = checked("read archive to tamper", fs::read(source))?;
        let expected_reason = match fault {
            Tamper::Bytes => {
                body.truncate(body.len() / 2);
                expect_eq!(
                    "truncated archive cannot be opened",
                    read_artifact_archive(&body, None).is_none(),
                    true
                );
                "no provider returned a compatible artifact"
            }
            Tamper::Signature | Tamper::GraphDigest => {
                let archive = read_artifact_archive(&body, None).expect("positive control archive");
                let mut attestation = archive.attestation.expect("positive control attestation");
                let mut graph_bytes = checked(
                    "recreate graph bytes",
                    portable_graph_bytes(&graph, MAX_ARTIFACT_GRAPH_BYTES),
                )?;
                expect_eq!(
                    "original graph digest",
                    sha256_hex(&graph_bytes),
                    attestation.claim.graph_sha256
                );
                let trust_reason = if matches!(fault, Tamper::Signature) {
                    let replacement = if attestation.signature.starts_with('A') {
                        "B"
                    } else {
                        "A"
                    };
                    attestation.signature.replace_range(..1, replacement);
                    "artifact signature is invalid"
                } else {
                    graph_bytes.push(b'\n');
                    "artifact graph digest does not match its attestation"
                };
                body = checked(
                    "rebuild tampered ZIP",
                    write_artifact_archive(&[
                        (
                            "attestation.json",
                            checked("encode attestation", serde_json::to_vec(&attestation))?,
                        ),
                        ("graph.json", graph_bytes),
                    ]),
                )?;
                let tampered =
                    read_artifact_archive(&body, None).expect("tampered ZIP still decodes");
                expect_eq!(
                    "tampered archive decodes to original graph",
                    tampered.graph,
                    graph
                );
                let trust = verify_artifact_attestation(VerifyArtifactInput {
                    attestation: tampered.attestation.as_ref(),
                    graph: &tampered.graph,
                    graph_sha256: Some(&tampered.graph_sha256),
                    now_ms: Some(self.now),
                    policy: Some(&self.trust),
                    runner: None,
                });
                expect_eq!(
                    "specific tampering rejected",
                    trust.reason.as_str(),
                    trust_reason
                );
                "no provider returned a trusted compatible artifact"
            }
        };
        let tampered = self.root.path().join("tampered.zip");
        checked("write tampered archive", fs::write(&tampered, body))?;
        let (ids, graph, reason) =
            self.restore_paths(Scope::Promoted, false, vec![tampered.clone()])?;
        checked("remove tampered archive", fs::remove_file(tampered))?;
        expect_eq!("tampered artifact rejected", reason, expected_reason);
        expect_eq!(
            "tampered artifact not restored",
            ids.is_empty() && graph.is_none(),
            true
        );
        Ok(Effect::RejectedTamper)
    }
}

impl Lifecycle for Artifacts {
    const ID: &str = "artifact_lifecycle";
    const DESCRIPTION: &str = "Publish, promote, tamper, prune and restore signed filesystem artifacts with a simulated clock";
    type Action = Action;
    type Model = Model;
    type App = App;
    type Observation = Observation;

    fn choices(model: &Model) -> Vec<Choice<Action>> {
        let mut shapes = vec![
            "complete",
            "complete",
            "uncovered",
            "incomplete",
            "complete_partition",
            "unreachable",
            "other_fingerprint",
        ];
        let has = |shape| model.entries.values().any(|entry| entry.shape == shape);
        for (shape, name) in [
            (Shape::FirstShard, "first_shard"),
            (Shape::SecondShard, "second_shard"),
        ] {
            if !has(shape) {
                shapes.extend([name, name]);
            }
        }
        let mut choices = vec![generated(
            "publish",
            [
                ("shape", g::element(shapes)),
                ("promote", g::boolean()),
                ("require_coverage", g::boolean()),
                ("keep", g::option(g::int(1, 3))),
            ],
        )
        .weight(10)];
        if !model.entries.is_empty() {
            choices.extend([
                generated(
                    "advance",
                    [(
                        "millis",
                        g::element([1, GRACE_MS - 1, GRACE_MS, GRACE_MS + 1, LIFETIME_MS]),
                    )],
                )
                .weight(3),
                generated(
                    "prune",
                    [
                        ("keep", g::int(1, 3)),
                        ("max_age", g::option(g::element([GRACE_MS, 2 * GRACE_MS]))),
                        ("reference", g::element(model.entries.keys())),
                    ],
                )
                .weight(3),
                generated(
                    "restore",
                    [
                        ("scope", g::element(["promoted", "fragments"])),
                        ("coverage", g::boolean()),
                    ],
                )
                .weight(4),
            ]);
        }
        let tamperable: Vec<_> = model
            .entries
            .iter()
            .filter_map(|(&id, entry)| {
                (entry.promoted
                    && matches!(entry.shape, Shape::Complete | Shape::Uncovered)
                    && model.now - entry.issued < LIFETIME_MS)
                    .then_some(id)
            })
            .collect();
        if !tamperable.is_empty() {
            choices.push(
                generated(
                    "tamper",
                    [
                        ("id", g::element(tamperable)),
                        ("fault", g::element(["bytes", "signature", "graph_digest"])),
                    ],
                )
                .weight(4),
            );
        }
        choices
    }

    fn advance(model: &mut Model, action: Action) -> Observation {
        let mut graph = None;
        let effect = match action {
            Action::Publish {
                shape,
                promote,
                require_coverage,
                keep,
            } => {
                model.attempt += 1;
                model.now += 1;
                let id = model.attempt;
                let refusal = match (shape, promote, require_coverage) {
                    (Shape::Incomplete, _, _) => {
                        Some("TIA refuses to publish an incomplete non-partition graph")
                    }
                    (
                        Shape::CompletePartition | Shape::FirstShard | Shape::SecondShard,
                        true,
                        _,
                    ) => Some("TIA refuses to promote a partial graph"),
                    (Shape::Uncovered, true, true) => {
                        Some("TIA refuses to promote a graph without complete coverage")
                    }
                    _ => None,
                };
                if let Some(reason) = refusal {
                    Effect::Refused(reason.into())
                } else {
                    model.entries.insert(
                        id,
                        Entry {
                            shape,
                            promoted: promote,
                            issued: model.now,
                        },
                    );
                    model.latest = Some(id);
                    if let Some(keep) = keep {
                        model.prune(keep, None, id);
                    }
                    Effect::Published(id)
                }
            }
            Action::Advance { millis } => {
                model.now += millis;
                Effect::Advanced
            }
            Action::Prune {
                keep,
                max_age,
                reference,
            } => {
                model.prune(keep, max_age, reference);
                Effect::Pruned
            }
            Action::Restore { scope, coverage } => {
                let (ids, restored) = model.restore(scope, coverage);
                graph = restored;
                Effect::Restored(ids)
            }
            Action::Tamper { .. } => Effect::RejectedTamper,
        };
        Observation {
            now: model.now,
            archives: model.entries.keys().copied().collect(),
            manifest: model.latest,
            effect,
            graph,
        }
    }

    fn apply(app: &mut App, action: Action) -> Result<Observation, Failure> {
        let mut graph = None;
        let effect = match action {
            Action::Publish {
                shape,
                promote,
                require_coverage,
                keep,
            } => app.publish(shape, promote, require_coverage, keep)?,
            Action::Advance { millis } => {
                app.now += millis;
                Effect::Advanced
            }
            Action::Prune {
                keep,
                max_age,
                reference,
            } => app.prune(keep, max_age, reference)?,
            Action::Restore { scope, coverage } => {
                let (effect, restored) = app.restore(scope, coverage)?;
                graph = restored;
                effect
            }
            Action::Tamper { id, fault } => app.tamper(id, fault)?,
        };
        Ok(Observation {
            now: app.now,
            archives: app.archives()?,
            manifest: app.manifest_id()?,
            effect,
            graph,
        })
    }
}
