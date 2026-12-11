use std::{collections::BTreeMap, fs, sync::Arc};

use serde::{Deserialize, Serialize};
use tear_host::{expect_eq, g, Choice, Failure};
use tiacore_engine::{
    baseline::{fingerprint::FingerprintEnvironment, MemoryBaselines, MemoryProject},
    plan::protocol::UnknownChange,
    TiaCore, TiaCoreOptions, TiaObservation,
};
use tiacore_store::MemoryGraphStore;
use tiacore_wire::{
    ports::{GraphCommit, GraphCommitResult, GraphStore, StoredGraph},
    runtime_graph::{CachedTestResult, CachedTestState, TestEdgeRecord},
    verification::{RunMode, RunPlanBaselineOrigin},
    TiaError,
};

use crate::{
    graph_fixture::{cache_path, checked, timestamp},
    lifecycle::{generated, Lifecycle},
};

pub struct EngineLifecycle;

const ID: &str = "engine_lifecycle";
const CONFIG: &str = "package.json";
const UNKNOWN: &str = "src/untracked.ts";
const SOURCES: [&str; 3] = ["src/shared.ts", "src/panels.ts", "src/retry.ts"];
const VARIANTS: [&str; 2] = ["src/feature-off.ts", "src/feature-on.ts"];
const TEST_FILES: [&str; 3] = [
    "test/ui.test.ts",
    "test/routes.test.ts",
    "test/retry.test.ts",
];

struct TestCase {
    id: &'static str,
    file: &'static str,
    source: &'static str,
}

const TESTS: [TestCase; 4] = [
    TestCase {
        id: "alpha",
        file: TEST_FILES[0],
        source: SOURCES[0],
    },
    TestCase {
        id: "beta",
        file: TEST_FILES[0],
        source: SOURCES[1],
    },
    TestCase {
        id: "gamma",
        file: TEST_FILES[1],
        source: SOURCES[0],
    },
    TestCase {
        id: "retry",
        file: TEST_FILES[2],
        source: SOURCES[2],
    },
];

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Cold {
        timing: u64,
    },
    EditSource {
        slot: usize,
        failure: usize,
        timing: u64,
    },
    Recheck {
        timing: u64,
    },
    EditConfig {
        timing: u64,
    },
    EditUnknown {
        timing: u64,
    },
    ChangeFingerprint {
        timing: u64,
    },
}

impl Action {
    fn changed_file(self) -> Option<&'static str> {
        match self {
            Self::EditSource { slot, .. } => Some(SOURCES[slot]),
            Self::EditConfig { .. } => Some(CONFIG),
            Self::EditUnknown { .. } => Some(UNKNOWN),
            _ => None,
        }
    }

    fn timing(self) -> u64 {
        match self {
            Self::Cold { timing }
            | Self::EditSource { timing, .. }
            | Self::Recheck { timing }
            | Self::EditConfig { timing }
            | Self::EditUnknown { timing }
            | Self::ChangeFingerprint { timing } => timing,
        }
    }

    fn outcome(self, slot: usize) -> CachedTestState {
        let failed = match self {
            Self::Cold { .. } => slot == 3,
            Self::EditSource { failure, .. } => slot == failure,
            _ => false,
        };
        if failed {
            CachedTestState::Failed
        } else {
            CachedTestState::Passed
        }
    }
}

#[derive(Default, Serialize)]
pub struct Model {
    runs: u64,
    results: BTreeMap<String, CachedTestResult>,
    evidence: BTreeMap<String, TestEdgeRecord>,
}

#[derive(Clone, Default)]
struct SharedStore(Arc<MemoryGraphStore>);

impl GraphStore for SharedStore {
    fn read(&self, cache_dir: &str) -> StoredGraph {
        self.0.read(cache_dir)
    }

    fn commit(&self, cache_dir: &str, commit: GraphCommit) -> Result<GraphCommitResult, TiaError> {
        self.0.commit(cache_dir, commit)
    }

    fn purge(&self, cache_dir: &str) -> Result<(), TiaError> {
        self.0.purge(cache_dir)
    }
}

#[derive(Default)]
pub struct App {
    root: Option<tempfile::TempDir>,
    store: SharedStore,
    baselines: MemoryBaselines,
    project: MemoryProject,
    fingerprint: u64,
    runs: u64,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
pub struct Observation {
    mode: RunMode,
    full_reason: Option<String>,
    baseline_origin: RunPlanBaselineOrigin,
    changes: Vec<String>,
    selected: Vec<String>,
    whole_files: Vec<String>,
    replay_count: u64,
    replayed: Vec<CachedTestResult>,
    results: BTreeMap<String, CachedTestResult>,
    evidence: BTreeMap<String, TestEdgeRecord>,
    updated_at: String,
}

fn duration(revision: u64, slot: usize) -> Option<f64> {
    Some((revision + slot as u64) as f64)
}

impl App {
    fn write(&mut self, file: &str, bytes: &str) -> Result<(), Failure> {
        let root = self.root.as_ref().expect("trial project opened");
        let path = root.path().join(file);
        checked(ID, fs::create_dir_all(path.parent().unwrap()))?;
        checked(ID, fs::write(path, bytes))?;
        self.project.files.insert(
            file.into(),
            tiacore_engine::baseline::fingerprint::hash_bytes(bytes),
        );
        Ok(())
    }

    fn open(&mut self) -> Result<(), Failure> {
        self.root = Some(checked(ID, tempfile::tempdir())?);
        for file in TEST_FILES.into_iter().chain(SOURCES).chain(VARIANTS) {
            self.write(file, "// initial\n")?;
        }
        self.write(CONFIG, "{}\n")
    }

    fn run(&mut self, action: Action) -> Result<Observation, Failure> {
        if self.root.is_none() {
            self.open()?;
        }
        self.runs += 1;
        let revision = self.runs * 100 + action.timing();
        if let Some(file) = action.changed_file() {
            self.write(file, &format!("{{\"revision\":{revision}}}\n"))?;
        }
        if matches!(action, Action::ChangeFingerprint { .. }) {
            self.fingerprint = revision;
        }
        let root = cache_path(self.root.as_ref().unwrap().path());
        self.baselines.set_project(root, self.project.clone());
        let test_files: Vec<_> = TEST_FILES.into_iter().map(str::to_owned).collect();
        let mut engine = checked(
            ID,
            TiaCore::with_backends(
                TiaCoreOptions {
                    root: Some(root.into()),
                    log: Some(false),
                    on_unknown_change: UnknownChange::Full,
                    test_files: Some(test_files.clone()),
                    fingerprint: Some(format!("runner-{}", self.fingerprint)),
                    runtime: Some(FingerprintEnvironment {
                        arch: "x64".into(),
                        platform: "linux".into(),
                        node_version: "24.0.1".into(),
                        bun_version: None,
                        plugin_version: "test".into(),
                    }),
                    ..TiaCoreOptions::new("tear", vec![])
                },
                BTreeMap::new(),
                Box::new(self.store.clone()),
                Box::new(self.baselines.clone()),
            ),
        )?
        .with_run_clock(move || timestamp(revision));
        let plan = checked(ID, engine.prepare())?.event.clone();
        let replayed = checked(ID, engine.replayed_results())?
            .into_iter()
            .cloned()
            .collect();
        let observations: Vec<_> = TESTS
            .iter()
            .enumerate()
            .filter(|(_, test)| {
                plan.mode == RunMode::Record
                    || plan.affected_test_ids.iter().any(|id| id == test.id)
                    || plan.whole_test_files.iter().any(|file| file == test.file)
            })
            .map(|(slot, test)| TiaObservation {
                duration: duration(revision, slot),
                file: test.file.into(),
                files: vec![test.source.into(), VARIANTS[self.runs as usize % 2].into()],
                full_name: test.id.into(),
                id: test.id.into(),
                state: action.outcome(slot),
            })
            .collect();
        let whole_files = if plan.mode == RunMode::Record {
            &test_files
        } else {
            &plan.whole_test_files
        };
        let graph = checked(ID, engine.commit(&observations, whole_files))?
            .ok_or_else(|| Failure::assert(ID, "prepared run skipped its commit"))?;
        expect_eq!(ID, graph.complete, true);
        expect_eq!(
            ID,
            self.store.read(&engine.cache_dir).graph.as_ref(),
            Some(&graph)
        );
        Ok(Observation {
            mode: plan.mode,
            full_reason: (plan.mode == RunMode::Record).then_some(plan.reason),
            baseline_origin: plan.baseline.origin,
            changes: plan.changed_files,
            selected: plan.affected_test_ids,
            whole_files: plan.whole_test_files,
            replay_count: plan.replayed_tests,
            replayed,
            results: graph.results,
            evidence: graph.test_edges,
            updated_at: graph.updated_at,
        })
    }
}

impl Lifecycle for EngineLifecycle {
    const ID: &str = ID;
    const DESCRIPTION: &str = "Engine selection, replay, and evidence across successive commits";

    type Action = Action;
    type Model = Model;
    type App = App;
    type Observation = Observation;

    fn choices(model: &Model) -> Vec<Choice<Action>> {
        let timing = || ("timing", g::int(0, 50));
        let edit = |last_slot| {
            generated(
                "edit_source",
                [
                    ("slot", g::int(0, last_slot)),
                    ("failure", g::int(0, 4)),
                    timing(),
                ],
            )
        };
        let check = || generated("recheck", [timing()]);
        let config = || generated("edit_config", [timing()]);
        let unknown = || generated("edit_unknown", [timing()]);
        let fingerprint = || generated("change_fingerprint", [timing()]);
        // Every full trial checks each fallback and a partial commit before mixing actions.
        match model.runs {
            0 => vec![generated("cold", [timing()])],
            1 => vec![edit(1)],
            2 => vec![check()],
            3 => vec![config()],
            4 => vec![unknown()],
            5 => vec![fingerprint()],
            _ => vec![edit(2), check(), config(), unknown(), fingerprint()],
        }
    }

    fn advance(model: &mut Model, action: Action) -> Observation {
        let cold = model.runs == 0;
        model.runs += 1;
        let revision = model.runs * 100 + action.timing();
        let full_reason = match action {
            Action::Cold { .. } => Some("no compatible graph found".into()),
            Action::EditConfig { .. } | Action::ChangeFingerprint { .. } => {
                Some("project structure changed".into())
            }
            Action::EditUnknown { .. } => {
                Some(format!("changed file is unknown to the graph: {UNKNOWN}"))
            }
            _ => None,
        };
        let full = full_reason.is_some();
        let changed_source = action.changed_file();
        let mut selected = Vec::new();
        let mut replayed = Vec::new();
        for (slot, test) in TESTS.iter().enumerate() {
            if !full {
                let previous = &model.results[test.id];
                if changed_source != Some(test.source) && previous.state != CachedTestState::Failed
                {
                    replayed.push(previous.clone());
                    continue;
                }
                selected.push(test.id.into());
            }
            model.results.insert(
                test.id.into(),
                CachedTestResult {
                    duration: duration(revision, slot),
                    file: test.file.into(),
                    full_name: test.id.into(),
                    id: test.id.into(),
                    state: action.outcome(slot),
                },
            );
            let mut files = vec![
                test.file.into(),
                test.source.into(),
                VARIANTS[model.runs as usize % 2].into(),
            ];
            files.sort();
            model.evidence.insert(
                test.id.into(),
                TestEdgeRecord {
                    file: test.file.into(),
                    files,
                },
            );
        }
        let changes = match action {
            Action::EditSource { .. } | Action::EditUnknown { .. } => {
                changed_source.into_iter().map(str::to_owned).collect()
            }
            _ => vec![],
        };
        Observation {
            mode: if full {
                RunMode::Record
            } else {
                RunMode::Replay
            },
            full_reason,
            baseline_origin: if cold {
                RunPlanBaselineOrigin::None
            } else {
                RunPlanBaselineOrigin::Local
            },
            changes,
            selected,
            whole_files: vec![],
            replay_count: replayed.len() as u64,
            replayed,
            results: model.results.clone(),
            evidence: model.evidence.clone(),
            updated_at: timestamp(revision),
        }
    }

    fn apply(app: &mut App, action: Action) -> Result<Observation, Failure> {
        app.run(action)
    }
}
