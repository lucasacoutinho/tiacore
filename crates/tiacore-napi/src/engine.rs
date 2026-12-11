use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
    time::SystemTime,
};

use crate::{
    artifacts::{SourcesInput, TrustInput},
    blocking, decode, encode, encode_js, encode_optional_js, invalid, json_to_js, native_error,
    store::ObservationsInput,
    JsonCallback,
};
use chrono::{DateTime, SecondsFormat, Utc};
use napi::{Env, Result, Unknown};
use napi_derive::napi;
use serde::Deserialize;
use serde_json::{json, Value};
use tiacore_core::canonical::{dedup_sorted_utf16, sort_utf16};
use tiacore_engine::{
    baseline::{
        fingerprint::{self, FingerprintEnvironment, FingerprintOptions},
        LiveBaselines,
    },
    coverage::{
        merge::{self, CoverageMap},
        thresholds::{self, CoverageThresholds},
    },
    edges::{
        self, DatabaseOptions, FrameworkEdgeContext, FrameworkOptions, SubprocessMapping,
        ViewOptions,
    },
    explain::format_run_plan_details,
    glob::GlobMatcher,
    host_path::resolve_path,
    lifecycle::{skipped_commit_message, CommitOutcome, RunStamp},
    plan::{
        protocol::{self, ExecutionPolicy, ImpactPlanInput, UnknownChange},
        runtime::{self, RuntimePlanInput, RuntimePlanOptions},
    },
    scheduling::{normalized_concurrency, SuiteScheduler},
    TiaCore, TiaCoreOptions, TiaObservation,
};
use tiacore_wire::{
    ports::BaselineBackend,
    protocol::{parse_impact_graph, TiaImpactPlan, TiaSuiteDescriptor},
    runtime_graph::{
        Baseline, CachedTestState, CoverageRecord, CoverageTemplate, RuntimePartition,
        TiaRuntimeGraph,
    },
    verification::{
        ProtocolSnapshotKind, RunPlanBaseline, RunPlanBaselineOrigin,
        TiaProtocolVerificationSnapshot, TiaReplayRunEvent, TiaSuiteOutcome, TiaVerificationPhase,
        TiaVerificationSnapshot, TIA_VERIFICATION_SNAPSHOT_VERSION,
    },
};

#[napi]
pub fn glob_match(pattern: String, path: String) -> Result<bool> {
    Ok(GlobMatcher::new(&[pattern]).is_match(&path))
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct FingerprintOptionsInput {
    exclude: Vec<String>,
    framework_fingerprint: String,
    ignore_changes: Vec<String>,
    include: Vec<String>,
    on_unknown_change: UnknownChange,
}

impl From<FingerprintOptionsInput> for FingerprintOptions {
    fn from(input: FingerprintOptionsInput) -> Self {
        Self {
            exclude: input.exclude,
            framework_fingerprint: input.framework_fingerprint,
            ignore_changes: input.ignore_changes,
            include: input.include,
            on_unknown_change: input.on_unknown_change,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EnvironmentInput {
    arch: Option<String>,
    platform: Option<String>,
    node_version: String,
    bun_version: Option<String>,
    plugin_version: Option<String>,
}

impl From<EnvironmentInput> for FingerprintEnvironment {
    fn from(input: EnvironmentInput) -> Self {
        let mut env = Self::host(input.node_version, input.bun_version);
        if let Some(arch) = input.arch {
            env.arch = arch;
        }
        if let Some(platform) = input.platform {
            env.platform = platform;
        }
        if let Some(plugin_version) = input.plugin_version {
            env.plugin_version = plugin_version;
        }
        env
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ProjectInput {
    root: String,
    #[serde(default)]
    options: FingerprintOptionsInput,
    #[serde(default)]
    extra_files: Vec<String>,
    #[serde(alias = "runtime")]
    environment: Option<EnvironmentInput>,
}

#[napi]
pub fn fingerprint_project(input: Value) -> Result<String> {
    let input: ProjectInput = decode(input, "project fingerprint input")?;
    let env = input
        .environment
        .map_or_else(FingerprintEnvironment::detect_node, Into::into);
    fingerprint::project_fingerprint(input.root, &input.options.into(), &input.extra_files, &env)
        .map_err(native_error)
}

#[napi]
pub fn capture_baseline(
    env: &Env,
    root: String,
    ignored_prefixes: Vec<String>,
) -> Result<Option<Unknown<'_>>> {
    encode_optional_js(env, LiveBaselines.capture(&root, &ignored_prefixes))
}

#[napi]
pub fn changed_since(
    root: String,
    baseline: Value,
    ignored_prefixes: Vec<String>,
) -> Result<Option<Vec<String>>> {
    let baseline: Baseline = decode(baseline, "baseline")?;
    Ok(LiveBaselines.changed_since(&root, &baseline, &ignored_prefixes))
}

#[napi]
pub fn current_git_sha(root: String) -> Option<String> {
    LiveBaselines.current_sha(&root)
}

#[napi]
pub fn is_git_ancestor(root: String, ancestor: String, head: String) -> bool {
    LiveBaselines.is_ancestor(&root, &ancestor, &head)
}

#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct RuntimeOptions {
    fresh: bool,
    ignore_changes: Vec<String>,
    on_unknown_change: UnknownChange,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanRuntimeInput {
    baseline: Option<RunPlanBaseline>,
    #[serde(default)]
    coverage_requested: bool,
    environment_matches: Option<bool>,
    fingerprint: String,
    graph: Option<TiaRuntimeGraph>,
    #[serde(default)]
    options: RuntimeOptions,
    test_files: Option<Vec<String>>,
    #[serde(alias = "changedFiles")]
    changes: Option<Vec<String>>,
    existing_files: Option<HashSet<String>>,
    root: Option<String>,
}

#[napi]
pub fn plan_runtime(env: &Env, input: Value) -> Result<Unknown<'_>> {
    let input: PlanRuntimeInput = decode(input, "runtime plan input")?;
    let baseline = input.baseline.unwrap_or_else(|| RunPlanBaseline {
        artifact_id: None,
        origin: if input.graph.is_some() {
            RunPlanBaselineOrigin::Local
        } else {
            RunPlanBaselineOrigin::None
        },
        provider: None,
        reason: if input.graph.is_some() {
            "compatible local graph exists"
        } else {
            "no compatible graph found"
        }
        .into(),
        sha: input.graph.as_ref().map(|graph| graph.baseline.sha.clone()),
        source: input.graph.as_ref().and_then(|graph| graph.baseline.source),
    });
    let plan = runtime::plan_runtime(
        &RuntimePlanInput {
            baseline: &baseline,
            coverage_requested: input.coverage_requested,
            environment_matches: input.environment_matches.unwrap_or(true),
            fingerprint: &input.fingerprint,
            graph: input.graph.as_ref(),
            options: &RuntimePlanOptions {
                fresh: input.options.fresh,
                ignore_changes: input.options.ignore_changes,
                on_unknown_change: input.options.on_unknown_change,
            },
            test_files: input.test_files.as_deref(),
        },
        input.changes.as_deref(),
        |file| {
            if let Some(files) = &input.existing_files {
                files.contains(file)
            } else {
                Path::new(&resolve_path(input.root.as_deref().unwrap_or("."), file)).is_file()
            }
        },
    );
    encode_js(env, plan)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum ProtocolChanges {
    ChangeSet { files: Vec<String> },
    Files(Vec<String>),
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PlanProtocolInput {
    catalog: Vec<TiaSuiteDescriptor>,
    changes: ProtocolChanges,
    current_environment_fingerprint: String,
    current_fingerprint: String,
    graph: Option<Value>,
    #[serde(default)]
    policy: ExecutionPolicy,
}

#[napi]
pub fn plan_protocol(env: &Env, input: Value) -> Result<Unknown<'_>> {
    let input: PlanProtocolInput = decode(input, "protocol plan input")?;
    let (ProtocolChanges::ChangeSet { files } | ProtocolChanges::Files(files)) = input.changes;
    encode_js(
        env,
        protocol::create_impact_plan(ImpactPlanInput {
            catalog: &input.catalog,
            changes: &files,
            current_environment_fingerprint: &input.current_environment_fingerprint,
            current_fingerprint: &input.current_fingerprint,
            graph: input.graph.as_ref(),
            policy: &input.policy,
        })
        .map_err(native_error)?,
    )
}

#[napi]
pub fn explain_plan(plan: Value, maximum_decisions: Option<u32>) -> Result<String> {
    let plan: TiaReplayRunEvent = decode(plan, "run plan")?;
    Ok(format_run_plan_details(&plan, maximum_decisions.unwrap_or(20) as usize).join("\n"))
}

#[napi]
pub fn normalize_protocol_path(value: String) -> Result<String> {
    protocol::normalize_protocol_path(&value).map_err(native_error)
}

#[napi]
pub fn normalize_protocol_paths(values: Vec<String>) -> Result<Vec<String>> {
    protocol::normalize_protocol_paths(&values).map_err(native_error)
}

#[napi]
pub fn merge_impact_graphs(env: &Env, graphs: Vec<Value>) -> Result<Unknown<'_>> {
    encode_js(
        env,
        protocol::merge_impact_graphs(&graphs).map_err(native_error)?,
    )
}

#[napi(js_name = "normalizedConcurrency")]
pub fn native_concurrency(value: Option<f64>) -> Result<f64> {
    normalized_concurrency(value)
        .map(|count| count as f64)
        .map_err(native_error)
}

#[napi]
pub struct NativeGlobMatcher(GlobMatcher);

#[napi]
impl NativeGlobMatcher {
    #[napi(constructor)]
    pub fn new(patterns: Vec<String>) -> Self {
        Self(GlobMatcher::new(&patterns))
    }

    #[napi]
    pub fn matches(&self, path: String) -> bool {
        self.0.is_match(&path)
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ScheduleInput {
    suites: Vec<TiaSuiteDescriptor>,
    max_concurrency: Option<f64>,
}

#[napi]
pub fn schedule_suites(input: Value) -> Result<Value> {
    let input: ScheduleInput = decode(input, "suite schedule input")?;
    let max = normalized_concurrency(input.max_concurrency).map_err(native_error)?;
    let mut scheduler = SuiteScheduler::new(&input.suites, max).map_err(native_error)?;
    let mut batches = Vec::new();
    while !scheduler.is_finished() {
        let batch = scheduler.start_ready();
        batches.push(batch.iter().map(|(_, suite)| &suite.id).collect::<Vec<_>>());
        for (index, _) in batch {
            scheduler.finish(index).map_err(native_error)?;
        }
    }
    encode(batches)
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Toggle<T> {
    Enabled(bool),
    Options(T),
}

impl<T: Default> Toggle<T> {
    fn into_options(self) -> Option<T> {
        match self {
            Self::Enabled(enabled) => enabled.then(T::default),
            Self::Options(options) => Some(options),
        }
    }
}

#[derive(Default, Deserialize)]
struct DatabaseInput {
    migrations: Option<Vec<String>>,
    schemas: Option<Vec<String>>,
}

#[derive(Default, Deserialize)]
struct ViewInput {
    extensions: Option<Vec<String>>,
    roots: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SubprocessInput {
    Options { mappings: Vec<SubprocessMapping> },
    Mappings(Vec<SubprocessMapping>),
}

#[derive(Default, Deserialize)]
struct FrameworkInput {
    database: Option<Toggle<DatabaseInput>>,
    views: Option<Toggle<ViewInput>>,
    subprocess: Option<SubprocessInput>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct EdgesInput {
    files: Vec<String>,
    root: String,
    test_file: String,
    #[serde(default, alias = "framework")]
    options: FrameworkInput,
}

fn framework_adapters(options: FrameworkInput) -> Vec<Box<dyn edges::FrameworkEdgeAdapter>> {
    edges::framework_adapters(FrameworkOptions {
        database: options
            .database
            .and_then(Toggle::into_options)
            .map(|options| DatabaseOptions {
                migrations: options.migrations,
                schemas: options.schemas,
            }),
        views: options
            .views
            .and_then(Toggle::into_options)
            .map(|options| ViewOptions {
                extensions: options.extensions,
                roots: options.roots,
            }),
        subprocess: options.subprocess.map(|options| match options {
            SubprocessInput::Options { mappings } | SubprocessInput::Mappings(mappings) => mappings,
        }),
        ..FrameworkOptions::default()
    })
}

#[napi]
pub fn builtin_framework_fingerprint(options: Value) -> Result<String> {
    Ok(edges::framework_fingerprint(&framework_adapters(decode(
        options,
        "framework options",
    )?)))
}

#[napi]
pub fn discover_framework_edges(input: Value) -> Result<Value> {
    let input: EdgesInput = decode(input, "framework edges input")?;
    let adapters = framework_adapters(input.options);
    let result = edges::resolve_framework_edges(
        &adapters,
        &FrameworkEdgeContext {
            files: &input.files,
            root: &input.root,
            test_file: &input.test_file,
        },
    );
    Ok(json!({ "complete": result.complete, "files": result.files }))
}

#[derive(Deserialize)]
#[serde(untagged)]
enum CoverageInput {
    Graph {
        root: String,
        graph: Box<TiaRuntimeGraph>,
    },
    Records {
        root: String,
        #[serde(rename = "coverageMaps", alias = "templates")]
        coverage_maps: BTreeMap<String, CoverageTemplate>,
        records: Vec<CoverageRecord>,
    },
}

#[napi]
pub fn merge_coverage(env: &Env, input: Value) -> Result<Unknown<'_>> {
    let coverage = match decode(input, "coverage merge input")? {
        CoverageInput::Graph { root, graph } => merge::merged_graph_coverage(&graph, &root),
        CoverageInput::Records {
            root,
            coverage_maps,
            records,
        } => merge::merge_coverage_records(&root, &coverage_maps, &records),
    };
    encode_js(env, coverage)
}

#[derive(Deserialize)]
struct ThresholdInput {
    coverage: CoverageMap,
    root: String,
    thresholds: Option<CoverageThresholds>,
}

#[napi]
pub fn evaluate_coverage_thresholds(input: Value) -> Result<Value> {
    let input: ThresholdInput = decode(input, "coverage thresholds input")?;
    encode(thresholds::coverage_threshold_failures(
        &input.coverage,
        &input.root,
        input.thresholds.as_ref(),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotInput {
    #[serde(alias = "executed")]
    executed_test_ids: Vec<String>,
    generated_at: Option<String>,
    graph: Value,
    kind: Option<String>,
    phase: TiaVerificationPhase,
    plan: Value,
    runner: String,
    success: bool,
    #[serde(default, alias = "outcomes")]
    suite_outcomes: BTreeMap<String, TiaSuiteOutcome>,
}

#[napi]
pub fn build_verification_snapshot(env: &Env, input: Value) -> Result<Unknown<'_>> {
    let input: SnapshotInput = decode(input, "verification snapshot input")?;
    let mut executed_test_ids = input.executed_test_ids;
    sort_utf16(&mut executed_test_ids);
    dedup_sorted_utf16(&mut executed_test_ids);
    let generated_at = input.generated_at.unwrap_or_else(|| {
        DateTime::<Utc>::from(SystemTime::now()).to_rfc3339_opts(SecondsFormat::Millis, true)
    });
    match input.kind.as_deref() {
        Some("protocol") => encode_js(
            env,
            TiaProtocolVerificationSnapshot {
                executed_test_ids,
                generated_at,
                graph: parse_impact_graph(&input.graph).map_err(native_error)?,
                kind: ProtocolSnapshotKind::Protocol,
                phase: input.phase,
                plan: decode::<TiaImpactPlan>(input.plan, "impact plan")?,
                runner: input.runner,
                schema: TIA_VERIFICATION_SNAPSHOT_VERSION,
                success: input.success,
                suite_outcomes: input.suite_outcomes,
            },
        ),
        None | Some("runtime") => {
            let graph: TiaRuntimeGraph = decode(input.graph, "runtime graph")?;
            executed_test_ids.retain(|id| {
                graph
                    .results
                    .get(id)
                    .is_none_or(|result| result.state != CachedTestState::Skipped)
            });
            encode_js(
                env,
                TiaVerificationSnapshot {
                    executed_test_ids,
                    generated_at,
                    graph,
                    kind: None,
                    phase: input.phase,
                    plan: decode(input.plan, "run plan")?,
                    runner: input.runner,
                    schema: TIA_VERIFICATION_SNAPSHOT_VERSION,
                    success: input.success,
                },
            )
        }
        Some(_) => Err(invalid(
            "verification snapshot kind must be runtime or protocol",
        )),
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NativeCoreOptions {
    artifacts: Option<SourcesInput>,
    artifact_trust: Option<TrustInput>,
    cache_dir: Option<String>,
    #[serde(default)]
    coverage_requested: bool,
    #[serde(default)]
    exclude: Vec<String>,
    #[serde(default)]
    extra_files: Vec<String>,
    files: Vec<String>,
    fingerprint: Option<String>,
    #[serde(default)]
    project_cache: bool,
    #[serde(default)]
    ignored_prefixes: Vec<String>,
    verification_runner: Option<String>,
    #[serde(default)]
    framework_fingerprint: String,
    fresh: Option<bool>,
    #[serde(default)]
    ignore_changes: Vec<String>,
    include: Option<Vec<String>>,
    log: Option<bool>,
    #[serde(default)]
    on_unknown_change: UnknownChange,
    partition: Option<RuntimePartition>,
    root: Option<String>,
    runner: String,
    runtime: Option<EnvironmentInput>,
    test_files: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecordInput {
    #[serde(flatten)]
    observations: ObservationsInput,
    #[serde(default)]
    executed_test_ids: Vec<String>,
    complete: Option<bool>,
    coverage_complete: Option<bool>,
    success: bool,
}

#[napi]
pub struct NativeTiaCore(Arc<Mutex<TiaCore>>);

impl NativeTiaCore {
    fn core(&self) -> Result<MutexGuard<'_, TiaCore>> {
        self.0
            .try_lock()
            .map_err(|_| invalid("TIA core is currently preparing a run"))
    }
}

fn commit_result(outcome: CommitOutcome) -> Value {
    match outcome {
        CommitOutcome::Committed(graph) => json!({ "status": "committed", "graph": graph }),
        CommitOutcome::Skipped(reason) => json!({
            "status": "skipped", "reason": skipped_commit_message(&reason),
        }),
    }
}

#[napi]
impl NativeTiaCore {
    #[napi(constructor)]
    pub fn new(options: Value) -> Result<Self> {
        let options: NativeCoreOptions = decode(options, "TiaCore options")?;
        let core = TiaCore::new(TiaCoreOptions {
            artifacts: options
                .artifacts
                .map(SourcesInput::into_providers)
                .unwrap_or_default(),
            artifact_trust: options.artifact_trust.map(Into::into),
            cache_dir: options.cache_dir,
            coverage_requested: options.coverage_requested,
            exclude: options.exclude,
            extra_files: options.extra_files,
            files: options.files,
            fingerprint: options.fingerprint,
            framework_fingerprint: options.framework_fingerprint,
            fresh: options.fresh,
            ignore_changes: options.ignore_changes,
            include: options.include,
            log: options.log,
            on_unknown_change: options.on_unknown_change,
            partition: options.partition,
            replay_adapters: Vec::new(),
            root: options.root,
            runner: options.runner,
            runtime: options.runtime.map(Into::into),
            test_files: options.test_files,
        })
        .map_err(native_error)?;
        let core = if options.project_cache {
            core.with_project_cache(options.ignored_prefixes, options.verification_runner)
        } else {
            core.with_ignored_prefixes(options.ignored_prefixes)
        };
        Ok(Self(Arc::new(Mutex::new(core))))
    }

    #[napi(getter)]
    pub fn cache_dir(&self) -> Result<String> {
        Ok(self.core()?.cache_dir.clone())
    }

    #[napi(getter)]
    pub fn root(&self) -> Result<String> {
        Ok(self.core()?.root.clone())
    }

    #[napi(getter)]
    pub fn plan<'env>(&self, env: &'env Env) -> Result<Unknown<'env>> {
        encode_js(env, self.core()?.plan().map_err(native_error)?)
    }

    #[napi]
    pub fn prepare<'env>(&mut self, env: &'env Env) -> Result<Unknown<'env>> {
        encode_js(env, self.core()?.prepare().map_err(native_error)?)
    }

    #[napi]
    pub async fn prepare_async(
        &self,
        sources: Option<Value>,
        callback: Option<JsonCallback>,
    ) -> Result<()> {
        let core = Arc::clone(&self.0);
        blocking(move || {
            let providers = sources
                .map(|sources| decode::<SourcesInput>(sources, "artifact sources"))
                .transpose()?
                .map(|sources| sources.with_callback(callback))
                .transpose()?;
            core.lock()
                .map_err(|_| invalid("TIA core prepare failed"))?
                .prepare_with_artifacts(providers.as_deref())
                .map_err(native_error)?;
            Ok(())
        })
        .await
    }

    #[napi(getter)]
    pub fn partition(&self) -> Result<Value> {
        encode(self.core()?.partition())
    }

    #[napi]
    pub fn record<'env>(&self, env: &'env Env, input: Value) -> Result<Unknown<'env>> {
        let input: RecordInput = decode(input, "run observations")?;
        let defaults = RunStamp::default();
        let stamp = RunStamp {
            complete: input.complete.unwrap_or(defaults.complete),
            coverage_complete: input
                .coverage_complete
                .unwrap_or(defaults.coverage_complete),
        };
        let result = self
            .core()?
            .record(
                input.observations.into(),
                stamp,
                &input.executed_test_ids,
                input.success,
            )
            .map_err(native_error)?;
        json_to_js(env, commit_result(result))
    }

    #[napi]
    pub fn commit_outcome<'env>(
        &self,
        env: &'env Env,
        observations: Value,
        whole_test_files: Vec<String>,
    ) -> Result<Unknown<'env>> {
        let observations: Vec<TiaObservation> = decode(observations, "test observations")?;
        let outcome = self
            .core()?
            .commit_outcome(&observations, &whole_test_files)
            .map_err(native_error)?;
        json_to_js(env, commit_result(outcome))
    }

    #[napi]
    pub fn commit<'env>(
        &self,
        env: &'env Env,
        observations: Value,
        whole_test_files: Vec<String>,
    ) -> Result<Unknown<'env>> {
        let observations: Vec<TiaObservation> = decode(observations, "test observations")?;
        encode_js(
            env,
            self.core()?
                .commit(&observations, &whole_test_files)
                .map_err(native_error)?,
        )
    }

    #[napi]
    pub fn explain(&self, maximum_decisions: Option<u32>) -> Result<String> {
        let core = self.core()?;
        let plan = core.plan().map_err(native_error)?;
        Ok(
            format_run_plan_details(&plan.event, maximum_decisions.unwrap_or(20) as usize)
                .join("\n"),
        )
    }

    #[napi]
    pub fn replayed_results(&self) -> Result<Value> {
        encode(self.core()?.replayed_results().map_err(native_error)?)
    }
}

#[napi]
pub fn repository_top(root: String) -> Option<String> {
    tiacore_engine::baseline::git::repository_top(root)
}

#[napi]
pub fn replayed_results(input: Value) -> Result<Value> {
    let plan = decode(input, "runtime plan")?;
    encode(tiacore_engine::replay::replayed_results(&plan))
}

#[napi]
pub fn missing_selection_message(missing: Vec<String>) -> String {
    skipped_commit_message(
        &tiacore_engine::lifecycle::CommitSkipped::SelectionUnobserved { missing },
    )
}
