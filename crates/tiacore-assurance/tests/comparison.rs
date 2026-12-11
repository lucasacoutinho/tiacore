mod support;

use serde_json::{json, Value};
use support::{protocol, runtime};
use tiacore_assurance::verify::{
    compare::compare_verification_snapshots, protocol_compare::compare_protocol_snapshots,
    snapshot_read::read_snapshot,
};
use tiacore_wire::verification::{
    TiaCoverageCounterKind, TiaPhaseSnapshot, TiaVerificationIssueCode as Code,
    TiaVerificationPhase::{Full, Selective},
    TiaVerificationRunnerResult, VerificationUnit,
};

fn runtime_compare(selective: &Value, full: &Value) -> TiaVerificationRunnerResult {
    let Some(TiaPhaseSnapshot::Runtime(selective)) = read_snapshot(selective, Selective) else {
        panic!("invalid selective runtime fixture");
    };
    let Some(TiaPhaseSnapshot::Runtime(full)) = read_snapshot(full, Full) else {
        panic!("invalid full runtime fixture");
    };
    compare_verification_snapshots(&selective, &full)
}

fn protocol_compare(selective: &Value, full: &Value) -> TiaVerificationRunnerResult {
    let Some(TiaPhaseSnapshot::Protocol(selective)) = read_snapshot(selective, Selective) else {
        panic!("invalid selective protocol fixture");
    };
    let Some(TiaPhaseSnapshot::Protocol(full)) = read_snapshot(full, Full) else {
        panic!("invalid full protocol fixture");
    };
    compare_protocol_snapshots(&selective, &full)
}

fn codes(result: &TiaVerificationRunnerResult) -> Vec<Code> {
    result.issues.iter().map(|issue| issue.code).collect()
}

#[test]
fn runtime_clean_match_ignores_duration_and_reports_null_precision() {
    let selective = runtime(Selective);
    let mut full = runtime(Full);
    full["graph"]["results"]["case"]["duration"] = json!(4.5);
    let result = runtime_compare(&selective, &full);
    assert!(result.verified);
    assert_eq!(
        serde_json::to_value(result).unwrap(),
        json!({
            "issues": [], "runner": "vitest:fixture",
            "selection": {
                "changedFiles": [], "executedTestIds": [], "expectedTestIds": [],
                "falseNegativeRate": 0.0, "missedTestIds": [], "precision": null, "unnecessaryTestIds": []
            },
            "verified": true
        })
    );
}

#[test]
fn runtime_reports_an_omitted_failure_even_with_identical_cached_outcomes() {
    let mut selective = runtime(Selective);
    let mut full = runtime(Full);
    for snapshot in [&mut selective, &mut full] {
        snapshot["graph"]["results"]["case"]["state"] = json!("failed");
    }
    let result = runtime_compare(&selective, &full);
    assert!(!result.verified);
    assert_eq!(codes(&result), [Code::SelectionMiss, Code::OutcomeMismatch]);
    assert_eq!(
        result.issues[1].message,
        "selective phase missed failures: case"
    );

    full["executedTestIds"] = json!([]);
    assert_eq!(
        codes(&runtime_compare(&selective, &full)),
        [Code::SelectionMiss]
    );

    full["executedTestIds"] = json!(["case"]);
    selective["executedTestIds"] = json!(["case"]);
    assert!(runtime_compare(&selective, &full).verified);
}

#[test]
fn runtime_compares_dependency_paths_independent_of_their_order() {
    let mut selective = runtime(Selective);
    selective["graph"]["edges"]["test/example.test.ts"]
        .as_array_mut()
        .unwrap()
        .reverse();
    selective["graph"]["testEdges"]["case"]["files"]
        .as_array_mut()
        .unwrap()
        .reverse();
    assert!(runtime_compare(&selective, &runtime(Full)).verified);
}

#[test]
fn runtime_preserves_removed_dependencies_from_baseline_evidence() {
    let mut selective = runtime(Selective);
    let mut full = runtime(Full);
    for snapshot in [&mut selective, &mut full] {
        snapshot["graph"]["results"]["other"] = json!({
            "file": "test/other.test.ts",
            "fullName": "other",
            "id": "other",
            "state": "passed",
        });
        snapshot["graph"]["edges"]["test/example.test.ts"] = json!(["test/example.test.ts"]);
        snapshot["graph"]["edges"]["test/other.test.ts"] =
            json!(["src/other.ts", "test/other.test.ts"]);
        snapshot["graph"]["testEdges"]["case"]["files"] = json!(["test/example.test.ts"]);
        snapshot["graph"]["testEdges"]["other"] = json!({
            "file": "test/other.test.ts",
            "files": ["src/other.ts", "test/other.test.ts"],
        });
    }
    selective["baseline"] = json!({
        "edges": {
            "test/example.test.ts": ["src/example.ts", "test/example.test.ts"],
            "test/other.test.ts": ["src/other.ts", "test/other.test.ts"],
        },
        "testEdges": {
            "case": {
                "file": "test/example.test.ts",
                "files": ["src/example.ts", "test/example.test.ts"],
            },
            "other": {
                "file": "test/other.test.ts",
                "files": ["src/other.ts", "test/other.test.ts"],
            },
        },
    });
    selective["plan"]["changedFiles"] = json!(["src/example.ts", "test/example.test.ts"]);
    selective["executedTestIds"] = json!(["case"]);
    full["executedTestIds"] = json!(["case", "other"]);

    let result = runtime_compare(&selective, &full);
    assert!(result.verified, "{:?}", result.issues);
    let selection = result.selection.unwrap();
    assert_eq!(selection.expected_test_ids, ["case"]);
    assert!(selection.missed_test_ids.is_empty());
    assert!(selection.unnecessary_test_ids.is_empty());
}

#[test]
fn runtime_missed_cases_follow_both_graphs_and_strict_planning() {
    for change in ["src/example.ts", "src/unknown.ts", "package.json"] {
        let mut selective = runtime(Selective);
        selective["plan"]["changedFiles"] = json!([change]);
        selective["plan"]["affectedTestIds"] = json!(["invented"]);
        let result = runtime_compare(&selective, &runtime(Full));
        assert_eq!(codes(&result), [Code::SelectionMiss], "{change}");
        assert_eq!(result.selection.unwrap().missed_test_ids, ["case"]);
        assert_eq!(
            result.issues[0].message,
            "selective phase missed 1 required test: case"
        );
    }
    let mut selective = runtime(Selective);
    selective["plan"]["changedFiles"] = json!(["test/deleted.test.ts"]);
    assert!(runtime_compare(&selective, &runtime(Full)).verified);
    for change in ["src/lazy.ts", "src/removed.ts"] {
        let left = runtime(Selective);
        let right = runtime(Full);
        let (mut selective, mut full) = (left, right);
        selective["plan"]["changedFiles"] = json!([change]);
        let graph = if change.contains("lazy") {
            &mut full
        } else {
            &mut selective
        };
        graph["graph"]["edges"]["test/example.test.ts"]
            .as_array_mut()
            .unwrap()
            .push(json!(change));
        graph["graph"]["testEdges"]["case"]["files"]
            .as_array_mut()
            .unwrap()
            .push(json!(change));
        let result = runtime_compare(&selective, &full);
        assert_eq!(
            codes(&result),
            [Code::SelectionMiss, Code::DependencyMismatch]
        );
    }
}

#[test]
fn runtime_records_every_guard_in_order() {
    let mut selective = runtime(Selective);
    let mut full = runtime(Full);
    selective["plan"]["wholeTestFiles"] = json!(["test/example.test.ts"]);
    selective["graph"]["complete"] = json!(false);
    full["graph"]["complete"] = json!(false);
    full["graph"]["coverageComplete"] = json!(false);
    full["graph"]["results"]["case"]["state"] = json!("failed");
    full["graph"]["testEdges"]["case"]["files"] = json!([]);
    let result = runtime_compare(&selective, &full);
    assert!(!result.verified);
    assert_eq!(
        codes(&result),
        [
            Code::SelectionMiss,
            Code::IncompleteGraph,
            Code::IncompleteGraph,
            Code::OutcomeMismatch,
            Code::DependencyMismatch,
            Code::CoverageMismatch,
        ]
    );
    assert_eq!(
        result.issues.last().unwrap().differences.as_deref(),
        Some([].as_slice())
    );
}

#[test]
fn runtime_reruns_failed_selective_tests_and_excludes_nonrunnable_ids() {
    let mut selective = runtime(Selective);
    let mut full = runtime(Full);
    for graph in [&mut selective["graph"], &mut full["graph"]] {
        graph["results"]["skipped"] = json!({"id":"skipped","state":"skipped","file":"test/example.test.ts","fullName":"skipped"});
        graph["results"]["other"] =
            json!({"id":"other","state":"passed","file":"test/example.test.ts","fullName":"other"});
        graph["results"]["module:test/c.test.ts"] = json!({"id":"module:test/c.test.ts","state":"failed","file":"test/c.test.ts","fullName":"load error"});
        graph["results"]["case"]["state"] = json!("failed");
    }
    selective["executedTestIds"] = json!(["case", "skipped", "gone", "module:test/c.test.ts"]);
    let result = runtime_compare(&selective, &full);
    let selection = result.selection.unwrap();
    assert_eq!(selection.expected_test_ids, ["case", "other"]);
    assert_eq!(selection.executed_test_ids, ["case"]);
    assert_eq!(selection.missed_test_ids, ["other"]);
}

fn add_coverage(value: &mut Value, branch: i32, count: i32, map: &str) {
    let graph = &mut value["graph"];
    graph["coverageMaps"][map] = json!({
        "b": {}, "branchMap": {}, "f": {}, "fnMap": {}, "s": {}, "statementMap": {}
    });
    for file in ["t3", "t2", "t1"] {
        graph["collectionCoverage"][file]["src/lib.ts"] =
            json!({"b":{"0":[branch,0]},"f":{"0":count},"s":{"0":count},"map":map});
    }
}

#[test]
fn runtime_coverage_compares_hits_and_caps_ordered_differences() {
    let mut selective = runtime(Selective);
    let mut full = runtime(Full);
    add_coverage(&mut selective, 1, 1, "map");
    add_coverage(&mut full, 3, 300, "map");
    full["graph"]["testCoverage"]["case"] = json!({
        "src/lib.ts": {"b": {}, "f": {}, "s": {"0": 0}, "map": "map"}
    });
    assert!(runtime_compare(&selective, &full).verified);
    add_coverage(&mut full, 0, 0, "map");
    let result = runtime_compare(&selective, &full);
    let differences = result.issues[0].differences.as_ref().unwrap();
    assert_eq!(codes(&result), [Code::CoverageMismatch]);
    assert_eq!(differences.len(), 8);
    assert_eq!(differences[0].kind, TiaCoverageCounterKind::Branch);
    assert_eq!(differences[0].test_file, "t1");
    assert_eq!(differences[7].kind, TiaCoverageCounterKind::Function);
    assert_eq!(differences[7].test_file, "t3");
    assert!(differences
        .iter()
        .all(|difference| difference.source_file == "src/lib.ts"));

    add_coverage(&mut full, 1, 1, "different-map");
    let result = runtime_compare(&selective, &full);
    assert_eq!(codes(&result), [Code::CoverageMismatch]);
    assert_eq!(result.issues[0].differences, Some(vec![]));
    selective["graph"]["coverageComplete"] = json!(false);
    full["graph"]["coverageComplete"] = json!(false);
    assert!(runtime_compare(&selective, &full).verified);
}

#[test]
fn protocol_catches_missed_and_unselected_failing_suites() {
    let mut selective = protocol(Selective);
    let mut full = protocol(Full);
    let result = protocol_compare(&selective, &full);
    assert!(result.verified);
    assert_eq!(result.unit, Some(VerificationUnit::Suite));
    assert_eq!(result.selection.unwrap().expected_test_ids, ["a"]);

    full["suiteOutcomes"]["b"] = json!("failed");
    let result = protocol_compare(&selective, &full);
    assert!(!result.verified);
    assert_eq!(codes(&result), [Code::OutcomeMismatch]);
    assert_eq!(
        result.issues[0].message,
        "selective phase missed failures: b"
    );
    assert!(result.selection.unwrap().missed_test_ids.is_empty());
    full["suiteOutcomes"]["b"] = json!("passed");

    selective["executedTestIds"] = json!([]);
    let result = protocol_compare(&selective, &full);
    assert_eq!(codes(&result), [Code::SelectionMiss]);
    assert_eq!(result.selection.unwrap().missed_test_ids, ["a"]);
}

#[test]
fn protocol_compares_permuted_dependency_evidence() {
    let mut fixture = protocol(Full);
    fixture["graph"]["suites"].as_array_mut().unwrap().push(json!({
        "adapter": "k6", "file": "tests/c.js", "id": "c", "project": "test", "dependsOn": ["a", "b"],
    }));
    fixture["graph"]["observations"]
        .as_array_mut()
        .unwrap()
        .push(json!({
            "confidence": "exact", "kind": "import", "source": "src/c.js", "suiteId": "c",
        }));
    fixture["plan"]["selected"] = json!(["a", "b", "c"]);
    fixture["executedTestIds"] = json!(["a", "b", "c"]);
    fixture["suiteOutcomes"]["c"] = json!("passed");
    let Some(TiaPhaseSnapshot::Protocol(full)) = read_snapshot(&fixture, Full) else {
        panic!("invalid full protocol fixture");
    };
    let mut selective = full.clone();
    selective.phase = Selective;
    selective.graph.suites[2]
        .depends_on
        .as_mut()
        .unwrap()
        .reverse();
    selective.graph.suites.reverse();
    selective.graph.observations.reverse();
    assert!(compare_protocol_snapshots(&selective, &full).verified);
}

#[test]
fn protocol_rejects_unknown_and_missing_outcomes_but_verifies_matching_failures() {
    let mut selective = protocol(Selective);
    let mut full = protocol(Full);
    full["suiteOutcomes"]["a"] = json!("unknown");
    selective["suiteOutcomes"]["a"] = json!("unknown");
    assert_eq!(
        codes(&protocol_compare(&selective, &full)),
        [Code::OutcomeMismatch]
    );
    full["suiteOutcomes"]["a"] = json!("failed");
    selective["suiteOutcomes"] = json!({});
    assert_eq!(
        codes(&protocol_compare(&selective, &full)),
        [Code::OutcomeMismatch]
    );
    selective["suiteOutcomes"]["a"] = json!("failed");
    assert!(protocol_compare(&selective, &full).verified);
}

#[test]
fn protocol_checks_full_scope_and_dependency_evidence() {
    let selective = protocol(Selective);
    let mut full = protocol(Full);
    full["executedTestIds"] = json!(["a"]);
    let result = protocol_compare(&selective, &full);
    assert_eq!(codes(&result), [Code::IncompleteGraph]);
    assert_eq!(
        result.issues[0].message,
        "full phase did not run 1 suite of its plan: b"
    );

    full["plan"]["selected"] = json!(["a"]);
    let mut selective = selective;
    selective["plan"]["cached"] = json!([]);
    assert!(protocol_compare(&selective, &full).verified);

    full["graph"]["complete"] = json!(false);
    full["graph"]["observations"] = json!([]);
    assert_eq!(
        codes(&protocol_compare(&selective, &full)),
        [Code::IncompleteGraph, Code::DependencyMismatch]
    );
}

#[test]
fn protocol_uses_union_of_evidence_and_closes_prerequisites() {
    let mut selective = protocol(Selective);
    let mut full = protocol(Full);
    for graph in [&mut selective["graph"], &mut full["graph"]] {
        graph["suites"][0]["dependsOn"] = json!(["b"]);
    }
    full["graph"]["observations"] = json!([]);
    let result = protocol_compare(&selective, &full);
    assert_eq!(
        codes(&result),
        [Code::SelectionMiss, Code::DependencyMismatch]
    );
    let selection = result.selection.unwrap();
    assert_eq!(selection.expected_test_ids, ["a", "b"]);
    assert_eq!(selection.missed_test_ids, ["b"]);
}

#[test]
fn snapshot_reader_validates_graphs_plans_kinds_and_phases() {
    let baseline = protocol(Selective);
    assert!(read_snapshot(&baseline, Full).is_none());
    for (field, bad) in [
        ("/phase", json!("unknown")),
        ("/kind", json!("other")),
        ("/runner", json!("")),
        ("/graph/protocolVersion", json!(2)),
        ("/plan/mode", json!("record")),
        ("/suiteOutcomes/a", json!("skipped")),
    ] {
        let mut value = baseline.clone();
        *value.pointer_mut(field).unwrap() = bad;
        assert!(read_snapshot(&value, Selective).is_none(), "{field}");
    }

    let mut baseline = runtime(Full);
    baseline["kind"] = json!("runtime");
    baseline["graph"]["schema"] = json!(3);
    baseline["graph"]["collectionCoverage"]["t"]["src/a"] = json!({
        "b": {}, "f": {}, "s": {"0": 8}, "branchMap": {}, "fnMap": {}, "statementMap": {}
    });
    let Some(TiaPhaseSnapshot::Runtime(snapshot)) = read_snapshot(&baseline, Full) else {
        panic!("portable runtime graph was rejected");
    };
    let hit = &snapshot.graph.collection_coverage["t"]["src/a"];
    assert_eq!(hit.s["0"], 8);
    assert!(snapshot.graph.coverage_maps.contains_key(&hit.map));
}
