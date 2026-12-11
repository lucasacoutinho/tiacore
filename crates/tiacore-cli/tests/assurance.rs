#![cfg(unix)]

mod common;

use std::{fs, path::Path};

use common::{invoke, read, root, write};
use serde_json::{json, Value};
use tiacore_wire::conformance::TIA_ADAPTER_CONFORMANCE_SCENARIOS;

#[test]
fn runs_javascript_command_lanes_and_reports_failure_where_the_receipt_went() {
    let root = root();
    let config = root.path().join("tiacore.config.mjs");
    fs::write(&config, r#"export default { lanes: [{ id: 'only', command: process.execPath, arguments: ['-e', 'process.exit(0)'] }] }"#).unwrap();
    let success = invoke(root.path(), &["run", "--output=-"]);
    success.ok();
    assert_eq!(success.json()["success"], true);
    assert_eq!(success.json()["lanes"][0]["result"], json!({"status":0}));

    fs::write(&config, r#"export default { lanes: [{ id: 'only', command: process.execPath, arguments: ['-e', 'process.exit(2)'] }] }"#).unwrap();
    for args in [&["run"][..], &["run", "--output", "-"][..]] {
        let failed = invoke(root.path(), args);
        assert_eq!(failed.code, 1);
        assert!(failed.stderr.is_empty());
        assert_eq!(failed.json()["success"], false);
        assert_eq!(failed.json()["lanes"][0]["status"], "failed");
    }
    let failed = invoke(root.path(), &["run", "--output", "out/receipt.json"]);
    assert_eq!(failed.code, 1);
    assert!(failed.stdout.is_empty());
    assert_eq!(
        failed.stderr,
        "TIA workspace run did not succeed; see out/receipt.json\n"
    );
    assert_eq!(
        read(root.path(), "out/receipt.json")["lanes"][0]["result"],
        json!({"status":2})
    );
}

#[test]
fn runs_json_lanes_with_injected_input_and_environment_and_orders_dependencies() {
    let root = root();
    write(
        root.path(),
        "tiacore.workspace.json",
        &json!({"lanes":[
            {"id":"parent","command":"/bin/sh","arguments":["-c", "read message; printf '%s %s\\n' \"$message\" \"$TOKEN\""],
             "environment":{"TOKEN":"fixture"}},
            {"id":"child","command":"/bin/sh","arguments":["-c","exit 0"],"dependsOn":["parent"]},
        ]}),
    );
    let mut stdin = &b"hello\n"[..];
    let (mut out, mut err) = (Vec::new(), Vec::new());
    let mut io = tiacore_cli::CliIo::new(&mut stdin, &mut out, &mut err, root.path());
    assert_eq!(tiacore_cli::run_cli(["run"], &mut io), 0);
    assert!(err.is_empty());
    let suffix = out.strip_prefix(b"hello fixture\n").unwrap();
    let receipt: Value = serde_json::from_slice(suffix).unwrap();
    assert_eq!(receipt["success"], true);
    assert_eq!(receipt["lanes"][1]["id"], "child");
}

#[test]
fn javascript_runner_objects_share_the_imported_module_state() {
    let root = root();
    fs::write(root.path().join("tiacore.config.mjs"), r#"
let count = 0
export const workspace = { lanes: [
    { id: 'record', runner: { async run() { count++; return { success: true } } } },
    { id: 'check', dependsOn: ['record'], runner: { async run() { return { success: count === 1 } } } }
] }
"#).unwrap();
    let result = invoke(root.path(), &["run"]);
    result.ok();
    assert_eq!(result.json()["lanes"][1]["result"]["success"], true);
    fs::write(
        root.path().join("tiacore.config.mjs"),
        "export default { async run() { return { success: true, custom: 123 } } }",
    )
    .unwrap();
    let result = invoke(root.path(), &["run"]);
    result.ok();
    assert_eq!(result.json(), json!({"success":true,"custom":123}));
}

fn spec() -> Value {
    let scenarios: Vec<_> = TIA_ADAPTER_CONFORMANCE_SCENARIOS
        .iter()
        .filter(|scenario| scenario.feature.is_none() && scenario.capability_levels.is_none())
        .map(|scenario| {
            json!({
                "arguments":["-c", "exit 0"], "command":"/bin/sh",
                "fixture":format!("fixtures/{}", scenario.id), "id":scenario.id,
            })
        })
        .collect();
    json!({
        "adapter":"example-static","capabilityLevel":"static-impact",
        "runner":{"name":"fixture","version":"1.0.0"},"scenarios":scenarios,
        "selectionGranularity":"profile","sourceRevision":"sha256:fixture",
    })
}

#[test]
fn executes_and_checks_certification_receipts() {
    let root = root();
    let mut spec = spec();
    write(root.path(), "spec.json", &spec);
    let result = invoke(
        root.path(),
        &[
            "certify",
            "execute",
            "--spec",
            "spec.json",
            "--output",
            "out/receipt.json",
        ],
    );
    result.ok();
    assert_eq!(
        read(root.path(), "out/receipt.json")["scenarios"]
            .as_array()
            .unwrap()
            .len(),
        9
    );
    let adapter = invoke(
        root.path(),
        &["certify", "adapter", "--receipt", "out/receipt.json"],
    );
    adapter.ok();
    assert_eq!(adapter.json()["passedScenarios"], 9);
    let mut receipt = read(root.path(), "out/receipt.json");
    receipt["extra"] = json!(true);
    write(root.path(), "bad.json", &receipt);
    let result = invoke(
        root.path(),
        &["certify", "adapter", "--receipt", "bad.json"],
    );
    assert_eq!(result.code, 1);
    assert!(result.stderr.contains("unknown field"));

    spec["scenarios"][0]["arguments"][1] =
        json!(r"printf 'first\n'; printf '\033[31mboom\033[0m\n' >&2; exit 2");
    spec["scenarios"][1]["arguments"][1] = json!("sleep 10");
    spec["scenarios"][1]["timeoutMs"] = json!(75);
    write(root.path(), "spec.json", &spec);
    let failing = invoke(
        root.path(),
        &[
            "certify",
            "execute",
            "--spec",
            "spec.json",
            "--output",
            "out/receipt.json",
        ],
    );
    assert_eq!(failing.code, 1);
    assert_eq!(failing.stderr, "TIA adapter certification failed scenarios: baseline-full, no-change-skip (baseline-full exited with code 2: boom; no-change-skip timed out after 75 ms); see out/receipt.json\n");
    assert!(failing.stdout.is_empty());
    assert_eq!(
        read(root.path(), "out/receipt.json")["scenarios"][0]["passed"],
        false
    );
    let stdout = invoke(root.path(), &["certify", "execute", "--spec", "spec.json"]);
    assert_eq!(stdout.code, 1);
    assert!(stdout.stderr.is_empty());
    assert_eq!(stdout.json()["scenarios"][1]["passed"], false);
}

#[test]
fn malformed_certification_does_not_start_earlier_scenarios() {
    let root = root();
    for (update, expected) in [
        (("id", json!("not-a-scenario")), "TIA adapter certification receipt scenarios[1].id is not a conformance scenario: not-a-scenario"),
        (("id", json!("baseline-full")), "TIA adapter certification receipt scenarios contains duplicate values"),
        (("assertions", json!(-1)), "TIA certification specification scenarios[1].assertions "),
        (("assertions", json!(1.5)), "TIA certification specification scenarios[1].assertions "),
        (("timeoutMs", json!(0)), "invalid timeout for certification scenario no-change-skip"),
    ] {
        let mut spec = spec();
        spec["scenarios"][0]["arguments"][1] = json!("touch marker");
        spec["scenarios"][1][update.0] = update.1;
        write(root.path(), "spec.json", &spec);
        let failed = invoke(root.path(), &["certify", "execute", "--spec", "spec.json"]);
        assert_eq!(failed.code, 1);
        assert!(failed.stderr.starts_with(expected), "{}", failed.stderr);
        assert!(!root.path().join("marker").exists());
    }
}

fn snapshot(phase: &str) -> Value {
    let suite = json!({"adapter":"fixture","file":"test/a.js","id":"a","project":"test"});
    let full = phase == "full";
    json!({
        "executedTestIds": ["a"], "generatedAt": "2026-07-31T00:00:00.000Z",
        "graph": {
            "complete":true,"environmentFingerprint":"local","fingerprint":"fixture",
            "protocolVersion":1,"observations":[{"confidence":"exact","kind":"import","source":"src/a.js","suiteId":"a"}],
            "suites":[suite],
        },
        "kind":"protocol","phase":phase,
        "plan":{
            "cached":[],"changedFiles":if full {vec![]} else {vec!["src/a.js"]},
            "mode": if full {"full"} else {"selective"},"protocolVersion":1,
            "reason":"fixture","reasons":{},"resourceLocks":[],"selected":["a"],
        },
        "runner":"fixture","schema":1,"success":true,"suiteOutcomes":{"a":"passed"},
    })
}

#[test]
fn verifies_real_snapshots_and_honors_command_cwd_and_argument_boundary() {
    let root = root();
    let project = root.path().join("project");
    fs::create_dir_all(&project).unwrap();
    for name in ["selective", "full"] {
        write(&project, &format!("{name}.json"), &snapshot(name));
    }
    fs::write(
        project.join("runner.sh"),
        r#"
set -eu
test "$1" = "--with-option"
case "$TIA_VERIFICATION_PHASE" in
  selective) test -z "${TIA_FRESH+x}";;
  full) test "$TIA_FRESH" = 1;;
  *) exit 2;;
esac
/bin/cp "$TIA_VERIFICATION_PHASE.json" "$TIA_VERIFICATION_SNAPSHOT_PATH"
"#,
    )
    .unwrap();
    let result = invoke(
        root.path(),
        &[
            "verify",
            "--cwd",
            "project",
            "--artifacts",
            "saved",
            "--output",
            "out/verify.json",
            "--",
            "/bin/sh",
            "runner.sh",
            "--with-option",
        ],
    );
    result.ok();
    assert!(result.stdout.is_empty());
    let receipt = read(&project, "out/verify.json");
    assert_eq!(receipt["schema"], 2);
    assert_eq!(receipt["success"], true);
    assert_eq!(
        receipt["command"],
        json!(["/bin/sh", "runner.sh", "--with-option"])
    );
    let retained = Path::new(receipt["artifactsDirectory"].as_str().unwrap());
    assert!(retained.starts_with(project.join("saved")));
    assert!(retained.join("full/snapshot.json").is_file());

    let failed = invoke(root.path(), &["verify", "--", "/bin/sh", "-c", "exit 0"]);
    assert_eq!(failed.code, 1);
    assert!(failed.stderr.is_empty());
    assert_eq!(failed.json()["success"], false);
    let failed = invoke(
        root.path(),
        &[
            "verify",
            "--cwd",
            "project",
            "--output",
            "failed.json",
            "--",
            "/bin/sh",
            "-c",
            "exit 1",
        ],
    );
    assert_eq!(failed.code, 1);
    assert!(failed.stdout.is_empty());
    assert_eq!(
        failed.stderr,
        format!(
            "TIA verification did not succeed; see {}\n",
            project.join("failed.json").display()
        )
    );
    assert_eq!(read(&project, "failed.json")["success"], false);
}
