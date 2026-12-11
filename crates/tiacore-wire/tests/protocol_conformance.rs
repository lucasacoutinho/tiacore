use serde_json::{json, Value};
use tiacore_wire::{
    canonical::{canonical_graph, canonical_json_string},
    protocol::{
        decode_impact_graph_for_plan, parse_artifact_envelope, parse_impact_graph,
        TIA_PROTOCOL_LIMITS, TIA_PROTOCOL_VERSION,
    },
    TiaError,
};

const CANONICALIZATION: &str =
    include_str!("../../../docs/protocol/conformance/protocol/v1/canonicalization.json");
const INVALID_GRAPHS: &str =
    include_str!("../../../docs/protocol/conformance/protocol/v1/invalid-graphs.json");
const PLANS: &str = include_str!("../../../docs/protocol/conformance/protocol/v1/plans.json");
const GENERATED_PLANS: &str =
    include_str!("../../../docs/protocol/conformance/protocol/v1/generated-plans.json");

fn fixture(contents: &str) -> Value {
    let value: Value = serde_json::from_str(contents).unwrap();
    assert_eq!(value["protocolVersion"], TIA_PROTOCOL_VERSION);
    value
}

#[test]
fn canonicalization_matches_the_protocol_vector_byte_for_byte() {
    // JSON.stringify of the fixture's expected object with recursively sorted keys.
    const EXPECTED_BYTES: &str = concat!(
        r#"{"complete":true,"environmentFingerprint":"node-24","fingerprint":"project-v1","#,
        r#""invalidators":[{"pattern":"a/**","reason":"a changed"},{"pattern":"z/**","reason":"z changed"}],"#,
        r#""knownSources":["docs/CHANGELOG.md","docs/README.md"],"observations":["#,
        r#"{"confidence":"exact","kind":"import","source":"src/a.ts","suiteId":"suite:a"},"#,
        r#"{"confidence":"observed","kind":"executed","source":"src/b.ts","suiteId":"suite:b"}],"#,
        r#""protocolVersion":1,"suites":[{"adapter":"example","file":"test/a.test.ts","id":"suite:a","project":"example"},"#,
        r#"{"adapter":"example","dependsOn":["suite:a"],"file":"test/b.test.ts","id":"suite:b","project":"example","#,
        r#""resourceLocks":["browser","database"],"tags":["e2e","slow"]}]}"#,
    );
    let vector = fixture(CANONICALIZATION);
    assert_eq!(
        serde_json::from_str::<Value>(EXPECTED_BYTES).unwrap(),
        vector["expected"]
    );
    let parsed = serde_json::to_value(parse_impact_graph(&vector["input"]).unwrap()).unwrap();
    assert_eq!(parsed, vector["expected"]);
    assert_eq!(
        canonical_json_string(&parsed).as_bytes(),
        EXPECTED_BYTES.as_bytes()
    );
}

#[test]
fn invalid_graphs_are_rejected_with_the_fixture_diagnostic() {
    let fixture = fixture(INVALID_GRAPHS);
    for vector in fixture["vectors"].as_array().unwrap() {
        let name = vector["name"].as_str().unwrap();
        let expected = vector["errorIncludes"].as_str().unwrap();
        let error = parse_impact_graph(&vector["graph"]).expect_err(name);
        assert!(matches!(error, TiaError::Invalid(_)));
        assert!(error.to_string().contains(expected), "{name}: {error}");
    }
}

fn assert_valid_graph(name: &str, graph: &Value) {
    let canonical = parse_impact_graph(graph).unwrap_or_else(|error| panic!("{name}: {error}"));
    let planning =
        decode_impact_graph_for_plan(graph).unwrap_or_else(|error| panic!("{name}: {error}"));
    assert_eq!(canonical_graph(planning), canonical, "{name}");
}

#[test]
fn both_decoders_match_typescript_on_every_plan_graph() {
    // The planner can skip graph decoding after a catalog, policy, or changes check.
    // Both direct TypeScript decoders reject these otherwise unmarked cases.
    const UNMARKED_INVALID_CASES: &[&str] = &[
        "generated 066",
        "generated 082",
        "generated 127",
        "generated 175",
        "generated 271",
        "generated 369",
        "generated 383",
    ];
    let plans = fixture(PLANS);
    for vector in plans["vectors"].as_array().unwrap() {
        assert_valid_graph(vector["name"].as_str().unwrap(), &plans["graph"]);
    }
    let generated = fixture(GENERATED_PLANS);
    for vector in generated["cases"].as_array().unwrap() {
        let name = vector["name"].as_str().unwrap();
        let graph = vector.get("graph").expect(name);
        if graph.is_null()
            || vector.get("expectedReasonPrefix").is_some()
            || UNMARKED_INVALID_CASES.contains(&name)
        {
            assert!(parse_impact_graph(graph).is_err(), "{name}");
            assert!(decode_impact_graph_for_plan(graph).is_err(), "{name}");
        } else {
            assert_valid_graph(name, graph);
        }
    }
}

#[test]
fn planning_sorts_only_invalidators_and_normalizes_paths() {
    let vector = fixture(CANONICALIZATION);
    let mut expected = vector["input"].clone();
    expected["invalidators"] = vector["expected"]["invalidators"].clone();
    expected["knownSources"][0] = json!("docs/README.md");
    expected["suites"][0]["file"] = json!("test/b.test.ts");
    expected["suites"][1]["file"] = json!("test/a.test.ts");
    expected["observations"][0]["source"] = json!("src/b.ts");
    expected["observations"][1]["source"] = json!("src/a.ts");
    let planning = decode_impact_graph_for_plan(&vector["input"]).unwrap();
    assert_eq!(serde_json::to_value(planning).unwrap(), expected);
}

fn graph() -> Value {
    fixture(CANONICALIZATION)["input"].clone()
}

#[test]
fn normalizes_before_duplicate_checks_and_rejects_dangling_dependencies() {
    for (path, replacement) in [
        ("/knownSources/1", json!("./docs/README.md")),
        (
            "/observations/1",
            json!({
                "source": "./src/b.ts", "kind": "executed", "confidence": "observed", "suiteId": "suite:b"
            }),
        ),
        (
            "/invalidators/1",
            json!({"pattern": "z/**", "reason": "z changed"}),
        ),
        ("/suites/1/id", json!("suite:b")),
        ("/suites/0/dependsOn", json!(["suite:a", "suite:a"])),
        ("/suites/0/resourceLocks", json!(["x", "x"])),
        ("/suites/0/tags", json!(["x", "x"])),
    ] {
        let mut value = graph();
        *value.pointer_mut(path).unwrap() = replacement;
        let error = parse_impact_graph(&value).unwrap_err();
        assert!(
            error.to_string().contains("duplicate values"),
            "{path}: {error}"
        );
    }

    let mut value = graph();
    value["suites"][0]["dependsOn"] = json!(["suite:missing"]);
    let error = parse_impact_graph(&value).unwrap_err();
    assert!(error
        .to_string()
        .contains("depends on unknown suite suite:missing"));
}

#[test]
fn applies_utf16_text_and_path_limits_and_rejects_bad_shapes() {
    let limits = TIA_PROTOCOL_LIMITS;
    let mut value = graph();
    value["fingerprint"] = json!("😀".repeat(limits.string_length / 2));
    value["environmentFingerprint"] = json!("");
    value["suites"][0]["file"] = json!("😀".repeat(limits.path_length / 2));
    assert!(parse_impact_graph(&value).is_ok());

    for (path, replacement) in [
        (
            "/fingerprint",
            json!("😀".repeat(limits.string_length / 2 + 1)),
        ),
        (
            "/environmentFingerprint",
            json!("😀".repeat(limits.string_length / 2 + 1)),
        ),
        (
            "/suites/0/file",
            json!("😀".repeat(limits.path_length / 2 + 1)),
        ),
        ("/fingerprint", json!("  \t\u{feff}")),
        ("/knownSources", Value::Null),
        ("/suites/0/dependsOn", Value::Null),
        (
            "/suites/0",
            json!(["example", "test/b.test.ts", "suite:b", "example"]),
        ),
        (
            "/observations/0",
            json!(["observed", "executed", "src/b.ts", "suite:b"]),
        ),
        ("/invalidators/0", json!(["z/**", "z changed"])),
        ("/observations/0/kind", json!("unknown")),
    ] {
        let mut value = value.clone();
        *value.pointer_mut(path).unwrap() = replacement;
        assert!(parse_impact_graph(&value).is_err(), "{path}");
    }
}

#[test]
fn rejects_all_oversized_protocol_collections() {
    let limits = TIA_PROTOCOL_LIMITS;
    for (field, limit) in [
        ("invalidators", limits.invalidators),
        ("knownSources", limits.known_sources),
        ("observations", limits.observations),
        ("suites", limits.suites),
    ] {
        let mut value = graph();
        value[field] = Value::Array(vec![Value::Null; limit + 1]);
        let error = parse_impact_graph(&value).unwrap_err();
        assert!(error
            .to_string()
            .contains(&format!("{field} exceeds the limit of {limit}")));
    }
    let mut value = graph();
    value["suites"][0]["tags"] = json!(vec!["tag"; limits.relations_per_suite + 1]);
    assert!(parse_impact_graph(&value)
        .unwrap_err()
        .to_string()
        .contains("tags exceeds the limit"));
}

#[test]
fn artifact_envelope_requires_strict_fields_and_one_based_partitions() {
    let mut value = json!({
        "adapter": "example",
        "artifactId": "artifact",
        "graph": graph(),
        "partition": { "group": "group", "index": 2.0, "total": 2 },
        "runId": "run"
    });
    let parsed = parse_artifact_envelope(&value).unwrap();
    assert_eq!(parsed.graph, parse_impact_graph(&value["graph"]).unwrap());
    assert_eq!(parsed.partition.unwrap().index, 2);

    for partition in [
        Value::Null,
        json!([1, 2]),
        json!({"index": 0, "total": 1}),
        json!({"index": 2, "total": 1}),
        json!({"index": 1, "total": 0}),
        json!({"index": 1, "total": 9_007_199_254_740_992_i64}),
        json!({"index": 1.5, "total": 2}),
        json!({"index": 1, "total": 1, "group": " "}),
        json!({"index": 1, "total": 1, "extra": true}),
    ] {
        value["partition"] = partition;
        assert!(parse_artifact_envelope(&value).is_err(), "{value}");
    }
    value.as_object_mut().unwrap().shift_remove("partition");
    assert!(parse_artifact_envelope(&value).unwrap().partition.is_none());
    value["graph"]["suites"][0]["extra"] = json!(true);
    assert!(parse_artifact_envelope(&value).is_err());
}

#[test]
fn verification_snapshots_round_trip_the_two_plan_shapes() {
    use tiacore_wire::verification::TiaPhaseSnapshot;

    let plans = fixture(PLANS);
    let protocol = json!({
        "executedTestIds": ["suite:login", "suite:settings"],
        "generatedAt": "2026-11-01T00:00:00.000Z",
        "graph": plans["graph"],
        "kind": "protocol",
        "phase": "selective",
        "plan": plans["vectors"][0]["expected"],
        "runner": "example",
        "schema": 1,
        "success": true,
        "suiteOutcomes": {"suite:login": "passed", "suite:settings": "unknown"}
    });
    let decoded: TiaPhaseSnapshot = serde_json::from_value(protocol.clone()).unwrap();
    assert!(matches!(decoded, TiaPhaseSnapshot::Protocol(_)));
    assert_eq!(serde_json::to_value(decoded).unwrap(), protocol);

    let mut runtime = json!({
        "executedTestIds": ["a"],
        "generatedAt": "2026-11-01T00:00:00.000Z",
        "graph": {
            "baseline": {"sha": "abc", "workingTree": {}},
            "collectionCoverage": {},
            "collectionFiles": {},
            "complete": true,
            "coverageComplete": false,
            "coverageMaps": {},
            "edges": {},
            "fingerprint": "fp",
            "results": {},
            "schema": 1,
            "testCoverage": {},
            "testEdges": {},
            "updatedAt": "2026-11-01T00:00:00.000Z"
        },
        "phase": "full",
        "plan": {
            "affectedTestIds": [],
            "affectedTests": [],
            "baseline": {"origin": "none", "reason": "fresh", "sha": null, "source": null},
            "changedFiles": [],
            "decisions": [{"target": "test-case", "file": "test/a.ts", "id": "a", "reasons": ["fresh"]}],
            "mode": "record",
            "reason": "fresh",
            "replayedTests": 0,
            "wholeTestFiles": []
        },
        "runner": "example",
        "schema": 1,
        "success": true
    });
    let decoded: TiaPhaseSnapshot = serde_json::from_value(runtime.clone()).unwrap();
    assert!(matches!(decoded, TiaPhaseSnapshot::Runtime(_)));
    assert_eq!(serde_json::to_value(decoded).unwrap(), runtime);

    runtime["kind"] = json!("runtime");
    let decoded: TiaPhaseSnapshot = serde_json::from_value(runtime.clone()).unwrap();
    assert!(matches!(decoded, TiaPhaseSnapshot::Runtime(_)));
    assert_eq!(serde_json::to_value(decoded).unwrap(), runtime);
}
