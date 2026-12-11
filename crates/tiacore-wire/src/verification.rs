use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{
    artifacts::TiaArtifactId,
    decode,
    protocol::{TiaImpactGraph, TiaImpactPlan},
    runtime_graph::{BaselineSource, TestEdgeRecord, TiaRuntimeGraph},
};

pub const TIA_VERIFICATION_SNAPSHOT_VERSION: u8 = 1;
pub const TIA_VERIFICATION_RECEIPT_VERSION: u8 = 2;

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TiaVerificationPhase {
    Full,
    Selective,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RuntimeSnapshotKind {
    Runtime,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum ProtocolSnapshotKind {
    Protocol,
}

#[derive(Clone, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaVerificationBaselineEvidence {
    pub edges: BTreeMap<String, Vec<String>>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub failed_test_ids: Vec<String>,
    pub test_edges: BTreeMap<String, TestEdgeRecord>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaVerificationSnapshot {
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub baseline: Option<TiaVerificationBaselineEvidence>,
    pub executed_test_ids: Vec<String>,
    pub generated_at: String,
    #[serde(deserialize_with = "decode::object")]
    pub graph: TiaRuntimeGraph,
    /// Older runtime snapshots omit the discriminator.
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub kind: Option<RuntimeSnapshotKind>,
    pub phase: TiaVerificationPhase,
    pub plan: TiaReplayRunEvent,
    pub runner: String,
    #[serde(deserialize_with = "decode::version::<TIA_VERIFICATION_SNAPSHOT_VERSION, _>")]
    pub schema: u8,
    pub success: bool,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TiaSuiteOutcome {
    Failed,
    Passed,
    Unknown,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaProtocolVerificationSnapshot {
    pub executed_test_ids: Vec<String>,
    pub generated_at: String,
    #[serde(deserialize_with = "decode::object")]
    pub graph: TiaImpactGraph,
    pub kind: ProtocolSnapshotKind,
    pub phase: TiaVerificationPhase,
    pub plan: TiaImpactPlan,
    pub runner: String,
    #[serde(deserialize_with = "decode::version::<TIA_VERIFICATION_SNAPSHOT_VERSION, _>")]
    pub schema: u8,
    pub success: bool,
    pub suite_outcomes: BTreeMap<String, TiaSuiteOutcome>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(untagged)]
pub enum TiaPhaseSnapshot {
    Protocol(Box<TiaProtocolVerificationSnapshot>),
    Runtime(Box<TiaVerificationSnapshot>),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TiaVerificationIssueCode {
    CoverageMismatch,
    DependencyMismatch,
    DuplicateSnapshot,
    FullRunFailed,
    IncompleteGraph,
    MissingFullSnapshot,
    MissingSelectiveSnapshot,
    OutcomeMismatch,
    SelectionMiss,
    SelectiveRunFailed,
    SnapshotInvalid,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TiaCoverageCounterKind {
    Branch,
    Function,
    Statement,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaCoverageDifference {
    pub kind: TiaCoverageCounterKind,
    pub source_file: String,
    pub test_file: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct TiaVerificationIssue {
    pub code: TiaVerificationIssueCode,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub differences: Option<Vec<TiaCoverageDifference>>,
    pub message: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub runner: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum VerificationUnit {
    Suite,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TiaVerificationRunnerResult {
    pub issues: Vec<TiaVerificationIssue>,
    pub runner: String,
    pub selection: Option<TiaVerificationSelection>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub unit: Option<VerificationUnit>,
    pub verified: bool,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaVerificationSelection {
    pub changed_files: Vec<String>,
    pub executed_test_ids: Vec<String>,
    pub expected_test_ids: Vec<String>,
    pub false_negative_rate: f64,
    pub missed_test_ids: Vec<String>,
    pub precision: Option<f64>,
    pub unnecessary_test_ids: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaVerificationAccuracy {
    pub executed_tests: u64,
    pub expected_tests: u64,
    pub false_negative_rate: f64,
    pub missed_tests: u64,
    pub precision: Option<f64>,
    pub unnecessary_tests: u64,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RunMode {
    Record,
    Replay,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaVerificationRunnerMetrics {
    pub executed_tests: u64,
    pub mode: RunMode,
    pub reason: String,
    pub replayed_tests: u64,
    pub runner: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TiaVerificationPhaseResult {
    pub duration: f64,
    pub metrics: Vec<TiaVerificationRunnerMetrics>,
    pub runners: Vec<String>,
    pub status: i32,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub struct TiaVerificationFallback {
    pub reason: String,
    pub runner: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaVerificationPerformance {
    pub duration_saved: f64,
    pub execution_reduction: Option<f64>,
    pub fallbacks: Vec<TiaVerificationFallback>,
    pub full_executed_tests: u64,
    pub selective_executed_tests: u64,
    pub selective_replayed_tests: u64,
    pub speedup: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TiaVerificationPhases {
    pub full: TiaVerificationPhaseResult,
    pub selective: TiaVerificationPhaseResult,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaVerificationReceipt {
    pub accuracy: TiaVerificationAccuracy,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifacts_directory: Option<String>,
    pub command: Vec<String>,
    pub completed_at: String,
    pub duration: f64,
    pub issues: Vec<TiaVerificationIssue>,
    pub performance: TiaVerificationPerformance,
    pub phases: TiaVerificationPhases,
    pub runners: Vec<TiaVerificationRunnerResult>,
    #[serde(deserialize_with = "decode::version::<TIA_VERIFICATION_RECEIPT_VERSION, _>")]
    pub schema: u8,
    pub started_at: String,
    pub success: bool,
    pub verified: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaVerificationOptions {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifacts_directory: Option<String>,
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<BTreeMap<String, Option<String>>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keep_artifacts: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub output: Option<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaReplayRunEvent {
    pub affected_test_ids: Vec<String>,
    pub affected_tests: Vec<String>,
    pub baseline: RunPlanBaseline,
    pub changed_files: Vec<String>,
    pub decisions: Vec<RunPlanDecision>,
    pub mode: RunMode,
    pub reason: String,
    pub replayed_tests: u64,
    pub whole_test_files: Vec<String>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(untagged)]
pub enum RunPlanArtifactId {
    Single(TiaArtifactId),
    Multiple(Vec<TiaArtifactId>),
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum RunPlanBaselineOrigin {
    Artifact,
    Local,
    None,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunPlanBaseline {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub artifact_id: Option<RunPlanArtifactId>,
    pub origin: RunPlanBaselineOrigin,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    pub reason: String,
    pub sha: Option<String>,
    pub source: Option<BaselineSource>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(tag = "target", rename_all = "kebab-case")]
pub enum RunPlanDecision {
    Run {
        reasons: Vec<String>,
    },
    TestCase {
        file: String,
        id: String,
        reasons: Vec<String>,
    },
    TestFile {
        file: String,
        reasons: Vec<String>,
    },
}
