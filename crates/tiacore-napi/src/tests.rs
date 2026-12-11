use serde_json::{json, Value};
use tiacore_wire::TiaError;

use crate::{artifacts, core, engine, native_error, store, wire};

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
