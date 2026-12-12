use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use tiacore_artifacts::{restore::ArtifactProvider, trust::TiaArtifactTrustPolicy};
use tiacore_core::{canonical::sort_utf16, path::is_safe_runner};
use tiacore_store::{
    partitions::{aggregate_local_partitions, partition_cache_dir, partition_group},
    FileGraphStore,
};
use tiacore_wire::{
    ports::{BaselineBackend, GraphStore},
    runtime_graph::{
        CachedTestResult, CachedTestState, RuntimePartition, TestEdgeRecord, TiaRuntimeGraph,
    },
    TiaError,
};

use crate::{
    baseline::{
        fingerprint::{
            project_fingerprint, runner_fingerprint, FingerprintEnvironment, FingerprintOptions,
        },
        LiveBaselines,
    },
    host_path::{project_relative, resolve_cache_dir, resolve_path},
    lifecycle::{
        begin_run, commit_run_with_clock, snapshot_project, ArtifactRestoreOptions, BeginRunInput,
        BegunRun, CommitOutcome, CommitRunInput, RunObservations, RunStamp,
    },
    plan::{
        protocol::UnknownChange,
        runtime::{RunPlan, RuntimePlanOptions},
    },
    replay::{
        notify_run_complete, notify_run_start, replayed_results, ReplayAdapter, ReplayComplete,
    },
    sorted_unique, timestamp,
    verification_snapshot::{
        verification_target, write_verification_snapshot, VerificationSnapshotInput,
        VerificationTarget,
    },
};

pub const DEFAULT_INCLUDE: &[&str] = &["**/*.{js,cjs,mjs,jsx,ts,cts,mts,tsx}"];
pub const DEFAULT_EXCLUDE: &[&str] = &[
    "**/node_modules/**",
    "**/.git/**",
    "**/.tia/**",
    "**/dist/**",
    "**/build/**",
    "**/coverage/**",
    "**/*.{test,spec}.{js,cjs,mjs,jsx,ts,cts,mts,tsx}",
    "**/__tests__/**",
    "**/__mocks__/**",
];

#[derive(Default)]
pub struct TiaCoreOptions {
    pub artifacts: Vec<Box<dyn ArtifactProvider + Send>>,
    pub artifact_trust: Option<TiaArtifactTrustPolicy>,
    pub cache_dir: Option<String>,
    pub coverage_requested: bool,
    pub exclude: Vec<String>,
    pub extra_files: Vec<String>,
    pub files: Vec<String>,
    pub fingerprint: Option<String>,
    pub framework_fingerprint: String,
    pub fresh: Option<bool>,
    pub ignore_changes: Vec<String>,
    pub include: Option<Vec<String>>,
    pub log: Option<bool>,
    pub on_unknown_change: UnknownChange,
    pub partition: Option<RuntimePartition>,
    pub replay_adapters: Vec<Box<dyn ReplayAdapter + Send>>,
    pub root: Option<String>,
    pub runner: String,
    pub runtime: Option<FingerprintEnvironment>,
    pub test_files: Option<Vec<String>>,
}

impl TiaCoreOptions {
    pub fn new(runner: impl Into<String>, files: Vec<String>) -> Self {
        Self {
            runner: runner.into(),
            files,
            ..Self::default()
        }
    }
}

#[derive(Clone, Debug)]
pub struct TiaCoreEngineOptions {
    pub cache_dir: String,
    pub fingerprint: FingerprintOptions,
    pub planning: RuntimePlanOptions,
    pub log: bool,
}

pub fn normalized_options(
    root: &str,
    options: &TiaCoreOptions,
    env: &BTreeMap<String, String>,
) -> TiaCoreEngineOptions {
    let fresh = options.fresh.unwrap_or_else(|| {
        env.get("TIA_FRESH").is_some_and(|value| {
            matches!(
                value.trim().to_ascii_lowercase().as_str(),
                "1" | "on" | "true" | "yes"
            )
        })
    });
    TiaCoreEngineOptions {
        cache_dir: resolve_cache_dir(root, options.cache_dir.as_deref().unwrap_or(".tia")),
        fingerprint: FingerprintOptions {
            exclude: DEFAULT_EXCLUDE
                .iter()
                .map(|value| (*value).to_owned())
                .chain(options.exclude.iter().cloned())
                .collect(),
            framework_fingerprint: options.framework_fingerprint.clone(),
            ignore_changes: options.ignore_changes.clone(),
            include: options.include.clone().unwrap_or_else(|| {
                DEFAULT_INCLUDE
                    .iter()
                    .map(|value| (*value).to_owned())
                    .collect()
            }),
            on_unknown_change: options.on_unknown_change,
        },
        planning: RuntimePlanOptions {
            fresh,
            ignore_changes: options.ignore_changes.clone(),
            on_unknown_change: options.on_unknown_change,
        },
        log: options.log.unwrap_or(true),
    }
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaObservation {
    pub duration: Option<f64>,
    pub file: String,
    pub files: Vec<String>,
    pub full_name: String,
    pub id: String,
    pub state: CachedTestState,
}

struct Prepared {
    run: BegunRun,
    verification: Option<VerificationTarget>,
    partition: Option<RuntimePartition>,
}

/// A run borrows its engine, so another preparation cannot replace its plan
/// while it is still being used.
///
/// ```compile_fail,E0599
/// fn commit_before_prepare(core: &tiacore_engine::TiaCore) {
///     core.commit(&[], &[]).unwrap();
/// }
/// ```
///
/// ```compile_fail,E0499
/// fn stale_plan(core: &mut tiacore_engine::TiaCore) {
///     let run = core.prepare().unwrap();
///     core.prepare().unwrap();
///     run.commit(&[], &[]).unwrap();
/// }
/// ```
pub struct PreparedRun<'a> {
    core: &'a TiaCore,
    prepared: &'a Prepared,
}

pub struct TiaCore {
    pub cache_dir: String,
    pub options: TiaCoreEngineOptions,
    pub root: String,
    config: TiaCoreOptions,
    runtime: FingerprintEnvironment,
    env: BTreeMap<String, String>,
    ignored_prefixes: Vec<String>,
    direct_fingerprint: bool,
    verification_runner: Option<String>,
    store: Box<dyn GraphStore + Send>,
    baselines: Box<dyn BaselineBackend + Send>,
    run_clock: Box<dyn Fn() -> String + Send>,
    prepared: Option<Prepared>,
}

impl TiaCore {
    pub fn new(options: TiaCoreOptions) -> Result<Self, TiaError> {
        Self::with_environment(options, std::env::vars().collect())
    }

    pub fn with_environment(
        options: TiaCoreOptions,
        env: BTreeMap<String, String>,
    ) -> Result<Self, TiaError> {
        Self::with_backends(
            options,
            env,
            Box::new(FileGraphStore::new()),
            Box::new(LiveBaselines),
        )
    }

    pub fn with_backends(
        mut config: TiaCoreOptions,
        env: BTreeMap<String, String>,
        store: Box<dyn GraphStore + Send>,
        baselines: Box<dyn BaselineBackend + Send>,
    ) -> Result<Self, TiaError> {
        if !is_safe_runner(&config.runner) {
            return Err(TiaError::Invalid(
                "TIA runner must be a safe relative path".into(),
            ));
        }
        if config.partition.as_ref().is_some_and(|partition| {
            partition.index < 1
                || partition.index > partition.total
                || partition.total > 9_007_199_254_740_991
        }) {
            return Err(TiaError::Invalid(
                "TIA run requires a valid one-based partition".into(),
            ));
        }
        let root = resolve_path("", config.root.as_deref().unwrap_or(""));
        let options = normalized_options(&root, &config, &env);
        let cache_dir = resolve_path(&options.cache_dir, &config.runner);
        if let Some(test_files) = &mut config.test_files {
            sort_utf16(test_files);
        }
        let runtime = config
            .runtime
            .take()
            .unwrap_or_else(FingerprintEnvironment::detect_node);
        Ok(Self {
            cache_dir,
            options,
            root,
            config,
            runtime,
            env,
            ignored_prefixes: Vec::new(),
            direct_fingerprint: false,
            verification_runner: None,
            store,
            baselines,
            run_clock: Box::new(timestamp),
            prepared: None,
        })
    }

    /// Supplies the persisted graph's RFC 3339 timestamp for each commit.
    pub fn with_run_clock(mut self, clock: impl Fn() -> String + Send + 'static) -> Self {
        self.run_clock = Box::new(clock);
        self
    }

    /// Uses the host runner's existing cache and fingerprint layout.
    pub fn with_project_cache(
        mut self,
        ignored_prefixes: Vec<String>,
        verification_runner: Option<String>,
    ) -> Self {
        self.cache_dir.clone_from(&self.options.cache_dir);
        self.direct_fingerprint = true;
        self.verification_runner = verification_runner;
        self.with_ignored_prefixes(ignored_prefixes)
    }

    /// Skips outputs produced by the host when taking Git baselines.
    pub fn with_ignored_prefixes(mut self, ignored_prefixes: Vec<String>) -> Self {
        self.ignored_prefixes = ignored_prefixes;
        self
    }

    pub fn partition(&self) -> Option<&RuntimePartition> {
        self.prepared.as_ref()?.partition.as_ref()
    }

    fn fingerprint(&self) -> Result<String, TiaError> {
        let fingerprint = project_fingerprint(
            &self.root,
            &self.options.fingerprint,
            &self.config.extra_files,
            &self.runtime,
        )?;
        if self.direct_fingerprint {
            return Ok(fingerprint);
        }
        Ok(runner_fingerprint(
            &fingerprint,
            &self.config.files,
            self.config.fingerprint.as_deref().unwrap_or_default(),
            &self.config.runner,
            self.config.test_files.as_deref(),
        ))
    }

    /// Dynamic hosts can resume the last successful preparation across calls.
    pub fn prepared(&self) -> Result<PreparedRun<'_>, TiaError> {
        let prepared = self
            .prepared
            .as_ref()
            .ok_or_else(|| TiaError::Invalid("TIA core has not been prepared".into()))?;
        Ok(PreparedRun {
            core: self,
            prepared,
        })
    }

    pub fn prepare(&mut self) -> Result<PreparedRun<'_>, TiaError> {
        self.prepare_with_artifacts(None)
    }

    /// Optional invocation-scoped providers let the host attach callbacks.
    pub fn prepare_with_artifacts(
        &mut self,
        providers: Option<&[Box<dyn ArtifactProvider + Send>]>,
    ) -> Result<PreparedRun<'_>, TiaError> {
        let verification = verification_target(&self.env)?;
        let ignored: Vec<_> = project_relative(&self.root, &self.options.cache_dir)
            .filter(|prefix| !prefix.is_empty())
            .into_iter()
            .chain(self.ignored_prefixes.iter().cloned())
            .collect();
        let fingerprint = self.fingerprint()?;
        let snapshot = snapshot_project(self.baselines.as_ref(), &self.root, &ignored, fingerprint);
        let partition = self
            .config
            .partition
            .as_ref()
            .map(|partition| RuntimePartition {
                group: Some(partition_group(
                    snapshot.baseline.as_ref(),
                    &snapshot.fingerprint,
                    partition.total,
                    partition.group.as_deref(),
                )),
                ..partition.clone()
            });
        let write_cache_dir = partition.as_ref().map(|partition| {
            partition_cache_dir(&self.cache_dir, partition)
                .to_string_lossy()
                .into_owned()
        });
        let providers: Vec<&dyn ArtifactProvider> = providers
            .unwrap_or(&self.config.artifacts)
            .iter()
            .map(|provider| provider.as_ref() as &dyn ArtifactProvider)
            .collect();
        let restore = (!providers.is_empty()).then_some(ArtifactRestoreOptions {
            log: self.options.log,
            providers: &providers,
            runner: Some(&self.config.runner),
            trust: self.config.artifact_trust.as_ref(),
        });
        let run = begin_run(
            BeginRunInput {
                cache_dir: &self.cache_dir,
                coverage_requested: self.config.coverage_requested,
                ignored_prefixes: &ignored,
                options: &self.options.planning,
                partitioned: partition.is_some(),
                restore,
                root: &self.root,
                snapshot,
                test_files: self.config.test_files.as_deref(),
                write_cache_dir: write_cache_dir.as_deref(),
            },
            self.store.as_ref(),
            self.baselines.as_ref(),
        )?;
        self.prepared = Some(Prepared {
            run,
            verification,
            partition,
        });
        let prepared = self.prepared()?;
        notify_run_start(&self.config.replay_adapters, prepared.plan(), |warning| {
            eprintln!("{warning}")
        });
        Ok(prepared)
    }
}

impl<'a> PreparedRun<'a> {
    pub fn plan(&self) -> &'a RunPlan {
        &self.prepared.run.plan
    }

    pub fn replayed_results(&self) -> Vec<&'a CachedTestResult> {
        replayed_results(self.plan())
    }

    pub fn commit(
        &self,
        observations: &[TiaObservation],
        whole_test_files: &[String],
    ) -> Result<Option<TiaRuntimeGraph>, TiaError> {
        match self.commit_outcome(observations, whole_test_files)? {
            CommitOutcome::Committed(graph) => Ok(Some(*graph)),
            CommitOutcome::Skipped(_) => Ok(None),
        }
    }

    pub fn commit_outcome(
        &self,
        observations: &[TiaObservation],
        whole_test_files: &[String],
    ) -> Result<CommitOutcome, TiaError> {
        let touched = sorted_unique(
            whole_test_files.iter().cloned().chain(
                observations
                    .iter()
                    .map(|observation| observation.file.clone()),
            ),
        );
        let mut update = RunObservations {
            executed_files: touched.clone(),
            fully_executed_files: whole_test_files.to_vec(),
            present_files: touched
                .into_iter()
                .chain(self.core.config.test_files.iter().flatten().cloned())
                .collect(),
            ..RunObservations::default()
        };
        for observation in observations {
            update.results.insert(
                observation.id.clone(),
                CachedTestResult {
                    duration: observation.duration,
                    file: observation.file.clone(),
                    full_name: observation.full_name.clone(),
                    id: observation.id.clone(),
                    state: observation.state,
                },
            );
            update.test_edges.insert(
                observation.id.clone(),
                TestEdgeRecord {
                    file: observation.file.clone(),
                    files: sorted_unique(
                        std::iter::once(observation.file.clone())
                            .chain(observation.files.iter().cloned()),
                    ),
                },
            );
        }
        let executed = observations
            .iter()
            .map(|observation| observation.id.clone())
            .collect::<Vec<_>>();
        self.record(
            update,
            RunStamp::default(),
            &executed,
            observations
                .iter()
                .all(|observation| observation.state != CachedTestState::Failed),
        )
    }

    /// Records the complete runner payload, including optional collection and
    /// per-test coverage, and aggregates the configured partition if ready.
    pub fn record(
        &self,
        update: RunObservations,
        stamp: RunStamp,
        executed_test_ids: &[String],
        success: bool,
    ) -> Result<CommitOutcome, TiaError> {
        let prepared = self.prepared;
        let executed_files = sorted_unique(update.executed_files.iter().cloned());
        let outcome = commit_run_with_clock(
            CommitRunInput {
                fingerprint: self.core.fingerprint()?,
                run: &prepared.run,
                stamp,
                partition: prepared.partition.clone(),
                update,
            },
            self.core.store.as_ref(),
            self.core.baselines.as_ref(),
            &self.core.run_clock,
        )?;
        let CommitOutcome::Committed(mut graph) = outcome else {
            return Ok(outcome);
        };
        if let Some(partition) = &prepared.partition
            && let Some(merged) = aggregate_local_partitions(
                self.core.store.as_ref(),
                &self.core.cache_dir,
                partition,
            )?
        {
            *graph = merged;
        }
        write_verification_snapshot(VerificationSnapshotInput {
            executed_test_ids,
            graph: &graph,
            plan: &prepared.run.plan,
            runner: self
                .core
                .verification_runner
                .as_deref()
                .unwrap_or(&self.core.config.runner),
            success,
            target: prepared.verification.as_ref(),
        })?;
        notify_run_complete(
            &self.core.config.replay_adapters,
            &ReplayComplete {
                plan: &prepared.run.plan.event,
                executed_test_files: &executed_files,
                coverage_report_directory: None,
            },
            |warning| eprintln!("{warning}"),
        );
        Ok(CommitOutcome::Committed(graph))
    }
}
