use serde_json::{json, Value};
use tiacore_wire::TiaError;

use crate::{artifacts, assurance, cli, core, engine, native_error, store, wire};

#[test]
fn path_rejections_match_the_typescript_discriminants() {
    assert_eq!(
        core::normalize_path(r"src\a/../file.ts".into()),
        json!({"_tag": "Accepted", "path": "src/file.ts"})
    );
    for (path, reason) in [
        ("../file.ts", "escape"),
        ("file:foo", "uri"),
        ("a/..", "empty"),
        ("/src/file.ts", "absolute"),
        ("a\0b", "nul"),
    ] {
        assert_eq!(
            core::normalize_path(path.into()),
            json!({"_tag": "Rejected", "reason": reason})
        );
    }
    assert_eq!(
        core::cmp_utf16(vec![0xd800].into(), vec![0xe000].into()),
        -1
    );
}

#[test]
fn selection_json_preserves_nested_reason_tags() {
    let problem = json!({
        "items": [
            {"id": "related", "group": "g", "deps": [], "needs": ["support"], "rerun": false},
            {"id": "support", "group": "h", "deps": [], "needs": [], "rerun": false}
        ],
        "groups": [{"key": "g", "file": "tests.js", "coarse": [], "exact": true, "rerun": false}],
        "known": [], "structural": {}, "onUnknown": "full", "changes": ["tests.js"]
    });
    let output: Value =
        serde_json::from_str(&core::select_json(problem.to_string()).unwrap()).unwrap();
    assert_eq!(
        output,
        json!({
            "_tag": "Only", "items": ["related", "support"], "groups": ["g"],
            "groupReasons": {"g": [{"_tag": "File", "path": "tests.js"}]},
            "itemReasons": {
                "related": [{"_tag": "Group", "reason": {"_tag": "File", "path": "tests.js"}}],
                "support": [{"_tag": "NeededBy", "id": "related"}]
            }
        })
    );
}

#[test]
fn verdict_uses_the_guard_order_and_issue_payloads() {
    let verdict = core::compute_verdict(json!({
        "expected": ["b", "a"], "executed": ["b"],
        "selectiveComplete": false, "fullComplete": true, "outcomesEqual": false,
        "dependenciesEqual": true, "coverageChecked": false, "coverageEqual": false
    }))
    .unwrap();
    assert_eq!(
        verdict,
        json!({
            "missed": ["a"], "verified": false,
            "issues": [
                {"code": "selection-miss", "missed": ["a"]},
                {"code": "incomplete-graph", "phase": "selective"},
                {"code": "outcome-mismatch"}
            ]
        })
    );
}

#[test]
fn rejected_coverage_window_event_preserves_state() {
    let mut window = core::NativeCoverageWindow::new(vec![2.0, 3.0]).unwrap();
    window
        .apply(json!({"kind": "gap", "after": [4, 3]}))
        .unwrap();
    window
        .apply(json!({"kind": "body", "id": 7, "after": [5, 4]}))
        .unwrap();
    assert!(window
        .apply(json!({"kind": "leftover", "after": [6, 3]}))
        .is_err());
    assert_eq!(window.boundary(), json!([5, 4]));
    assert_eq!(window.collection(), json!([2, 0]));
    assert_eq!(window.tests(), json!([{"id": 7, "counters": [1, 1]}]));
}

#[test]
fn error_mapping_keeps_the_kind_and_exact_message() {
    for (kind, error) in [
        ("TiaInvalid", TiaError::Invalid("a: b".into())),
        (
            "TiaIo",
            TiaError::Io {
                message: "a: b".into(),
            },
        ),
        ("TiaUntrusted", TiaError::Untrusted("a: b".into())),
        (
            "TiaFailed",
            TiaError::Failed {
                message: "a: b".into(),
                silent: true,
            },
        ),
    ] {
        assert_eq!(native_error(error).reason, format!("{kind}: a: b"));
    }
}

#[test]
fn protocol_constants_and_wire_diagnostics_are_exposed() {
    let constants = wire::protocol_constants();
    assert_eq!(constants["TIA_PROTOCOL_VERSION"], 1);
    assert_eq!(constants["TIA_PROTOCOL_LIMITS"]["pathLength"], 4096);
    assert_eq!(
        constants["GRAPH_SCHEMA_VERSION"],
        store::empty_runtime_graph().unwrap()["schema"]
    );
    let error = wire::parse_impact_graph(json!({
        "protocolVersion": 999, "complete": true, "fingerprint": "f",
        "environmentFingerprint": "e", "observations": [], "suites": []
    }))
    .unwrap_err();
    assert!(error.reason.starts_with("TiaInvalid: "));
    assert!(error.reason.contains("unsupported TIA protocol version"));
}

#[test]
fn compact_graph_bytes_and_archive_use_the_wire_graph() {
    let graph = store::empty_runtime_graph().unwrap();
    let bytes = artifacts::portable_graph_bytes(graph.clone(), None).unwrap();
    let zip = artifacts::write_artifact_archive(vec![artifacts::ArchiveEntryInput {
        name: "node/graph.json".into(),
        data: bytes,
    }])
    .unwrap();
    let restored = tiacore_artifacts::archive::read_artifact_archive(&zip, Some("node")).unwrap();
    assert_eq!(serde_json::to_value(restored.graph).unwrap(), graph);
    assert!(artifacts::portable_graph_bytes(graph, Some(4)).is_err());
}

#[test]
fn scheduler_honors_dependencies_and_resource_locks() {
    let output = engine::schedule_suites(json!({
        "maxConcurrency": 4,
        "suites": [
            {"id": "setup", "file": "setup.js", "adapter": "node", "project": "p", "resourceLocks": ["db"]},
            {"id": "uses-db", "file": "db.js", "adapter": "node", "project": "p", "resourceLocks": ["db"]},
            {"id": "dependent", "file": "uses-setup.js", "adapter": "node", "project": "p", "dependsOn": ["setup"]},
            {"id": "independent", "file": "smoke.js", "adapter": "node", "project": "p"}
        ]
    })).unwrap();
    assert_eq!(
        output,
        json!([["setup", "independent"], ["uses-db", "dependent"]])
    );
}

fn protocol_snapshot(phase: &str) -> Value {
    json!({
        "executedTestIds": ["suite"],
        "generatedAt": "2026-12-11T00:00:00Z",
        "graph": {
            "complete": true, "environmentFingerprint": "env", "fingerprint": "fixture",
            "observations": [], "protocolVersion": 1,
            "suites": [{"adapter": "node", "file": "test.mjs", "id": "suite", "project": "fixture"}]
        },
        "kind": "protocol", "phase": phase,
        "plan": {
            "cached": [], "changedFiles": [], "mode": "full", "protocolVersion": 1,
            "reason": "fixture", "reasons": {}, "resourceLocks": [], "selected": ["suite"]
        },
        "runner": "node:fixture", "schema": 1, "success": true,
        "suiteOutcomes": {"suite": "passed"}
    })
}

fn runtime_snapshot(phase: &str) -> Value {
    let mut graph = store::empty_runtime_graph().unwrap();
    graph["complete"] = json!(true);
    json!({
        "executedTestIds": [], "generatedAt": "2026-12-11T00:00:00Z", "graph": graph,
        "phase": phase,
        "plan": {
            "affectedTestIds": [], "affectedTests": [],
            "baseline": {"origin": "local", "reason": "fixture", "sha": "abc", "source": "git"},
            "changedFiles": [], "decisions": [], "mode": "record", "reason": "fixture",
            "replayedTests": 0, "wholeTestFiles": []
        },
        "runner": "vitest:fixture", "schema": 1, "success": true
    })
}

#[test]
fn compares_both_snapshot_kinds_as_verification_receipts() {
    for (make_snapshot, unit) in [
        (protocol_snapshot as fn(&str) -> Value, json!("suite")),
        (runtime_snapshot, Value::Null),
    ] {
        let selective = make_snapshot("selective");
        let mut full = make_snapshot("full");
        let receipt = assurance::compare_verification_snapshots(json!({
            "selective": selective, "full": full
        }))
        .unwrap();
        assert_eq!(receipt["schema"], 2);
        assert_eq!(receipt["verified"], true);
        assert_eq!(receipt["success"], true);
        assert_eq!(receipt["runners"][0]["unit"], unit);
        assert_eq!(
            assurance::format_verification_receipt(receipt).unwrap(),
            "TIA verification succeeded"
        );

        full["success"] = json!(false);
        let receipt = assurance::compare_verification_snapshots(json!({
            "selective": selective, "full": full
        }))
        .unwrap();
        assert_eq!(receipt["success"], false);
        assert_eq!(receipt["phases"]["full"]["status"], 1);
        assert_eq!(receipt["issues"][0]["code"], "full-run-failed");
    }
    assert!(assurance::compare_verification_snapshots(json!({
        "selective": protocol_snapshot("full"), "full": protocol_snapshot("full")
    }))
    .is_err());
}

#[test]
fn reads_only_valid_verification_snapshots() {
    let snapshot = tempfile::NamedTempFile::new().unwrap();
    let path = snapshot.path().to_str().unwrap().to_owned();
    let expected = protocol_snapshot("selective");
    std::fs::write(snapshot.path(), expected.to_string()).unwrap();
    let read = assurance::read_verification_snapshot(path.clone()).unwrap();
    assert_eq!(read["plan"], expected["plan"]);
    assert_eq!(read["suiteOutcomes"], expected["suiteOutcomes"]);
    std::fs::write(snapshot.path(), r#"{"phase":"selective","schema":99}"#).unwrap();
    assert!(assurance::read_verification_snapshot(path).is_err());
}

#[cfg(unix)]
#[test]
fn runs_verification_commands_for_both_phases() {
    let fixture = tempfile::tempdir().unwrap();
    for phase in ["selective", "full"] {
        std::fs::write(
            fixture.path().join(format!("{phase}.json")),
            protocol_snapshot(phase).to_string(),
        )
        .unwrap();
    }
    let receipt = assurance::run_verification(json!({
        "command": "sh", "cwd": fixture.path(), "output": "receipt.json",
        "arguments": ["-c", r#"cp "$TIA_VERIFICATION_PHASE.json" "$TIA_VERIFICATION_SNAPSHOT_PATH""#]
    }))
    .unwrap();
    assert_eq!(receipt["success"], true);
    assert_eq!(receipt["accuracy"]["expectedTests"], 1);
    let written: Value =
        serde_json::from_slice(&std::fs::read(fixture.path().join("receipt.json")).unwrap())
            .unwrap();
    assert_eq!(written, receipt);
}

#[cfg(unix)]
#[test]
fn runs_and_formats_adapter_certification() {
    use tiacore_assurance::certify::spec::load_scenario_catalog;
    use tiacore_wire::conformance::TiaAdapterCapabilityLevel;

    let fixture = tempfile::tempdir().unwrap();
    let catalog = load_scenario_catalog(None).unwrap();
    let scenarios = assurance::load_conformance_scenarios(None).unwrap();
    assert_eq!(
        scenarios.as_array().unwrap().len(),
        catalog.scenarios().len()
    );
    let catalog_path = fixture.path().join("catalog.json");
    std::fs::write(&catalog_path, serde_json::to_vec(&catalog).unwrap()).unwrap();
    assert_eq!(
        assurance::load_conformance_scenarios(Some(catalog_path.to_str().unwrap().into())).unwrap(),
        scenarios
    );
    let required = catalog.required_ids(TiaAdapterCapabilityLevel::StaticImpact, &[]);
    let scenarios = catalog.scenarios().iter().filter(|item| required.contains(&item.id)).map(|item| {
        let input = item.planner_input();
        let evidence = json!({"graph": input.expected_graph, "plan": input.plan().unwrap()});
        json!({
            "id": item.id, "command": "sh", "fixture": item.id,
            "arguments": ["-c", r#"test -s "$TIA_CERTIFICATION_SCENARIO_PATH" && printf '%s' "$1""#, "sh", evidence.to_string()]
        })
    }).collect::<Vec<_>>();
    let receipt = assurance::certify_adapter(json!({
        "adapter": "fixture", "capabilityLevel": "static-impact", "root": fixture.path(),
        "runner": {"name": "node", "version": "1.0.0"}, "scenarios": scenarios,
        "selectionGranularity": "test-file", "sourceRevision": "0123456789abcdef"
    }))
    .unwrap();
    assert_eq!(receipt["contractVersion"], 1);
    let judgment = assurance::certify_adapter_receipt(receipt.clone()).unwrap();
    assert_eq!(judgment["passedScenarios"], required.len());
    let formatted = assurance::format_certification_receipt(receipt.clone()).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&formatted).unwrap(), receipt);
    let parsed = assurance::parse_certification_receipt(receipt).unwrap();
    let actual: Vec<_> = parsed["scenarios"]
        .as_array()
        .unwrap()
        .iter()
        .map(|scenario| scenario["id"].as_str().unwrap())
        .collect();
    assert_eq!(actual, required);
    assert!(assurance::parse_certification_receipt(json!({"contractVersion": 99})).is_err());
}

#[cfg(unix)]
#[test]
fn loads_workspace_config_and_runs_dependencies_before_dependents() {
    let fixture = tempfile::tempdir().unwrap();
    let root = fixture.path().join("packages");
    std::fs::create_dir(&root).unwrap();
    let path = fixture.path().join("workspace.json");
    std::fs::write(&path, json!({
        "root": "packages", "packages": [
            {"id": "verify", "command": "sh", "dependsOn": ["build"], "arguments": ["-c", "test -f built"]},
            {"id": "build", "command": "sh", "arguments": ["-c", "touch built"]}
        ]
    }).to_string()).unwrap();
    let config = assurance::load_workspace_config(path.to_str().unwrap().into()).unwrap();
    assert_eq!(config["root"], json!(root));
    let receipt = assurance::run_workspace(config).unwrap();
    assert_eq!(receipt["success"], true);
    assert_eq!(receipt["lanes"][0]["id"], "verify");
    assert_eq!(receipt["lanes"][0]["status"], "passed");
    let text = assurance::format_workspace_receipt(receipt.clone()).unwrap();
    assert_eq!(serde_json::from_str::<Value>(&text).unwrap(), receipt);
}

#[test]
fn cli_captures_help_versions_and_usage_errors() {
    let capture = Some(json!({"capture": true}));
    let version = cli::run_cli(vec!["--version".into()], capture.clone()).unwrap();
    assert_eq!(
        version,
        json!({"exitCode": 0, "stdout": format!("{}\n", tiacore_cli::VERSION), "stderr": ""})
    );
    let help = cli::run_cli(vec!["artifacts".into(), "--help".into()], capture.clone()).unwrap();
    assert_eq!(help["exitCode"], 0);
    assert!(help["stdout"].as_str().unwrap().contains("promote"));
    let error = cli::run_cli(vec!["--unknown-option".into()], capture).unwrap();
    assert_eq!(error["exitCode"], 1);
    assert_eq!(error["stdout"], "");
    assert!(error["stderr"]
        .as_str()
        .unwrap()
        .contains("--unknown-option"));
}

#[cfg(unix)]
#[test]
fn cli_passes_isolated_stdin_cwd_and_environment_to_runner() {
    let fixture = tempfile::tempdir().unwrap();
    let config = fixture.path().join("test-workspace.json");
    std::fs::write(&config, json!({"lanes": [{
        "id": "read", "command": "sh",
        "arguments": ["-c", r#"read -r input && printf '%s/%s\n' "$TIA_NAPI_FIXTURE" "$input" && printf 'runner stderr\n' >&2"#]
    }]}).to_string()).unwrap();
    let receipt = cli::run_cli(
        vec!["run".into(), "--config".into(), "test-workspace.json".into()],
        Some(json!({"cwd": fixture.path(), "env": {"TIA_NAPI_FIXTURE": "café"}, "stdin": "payload\n"})),
    )
    .unwrap();
    assert_eq!(receipt["exitCode"], 0);
    assert!(receipt["stdout"]
        .as_str()
        .unwrap()
        .starts_with("café/payload\n"));
    assert_eq!(receipt["stderr"], "runner stderr\n");
    assert_ne!(std::env::current_dir().unwrap(), fixture.path());
    assert_ne!(
        std::env::var("TIA_NAPI_FIXTURE").ok().as_deref(),
        Some("café")
    );
}
