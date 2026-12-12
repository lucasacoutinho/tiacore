mod common;

use std::{cell::Cell, collections::BTreeMap};

use tiacore_artifacts::{
    restore::{ArtifactProvider, ArtifactProviderContext, TiaArtifactCandidate},
    trust::TiaArtifactTrustPolicy,
};
use tiacore_engine::{
    baseline::{
        fingerprint::FingerprintEnvironment, LiveBaselines, MemoryBaselines, MemoryProject,
    },
    lifecycle::{
        begin_run, ArtifactRestoreOptions, BeginRunInput, CommitOutcome, CommitSkipped,
        ProjectSnapshot,
    },
    plan::runtime::RuntimePlanOptions,
    replay::{ReplayAdapter, ReplayComplete},
    verification_snapshot::snapshot_name,
    TiaCore, TiaCoreOptions, TiaObservation,
};
use tiacore_store::{FileGraphStore, MemoryGraphStore};
use tiacore_wire::{
    artifacts::TiaArtifactId,
    ports::{GraphCommit, GraphCommitResult, GraphStore, StoredGraph},
    runtime_graph::{
        BaselineSource, CachedTestResult, CachedTestState, RuntimePartition, TiaRuntimeGraph,
    },
    verification::{
        RunMode, RunPlanArtifactId, RunPlanBaselineOrigin, TiaReplayRunEvent,
        TiaVerificationSnapshot,
    },
    TiaError,
};

use common::write;

fn config(root: &std::path::Path) -> TiaCoreOptions {
    TiaCoreOptions {
        root: Some(root.to_str().unwrap().into()),
        runtime: Some(FingerprintEnvironment::host("24.0.1", None)),
        log: Some(false),
        ..TiaCoreOptions::new("custom", vec!["settings.ts".into()])
    }
}

fn observation(id: &str, state: CachedTestState) -> TiaObservation {
    TiaObservation {
        duration: Some(12.5),
        file: format!("test/{id}.test.ts"),
        files: vec![format!("src/{id}.ts")],
        full_name: format!("Suite {id}"),
        id: id.into(),
        state,
    }
}

fn fixture(root: &std::path::Path) {
    for file in [
        "test/a.test.ts",
        "test/b.test.ts",
        "src/a.ts",
        "src/b.ts",
        "package.json",
    ] {
        write(root, file, "initial");
    }
}

#[test]
fn file_store_prepare_commit_replay_and_skip_when_observations_are_stale() {
    let root = tempfile::tempdir().unwrap();
    fixture(root.path());
    let build = || {
        TiaCore::with_backends(
            config(root.path()),
            BTreeMap::new(),
            Box::new(FileGraphStore::new()),
            Box::new(LiveBaselines),
        )
        .unwrap()
    };
    let a = observation("a", CachedTestState::Passed);
    let b = observation("b", CachedTestState::Passed);
    let mut record = build();
    assert!(record.prepared().is_err());
    let record = record.prepare().unwrap();
    assert_eq!(record.plan().mode, RunMode::Record);
    let saved = record
        .commit(&[a.clone(), b.clone()], &[a.file.clone(), b.file])
        .unwrap()
        .unwrap();
    assert!(saved.complete);
    assert_eq!(saved.results.len(), 2);

    write(root.path(), "src/a.ts", "changed");
    let mut core = build();
    let replay = core.prepare().unwrap();
    assert_eq!(replay.plan().affected_test_ids, ["a"]);
    assert_eq!(replay.replayed_results()[0].id, "b");
    assert_eq!(
        replay.commit_outcome(&[], &[]).unwrap(),
        CommitOutcome::Skipped(CommitSkipped::SelectionUnobserved {
            missing: vec!["Suite a".into()]
        })
    );
    write(root.path(), "src/b.ts", "raced");
    assert_eq!(
        replay
            .commit_outcome(std::slice::from_ref(&a), &[])
            .unwrap(),
        CommitOutcome::Skipped(CommitSkipped::FilesChanged {
            changed: vec!["src/b.ts".into()]
        })
    );
    assert_eq!(
        FileGraphStore::new().read(&core.cache_dir).graph.unwrap(),
        saved
    );
    let replay = core.prepare().unwrap();
    assert_eq!(replay.plan().affected_test_ids, ["a", "b"]);
    assert!(replay
        .commit(&[a, observation("b", CachedTestState::Failed)], &[])
        .unwrap()
        .is_some());
    assert_eq!(build().prepare().unwrap().plan().affected_test_ids, ["b"]);
}

#[derive(Clone, Default)]
struct Recorder(std::sync::Arc<std::sync::Mutex<Vec<String>>>);

impl ReplayAdapter for Recorder {
    fn on_run_start(&self, plan: &TiaReplayRunEvent) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .push(format!("start:{}", plan.replayed_tests));
        Ok(())
    }

    fn on_test_replayed(&self, result: &CachedTestResult) -> Result<(), String> {
        self.0.lock().unwrap().push(format!("replay:{}", result.id));
        Ok(())
    }

    fn on_run_complete(&self, event: &ReplayComplete<'_>) -> Result<(), String> {
        self.0
            .lock()
            .unwrap()
            .push(format!("complete:{}", event.executed_test_files.join(",")));
        Ok(())
    }
}

#[test]
fn memory_ports_emit_lifecycle_events_and_write_a_wire_snapshot() {
    let root = tempfile::tempdir().unwrap();
    let verification = tempfile::tempdir().unwrap();
    fixture(root.path());
    let mut options = config(root.path());
    let recorder = Recorder::default();
    options.replay_adapters.push(Box::new(recorder.clone()));
    let root_name = root.path().to_string_lossy();
    let baselines =
        MemoryBaselines::new([(root_name.into_owned(), MemoryProject::default())].into());
    let env = [
        (
            "TIA_VERIFICATION_DIRECTORY".into(),
            verification.path().to_string_lossy().into_owned(),
        ),
        ("TIA_VERIFICATION_PHASE".into(), "selective".into()),
    ]
    .into();
    let mut engine = TiaCore::with_backends(
        options,
        env,
        Box::new(MemoryGraphStore::new()),
        Box::new(baselines),
    )
    .unwrap();
    let run = engine.prepare().unwrap();
    let graph = run
        .commit(
            &[
                observation("a", CachedTestState::Passed),
                observation("b", CachedTestState::Skipped),
            ],
            &["test/a.test.ts".into(), "test/b.test.ts".into()],
        )
        .unwrap()
        .unwrap();
    let path = verification
        .path()
        .join("selective")
        .join(snapshot_name("custom", &graph.fingerprint));
    let snapshot: TiaVerificationSnapshot =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(snapshot.executed_test_ids, ["a"]);
    assert_eq!(snapshot.graph, graph);
    assert!(snapshot.success);
    let run = engine.prepare().unwrap();
    assert_eq!(run.plan().replayed_tests, 2);
    assert!(run.commit(&[], &[]).unwrap().is_some());
    assert_eq!(
        *recorder.0.lock().unwrap(),
        [
            "start:0",
            "complete:test/a.test.ts,test/b.test.ts",
            "start:2",
            "replay:a",
            "replay:b",
            "complete:"
        ]
    );
    assert_eq!(
        std::fs::read_dir(path.parent().unwrap()).unwrap().count(),
        1
    );
}

#[test]
fn isolated_partitions_aggregate_only_when_the_local_set_is_complete() {
    let root = tempfile::tempdir().unwrap();
    fixture(root.path());
    let builds = |index| {
        let mut options = config(root.path());
        options.partition = Some(RuntimePartition {
            group: None,
            index,
            total: 2,
        });
        TiaCore::with_backends(
            options,
            BTreeMap::new(),
            Box::new(FileGraphStore::new()),
            Box::new(LiveBaselines),
        )
        .unwrap()
    };
    let mut first = builds(1);
    let mut second = builds(2);
    let first_run = first.prepare().unwrap();
    let second_run = second.prepare().unwrap();
    assert_eq!(
        first_run.plan().baseline.reason,
        "partitioned run records an isolated graph fragment"
    );
    assert_eq!(second_run.plan().mode, RunMode::Record);
    let fragment = first_run
        .commit(
            &[observation("a", CachedTestState::Passed)],
            &["test/a.test.ts".into()],
        )
        .unwrap()
        .unwrap();
    assert!(!fragment.complete);
    assert_eq!(fragment.partition.unwrap().index, 1);
    assert!(FileGraphStore::new().read(&first.cache_dir).graph.is_none());
    let merged = second_run
        .commit(
            &[observation("b", CachedTestState::Passed)],
            &["test/b.test.ts".into()],
        )
        .unwrap()
        .unwrap();
    assert!(merged.complete);
    assert!(merged.partition.is_none());
    assert_eq!(merged.results.len(), 2);
    assert_eq!(
        FileGraphStore::new().read(&second.cache_dir).graph.unwrap(),
        merged
    );
}

struct Fragments(Vec<TiaRuntimeGraph>);

impl ArtifactProvider for Fragments {
    fn name(&self) -> &str {
        "fixture-provider"
    }

    fn load(&self, _: ArtifactProviderContext<'_>) -> Result<Vec<TiaArtifactCandidate>, TiaError> {
        Ok(self
            .0
            .iter()
            .enumerate()
            .map(|(index, graph)| TiaArtifactCandidate {
                attestation: None,
                graph: graph.clone(),
                graph_sha256: None,
                group: Some(TiaArtifactId::Str("group".into())),
                id: TiaArtifactId::Str(format!("shard-{}", index + 1)),
            })
            .collect())
    }
}

#[derive(Default)]
struct CountingStore {
    store: MemoryGraphStore,
    reads: Cell<usize>,
}

impl GraphStore for CountingStore {
    fn read(&self, cache_dir: &str) -> StoredGraph {
        self.reads.set(self.reads.get() + 1);
        self.store.read(cache_dir)
    }

    fn commit(&self, cache_dir: &str, commit: GraphCommit) -> Result<GraphCommitResult, TiaError> {
        self.store.commit(cache_dir, commit)
    }

    fn purge(&self, cache_dir: &str) -> Result<(), TiaError> {
        self.store.purge(cache_dir)
    }
}

#[test]
fn prepare_reuses_the_restore_read_until_a_provider_commits_a_graph() {
    let root = tempfile::tempdir().unwrap();
    let root = root.path().to_str().unwrap();
    let mut graph = tiacore_store::update::empty_graph();
    graph.fingerprint = "current".into();
    graph.complete = true;
    graph.baseline.source = Some(BaselineSource::Filesystem);
    let baselines = MemoryBaselines::default();
    let trust = TiaArtifactTrustPolicy {
        allow_unsigned: true,
        ..TiaArtifactTrustPolicy::default()
    };
    for (local, available, reads, origin) in [
        (true, false, 1, RunPlanBaselineOrigin::Local),
        (false, false, 1, RunPlanBaselineOrigin::None),
        (false, true, 2, RunPlanBaselineOrigin::Artifact),
    ] {
        let store = CountingStore::default();
        if local {
            store
                .commit(
                    "cache",
                    GraphCommit {
                        graph: graph.clone(),
                        expected: None,
                        expected_digest: None,
                        lock_timeout_ms: None,
                        stale_lock_ms: None,
                    },
                )
                .unwrap();
        }
        let provider = Fragments(if available {
            vec![graph.clone()]
        } else {
            Vec::new()
        });
        let begun = begin_run(
            BeginRunInput {
                cache_dir: "cache",
                coverage_requested: false,
                ignored_prefixes: &[],
                options: &RuntimePlanOptions::default(),
                partitioned: false,
                restore: Some(ArtifactRestoreOptions {
                    log: false,
                    providers: &[&provider],
                    runner: None,
                    trust: Some(&trust),
                }),
                root,
                snapshot: ProjectSnapshot {
                    baseline: None,
                    fingerprint: graph.fingerprint.clone(),
                },
                test_files: None,
                write_cache_dir: None,
            },
            &store,
            &baselines,
        )
        .unwrap();
        assert_eq!(store.reads.get(), reads);
        assert_eq!(begun.plan.baseline.origin, origin);
        assert_eq!(begun.graph.is_some(), local || available);
    }
}

#[test]
fn artifact_restore_merges_trusted_fragments_and_reports_their_provenance() {
    let root = tempfile::tempdir().unwrap();
    fixture(root.path());
    let mut fragments = Vec::new();
    for (index, id) in [(1, "a"), (2, "b")] {
        let mut options = config(root.path());
        options.partition = Some(RuntimePartition {
            group: Some("group".into()),
            index,
            total: 2,
        });
        let mut engine = TiaCore::with_backends(
            options,
            BTreeMap::new(),
            Box::new(MemoryGraphStore::new()),
            Box::new(LiveBaselines),
        )
        .unwrap();
        let run = engine.prepare().unwrap();
        fragments.push(
            run.commit(
                &[observation(id, CachedTestState::Passed)],
                &[format!("test/{id}.test.ts")],
            )
            .unwrap()
            .unwrap(),
        );
    }

    let mut options = config(root.path());
    options
        .artifacts
        .push(Box::new(Fragments(fragments.clone())));
    let mut untrusted = TiaCore::with_backends(
        options,
        BTreeMap::new(),
        Box::new(MemoryGraphStore::new()),
        Box::new(LiveBaselines),
    )
    .unwrap();
    let plan = untrusted.prepare().unwrap().plan();
    assert_eq!(plan.mode, RunMode::Record);
    assert_eq!(plan.baseline.origin, RunPlanBaselineOrigin::None);

    let mut options = config(root.path());
    options.artifacts.push(Box::new(Fragments(fragments)));
    options.artifact_trust = Some(TiaArtifactTrustPolicy {
        allow_unsigned: true,
        ..TiaArtifactTrustPolicy::default()
    });
    let mut engine = TiaCore::with_backends(
        options,
        BTreeMap::new(),
        Box::new(MemoryGraphStore::new()),
        Box::new(LiveBaselines),
    )
    .unwrap();
    let plan = engine.prepare().unwrap().plan();
    assert_eq!(plan.mode, RunMode::Replay);
    assert_eq!(plan.baseline.origin, RunPlanBaselineOrigin::Artifact);
    assert_eq!(plan.baseline.provider.as_deref(), Some("fixture-provider"));
    assert_eq!(
        plan.baseline.artifact_id,
        Some(RunPlanArtifactId::Multiple(vec![
            TiaArtifactId::Str("shard-1".into()),
            TiaArtifactId::Str("shard-2".into())
        ]))
    );
    assert_eq!(plan.replayed_tests, 2);
}

#[test]
fn verification_configuration_is_validated_before_fresh_purge() {
    let root = tempfile::tempdir().unwrap();
    fixture(root.path());
    let mut saved = TiaCore::with_backends(
        config(root.path()),
        BTreeMap::new(),
        Box::new(FileGraphStore::new()),
        Box::new(LiveBaselines),
    )
    .unwrap();
    saved
        .prepare()
        .unwrap()
        .commit(
            &[observation("a", CachedTestState::Passed)],
            &["test/a.test.ts".into()],
        )
        .unwrap()
        .unwrap();

    let mut options = config(root.path());
    options.fresh = Some(true);
    let mut invalid = TiaCore::with_backends(
        options,
        [("TIA_VERIFICATION_PHASE".into(), "full".into())].into(),
        Box::new(FileGraphStore::new()),
        Box::new(LiveBaselines),
    )
    .unwrap();
    let Err(error) = invalid.prepare() else {
        panic!("incomplete verification environment accepted")
    };
    assert!(error.to_string().contains("must be set together"));
    assert!(invalid.prepared().is_err());
    assert!(FileGraphStore::new().read(&saved.cache_dir).graph.is_some());
}
