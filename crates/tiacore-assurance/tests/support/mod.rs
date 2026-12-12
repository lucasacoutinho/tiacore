use serde_json::{json, Value};
use tiacore_wire::{runtime_graph::GRAPH_SCHEMA_VERSION, verification::TiaVerificationPhase};

pub fn runtime(phase: TiaVerificationPhase) -> Value {
    let full = phase == TiaVerificationPhase::Full;
    json!({
        "executedTestIds": if full { vec!["case"] } else { vec![] },
        "generatedAt": "2026-07-31T00:00:00.000Z",
        "graph": {
            "baseline": { "sha": "abc", "source": "git", "workingTree": {} },
            "collectionCoverage": {}, "collectionFiles": {}, "coverageMaps": {},
            "complete": true, "coverageComplete": true,
            "edges": {"test/example.test.ts": ["src/example.ts", "test/example.test.ts"]},
            "fingerprint": "fixture", "schema": GRAPH_SCHEMA_VERSION,
            "results": {"case": {"file": "test/example.test.ts", "fullName": "example", "id": "case", "state": "passed"}},
            "testCoverage": {},
            "testEdges": {"case": {"file": "test/example.test.ts", "files": ["src/example.ts", "test/example.test.ts"]}},
            "updatedAt": "2026-07-31T00:00:00.000Z"
        },
        "phase": phase,
        "plan": {
            "affectedTestIds": [], "affectedTests": [],
            "baseline": { "origin": "local", "reason": "fixture", "sha": "abc", "source": "git" },
            "changedFiles": [], "decisions": [],
            "mode": if full { "record" } else { "replay" },
            "reason": "fixture", "replayedTests": u8::from(!full), "wholeTestFiles": []
        },
        "runner": "vitest:fixture", "schema": 1, "success": true
    })
}

pub fn protocol(phase: TiaVerificationPhase) -> Value {
    let full = phase == TiaVerificationPhase::Full;
    let selected = if full { vec!["a", "b"] } else { vec!["a"] };
    json!({
        "executedTestIds": selected,
        "generatedAt": "2026-07-31T00:00:00.000Z",
        "graph": {
            "complete": true, "environmentFingerprint": "env", "fingerprint": "fixture",
            "protocolVersion": 1, "invalidators": [{"pattern":"package.json","reason":"package configuration changed"}],
            "observations": [{"confidence":"exact","kind":"import","source":"src/a.js","suiteId":"a"}],
            "suites": [
                {"adapter":"k6","file":"tests/a.js","id":"a","project":"test"},
                {"adapter":"k6","file":"tests/b.js","id":"b","project":"test"}
            ]
        },
        "kind": "protocol", "phase": phase,
        "plan": {
            "cached": if full { vec![] } else { vec!["b"] },
            "changedFiles": if full { vec![] } else { vec!["src/a.js"] },
            "mode": if full { "full" } else { "selective" },
            "protocolVersion": 1, "reason": "fixture", "reasons": {}, "resourceLocks": [], "selected": selected
        },
        "runner": "k6:fixture", "schema": 1, "success": true,
        "suiteOutcomes": if full { json!({"a":"passed","b":"passed"}) } else { json!({"a":"passed"}) }
    })
}
