use serde::Deserialize;
use serde_json::Value;
use tiacore_engine::plan::protocol::{create_impact_plan, ExecutionPolicy, ImpactPlanInput};
use tiacore_wire::protocol::{TiaImpactPlan, TiaSuiteDescriptor};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Case {
    name: String,
    changes: Vec<String>,
    fingerprint: String,
    environment_fingerprint: String,
    #[serde(default)]
    policy: ExecutionPolicy,
    expected: Option<TiaImpactPlan>,
    #[serde(default)]
    expected_error: bool,
    expected_reason_prefix: Option<String>,
}

fn check(case: Case, catalog: &[TiaSuiteDescriptor], graph: Option<&Value>) {
    let actual = create_impact_plan(ImpactPlanInput {
        catalog,
        changes: &case.changes,
        current_environment_fingerprint: &case.environment_fingerprint,
        current_fingerprint: &case.fingerprint,
        graph,
        policy: &case.policy,
    });
    if case.expected_error {
        assert!(
            actual.is_err(),
            "{} unexpectedly planned: {actual:?}",
            case.name
        );
    } else {
        let actual = actual.unwrap_or_else(|error| panic!("{}: {error}", case.name));
        if let Some(prefix) = case.expected_reason_prefix {
            assert!(actual.reason.starts_with(&prefix), "{}", case.name);
        }
        assert_eq!(actual, case.expected.unwrap(), "{}", case.name);
    }
}

#[test]
fn plans_every_handwritten_protocol_vector() {
    #[derive(Deserialize)]
    struct Vectors {
        catalog: Vec<TiaSuiteDescriptor>,
        graph: Value,
        vectors: Vec<Case>,
    }
    let vectors: Vectors = serde_json::from_str(include_str!(
        "../../../docs/protocol/conformance/protocol/v1/plans.json"
    ))
    .unwrap();
    assert_eq!(vectors.vectors.len(), 5);
    for case in vectors.vectors {
        check(case, &vectors.catalog, Some(&vectors.graph));
    }
}

#[test]
fn plans_every_generated_protocol_vector() {
    #[derive(Deserialize)]
    struct Generated {
        #[serde(flatten)]
        case: Case,
        catalog: Vec<TiaSuiteDescriptor>,
        graph: Option<Value>,
    }
    #[derive(Deserialize)]
    struct Vectors {
        cases: Vec<Generated>,
    }
    let vectors: Vectors = serde_json::from_str(include_str!(
        "../../../docs/protocol/conformance/protocol/v1/generated-plans.json"
    ))
    .unwrap();
    assert_eq!(vectors.cases.len(), 400);
    for vector in vectors.cases {
        check(vector.case, &vector.catalog, vector.graph.as_ref());
    }
}
