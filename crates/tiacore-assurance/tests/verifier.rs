mod support;

use std::{collections::BTreeMap, fs, path::Path};

use serde_json::{json, Value};
use support::{protocol, runtime};
use tiacore_assurance::verify::{
    receipt::format_summary,
    runner::{TIA_CACHE_DIR_ENV, TIA_VERIFICATION_SNAPSHOT_PATH_ENV},
    snapshot_read::MAX_SNAPSHOT_BYTES,
    TiaVerificationOptions, TiaVerifier,
};
use tiacore_engine::verification_snapshot::{
    TIA_VERIFICATION_DIRECTORY_ENV, TIA_VERIFICATION_PHASE_ENV,
};
use tiacore_wire::verification::{
    TiaVerificationIssueCode as Code,
    TiaVerificationPhase::{Full, Selective},
    TiaVerificationReceipt,
};

fn options(root: &Path) -> TiaVerificationOptions {
    TiaVerificationOptions {
        arguments: None,
        artifacts_directory: None,
        command: "runner".into(),
        cwd: Some(root.to_string_lossy().into()),
        environment: None,
        keep_artifacts: None,
        output: Some("out/receipt.json".into()),
    }
}

#[test]
fn writes_the_v2_receipt_for_multiple_kinds_and_preserves_command_failure() {
    let root = tempfile::tempdir().unwrap();
    let mut options = options(root.path());
    options.environment = Some(BTreeMap::from([("TIA_FRESH".into(), Some("yes".into()))]));
    let mut phases = Vec::new();
    let mut scratch = Vec::new();
    let receipt = TiaVerifier::new(options)
        .unwrap()
        .run_with(|request| {
            phases.push(request.phase);
            let env = &request.environment;
            let full = request.phase == Full;
            assert_eq!(
                env[TIA_CACHE_DIR_ENV].as_deref(),
                Some(request.cache_directory.as_os_str())
            );
            assert_eq!(
                env[TIA_VERIFICATION_SNAPSHOT_PATH_ENV].as_deref(),
                Some(request.snapshot_path.as_os_str())
            );
            assert_eq!(
                env[TIA_VERIFICATION_PHASE_ENV].as_ref().unwrap(),
                if full { "full" } else { "selective" }
            );
            assert_eq!(
                env["TIA_FRESH"].as_ref().and_then(|value| value.to_str()),
                full.then_some("1")
            );
            assert!(!request.cache_directory.join("marker").exists());
            fs::write(request.cache_directory.join("marker"), "private").unwrap();
            scratch.push(request.cache_directory.clone());
            let snapshot = runtime(request.phase);
            fs::write(&request.snapshot_path, snapshot.to_string()).unwrap();
            let second_path = request.snapshot_path.with_file_name("00-protocol.json");
            fs::write(second_path, protocol(request.phase).to_string()).unwrap();
            Ok(if full { 130 } else { 3 })
        })
        .unwrap();

    assert_eq!(phases, [Selective, Full]);
    assert_ne!(scratch[0], scratch[1]);
    assert!(scratch.iter().all(|path| !path.exists()));
    assert!(receipt.verified);
    assert!(!receipt.success);
    assert_eq!(receipt.accuracy.expected_tests, 1);
    assert_eq!(receipt.accuracy.precision, Some(1.0));
    assert_eq!(receipt.performance.full_executed_tests, 3);
    assert_eq!(receipt.performance.selective_executed_tests, 1);
    assert_eq!(receipt.performance.selective_replayed_tests, 2);
    let text = fs::read_to_string(root.path().join("out/receipt.json")).unwrap();
    assert!(text.ends_with('\n'));
    assert_eq!(
        serde_json::from_str::<TiaVerificationReceipt>(&text).unwrap(),
        receipt
    );
    let json: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(json["schema"], 2);
    assert!(json.get("artifactsDirectory").is_none());
    assert_eq!(
        json["phases"]["selective"]["metrics"][0],
        json!({
            "executedTests": 1, "mode": "replay", "reason": "fixture", "replayedTests": 1, "runner":"k6:fixture"
        })
    );
    assert_eq!(format_summary(&receipt), "TIA verification did not succeed\nselective command exited with status 3\nfull command exited with status 130");
}

#[cfg(unix)]
#[test]
fn runs_a_real_script_with_both_snapshot_conventions_and_can_keep_artifacts() {
    let root = tempfile::tempdir().unwrap();
    let mut options = options(root.path());
    options.command = "/bin/sh".into();
    options.arguments = Some(vec!["runner.sh".into(), "--one argument".into()]);
    options.artifacts_directory = Some("saved".into());
    fs::write(
        root.path().join("selective.json"),
        runtime(Selective).to_string(),
    )
    .unwrap();
    fs::write(root.path().join("full.json"), runtime(Full).to_string()).unwrap();
    fs::write(
        root.path().join("runner.sh"),
        r#"
set -eu
test "$1" = '--one argument'
test -d "$TIA_CACHE_DIR"
test ! -e "$TIA_CACHE_DIR/wrote"
touch "$TIA_CACHE_DIR/wrote"
case "$TIA_VERIFICATION_PHASE" in
  selective)
    test -z "${TIA_FRESH+x}"
    cp selective.json "$TIA_VERIFICATION_SNAPSHOT_PATH"
    ;;
  full)
    test "$TIA_FRESH" = 1
    cp full.json "$TIA_VERIFICATION_DIRECTORY/full/engine-style.json"
    ;;
esac
"#,
    )
    .unwrap();
    let result = TiaVerifier::new(options).unwrap().run().unwrap();
    assert!(result.success);
    let kept = result.artifacts_directory.unwrap();
    let kept = Path::new(&kept);
    assert!(kept.starts_with(root.path().join("saved")));
    assert!(kept.join("selective/snapshot.json").is_file());
    assert!(kept.join("full/engine-style.json").is_file());
    assert!(kept.join("cache/selective/wrote").is_file());
    assert!(kept.join("cache/full/wrote").is_file());
}

#[test]
fn verifier_reports_duplicates_missing_snapshots_and_kind_changes() {
    let root = tempfile::tempdir().unwrap();
    let verify = TiaVerifier::new(options(root.path())).unwrap();
    let result = verify
        .run_with(|request| {
            if request.phase == Selective {
                let first = runtime(Selective);
                fs::write(
                    request.snapshot_path.with_file_name("a.json"),
                    first.to_string(),
                )
                .unwrap();
                let mut second = first;
                second["graph"]["complete"] = json!(false);
                fs::write(
                    request.snapshot_path.with_file_name("z.json"),
                    second.to_string(),
                )
                .unwrap();
                fs::write(request.snapshot_path.with_extension("tmp"), "bogus").unwrap();
                fs::write(&request.snapshot_path, protocol(Selective).to_string()).unwrap();
            } else {
                fs::write(&request.snapshot_path, runtime(Full).to_string()).unwrap();
            }
            Ok(0)
        })
        .unwrap();
    assert!(!result.verified);
    assert_eq!(
        result
            .issues
            .iter()
            .map(|issue| issue.code)
            .collect::<Vec<_>>(),
        [Code::DuplicateSnapshot, Code::MissingFullSnapshot]
    );
    assert!(result.runners[1].verified);
    assert_eq!(result.phases.selective.metrics.len(), 3);

    let result = verify
        .run_with(|request| {
            let mut snapshot = if request.phase == Selective {
                protocol(Selective)
            } else {
                runtime(Full)
            };
            snapshot["runner"] = json!("same");
            fs::write(&request.snapshot_path, snapshot.to_string()).unwrap();
            Ok(0)
        })
        .unwrap();
    assert_eq!(
        result.issues[0].message,
        "same wrote a different kind of snapshot in each phase"
    );
    assert!(result.runners[0].selection.is_none());

    let result = verify.run_with(|_| Ok(0)).unwrap();
    assert_eq!(result.issues[0].code, Code::SnapshotInvalid);
    assert!(result.runners.is_empty());
}

#[test]
fn malformed_or_oversize_snapshot_stops_verification_and_cleans_up() {
    let root = tempfile::tempdir().unwrap();
    let verify = TiaVerifier::new(options(root.path())).unwrap();
    for (payload, message) in [
        (None, "exceeds"),
        (
            Some(runtime(Full).to_string()),
            "invalid TIA verification snapshot",
        ),
        (Some("{".to_owned()), "JSON"),
    ] {
        let mut temp = None;
        let err = verify
            .run_with(|request| {
                assert_eq!(request.phase, Selective);
                temp = request.environment[TIA_VERIFICATION_DIRECTORY_ENV].clone();
                if let Some(payload) = &payload {
                    fs::write(&request.snapshot_path, payload).unwrap();
                } else {
                    fs::File::create(&request.snapshot_path)
                        .unwrap()
                        .set_len(MAX_SNAPSHOT_BYTES + 1)
                        .unwrap();
                }
                Ok(0)
            })
            .unwrap_err();
        assert!(err.to_string().contains("snapshot.json"));
        assert!(err.to_string().contains(message));
        assert!(!Path::new(&temp.unwrap()).exists());
        assert!(!root.path().join("out/receipt.json").exists());
    }
}

#[test]
fn verifier_validates_command_and_does_not_write_receipt_on_spawn_failure() {
    let root = tempfile::tempdir().unwrap();
    let mut options = options(root.path());
    options.command = " ".into();
    assert!(TiaVerifier::new(options.clone()).is_err());
    options.command = root
        .path()
        .join("not-an-executable")
        .to_string_lossy()
        .into();
    assert!(TiaVerifier::new(options).unwrap().run().is_err());
    assert!(!root.path().join("out/receipt.json").exists());
}
