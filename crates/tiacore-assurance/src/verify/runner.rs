use std::{
    collections::BTreeMap,
    ffi::OsString,
    fs,
    path::{Path, PathBuf},
    time::Instant,
};

use tiacore_engine::verification_snapshot::{
    TIA_VERIFICATION_DIRECTORY_ENV, TIA_VERIFICATION_PHASE_ENV,
};
use tiacore_wire::{
    verification::{
        TiaVerificationIssueCode as Code, TiaVerificationOptions, TiaVerificationPhase,
        TiaVerificationPhases, TiaVerificationReceipt, TIA_VERIFICATION_RECEIPT_VERSION,
    },
    TiaError,
};

use super::{
    issues::issue,
    receipt::{accuracy_receipt, compare_phases, performance_receipt, phase_result, ExecutedPhase},
    snapshot_read::read_phase_snapshots,
};
use crate::{invalid, io_error, milliseconds, process, timestamp, trim_text, write_json};

pub const TIA_VERIFICATION_SNAPSHOT_PATH_ENV: &str = "TIA_VERIFICATION_SNAPSHOT_PATH";
pub const TIA_CACHE_DIR_ENV: &str = "TIA_CACHE_DIR";

pub struct VerificationCommand<'a> {
    pub command: &'a str,
    pub arguments: &'a [String],
    pub cwd: &'a Path,
    pub environment: BTreeMap<String, Option<OsString>>,
    pub phase: TiaVerificationPhase,
    pub cache_directory: PathBuf,
    /// Single-file target. Runners writing several snapshots can use the phase directory.
    pub snapshot_path: PathBuf,
}

pub(super) fn validate(options: &TiaVerificationOptions) -> Result<(), TiaError> {
    if trim_text(&options.command).is_empty() {
        return Err(invalid("TIA verification command cannot be empty"));
    }
    Ok(())
}

pub fn verify(options: &TiaVerificationOptions) -> Result<TiaVerificationReceipt, TiaError> {
    verify_with(options, |request| {
        process::terminal(
            request.command,
            request.arguments,
            request.cwd,
            &request.environment,
        )
    })
}

/// Runs the same command with private phase caches and snapshot locations.
/// A runner can restore a baseline into the selective cache before executing tests.
pub fn verify_with(
    options: &TiaVerificationOptions,
    mut execute: impl FnMut(&VerificationCommand<'_>) -> Result<i32, TiaError>,
) -> Result<TiaVerificationReceipt, TiaError> {
    validate(options)?;
    let cwd = std::path::absolute(options.cwd.as_deref().unwrap_or(".")).map_err(io_error)?;
    let keep = options.keep_artifacts == Some(true) || options.artifacts_directory.is_some();
    let mut directory = if let Some(root) = &options.artifacts_directory {
        let root = cwd.join(root);
        fs::create_dir_all(&root).map_err(io_error)?;
        tempfile::Builder::new().prefix("run-").tempdir_in(root)
    } else {
        tempfile::Builder::new().prefix("tiacore-verify-").tempdir()
    }
    .map_err(io_error)?;
    directory.disable_cleanup(keep);
    let path = directory.path();
    let started_at = timestamp();
    let started = Instant::now();
    let mut run = |phase, name| {
        let snapshot_directory = path.join(name);
        let cache_directory = path.join("cache").join(name);
        fs::create_dir_all(&snapshot_directory).map_err(io_error)?;
        fs::create_dir_all(&cache_directory).map_err(io_error)?;
        let snapshot_path = snapshot_directory.join("snapshot.json");
        let mut environment: BTreeMap<_, _> = options
            .environment
            .iter()
            .flatten()
            .map(|(key, value)| (key.clone(), value.as_deref().map(OsString::from)))
            .collect();
        environment.extend([
            (
                TIA_VERIFICATION_DIRECTORY_ENV.into(),
                Some(path.as_os_str().into()),
            ),
            (
                TIA_VERIFICATION_PHASE_ENV.into(),
                Some(OsString::from(name)),
            ),
            (
                TIA_VERIFICATION_SNAPSHOT_PATH_ENV.into(),
                Some(snapshot_path.as_os_str().into()),
            ),
            (
                TIA_CACHE_DIR_ENV.into(),
                Some(cache_directory.as_os_str().into()),
            ),
            (
                "TIA_FRESH".into(),
                (phase == TiaVerificationPhase::Full).then(|| "1".into()),
            ),
        ]);
        let request = VerificationCommand {
            command: &options.command,
            arguments: options.arguments.as_deref().unwrap_or_default(),
            cwd: &cwd,
            environment,
            phase,
            cache_directory,
            snapshot_path,
        };
        let phase_start = Instant::now();
        let status = execute(&request)?;
        let duration = milliseconds(phase_start.elapsed());
        let snapshots = read_phase_snapshots(&snapshot_directory, phase)?;
        Ok::<_, TiaError>(ExecutedPhase {
            duration,
            snapshots,
            status,
        })
    };
    let selective = run(TiaVerificationPhase::Selective, "selective")?;
    let full = run(TiaVerificationPhase::Full, "full")?;
    let comparison = compare_phases(&selective.snapshots, &full.snapshots);
    let verified = !comparison.runners.is_empty()
        && comparison.issues.is_empty()
        && comparison.runners.iter().all(|runner| runner.verified);
    let mut issues = comparison.issues;
    for (phase, status, code) in [
        ("selective", selective.status, Code::SelectiveRunFailed),
        ("full", full.status, Code::FullRunFailed),
    ] {
        if status != 0 {
            issues.push(issue(
                code,
                format!("{phase} command exited with status {status}"),
                None,
            ));
        }
    }
    let phases = TiaVerificationPhases {
        full: phase_result(&full),
        selective: phase_result(&selective),
    };
    let receipt = TiaVerificationReceipt {
        accuracy: accuracy_receipt(&comparison.runners),
        artifacts_directory: keep.then(|| path.to_string_lossy().into_owned()),
        command: std::iter::once(options.command.clone())
            .chain(options.arguments.iter().flatten().cloned())
            .collect(),
        completed_at: timestamp(),
        duration: milliseconds(started.elapsed()),
        issues,
        performance: performance_receipt(&phases.selective, &phases.full),
        phases,
        runners: comparison.runners,
        schema: TIA_VERIFICATION_RECEIPT_VERSION,
        started_at,
        success: verified && selective.status == 0 && full.status == 0,
        verified,
    };
    if let Some(output) = &options.output {
        write_json(&cwd.join(output), &receipt)?;
    }
    Ok(receipt)
}
