use std::{
    collections::{BTreeMap, HashSet},
    path::Path,
    sync::{Arc, Mutex, MutexGuard},
    time::SystemTime,
};

use crate::{
    artifacts::{SourcesInput, TrustInput},
    blocking, call_json, decode, encode, encode_js, encode_json, encode_optional_js, invalid,
    json_to_js_sorted, native_error,
    store::ObservationsInput,
    JsonCallback,
};
use chrono::{DateTime, SecondsFormat, Utc};
use napi::{Env, Result, Unknown};
use napi_derive::napi;
use serde::{Deserialize, Serialize};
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
    glob::{GlobMatcher, GlobOptions},
    host_path::resolve_path,
    lifecycle::{skipped_commit_message, CommitOutcome, RunStamp},
    plan::{
        protocol::{self, ExecutionPolicy, ImpactPlanInput, UnknownChange},
        runtime::{self, RuntimePlanInput, RuntimePlanOptions},
    },
    scheduling::{execute_suites as run_suites, normalized_concurrency, SuiteScheduler},
    PreparedRun, TiaCore, TiaCoreOptions, TiaObservation,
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
        TiaProtocolVerificationSnapshot, TiaReplayRunEvent, TiaSuiteOutcome,
        TiaVerificationBaselineEvidence, TiaVerificationPhase, TiaVerificationSnapshot,
        TIA_VERIFICATION_SNAPSHOT_VERSION,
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
pub fn hash_file(path: String) -> String {
    fingerprint::hash_file(path)
}

#[napi]
pub fn fingerprint_runtime(bun_version: Option<String>) -> String {
    fingerprint::fingerprint_runtime(bun_version.as_deref())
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
pub fn plan_protocol(env: &Env, input: String) -> Result<Unknown<'_>> {
    encode_js(env, plan_protocol_input(&input)?)
}

fn plan_protocol_input(input: &str) -> Result<TiaImpactPlan> {
    let input: PlanProtocolInput = serde_json::from_str(input)
        .map_err(|error| invalid(format!("protocol plan input: {error}")))?;
    let (ProtocolChanges::ChangeSet { files } | ProtocolChanges::Files(files)) = input.changes;
    protocol::create_impact_plan(ImpactPlanInput {
        catalog: &input.catalog,
        changes: &files,
        current_environment_fingerprint: &input.current_environment_fingerprint,
        current_fingerprint: &input.current_fingerprint,
        graph: input.graph.as_ref(),
        policy: &input.policy,
    })
    .map_err(native_error)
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
    pub fn new(patterns: Vec<String>, contains: Option<bool>) -> Self {
        Self(GlobMatcher::with_options(
            &patterns,
            GlobOptions {
                dot: true,
                contains: contains.unwrap_or(false),
            },
        ))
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

#[napi]
pub async fn execute_suites(input: Value, run: JsonCallback) -> Result<Value> {
    blocking(move || {
        let input: ScheduleInput = decode(input, "suite execution input")?;
        let concurrency = input
            .max_concurrency
            .filter(|count| count.is_finite() && count.fract() == 0.0 && *count > 0.0)
            .ok_or_else(|| invalid("TIA adapter maxConcurrency must be a positive integer"))?;
        let executions = run_suites(&input.suites, concurrency as usize, |suite| {
            let value = call_json(&run, json!(suite.id))?;
            serde_json::from_value(value)
                .map_err(|error| tiacore_wire::TiaError::Invalid(error.to_string()))
        })
        .map_err(native_error)?;
        Ok(Value::Array(executions.into_iter().map(|execution| {
            json!({ "suiteId": execution.suite_id, "status": execution.status })
        }).collect()))
    })
    .await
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

#[napi]
pub struct NativeFrameworkEdges {
    adapters: Vec<Box<dyn edges::FrameworkEdgeAdapter>>,
}

#[napi]
impl NativeFrameworkEdges {
    #[napi(constructor)]
    pub fn new(options: Value) -> Result<Self> {
        Ok(Self {
            adapters: framework_adapters(decode(options, "framework options")?),
        })
    }

    #[napi]
    pub fn resolve(&self, input: Value) -> Result<Value> {
        let input: EdgesInput = decode(input, "framework edge context")?;
        let context = FrameworkEdgeContext {
            files: &input.files,
            root: &input.root,
            test_file: &input.test_file,
        };
        let result = edges::resolve_framework_edges(&self.adapters, &context);
        Ok(json!({ "complete": result.complete, "files": result.files }))
    }

    #[napi]
    pub fn resolve_adapter(&self, name: String, input: Value) -> Result<Vec<String>> {
        let input: EdgesInput = decode(input, "framework edge context")?;
        let adapter = self
            .adapters
            .iter()
            .find(|adapter| adapter.name() == name)
            .ok_or_else(|| invalid("framework adapter is not configured"))?;
        adapter
            .resolve(&FrameworkEdgeContext {
                files: &input.files,
                root: &input.root,
                test_file: &input.test_file,
            })
            .map_err(|error| napi::Error::from_reason(error.to_string()))
    }
}

#[napi]
pub fn tables_from_sql(source: String) -> Vec<String> {
    edges::database::tables_from_sql(&source)
}

#[napi]
pub fn matching_framework_files(root: String, patterns: Vec<String>) -> Result<Vec<String>> {
    edges::files::matching_files(root, &patterns)
        .map_err(|error| napi::Error::from_reason(error.to_string()))
}

#[derive(Deserialize)]
struct CoverageGraphInput {
    root: String,
    graph: Box<TiaRuntimeGraph>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct CoverageRecordsInput {
    root: String,
    #[serde(alias = "templates")]
    coverage_maps: BTreeMap<String, CoverageTemplate>,
    records: Vec<CoverageRecord>,
}

fn merged_coverage(input: Value) -> Result<CoverageMap> {
    if input.get("graph").is_some() {
        let input: CoverageGraphInput = decode(input, "coverage merge input")?;
        Ok(merge::merged_graph_coverage(&input.graph, &input.root))
    } else {
        let input: CoverageRecordsInput = decode(input, "coverage merge input")?;
        Ok(merge::merge_coverage_records(
            &input.root,
            &input.coverage_maps,
            &input.records,
        ))
    }
}

#[napi]
pub fn compact_file_coverage(file: Value) -> Result<Value> {
    let file: CoverageTemplate = decode(file, "file coverage")?;
    let (template, hits) = tiacore_engine::coverage::templates::compact_file_coverage(&file);
    Ok(json!({ "hits": hits, "template": template }))
}

// A run's counters can exceed napi-rs's node limit for serde_json::Value.
// Deserialize the complete document in Rust, including on coverage replay.
fn decode_json<T: serde::de::DeserializeOwned>(json: &str, label: &str) -> Result<T> {
    serde_json::from_str(json).map_err(|error| invalid(format!("{label}: {error}")))
}

#[napi]
pub fn merge_coverage(env: &Env, input: String) -> Result<Unknown<'_>> {
    let coverage = merged_coverage(decode_json(&input, "coverage merge input")?)?;
    // Preserve Istanbul's key order in nested instrumentation metadata.
    json_to_js_sorted(env, encode(coverage)?, 2)
}

#[derive(Deserialize)]
struct ThresholdInput {
    coverage: CoverageMap,
    root: String,
    thresholds: Option<CoverageThresholds>,
}

#[napi]
pub fn evaluate_coverage_thresholds(input: String) -> Result<Value> {
    let input: ThresholdInput = decode_json(&input, "coverage thresholds input")?;
    encode(thresholds::coverage_threshold_failures(
        &input.coverage,
        &input.root,
        input.thresholds.as_ref(),
    ))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SnapshotInput {
    #[serde(default)]
    baseline: Option<TiaVerificationBaselineEvidence>,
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
                    baseline: input.baseline,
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
    env: Option<BTreeMap<String, String>>,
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

    fn with_run<T>(&self, action: impl FnOnce(PreparedRun<'_>) -> Result<T>) -> Result<T> {
        let core = self.core()?;
        action(core.prepared().map_err(native_error)?)
    }
}

fn commit_result(outcome: CommitOutcome) -> Result<String> {
    #[derive(Serialize)]
    #[serde(tag = "status", rename_all = "lowercase")]
    enum ResultJson {
        Committed { graph: Box<TiaRuntimeGraph> },
        Skipped { reason: String },
    }
    encode_json(match outcome {
        CommitOutcome::Committed(graph) => ResultJson::Committed { graph },
        CommitOutcome::Skipped(reason) => ResultJson::Skipped {
            reason: skipped_commit_message(&reason),
        },
    })
}

#[napi]
impl NativeTiaCore {
    #[napi(constructor)]
    pub fn new(options: Value) -> Result<Self> {
        let options: NativeCoreOptions = decode(options, "TiaCore options")?;
        let core = TiaCore::with_environment(
            TiaCoreOptions {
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
            },
            options.env.unwrap_or_else(|| std::env::vars().collect()),
        )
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
        self.with_run(|run| encode_js(env, run.plan()))
    }

    #[napi(getter)]
    pub fn plan_json(&self) -> Result<String> {
        self.with_run(|run| encode_json(run.plan()))
    }

    #[napi(getter)]
    pub fn plan_header_json(&self) -> Result<String> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct PlanHeader<'a> {
            #[serde(flatten)]
            event: &'a TiaReplayRunEvent,
            has_graph: bool,
            graph_coverage_complete: bool,
        }

        self.with_run(|run| {
            let plan = run.plan();
            encode_json(PlanHeader {
                event: &plan.event,
                has_graph: plan.graph.is_some(),
                graph_coverage_complete: plan
                    .graph
                    .as_ref()
                    .is_some_and(|graph| graph.coverage_complete),
            })
        })
    }

    #[napi(getter)]
    pub fn plan_graph_json(&self) -> Result<Option<String>> {
        self.with_run(|run| run.plan().graph.as_ref().map(encode_json).transpose())
    }

    #[napi]
    pub fn prepare<'env>(&mut self, env: &'env Env) -> Result<Unknown<'env>> {
        encode_js(env, self.core()?.prepare().map_err(native_error)?.plan())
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
    pub fn record(&self, input: String) -> Result<String> {
        let input: RecordInput = decode_json(&input, "run observations")?;
        let defaults = RunStamp::default();
        let stamp = RunStamp {
            complete: input.complete.unwrap_or(defaults.complete),
            coverage_complete: input
                .coverage_complete
                .unwrap_or(defaults.coverage_complete),
        };
        let result = self.with_run(|run| {
            run.record(
                input.observations.into(),
                stamp,
                &input.executed_test_ids,
                input.success,
            )
            .map_err(native_error)
        })?;
        commit_result(result)
    }

    #[napi]
    pub fn commit_outcome(
        &self,
        observations: String,
        whole_test_files: Vec<String>,
    ) -> Result<String> {
        let observations: Vec<TiaObservation> = decode_json(&observations, "test observations")?;
        let outcome = self.with_run(|run| {
            run.commit_outcome(&observations, &whole_test_files)
                .map_err(native_error)
        })?;
        commit_result(outcome)
    }

    #[napi]
    pub fn commit(&self, observations: String, whole_test_files: Vec<String>) -> Result<String> {
        let observations: Vec<TiaObservation> = decode_json(&observations, "test observations")?;
        let graph = self.with_run(|run| {
            run.commit(&observations, &whole_test_files)
                .map_err(native_error)
        })?;
        encode_json(graph)
    }

    #[napi]
    pub fn explain(&self, maximum_decisions: Option<u32>) -> Result<String> {
        self.with_run(|run| {
            Ok(
                format_run_plan_details(
                    &run.plan().event,
                    maximum_decisions.unwrap_or(20) as usize,
                )
                .join("\n"),
            )
        })
    }

    #[napi]
    pub fn replayed_results(&self) -> Result<Value> {
        self.with_run(|run| encode(run.replayed_results()))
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

#[cfg(test)]
mod protocol_binding_tests {
    use super::{json, plan_protocol_input};

    #[test]
    fn json_plan_keeps_wire_validation_and_special_suite_ids() {
        let suite = json!({
            "adapter": "node", "file": "test/á.ts", "id": "__proto__", "project": "node"
        });
        let mut input = json!({
            "catalog": [suite],
            "changes": {"files": ["src/á.ts"]},
            "currentEnvironmentFingerprint": "environment",
            "currentFingerprint": "project",
            "graph": {
                "complete": true,
                "environmentFingerprint": "environment",
                "fingerprint": "project",
                "observations": [{
                    "confidence": "observed", "kind": "executed",
                    "source": "./src/á.ts", "suiteId": "__proto__"
                }],
                "protocolVersion": 1,
                "suites": [suite]
            }
        });
        let plan = plan_protocol_input(&input.to_string()).unwrap();
        assert_eq!(plan.selected, ["__proto__"]);
        assert_eq!(
            plan.reasons["__proto__"],
            ["observed dependency changed: src/á.ts"]
        );

        input["graph"]["observations"][0]["suiteId"] = json!("missing");
        let plan = plan_protocol_input(&input.to_string()).unwrap();
        assert_eq!(
            plan.reason,
            "invalid impact graph: TIA impact graph observation references unknown suite missing"
        );
    }
}

#[cfg(test)]
mod coverage_binding_tests {
    use super::merged_coverage;
    use serde_json::json;

    #[test]
    fn merges_graph_and_records_with_opaque_instrumentation_maps() {
        let template = json!({
            "b": {}, "branchMap": {}, "f": {}, "fnMap": {},
            "s": {"0": 0},
            "statementMap": {"0": {"start": {"line": 1, "column": 0}, "end": {"line": 1, "column": 1}}}
        });
        let record = json!({"src/a.ts": {"b": {}, "f": {}, "s": {"0": 3}, "map": "m"}});
        let records =
            json!({"root": "/project", "coverageMaps": {"m": template}, "records": [record]});
        let result = merged_coverage(records.clone()).unwrap();
        assert_eq!(result["/project/src/a.ts"].data.s["0"], 3);
        let mut graph = crate::store::empty_runtime_graph().unwrap();
        graph["coverageMaps"] = records["coverageMaps"].clone();
        graph["testCoverage"] = json!({"case": record});
        let graph_result = merged_coverage(json!({"root": "/project", "graph": graph})).unwrap();
        assert_eq!(graph_result["/project/src/a.ts"].data.s["0"], 3);
    }
}
