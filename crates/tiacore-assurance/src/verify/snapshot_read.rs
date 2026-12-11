use std::{
    collections::BTreeMap,
    fs,
    io::ErrorKind,
    path::{Path, PathBuf},
};

use serde::Deserialize;
use serde_json::Value;
use tiacore_artifacts::portable_graph::parse_artifact_graph;
use tiacore_core::canonical::cmp_utf16;
use tiacore_wire::{
    artifacts::MAX_ARTIFACT_GRAPH_BYTES,
    protocol::{parse_impact_graph, TiaImpactPlan},
    verification::{
        ProtocolSnapshotKind, RuntimeSnapshotKind, TiaPhaseSnapshot,
        TiaProtocolVerificationSnapshot, TiaReplayRunEvent, TiaSuiteOutcome,
        TiaVerificationBaselineEvidence, TiaVerificationPhase, TiaVerificationSnapshot,
        TIA_VERIFICATION_SNAPSHOT_VERSION,
    },
    TiaError,
};

use crate::{invalid, io_error, read_bounded};

pub const MAX_SNAPSHOT_BYTES: u64 = MAX_ARTIFACT_GRAPH_BYTES;
const MAX_PHASE_BYTES: u64 = 4 * MAX_SNAPSHOT_BYTES;
const MAX_SNAPSHOTS_PER_PHASE: usize = 1024;

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Envelope {
    executed_test_ids: Vec<String>,
    generated_at: String,
    phase: TiaVerificationPhase,
    runner: String,
    success: bool,
}

pub fn read_snapshot(value: &Value, phase: TiaVerificationPhase) -> Option<TiaPhaseSnapshot> {
    let object = value.as_object()?;
    if object.get("schema")?.as_f64()? != f64::from(TIA_VERIFICATION_SNAPSHOT_VERSION) {
        return None;
    }
    let Envelope {
        executed_test_ids,
        generated_at,
        phase: actual,
        runner,
        success,
    } = Envelope::deserialize(value).ok()?;
    if actual != phase || runner.is_empty() {
        return None;
    }
    let schema = TIA_VERIFICATION_SNAPSHOT_VERSION;
    let source = object.get("graph")?;
    let plan = object.get("plan")?;
    let fields = plan.as_object()?;
    match object.get("kind") {
        Some(kind) if kind == "protocol" => {
            let mut plan_fields = fields.clone();
            plan_fields.retain(|name, _| {
                matches!(
                    name.as_str(),
                    "cached"
                        | "changedFiles"
                        | "mode"
                        | "protocolVersion"
                        | "reason"
                        | "reasons"
                        | "resourceLocks"
                        | "selected"
                )
            });
            let plan = TiaImpactPlan::deserialize(Value::Object(plan_fields)).ok()?;
            let suite_outcomes = object.get("suiteOutcomes")?;
            suite_outcomes.as_object()?;
            let suite_outcomes =
                BTreeMap::<String, TiaSuiteOutcome>::deserialize(suite_outcomes).ok()?;
            Some(TiaPhaseSnapshot::Protocol(Box::new(
                TiaProtocolVerificationSnapshot {
                    executed_test_ids,
                    generated_at,
                    graph: parse_impact_graph(source).ok()?,
                    kind: ProtocolSnapshotKind::Protocol,
                    phase,
                    plan,
                    runner,
                    schema,
                    success,
                    suite_outcomes,
                },
            )))
        }
        kind => {
            let kind = match kind {
                None => None,
                Some(value) if value == "runtime" => Some(RuntimeSnapshotKind::Runtime),
                _ => return None,
            };
            let baseline = fields.get("baseline")?.as_object()?;
            baseline.get("sha")?;
            baseline.get("source")?;
            for key in ["artifactId", "provider"] {
                if baseline.get(key).is_some_and(Value::is_null) {
                    return None;
                }
            }
            for decision in fields.get("decisions")?.as_array()? {
                decision.as_object()?;
            }
            let plan = TiaReplayRunEvent::deserialize(plan).ok()?;
            let prior = match object.get("baseline") {
                None => None,
                Some(value) => Some(TiaVerificationBaselineEvidence::deserialize(value).ok()?),
            };
            Some(TiaPhaseSnapshot::Runtime(Box::new(
                TiaVerificationSnapshot {
                    baseline: prior,
                    executed_test_ids,
                    generated_at,
                    graph: parse_artifact_graph(source)?,
                    kind,
                    phase,
                    plan,
                    runner,
                    schema,
                    success,
                },
            )))
        }
    }
}

pub fn read_phase_snapshots(
    directory: &Path,
    phase: TiaVerificationPhase,
) -> Result<Vec<TiaPhaseSnapshot>, TiaError> {
    let entries = match fs::read_dir(directory) {
        Ok(entries) => entries,
        Err(error) if error.kind() == ErrorKind::NotFound => return Ok(Vec::new()),
        Err(error) => return Err(io_error(format!("{}: {error}", directory.display()))),
    };
    let mut paths = Vec::<PathBuf>::new();
    for entry in entries {
        let entry = entry.map_err(io_error)?;
        if entry.file_name().to_string_lossy().ends_with(".json") {
            paths.push(entry.path());
            if paths.len() > MAX_SNAPSHOTS_PER_PHASE {
                return Err(invalid("too many TIA verification snapshots in one phase"));
            }
        }
    }
    paths.sort_by(|a, b| {
        cmp_utf16(
            &a.file_name().unwrap_or_default().to_string_lossy(),
            &b.file_name().unwrap_or_default().to_string_lossy(),
        )
    });
    let mut remaining_bytes = MAX_PHASE_BYTES;
    paths
        .iter()
        .map(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            let bytes = read_bounded(path, MAX_SNAPSHOT_BYTES.min(remaining_bytes))?;
            remaining_bytes -= bytes.len() as u64;
            let json: Value = serde_json::from_slice(&bytes).map_err(|error| {
                invalid(format!(
                    "invalid TIA verification snapshot: {name}: JSON {error}"
                ))
            })?;
            read_snapshot(&json, phase)
                .ok_or_else(|| invalid(format!("invalid TIA verification snapshot: {name}")))
        })
        .collect()
}
