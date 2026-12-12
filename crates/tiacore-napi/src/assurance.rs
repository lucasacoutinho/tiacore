use std::{fs::File, io::Read, path::Path};

use napi::{Env, Result, Unknown};
use napi_derive::napi;
use serde::{de::DeserializeOwned, Deserialize};
use serde_json::Value;
use tiacore_assurance::{
    certify::{
        self, spec::load_scenario_catalog, TiaAdapterCertificationReceipt,
        TiaExecutableCertificationOptions,
    },
    verify::{
        self,
        compare::compare_verification_snapshots as compare_runtime,
        protocol_compare::compare_protocol_snapshots,
        receipt::{
            accuracy_receipt, format_summary, performance_receipt, phase_result, ExecutedPhase,
        },
        snapshot_read::{read_snapshot, MAX_SNAPSHOT_BYTES},
        TiaVerificationOptions, TiaVerificationReceipt,
    },
    workspace::{
        runner::run_command_lane, TiaWorkspaceOptions, TiaWorkspaceResult, TiaWorkspaceRunner,
    },
};
use tiacore_wire::verification::{
    TiaPhaseSnapshot, TiaVerificationIssue, TiaVerificationIssueCode, TiaVerificationPhase,
    TiaVerificationPhases, TIA_VERIFICATION_RECEIPT_VERSION,
};

use crate::{
    blocking, call_json, decode, encode, invalid, io_error, json_to_js, native_error, JsonCallback,
};

#[derive(Deserialize)]
struct SnapshotPair {
    selective: Value,
    full: Value,
}

fn snapshot(value: &Value, phase: TiaVerificationPhase) -> Result<TiaPhaseSnapshot> {
    read_snapshot(value, phase)
        .ok_or_else(|| invalid(format!("invalid {phase:?} TIA verification snapshot")))
}

fn snapshot_metadata(snapshot: &TiaPhaseSnapshot) -> (&str, &str, bool) {
    match snapshot {
        TiaPhaseSnapshot::Runtime(snapshot) => {
            (&snapshot.runner, &snapshot.generated_at, snapshot.success)
        }
        TiaPhaseSnapshot::Protocol(snapshot) => {
            (&snapshot.runner, &snapshot.generated_at, snapshot.success)
        }
    }
}

/// Compares a pair of snapshots from the same runner. Phase process timings
/// and command arguments are unavailable when comparing saved snapshots.
#[napi]
pub fn compare_verification_snapshots(input: Value) -> Result<Value> {
    use TiaVerificationPhase::{Full, Selective};

    let pair: SnapshotPair = decode(input, "verification snapshots")?;
    let selective = snapshot(&pair.selective, Selective)?;
    let full = snapshot(&pair.full, Full)?;
    let (selective_runner, started_at, selective_success) = snapshot_metadata(&selective);
    let (full_runner, completed_at, full_success) = snapshot_metadata(&full);
    if selective_runner != full_runner {
        return Err(invalid(
            "TIA verification snapshots must name the same runner",
        ));
    }
    let runner = match (&selective, &full) {
        (TiaPhaseSnapshot::Runtime(left), TiaPhaseSnapshot::Runtime(right)) => {
            compare_runtime(left, right)
        }
        (TiaPhaseSnapshot::Protocol(left), TiaPhaseSnapshot::Protocol(right)) => {
            compare_protocol_snapshots(left, right)
        }
        _ => {
            return Err(invalid(
                "TIA verification snapshots must have the same kind",
            ))
        }
    };
    let mut issues = runner.issues.clone();
    for (success, phase, code) in [
        (
            selective_success,
            "selective",
            TiaVerificationIssueCode::SelectiveRunFailed,
        ),
        (
            full_success,
            "full",
            TiaVerificationIssueCode::FullRunFailed,
        ),
    ] {
        if !success {
            issues.push(TiaVerificationIssue {
                code,
                differences: None,
                message: format!("{phase} snapshot reported an unsuccessful run"),
                runner: Some(runner.runner.clone()),
            });
        }
    }
    let (started_at, completed_at) = (started_at.to_owned(), completed_at.to_owned());
    let phase = |snapshot, success: bool| {
        phase_result(&ExecutedPhase {
            duration: 0.0,
            snapshots: vec![snapshot],
            status: i32::from(!success),
        })
    };
    let phases = TiaVerificationPhases {
        selective: phase(selective, selective_success),
        full: phase(full, full_success),
    };
    encode(TiaVerificationReceipt {
        accuracy: accuracy_receipt(std::slice::from_ref(&runner)),
        artifacts_directory: None,
        command: Vec::new(),
        completed_at,
        duration: 0.0,
        issues,
        performance: performance_receipt(&phases.selective, &phases.full),
        phases,
        schema: TIA_VERIFICATION_RECEIPT_VERSION,
        started_at,
        success: runner.verified && selective_success && full_success,
        verified: runner.verified,
        runners: vec![runner],
    })
}

fn read_json<T: DeserializeOwned>(path: &Path, limit: u64) -> Result<T> {
    let io = |error| io_error(format!("{}: {error}", path.display()));
    #[cfg(unix)]
    let file = {
        use rustix::fs::{open, Mode, OFlags};
        open(
            path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map(File::from)
        .map_err(std::io::Error::from)
    };
    #[cfg(not(unix))]
    let file = File::open(path);
    let file = file.map_err(io)?;
    let metadata = file.metadata().map_err(io)?;
    if !metadata.is_file() {
        return Err(invalid(format!("{} is not a regular file", path.display())));
    }
    let too_large = || invalid(format!("{} exceeds {limit} bytes", path.display()));
    if metadata.len() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    serde_json::from_slice(&bytes).map_err(|error| invalid(format!("{}: {error}", path.display())))
}

pub fn read_verification_snapshot(path: String) -> Result<Value> {
    let value: Value = read_json(Path::new(&path), MAX_SNAPSHOT_BYTES)?;
    let phase = TiaVerificationPhase::deserialize(&value["phase"])
        .map_err(|error| invalid(format!("{path}: {error}")))?;
    encode(snapshot(&value, phase)?)
}

#[napi(js_name = "readVerificationSnapshot")]
pub fn read_verification_snapshot_js(env: &Env, path: String) -> Result<Unknown<'_>> {
    json_to_js(env, read_verification_snapshot(path)?)
}

#[napi]
pub fn validate_verification(options: Value) -> Result<()> {
    verify::TiaVerifier::new(decode(options, "verification options")?)
        .map(|_| ())
        .map_err(native_error)
}

#[napi]
pub fn run_verification(options: Value) -> Result<Value> {
    let options: TiaVerificationOptions = decode(options, "verification options")?;
    encode(verify::verify(&options).map_err(native_error)?)
}

#[napi]
pub async fn run_verification_async(options: Value) -> Result<Value> {
    blocking(move || run_verification(options)).await
}

#[napi]
pub fn format_verification_receipt(receipt: Value) -> Result<String> {
    Ok(format_summary(&decode(receipt, "verification receipt")?))
}

#[napi]
pub fn load_conformance_scenarios(path: Option<String>) -> Result<Value> {
    let catalog = load_scenario_catalog(path.as_deref().map(Path::new)).map_err(native_error)?;
    encode(catalog.scenarios())
}

#[napi]
pub fn certify_adapter(options: Value) -> Result<Value> {
    let options: TiaExecutableCertificationOptions = decode(options, "certification options")?;
    encode(certify::execute_adapter_certification(&options).map_err(native_error)?)
}

#[napi]
pub async fn certify_adapter_async(
    options: Value,
    require_protocol_output: Option<bool>,
) -> Result<Value> {
    blocking(move || {
        if require_protocol_output.unwrap_or(true) {
            return certify_adapter(options);
        }
        let options = decode(options, "certification options")?;
        encode(certify::execute::certify_process_outcomes(&options).map_err(native_error)?)
    })
    .await
}

#[napi]
pub fn parse_certification_receipt(value: Value) -> Result<Value> {
    encode(certify::parse_adapter_certification_receipt(&value).map_err(native_error)?)
}

#[napi]
pub fn certify_adapter_receipt(value: Value) -> Result<Value> {
    encode(certify::certify_adapter_receipt(&value).map_err(native_error)?)
}

#[napi]
pub fn format_certification_receipt(receipt: Value) -> Result<String> {
    let receipt: TiaAdapterCertificationReceipt = decode(receipt, "certification receipt")?;
    serde_json::to_string_pretty(&receipt)
        .map(|mut text| {
            text.push('\n');
            text
        })
        .map_err(io_error)
}

pub fn load_workspace_config(path: String) -> Result<Value> {
    let path = std::path::absolute(path).map_err(io_error)?;
    let mut options: TiaWorkspaceOptions = read_json(&path, 1024 * 1024)?;
    let root = path.parent().unwrap_or_else(|| Path::new("."));
    let root = root.join(options.root.as_deref().unwrap_or("."));
    options.root = Some(
        root.into_os_string()
            .into_string()
            .map_err(|_| invalid("TIA workspace root must be UTF-8"))?,
    );
    // The Rust loader returns a runner with private options. Validate the
    // options here so the JS caller can receive them and run them later.
    TiaWorkspaceRunner::new(options.clone()).map_err(native_error)?;
    encode(options)
}

#[napi(js_name = "loadWorkspaceConfig")]
pub fn load_workspace_config_js(env: &Env, path: String) -> Result<Unknown<'_>> {
    json_to_js(env, load_workspace_config(path)?)
}

#[napi]
pub fn run_workspace(options: Value) -> Result<Value> {
    let options: TiaWorkspaceOptions = decode(options, "workspace options")?;
    let runner = TiaWorkspaceRunner::new(options).map_err(native_error)?;
    encode(runner.run().map_err(native_error)?)
}

#[napi]
pub async fn run_workspace_async(
    options: Value,
    callback_ids: Option<Vec<String>>,
    callback: Option<JsonCallback>,
) -> Result<Value> {
    blocking(move || {
        let Some(callback) = callback else {
            return run_workspace(options);
        };
        let callback_ids = callback_ids.unwrap_or_default();
        let options = decode(options, "workspace options")?;
        let runner = TiaWorkspaceRunner::new(options).map_err(native_error)?;
        encode(
            runner
                .run_with(|lane, cwd| {
                    if callback_ids.contains(&lane.id) {
                        call_json(&callback, Value::String(lane.id.clone()))
                    } else {
                        run_command_lane(lane, cwd)
                    }
                })
                .map_err(native_error)?,
        )
    })
    .await
}

#[napi]
pub fn validate_workspace(options: Value) -> Result<()> {
    TiaWorkspaceRunner::new(decode(options, "workspace options")?).map_err(native_error)?;
    Ok(())
}

#[napi]
pub fn format_workspace_receipt(receipt: Value) -> Result<String> {
    let receipt: TiaWorkspaceResult = decode(receipt, "workspace receipt")?;
    receipt.format_json().map_err(native_error)
}
