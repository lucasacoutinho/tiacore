use std::{fs, path::Path};

use serde_json::{json, Value};
use tiacore_assurance::certify::{
    certify_adapter_receipt,
    execute::{run_certification, run_certification_with_catalog},
    execute_adapter_certification,
    parse::{certify_adapter_receipt_with_catalog, parse_adapter_certification_receipt},
    spec::{load_executable_spec, load_scenario_catalog},
    TiaExecutableCertificationOptions, TiaExecutableScenario,
};
use tiacore_wire::{
    conformance::{
        TiaAdapterCapabilityLevel as Level, TiaAdapterFeature as Feature, TiaAdapterRunner,
        TiaAdapterSelectionGranularity as Granularity, TIA_ADAPTER_CONFORMANCE_SCENARIOS,
    },
    protocol::TiaImpactPlanMode,
};

fn options(root: &Path) -> TiaExecutableCertificationOptions {
    TiaExecutableCertificationOptions {
        adapter: "test-adapter".into(),
        capability_level: Level::StaticImpact,
        features: None,
        root: Some(root.to_string_lossy().into()),
        runner: TiaAdapterRunner {
            name: "fixture".into(),
            version: "1.0.0".into(),
        },
        scenarios: Vec::new(),
        selection_granularity: Granularity::TestFile,
        source_revision: "0123456789abcdef".into(),
    }
}

fn shell(id: &str, code: &str) -> TiaExecutableScenario {
    TiaExecutableScenario {
        arguments: Some(vec!["-c".into(), code.into()]),
        assertions: None,
        command: "/bin/sh".into(),
        cwd: None,
        environment: None,
        fixture: format!("fixtures/{id}"),
        id: id.into(),
        timeout_ms: None,
    }
}

#[test]
fn built_in_catalog_matches_wire_contract_and_capability_scope() {
    let catalog = load_scenario_catalog(None).unwrap();
    assert_eq!(
        serde_json::to_value(catalog.scenarios()).unwrap(),
        serde_json::to_value(TIA_ADAPTER_CONFORMANCE_SCENARIOS).unwrap()
    );
    assert_eq!(catalog.required_ids(Level::StaticImpact, &[]).len(), 9);
    assert_eq!(catalog.required_ids(Level::ObservedFileTia, &[]).len(), 11);
    assert_eq!(catalog.required_ids(Level::RuntimeTia, &[]).len(), 12);
    let ids = catalog.required_ids(
        Level::RuntimeTia,
        &[Feature::Worktrees, Feature::CachedOutcomes],
    );
    assert_eq!(ids.len(), 14);
    assert!(ids.contains(&"cached-outcomes-replayed".into()));
    assert!(ids.contains(&"worktree-ancestry-safe".into()));
}

fn published_receipt() -> Value {
    let catalog = load_scenario_catalog(None).unwrap();
    let scenarios: Vec<_> = catalog
        .required_ids(Level::StaticImpact, &[])
        .into_iter()
        .rev()
        .map(|id| json!({"id":id,"evidence":{"fixture":"fixture","assertions":1},"passed":true}))
        .collect();
    json!({
        "adapter":" static ", "capabilityLevel":"static-impact", "contractVersion":1,
        "environment":{"architecture":"x64","operatingSystem":"linux"}, "features":[],
        "generatedAt":"2026-07-31T00:00:00.000Z", "protocolVersion":1,
        "runner":{"name":"fixture","version":"1.0.0"}, "scenarios":scenarios,
        "selectionGranularity":"test-file", "sourceRevision":"revision"
    })
}

#[test]
fn receipt_parser_validates_canonical_shape_and_judges_evidence() {
    let receipt = published_receipt();
    let parsed = parse_adapter_certification_receipt(&receipt).unwrap();
    assert_eq!(parsed.adapter, " static ");
    assert_eq!(parsed.scenarios[0].id, "affected-selective");
    assert_eq!(
        certify_adapter_receipt(&receipt).unwrap().passed_scenarios,
        9
    );
    for (field, replacement) in [
        ("/adapter", json!(" ")),
        ("/contractVersion", json!(2)),
        ("/features", json!(["parallelism", "parallelism"])),
        ("/generatedAt", json!("soon")),
        ("/environment", json!(["x64", "linux"])),
        ("/capabilityLevel", json!("runtime-tia")),
        ("/scenarios/0/evidence/assertions", json!(-1)),
        ("/scenarios/0/id", json!("unknown")),
    ] {
        let mut broken = receipt.clone();
        *broken.pointer_mut(field).unwrap() = replacement;
        assert!(
            parse_adapter_certification_receipt(&broken).is_err(),
            "{field}"
        );
    }
    let mut broken = receipt.clone();
    broken["scenarios"][0]["evidence"]["command"] = Value::Null;
    assert!(parse_adapter_certification_receipt(&broken).is_err());
    broken["scenarios"][0]["evidence"]
        .as_object_mut()
        .unwrap()
        .remove("command");
    broken["scenarios"][0]["evidence"]["assertions"] = json!(0);
    assert!(certify_adapter_receipt(&broken)
        .unwrap_err()
        .to_string()
        .contains("has no assertions"));
    broken["scenarios"][0]["passed"] = json!(false);
    assert!(certify_adapter_receipt(&broken)
        .unwrap_err()
        .to_string()
        .contains("failed scenarios"));
    broken["features"] = json!(["worktrees"]);
    assert!(certify_adapter_receipt(&broken)
        .unwrap_err()
        .to_string()
        .contains("missing scenarios: worktree-ancestry-safe"));
}

#[cfg(unix)]
#[test]
fn real_adapter_script_runs_all_applicable_scenarios_and_cannot_forge_plan_or_graph() {
    let root = tempfile::tempdir().unwrap();
    let mut options = options(root.path());
    let catalog = load_scenario_catalog(None).unwrap();
    for id in catalog.required_ids(Level::StaticImpact, &[]) {
        let definition = catalog
            .scenarios()
            .iter()
            .find(|scenario| scenario.id == id)
            .unwrap();
        let input = definition.planner_input();
        let plan = input.plan().unwrap();
        let mode = match id.as_str() {
            "no-change-skip" => TiaImpactPlanMode::Skip,
            "affected-selective" | "cross-platform-paths" | "resource-locks" => {
                TiaImpactPlanMode::Selective
            }
            _ => TiaImpactPlanMode::Full,
        };
        assert_eq!(plan.mode, mode, "{id}");
        if id == "resource-locks" {
            assert_eq!(plan.resource_locks, ["device"]);
        }
        if id == "cross-platform-paths" {
            assert_eq!(plan.changed_files, ["src/a.js"]);
        }
        let evidence = json!({"graph": input.expected_graph, "plan": plan});
        fs::write(root.path().join(format!("{id}.json")), evidence.to_string()).unwrap();
        options.scenarios.push(shell(
            &id,
            r#"
set -eu
test -s "$TIA_CERTIFICATION_SCENARIO_PATH"
test "$TIA_CERTIFICATION_FIXTURE" = "fixtures/$TIA_CERTIFICATION_SCENARIO"
cat "$TIA_CERTIFICATION_SCENARIO.json"
"#,
        ));
    }
    let spec = root.path().join("certify.json");
    fs::write(&spec, serde_json::to_vec(&options).unwrap()).unwrap();
    let options = load_executable_spec(&spec).unwrap();
    let result = execute_adapter_certification(&options).unwrap();
    assert_eq!(result.scenarios.len(), 9);
    assert_eq!(
        certify_adapter_receipt(&serde_json::to_value(&result).unwrap())
            .unwrap()
            .passed_scenarios,
        9
    );

    let path = root.path().join("affected-selective.json");
    let mut evidence: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    evidence["plan"]["selected"] = json!(["b"]);
    fs::write(&path, evidence.to_string()).unwrap();
    let path = root.path().join("baseline-full.json");
    let mut evidence: Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    evidence["graph"]["observations"][0]["suiteId"] = json!("missing");
    fs::write(&path, evidence.to_string()).unwrap();
    let result = run_certification(&options).unwrap();
    assert_eq!(result.diagnoses.len(), 2);
    assert!(result.diagnoses["affected-selective"].contains("differs from the engine plan"));
    assert!(result.diagnoses["baseline-full"].contains("unknown suite"));
    assert!(!result.receipt.scenarios[0].passed);
    assert!(certify_adapter_receipt(&serde_json::to_value(&result.receipt).unwrap()).is_err());
}

#[cfg(unix)]
#[test]
fn custom_scenario_file_supplies_a_trusted_planner_input() {
    let root = tempfile::tempdir().unwrap();
    let catalog = load_scenario_catalog(None).unwrap();
    let input = catalog.scenarios()[0].planner_input();
    let custom_catalog = root.path().join("scenarios.json");
    fs::write(
        &custom_catalog,
        json!({
            "contractVersion":1, "scenarios":[{"id":"custom","input":input}]
        })
        .to_string(),
    )
    .unwrap();
    let catalog = load_scenario_catalog(Some(&custom_catalog)).unwrap();
    fs::write(
        root.path().join("custom.json"),
        json!({
            "graph":input.expected_graph, "plan":input.plan().unwrap()
        })
        .to_string(),
    )
    .unwrap();
    let mut options = options(root.path());
    options.scenarios.push(shell("custom", "cat custom.json"));
    let result = run_certification_with_catalog(&options, &catalog).unwrap();
    assert!(result.diagnoses.is_empty());
    assert_eq!(
        certify_adapter_receipt_with_catalog(
            &serde_json::to_value(&result.receipt).unwrap(),
            &catalog
        )
        .unwrap()
        .required_scenarios,
        ["custom"]
    );
}

#[cfg(unix)]
#[test]
fn certification_reports_bad_output_exit_timeout_and_overflow_and_preflights_every_timeout() {
    let root = tempfile::tempdir().unwrap();
    let mut options = options(root.path());
    options.scenarios = vec![
        shell("baseline-full", "printf 'not json'"),
        shell(
            "no-change-skip",
            "printf '\\033[31mfixture refused\\033[0m\\n' >&2; exit 3",
        ),
        shell("affected-selective", "sleep 4"),
        shell("unknown-change-full", "head -c 1048577 /dev/zero"),
    ];
    options.scenarios[2].timeout_ms = Some(30.0);
    let result = run_certification(&options).unwrap();
    assert_eq!(result.diagnoses.len(), 4);
    assert!(result.diagnoses["baseline-full"].contains("did not emit JSON"));
    assert_eq!(
        result.diagnoses["no-change-skip"],
        "exited with code 3: fixture refused"
    );
    assert_eq!(
        result.diagnoses["affected-selective"],
        "timed out after 30 ms"
    );
    assert!(result.diagnoses["unknown-change-full"].contains("wrote more than 1048576 bytes"));
    assert!(result
        .receipt
        .scenarios
        .iter()
        .all(|scenario| !scenario.passed));

    options.scenarios[0] = shell("baseline-full", "touch marker");
    options.scenarios[3].timeout_ms = Some(0.0);
    assert!(run_certification(&options)
        .unwrap_err()
        .to_string()
        .contains("invalid timeout"));
    assert!(!root.path().join("marker").exists());

    options.scenarios = vec![shell("baseline-full", "true")];
    options.scenarios[0].command = root.path().join("missing").to_string_lossy().into();
    assert!(run_certification(&options).is_err());
}
