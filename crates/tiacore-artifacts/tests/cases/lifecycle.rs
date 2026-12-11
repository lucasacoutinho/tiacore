use std::{
    cell::RefCell,
    fs::{self, File, FileTimes},
    path::{Path, PathBuf},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::{json, Value};
use tiacore_artifacts::{
    archive::{read_artifact_archive, write_artifact_archive},
    filesystem::{FilesystemArtifactProvider, TiaFilesystemArtifactOptions, MAX_FILES},
    publish::{options_problem, publish_graph_at, TiaArtifactPublisherOptions},
    restore::{
        restore_graph, restore_keeping, ArtifactProvider, ArtifactProviderContext, PartitionMerge,
        RestoreArtifactsInput, RestoredArtifactId, TiaArtifactCandidate,
    },
    retention::{prune_artifact_directory, MAX_PROMOTED_KEPT},
    sink::{put_to_directory, ArtifactSinkInput},
    trust::{create_artifact_attestation, TiaArtifactTrustPolicy},
};
use tiacore_core::retention::{
    archive_key, Retention, RetentionOptions, RetentionPolicy, MANIFEST_KEY,
};
use tiacore_wire::{
    artifacts::TiaArtifactId,
    ports::{BaselineBackend, GraphCommit, GraphCommitResult, GraphStore, StoredGraph},
    runtime_graph::{Baseline, BaselineSource, RuntimePartition, TiaRuntimeGraph},
    TiaError,
};

use crate::common::{claim, graph, public_key, signing};

struct Store {
    read: RefCell<Vec<String>>,
    state: StoredGraph,
    commits: RefCell<Vec<GraphCommit>>,
    outcome: Option<GraphCommitResult>,
}

impl Store {
    fn new(graph: Option<TiaRuntimeGraph>) -> Self {
        Self {
            read: RefCell::new(Vec::new()),
            state: StoredGraph {
                digest: graph.as_ref().map(|_| "stored digest".into()),
                graph,
            },
            commits: RefCell::new(Vec::new()),
            outcome: None,
        }
    }
}

impl GraphStore for Store {
    fn read(&self, path: &str) -> StoredGraph {
        self.read.borrow_mut().push(path.into());
        self.state.clone()
    }

    fn commit(&self, _path: &str, commit: GraphCommit) -> Result<GraphCommitResult, TiaError> {
        let result = self
            .outcome
            .clone()
            .unwrap_or_else(|| GraphCommitResult::Committed {
                graph: commit.graph.clone(),
            });
        self.commits.borrow_mut().push(commit);
        Ok(result)
    }

    fn purge(&self, _path: &str) -> Result<(), TiaError> {
        unreachable!("artifacts never purge the graph store")
    }
}

struct History(Option<String>, RefCell<Vec<String>>);

impl BaselineBackend for History {
    fn capture(&self, _: &str, _: &[String]) -> Option<Baseline> {
        unreachable!("restore only uses ancestry")
    }
    fn changed_since(&self, _: &str, _: &Baseline, _: &[String]) -> Option<Vec<String>> {
        unreachable!("restore only uses ancestry")
    }
    fn current_sha(&self, _root: &str) -> Option<String> {
        self.0.clone()
    }
    fn is_ancestor(&self, _root: &str, ancestor: &str, _head: &str) -> bool {
        self.1.borrow_mut().push(ancestor.into());
        ancestor == "s"
    }
}

fn stamp(path: &Path, seconds_ago: u64) {
    File::open(path)
        .unwrap()
        .set_times(
            FileTimes::new().set_modified(SystemTime::now() - Duration::from_secs(seconds_ago)),
        )
        .unwrap();
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap()
        .as_millis() as i64
}

fn publisher(root: &Path) -> TiaArtifactPublisherOptions<'static> {
    TiaArtifactPublisherOptions {
        root: Some(root.into()),
        run_id: "publish-1".into(),
        artifact_id: TiaArtifactId::Str("id".into()),
        runner: Some("node".into()),
        filesystem: tiacore_artifacts::publish::TiaFilesystemArtifactSinkOptions {
            retention: Retention::Options(RetentionOptions {
                keep: Some(1.0),
                max_age_days: None,
            }),
            ..Default::default()
        },
        group: Some(TiaArtifactId::Int(5)),
        parents: vec![TiaArtifactId::Int(2), TiaArtifactId::Int(2)],
        producer: Some("ci".into()),
        require_coverage: true,
        cache_dir: Some(PathBuf::from("cache/../.tia")),
        sink: None,
        signing: signing(),
    }
}

#[test]
fn filesystem_publish_promote_prune_and_restore_through_the_ports() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join(".tia-artifacts");
    let store = Store::new(Some(graph("fp")));
    let mut options = publisher(root.path());
    let now = now_ms();
    let older = publish_graph_at(&options, false, &store, now).unwrap();
    let old_path = directory.join(archive_key(&older.sha256));
    let first_promoted = publish_graph_at(&options, true, &store, now + 1).unwrap();
    let first_path = directory.join(archive_key(&first_promoted.sha256));
    stamp(&old_path, 10_000);
    stamp(&first_path, 9_000);
    let promoted = publish_graph_at(&options, true, &store, now + 2).unwrap();
    let promoted_path = directory.join(archive_key(&promoted.sha256));
    stamp(&promoted_path, 8_000);
    options.run_id = "publish-2".into();
    let new = publish_graph_at(&options, false, &store, now + 3).unwrap();
    assert!(!old_path.exists());
    assert!(!first_path.exists());
    assert!(promoted_path.exists());
    assert!(directory.join(archive_key(&new.sha256)).exists());
    assert!(store
        .read
        .borrow()
        .iter()
        .all(|path| Path::new(path) == root.path().join(".tia")));

    let manifest: Value =
        serde_json::from_slice(&fs::read(directory.join(MANIFEST_KEY)).unwrap()).unwrap();
    assert_eq!(manifest["artifacts"][0]["sha256"], new.sha256);
    assert_eq!(manifest["artifacts"][0]["lineage"]["parents"], json!([2]));
    assert_eq!(manifest["artifacts"][0]["runner"], "node");
    assert_eq!(new.sink, "filesystem artifact sink");
    assert_eq!(new.manifest_url, "./manifest.json");
    assert_eq!(new.baseline_sha, "s");
    let body = fs::read(&promoted_path).unwrap();
    assert!(
        read_artifact_archive(&body, Some("node"))
            .unwrap()
            .attestation
            .unwrap()
            .claim
            .promoted
    );

    let mut stale = graph("fp");
    stale.coverage_complete = false;
    let store = Store::new(Some(stale));
    let provider = FilesystemArtifactProvider {
        options: Default::default(),
        store: &store,
    };
    let providers: [&dyn ArtifactProvider; 1] = [&provider];
    let mut trust = TiaArtifactTrustPolicy {
        require_promoted: true,
        ..Default::default()
    };
    trust.public_keys.insert("k".into(), public_key());
    let history = History(Some("head".into()), RefCell::default());
    let result = restore_keeping(
        &RestoreArtifactsInput {
            cache_dir: "restore-cache",
            coverage_requested: true,
            fingerprint: "fp",
            log: false,
            providers: &providers,
            root: Some(root.path()),
            runner: Some("node"),
            trust: Some(&trust),
        },
        &store,
        &history,
        &|_: &[&TiaRuntimeGraph]| None,
    )
    .unwrap();
    assert!(result.result.restored);
    assert!(result.kept.is_none());
    assert_eq!(
        result.result.artifact_id,
        Some(RestoredArtifactId::Single(TiaArtifactId::Str(
            promoted_path.to_str().unwrap().into()
        )))
    );
    let commit = &store.commits.borrow()[0];
    assert_eq!(commit.expected, store.state.graph);
    assert_eq!(commit.expected_digest, store.state.digest);
    assert!(commit.graph.coverage_complete);
    assert_eq!(*history.1.borrow(), ["s"]);
}

#[test]
fn timed_publication_retains_a_baseline_valid_at_publication_time() {
    let root = tempfile::tempdir().unwrap();
    let options = publisher(root.path());
    let store = Store::new(Some(graph("fp")));
    let issued_ms = 1_577_836_800_000;
    let promoted = publish_graph_at(&options, true, &store, issued_ms).unwrap();
    let path = root
        .path()
        .join(".tia-artifacts")
        .join(archive_key(&promoted.sha256));
    File::open(&path)
        .unwrap()
        .set_modified(UNIX_EPOCH + Duration::from_millis(issued_ms as u64))
        .unwrap();

    publish_graph_at(&options, false, &store, issued_ms + 1_800_000).unwrap();
    assert!(
        path.is_file(),
        "retention deleted a still-valid promoted baseline"
    );
}

#[test]
fn publish_refusals_and_option_errors_match_the_reference() {
    let root = tempfile::tempdir().unwrap();
    let mut options = publisher(root.path());
    options.run_id.clear();
    options.runner = Some("../invalid".into());
    assert_eq!(
        options_problem(&options),
        Some("TIA artifact run id cannot be empty")
    );
    options.run_id = "r".into();
    assert_eq!(
        options_problem(&options),
        Some("TIA artifact runner must be a safe relative path")
    );
    options.runner = None;
    options.signing.expires_in_seconds = Some(0);
    assert_eq!(
        options_problem(&options),
        Some("TIA artifact signing expiry must be between 1 second and 1 year")
    );
    options.signing.expires_in_seconds = None;
    let mut value = graph("fp");
    value.complete = false;
    assert_eq!(
        publish_graph_at(&options, true, &Store::new(Some(value.clone())), now_ms())
            .unwrap_err()
            .to_string(),
        "TIA refuses to publish an incomplete non-partition graph"
    );
    value.partition = Some(RuntimePartition {
        group: None,
        index: 1,
        total: 2,
    });
    assert_eq!(
        publish_graph_at(&options, true, &Store::new(Some(value.clone())), now_ms())
            .unwrap_err()
            .to_string(),
        "TIA refuses to promote a partial graph"
    );
    assert!(publish_graph_at(&options, false, &Store::new(Some(value.clone())), now_ms()).is_ok());
    value.partition = None;
    value.complete = true;
    value.coverage_complete = false;
    value.baseline.sha.clear();
    let store = Store::new(Some(value));
    assert_eq!(
        publish_graph_at(&options, true, &store, now_ms())
            .unwrap_err()
            .to_string(),
        "TIA refuses to promote a graph without complete coverage"
    );
    assert_eq!(
        publish_graph_at(&options, false, &store, now_ms())
            .unwrap_err()
            .to_string(),
        "TIA refuses to publish a graph without baseline lineage"
    );
}

#[test]
fn retention_caps_extra_promoted_lines_and_honors_both_manifests() {
    let root = tempfile::tempdir().unwrap();
    let policy = RetentionPolicy {
        keep: 1,
        max_age_ms: Some(1.0),
    };
    let archive_path = |index| root.path().join(format!("tiacore-{index:024x}.zip"));
    for index in 0..MAX_PROMOTED_KEPT + 5 {
        let mut claim = claim();
        claim.fingerprint = format!("line-{index}");
        claim.expires_at = if index == 0 {
            "2000-01-01T00:00:00Z"
        } else {
            "2099-01-01T00:00:00Z"
        }
        .into();
        let signed = create_artifact_attestation(claim, &signing()).unwrap();
        let zip = write_artifact_archive(&[(
            ".tia/attestation.json",
            serde_json::to_vec(&signed).unwrap(),
        )])
        .unwrap();
        let path = archive_path(index);
        fs::write(&path, zip).unwrap();
        stamp(&path, 7_200 - index as u64);
    }
    let on_disk = json!({"version": 1, "artifacts": [{"id": 1, "url": "./artifact", "sha256": format!("{:024x}{}", 1, "0".repeat(40))}]});
    let own = json!({"version": 1, "artifacts": [{"id": 2, "url": "./tiacore-000000000000000000000002.zip?ignore=x"}]});
    let on_disk = serde_json::to_vec(&on_disk).unwrap();
    let own = serde_json::to_vec(&own).unwrap();
    fs::write(root.path().join(MANIFEST_KEY), b"{}").unwrap();
    prune_artifact_directory(root.path(), policy, &own).unwrap();
    assert!(archive_path(0).exists());
    fs::write(root.path().join(MANIFEST_KEY), on_disk).unwrap();
    prune_artifact_directory(root.path(), policy, &own).unwrap();
    assert!(!archive_path(0).exists());
    assert!(archive_path(1).exists());
    assert!(archive_path(2).exists());
    assert!(!archive_path(3).exists());
    assert!(!archive_path(4).exists());
    assert!(archive_path(5).exists());
    assert_eq!(
        fs::read_dir(root.path()).unwrap().count(),
        1 + 2 + MAX_PROMOTED_KEPT
    );
}

#[test]
fn filesystem_sink_writes_atomic_siblings_and_rejects_escaping_keys() {
    let root = tempfile::tempdir().unwrap();
    let put = |key| {
        put_to_directory(
            root.path(),
            Some("https://storage.test/sub"),
            ArtifactSinkInput {
                body: b"contents",
                content_type: "application/json",
                key,
                sha256: "test",
            },
            Retention::Disabled,
        )
    };
    let received = put("nested/metadata.json").unwrap();
    assert_eq!(
        received.url,
        "https://storage.test/sub/nested/metadata.json"
    );
    assert_eq!(
        fs::read(root.path().join("nested/metadata.json")).unwrap(),
        b"contents"
    );
    assert_eq!(fs::read_dir(root.path().join("nested")).unwrap().count(), 1);
    fs::create_dir(root.path().join("nested/blocked")).unwrap();
    assert!(put("nested/blocked").is_err());
    assert_eq!(fs::read_dir(root.path().join("nested")).unwrap().count(), 2);
    for key in [
        "../escape",
        ".",
        "",
        "dir/../../escape",
        "C:escape",
        "dir\\escape",
    ] {
        assert_eq!(
            put(key).unwrap_err().to_string(),
            "TIA artifact sink key escapes its directory"
        );
    }
}

#[test]
fn filesystem_walk_uses_state_basename_and_bounds_matching_files() {
    let root = tempfile::tempdir().unwrap();
    fs::write(root.path().join("old-state.json"), b"{}").unwrap();
    let store = Store::new(Some(graph("fp")));
    let provider = FilesystemArtifactProvider {
        options: TiaFilesystemArtifactOptions {
            paths: Some(vec![root.path().into()]),
            group: Some("hold".into()),
        },
        store: &store,
    };
    let context = ArtifactProviderContext {
        fingerprint: "fp",
        root: None,
        runner: None,
    };
    assert!(provider.load(context).unwrap().is_empty());
    assert!(store.read.borrow().is_empty());
    fs::write(root.path().join("state.json"), b"{}").unwrap();
    assert_eq!(
        provider.load(context).unwrap()[0].group,
        Some(TiaArtifactId::Str("hold".into()))
    );
    for index in 0..MAX_FILES {
        fs::write(root.path().join(format!("{index:04}.zip")), b"").unwrap();
    }
    assert!(provider.load(context).unwrap().is_empty());
    assert_eq!(store.read.borrow().len(), 1);
}

#[cfg(unix)]
#[test]
fn filesystem_walk_skips_file_and_directory_symlinks() {
    let root = tempfile::tempdir().unwrap();
    let external = tempfile::tempdir().unwrap();
    fs::write(external.path().join("state.json"), b"{}").unwrap();
    std::os::unix::fs::symlink(external.path(), root.path().join("directory-link")).unwrap();
    std::os::unix::fs::symlink(
        external.path().join("state.json"),
        root.path().join("state.json"),
    )
    .unwrap();
    let store = Store::new(Some(graph("fp")));
    let provider = FilesystemArtifactProvider {
        options: TiaFilesystemArtifactOptions {
            paths: Some(vec![root.path().into()]),
            group: None,
        },
        store: &store,
    };
    assert!(provider
        .load(ArtifactProviderContext {
            fingerprint: "fp",
            root: None,
            runner: None
        })
        .unwrap()
        .is_empty());
    let put = put_to_directory(
        root.path(),
        None,
        ArtifactSinkInput {
            body: b"data",
            content_type: "application/zip",
            key: "directory-link/archive.zip",
            sha256: "",
        },
        Retention::Disabled,
    );
    assert_eq!(
        put.unwrap_err().to_string(),
        "TIA artifact sink key escapes its directory"
    );
}

struct Provider(Vec<TiaArtifactCandidate>);

impl ArtifactProvider for Provider {
    fn name(&self) -> &str {
        "test provider"
    }
    fn load(&self, _: ArtifactProviderContext<'_>) -> Result<Vec<TiaArtifactCandidate>, TiaError> {
        Ok(self.0.clone())
    }
}

fn candidate(graph: TiaRuntimeGraph, group: &str, id: i64) -> TiaArtifactCandidate {
    TiaArtifactCandidate {
        attestation: None,
        graph,
        graph_sha256: None,
        group: Some(TiaArtifactId::Str(group.into())),
        id: TiaArtifactId::Int(id),
    }
}

#[test]
fn restore_merges_isolated_sets_and_reports_only_used_fragments() {
    let fragment = |group: &str, index| {
        let mut fragment = graph("fp");
        fragment.complete = false;
        fragment.partition = Some(RuntimePartition {
            group: Some(group.into()),
            index,
            total: 2,
        });
        fragment
            .edges
            .insert(format!("suite-{index}"), vec![format!("source-{index}")]);
        fragment
    };
    let provider = Provider(vec![
        candidate(fragment("stray", 1), "same-provider-group", 1),
        candidate(fragment("ready", 1), "other-provider-group", 2),
        candidate(fragment("ready", 1), "same-provider-group", 3),
        candidate(fragment("ready", 1), "same-provider-group", 4),
        candidate(fragment("ready", 2), "same-provider-group", 5),
    ]);
    let calls = RefCell::new(Vec::new());
    let merger = |fragments: &[&TiaRuntimeGraph]| {
        calls.borrow_mut().push(fragments.len());
        if fragments.len() != 3 {
            return None;
        }
        let mut graph = fragments[1].clone();
        graph.complete = true;
        graph.partition = None;
        graph.edges.extend(fragments[2].edges.clone());
        Some(PartitionMerge {
            graph,
            used: vec![1, 2],
        })
    };
    let trust = TiaArtifactTrustPolicy {
        allow_unsigned: true,
        ..Default::default()
    };
    let store = Store::new(None);
    let history = History(Some("head".into()), RefCell::default());
    let providers: [&dyn ArtifactProvider; 1] = [&provider];
    let result = restore_graph(
        &RestoreArtifactsInput {
            cache_dir: "cache",
            coverage_requested: true,
            fingerprint: "fp",
            log: false,
            providers: &providers,
            root: None,
            runner: None,
            trust: Some(&trust),
        },
        &store,
        &history,
        &merger,
    )
    .unwrap();
    assert_eq!(
        result.artifact_id,
        Some(RestoredArtifactId::Merged(vec![
            TiaArtifactId::Int(4),
            TiaArtifactId::Int(5)
        ]))
    );
    assert_eq!(*calls.borrow(), [1, 3]);
    assert_eq!(*history.1.borrow(), ["s"]);
    assert_eq!(store.commits.borrow().len(), 1);
    let commits = store.commits.borrow();
    assert_eq!(commits[0].graph.edges["suite-1"], ["source-1"]);
    assert_eq!(commits[0].graph.edges["suite-2"], ["source-2"]);
}

#[test]
fn restore_distinguishes_trust_rejection_from_unreachable_lineage() {
    let provider = Provider(vec![candidate(graph("fp"), "group", 1)]);
    let providers: [&dyn ArtifactProvider; 1] = [&provider];
    let mut input = RestoreArtifactsInput {
        cache_dir: "cache",
        coverage_requested: false,
        fingerprint: "fp",
        log: false,
        providers: &providers,
        root: None,
        runner: None,
        trust: None,
    };
    let store = Store::new(None);
    let history = History(None, RefCell::default());
    let merge = |_: &[&TiaRuntimeGraph]| None;
    let denied = restore_keeping(&input, &store, &history, &merge).unwrap();
    assert_eq!(
        denied.result.reason,
        "no provider returned a trusted compatible artifact"
    );
    assert!(denied.kept.is_some());
    let unsigned = TiaArtifactTrustPolicy {
        allow_unsigned: true,
        ..Default::default()
    };
    input.trust = Some(&unsigned);
    let unreachable = restore_keeping(&input, &store, &history, &merge).unwrap();
    assert_eq!(
        unreachable.result.reason,
        "no provider returned a compatible artifact"
    );
    assert!(unreachable.kept.is_some());
    assert!(store.commits.borrow().is_empty());
    assert!(history.1.borrow().is_empty());
}

#[test]
fn restore_preserves_a_compatible_local_graph_and_reports_a_commit_race() {
    let mut value = graph("fp");
    value.baseline.source = Some(BaselineSource::Filesystem);
    let provider = Provider(vec![candidate(value.clone(), "snapshot", 1)]);
    let trust = TiaArtifactTrustPolicy {
        allow_unsigned: true,
        ..Default::default()
    };
    let providers: [&dyn ArtifactProvider; 1] = [&provider];
    let input = RestoreArtifactsInput {
        cache_dir: "cache",
        coverage_requested: true,
        fingerprint: "fp",
        log: false,
        providers: &providers,
        root: None,
        runner: None,
        trust: Some(&trust),
    };
    let history = History(None, RefCell::default());
    let merge = |_: &[&TiaRuntimeGraph]| None;
    let local =
        restore_keeping(&input, &Store::new(Some(value.clone())), &history, &merge).unwrap();
    assert_eq!(local.result.reason, "compatible local graph exists");
    assert!(local.kept.is_some());

    let mut store = Store::new(None);
    store.outcome = Some(GraphCommitResult::Conflict { graph: Some(value) });
    let race = restore_keeping(&input, &store, &history, &merge).unwrap();
    assert_eq!(
        race.result.reason,
        "compatible local graph won artifact restore race"
    );
    assert!(race.kept.is_none());
    assert!(history.1.borrow().is_empty());
}
