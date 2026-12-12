use std::{
    collections::BTreeMap,
    fs,
    io::{BufWriter, Write},
    path::{Path, PathBuf},
};

use serde::Serialize;
use tiacore_wire::{
    protocol::{TiaImpactGraph, TiaImpactPlan},
    runtime_graph::{CachedTestState, TiaRuntimeGraph},
    verification::{
        ProtocolSnapshotKind, TiaProtocolVerificationSnapshot, TiaReplayRunEvent, TiaSuiteOutcome,
        TiaVerificationBaselineEvidence, TiaVerificationPhase, TIA_VERIFICATION_SNAPSHOT_VERSION,
    },
    TiaError,
};

use crate::{
    baseline::fingerprint::hash_bytes, io_error, plan::runtime::RunPlan, sorted_unique, timestamp,
};

pub const TIA_VERIFICATION_DIRECTORY_ENV: &str = "TIA_VERIFICATION_DIRECTORY";
pub const TIA_VERIFICATION_PHASE_ENV: &str = "TIA_VERIFICATION_PHASE";

#[derive(Clone, Debug)]
pub struct VerificationTarget {
    pub directory: PathBuf,
    pub phase: TiaVerificationPhase,
}

pub fn verification_target(
    env: &BTreeMap<String, String>,
) -> Result<Option<VerificationTarget>, TiaError> {
    let (directory, phase) = match (env.get(TIA_VERIFICATION_DIRECTORY_ENV), env.get(TIA_VERIFICATION_PHASE_ENV)) {
        (None, None) => return Ok(None),
        (Some(directory), Some(phase)) => (directory, phase),
        _ => return Err(TiaError::Invalid(format!("{TIA_VERIFICATION_DIRECTORY_ENV} and {TIA_VERIFICATION_PHASE_ENV} must be set together"))),
    };
    let phase = match phase.as_str() {
        "full" => TiaVerificationPhase::Full,
        "selective" => TiaVerificationPhase::Selective,
        _ => {
            return Err(TiaError::Invalid(format!(
                "{TIA_VERIFICATION_PHASE_ENV} must be selective or full"
            )))
        }
    };
    Ok(Some(VerificationTarget {
        directory: directory.into(),
        phase,
    }))
}

pub fn snapshot_name(runner: &str, fingerprint: &str) -> String {
    format!("{}.json", hash_bytes(format!("{runner}\0{fingerprint}")))
}

fn persist_snapshot(
    target: &VerificationTarget,
    runner: &str,
    fingerprint: &str,
    snapshot: &impl Serialize,
) -> Result<PathBuf, TiaError> {
    let phase = match target.phase {
        TiaVerificationPhase::Full => "full",
        TiaVerificationPhase::Selective => "selective",
    };
    let directory = Path::new(&target.directory).join(phase);
    fs::create_dir_all(&directory).map_err(io_error)?;
    let path = directory.join(snapshot_name(runner, fingerprint));
    let mut temporary = tempfile::Builder::new()
        .suffix(".tmp")
        .tempfile_in(&directory)
        .map_err(io_error)?;
    {
        let mut writer = BufWriter::new(temporary.as_file_mut());
        serde_json::to_writer(&mut writer, snapshot).map_err(io_error)?;
        writer.write_all(b"\n").map_err(io_error)?;
        writer.flush().map_err(io_error)?;
    }
    temporary.persist(&path).map_err(io_error)?;
    Ok(path)
}

pub struct VerificationSnapshotInput<'a> {
    pub executed_test_ids: &'a [String],
    pub graph: &'a TiaRuntimeGraph,
    pub plan: &'a RunPlan,
    pub runner: &'a str,
    pub success: bool,
    pub target: Option<&'a VerificationTarget>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RuntimeSnapshot<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    baseline: Option<TiaVerificationBaselineEvidence>,
    executed_test_ids: Vec<String>,
    generated_at: String,
    phase: TiaVerificationPhase,
    plan: &'a TiaReplayRunEvent,
    runner: &'a str,
    schema: u8,
    success: bool,
    graph: &'a TiaRuntimeGraph,
}

fn baseline_evidence(plan: &RunPlan) -> Option<TiaVerificationBaselineEvidence> {
    let prior = plan.graph.as_ref()?;
    let failed_test_ids = sorted_unique(
        prior
            .results
            .values()
            .filter(|result| {
                result.state == CachedTestState::Failed && !result.id.starts_with("module:")
            })
            .map(|result| result.id.clone()),
    );
    Some(TiaVerificationBaselineEvidence {
        edges: prior.edges.clone(),
        failed_test_ids,
        test_edges: prior.test_edges.clone(),
    })
}

pub fn write_verification_snapshot(
    input: VerificationSnapshotInput<'_>,
) -> Result<Option<PathBuf>, TiaError> {
    let Some(target) = input.target else {
        return Ok(None);
    };
    let snapshot = RuntimeSnapshot {
        baseline: baseline_evidence(input.plan),
        executed_test_ids: sorted_unique(
            input
                .executed_test_ids
                .iter()
                .filter(|id| {
                    input
                        .graph
                        .results
                        .get(*id)
                        .is_none_or(|result| result.state != CachedTestState::Skipped)
                })
                .cloned(),
        ),
        generated_at: timestamp(),
        phase: target.phase,
        plan: &input.plan.event,
        runner: input.runner,
        schema: TIA_VERIFICATION_SNAPSHOT_VERSION,
        success: input.success,
        graph: input.graph,
    };
    persist_snapshot(target, input.runner, &input.graph.fingerprint, &snapshot).map(Some)
}

pub struct ProtocolSnapshotInput<'a> {
    pub executed: &'a [String],
    pub graph: &'a TiaImpactGraph,
    pub outcomes: &'a BTreeMap<String, TiaSuiteOutcome>,
    pub plan: &'a TiaImpactPlan,
    pub runner: &'a str,
    pub success: bool,
    pub target: Option<&'a VerificationTarget>,
}

pub fn write_protocol_verification_snapshot(
    input: ProtocolSnapshotInput<'_>,
) -> Result<Option<PathBuf>, TiaError> {
    let Some(target) = input.target else {
        return Ok(None);
    };
    let snapshot = TiaProtocolVerificationSnapshot {
        executed_test_ids: sorted_unique(input.executed.iter().cloned()),
        generated_at: timestamp(),
        graph: input.graph.clone(),
        kind: ProtocolSnapshotKind::Protocol,
        phase: target.phase,
        plan: input.plan.clone(),
        runner: input.runner.to_owned(),
        schema: TIA_VERIFICATION_SNAPSHOT_VERSION,
        success: input.success,
        suite_outcomes: input.outcomes.clone(),
    };
    persist_snapshot(target, input.runner, &input.graph.fingerprint, &snapshot).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde::ser::SerializeSeq;

    struct BrokenSnapshot;

    impl Serialize for BrokenSnapshot {
        fn serialize<S: serde::Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
            let mut fields = serializer.serialize_seq(None)?;
            fields.serialize_element(&"incomplete".repeat(8192))?;
            Err(serde::ser::Error::custom("serialization stopped"))
        }
    }

    #[test]
    fn mid_write_serialization_failure_preserves_the_snapshot_and_removes_the_temp_file() {
        let directory = tempfile::tempdir().unwrap();
        let target = VerificationTarget {
            directory: directory.path().to_owned(),
            phase: TiaVerificationPhase::Selective,
        };
        let path = persist_snapshot(&target, "vitest", "project", &"original").unwrap();
        let before = fs::read(&path).unwrap();
        let error = persist_snapshot(&target, "vitest", "project", &BrokenSnapshot).unwrap_err();
        assert!(error.to_string().contains("serialization stopped"));
        assert_eq!(fs::read(&path).unwrap(), before);
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1);
    }
}
