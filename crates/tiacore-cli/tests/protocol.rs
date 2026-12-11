mod common;

use common::{invoke, read, root, write};
use serde_json::{json, Value};

const CANONICAL: &str =
    include_str!("../../../docs/protocol/conformance/protocol/v1/canonicalization.json");
const PLANS: &str = include_str!("../../../docs/protocol/conformance/protocol/v1/plans.json");

#[test]
fn validates_canonicalizes_and_inspects_real_protocol_fixtures() {
    let root = root();
    let fixture: Value = serde_json::from_str(CANONICAL).unwrap();
    write(root.path(), "graph.json", &fixture["input"]);
    for args in [
        &["doctor", "--graph", "graph.json"][..],
        &["protocol", "validate", "--graph=graph.json"][..],
    ] {
        let result = invoke(root.path(), args);
        result.ok();
        assert_eq!(
            result.json(),
            json!({"ok":true,"protocolVersion":1,"suites":2})
        );
    }
    let canonical = invoke(
        root.path(),
        &[
            "protocol",
            "canonicalize",
            "--graph",
            "graph.json",
            "--output",
            "reports/canonical.json",
        ],
    );
    canonical.ok();
    assert!(canonical.stdout.is_empty());
    assert_eq!(
        read(root.path(), "reports/canonical.json"),
        fixture["expected"]
    );
    let inspected = invoke(root.path(), &["inspect", "--graph", "graph.json"]);
    inspected.ok();
    assert_eq!(
        inspected.json(),
        json!({
            "adapters": ["example"], "complete": true, "environmentFingerprint": "node-24",
            "fingerprint": "project-v1", "observations": 2, "protocolVersion": 1, "suites": 2,
        })
    );
    let merged = invoke(
        root.path(),
        &[
            "protocol",
            "merge",
            "--graph",
            "graph.json",
            "--graph=reports/canonical.json",
        ],
    );
    merged.ok();
    assert_eq!(merged.json(), fixture["expected"]);
}

#[test]
fn plans_from_the_published_protocol_vectors() {
    let root = root();
    let fixture: Value = serde_json::from_str(PLANS).unwrap();
    write(root.path(), "graph.json", &fixture["graph"]);
    write(root.path(), "catalog.json", &fixture["catalog"]);
    for vector in fixture["vectors"].as_array().unwrap() {
        write(
            root.path(),
            "changes.json",
            &json!({"files": vector["changes"]}),
        );
        let mut args = vec![
            "protocol",
            "plan",
            "--catalog",
            "catalog.json",
            "--changes",
            "changes.json",
            "--graph",
            "graph.json",
            "--environment-fingerprint",
            vector["environmentFingerprint"].as_str().unwrap(),
            "--fingerprint",
            vector["fingerprint"].as_str().unwrap(),
            "--output",
            "out/plan.json",
        ];
        if let Some(policy) = vector.get("policy") {
            write(root.path(), "policy.json", policy);
            args.extend(["--policy", "policy.json"]);
        }
        let result = invoke(root.path(), &args);
        result.ok();
        assert!(result.stdout.is_empty());
        assert_eq!(
            read(root.path(), "out/plan.json"),
            vector["expected"],
            "{}",
            vector["name"]
        );
    }
    write(root.path(), "policy.json", &json!({"forceFull": "yes"}));
    let invalid = invoke(
        root.path(),
        &[
            "plan",
            "--catalog",
            "catalog.json",
            "--changes",
            "changes.json",
            "--environment-fingerprint",
            "node-24",
            "--fingerprint",
            "project-v1",
            "--policy",
            "policy.json",
        ],
    );
    assert_eq!(invalid.code, 1);
    assert_eq!(
        invalid.stderr,
        "TIA execution policy forceFull Expected boolean\n"
    );
    assert!(invalid.stdout.is_empty());
}

#[test]
fn rejects_an_invalid_graph_and_names_missing_inputs() {
    let root = root();
    write(root.path(), "graph.json", &json!({"protocolVersion": 0}));
    let invalid = invoke(
        root.path(),
        &["protocol", "validate", "--graph", "graph.json"],
    );
    assert_eq!(invalid.code, 1);
    assert!(invalid.stdout.is_empty());
    assert!(invalid.stderr.contains("TIA impact graph"));
    let missing = invoke(root.path(), &["doctor", "--graph", "missing.json"]);
    assert_eq!(missing.code, 1);
    assert!(missing.stdout.is_empty());
    assert!(missing.stderr.starts_with("ENOENT"));
}
