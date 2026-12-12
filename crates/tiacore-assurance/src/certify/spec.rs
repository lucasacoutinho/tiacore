use std::{collections::HashSet, path::Path};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tiacore_core::canonical::cmp_utf16;
use tiacore_engine::plan::protocol::{create_impact_plan, ExecutionPolicy, ImpactPlanInput};
use tiacore_wire::{
    conformance::{
        TiaAdapterCapabilityLevel, TiaAdapterFeature, TiaExecutableCertificationOptions,
        TIA_ADAPTER_CONFORMANCE_SCENARIOS, TIA_ADAPTER_CONFORMANCE_VERSION,
    },
    protocol::{TiaImpactPlan, TiaSuiteDescriptor},
    TiaError,
};

use crate::{invalid, read_bounded, trim_text};

const CATALOG: &str =
    include_str!("../../../../docs/protocol/conformance/adapter/v1/scenarios.json");
const MAX_SPEC_BYTES: u64 = 1024 * 1024;

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScenarioDefinition {
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capability_levels: Option<Vec<TiaAdapterCapabilityLevel>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feature: Option<TiaAdapterFeature>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub input: Option<ScenarioInput>,
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScenarioInput {
    pub catalog: Vec<TiaSuiteDescriptor>,
    pub changes: Vec<String>,
    pub current_environment_fingerprint: String,
    pub current_fingerprint: String,
    pub graph: Option<Value>,
    #[serde(default)]
    pub policy: ExecutionPolicy,
    /// A custom scenario may pin the exact graph expected after execution.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expected_graph: Option<Value>,
}

impl ScenarioInput {
    pub fn plan(&self) -> Result<TiaImpactPlan, TiaError> {
        create_impact_plan(ImpactPlanInput {
            catalog: &self.catalog,
            changes: &self.changes,
            current_environment_fingerprint: &self.current_environment_fingerprint,
            current_fingerprint: &self.current_fingerprint,
            graph: self.graph.as_ref(),
            policy: &self.policy,
        })
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ScenarioCatalog {
    contract_version: u8,
    scenarios: Vec<ScenarioDefinition>,
}

impl ScenarioCatalog {
    pub fn scenarios(&self) -> &[ScenarioDefinition] {
        &self.scenarios
    }

    pub fn required_ids(
        &self,
        level: TiaAdapterCapabilityLevel,
        features: &[TiaAdapterFeature],
    ) -> Vec<String> {
        let mut ids: Vec<_> = self
            .scenarios
            .iter()
            .filter(|scenario| {
                scenario
                    .capability_levels
                    .as_ref()
                    .is_none_or(|levels| levels.contains(&level))
                    && scenario
                        .feature
                        .is_none_or(|feature| features.contains(&feature))
            })
            .map(|scenario| scenario.id.clone())
            .collect();
        ids.sort_by(|left, right| cmp_utf16(left, right));
        ids
    }
}

pub fn load_scenario_catalog(path: Option<&Path>) -> Result<ScenarioCatalog, TiaError> {
    let bytes = path
        .map(|path| read_bounded(path, MAX_SPEC_BYTES))
        .transpose()?;
    let catalog: ScenarioCatalog =
        serde_json::from_slice(bytes.as_deref().unwrap_or(CATALOG.as_bytes()))
            .map_err(|error| invalid(format!("TIA adapter scenario catalog: {error}")))?;
    if catalog.contract_version != TIA_ADAPTER_CONFORMANCE_VERSION
        || catalog.scenarios.is_empty()
        || catalog.scenarios.len() > TIA_ADAPTER_CONFORMANCE_SCENARIOS.len()
    {
        return Err(invalid(
            "invalid TIA adapter scenario catalog version or size",
        ));
    }
    let mut ids = HashSet::new();
    for scenario in &catalog.scenarios {
        if trim_text(&scenario.id).is_empty() || !ids.insert(&scenario.id) {
            return Err(invalid(format!(
                "duplicate or empty TIA adapter scenario id: {}",
                scenario.id
            )));
        }
        if scenario.input.is_none()
            && !TIA_ADAPTER_CONFORMANCE_SCENARIOS
                .iter()
                .any(|known| known.id == scenario.id)
        {
            return Err(invalid(format!(
                "TIA adapter scenario {} needs a planner input",
                scenario.id
            )));
        }
    }
    Ok(catalog)
}

pub fn load_executable_spec(path: &Path) -> Result<TiaExecutableCertificationOptions, TiaError> {
    let mut options: TiaExecutableCertificationOptions =
        serde_json::from_slice(&read_bounded(path, MAX_SPEC_BYTES)?).map_err(|error| {
            invalid(format!(
                "TIA adapter executable spec {}: {error}",
                path.display()
            ))
        })?;
    if let Some(root) = &options.root {
        // Executable specs follow the TS command and resolve root from the caller's cwd.
        options.root = Some(
            std::path::absolute(root)
                .map_err(crate::io_error)?
                .into_os_string()
                .into_string()
                .map_err(|_| invalid("TIA adapter root must be UTF-8"))?,
        );
    }
    Ok(options)
}

impl ScenarioDefinition {
    /// The protocol fixture for this scenario. The command supplies any
    /// runtime-specific assertions through its exit status.
    pub fn planner_input(&self) -> ScenarioInput {
        self.input
            .clone()
            .unwrap_or_else(|| standard_input(&self.id))
    }
}

fn standard_input(scenario: &str) -> ScenarioInput {
    let cross_platform = scenario == "cross-platform-paths";
    let catalog = vec![
        TiaSuiteDescriptor {
            adapter: "fixture".into(),
            depends_on: None,
            file: "tests/a.test.js".into(),
            id: "a".into(),
            project: "fixture".into(),
            resource_locks: Some(vec!["device".into()]),
            tags: None,
        },
        TiaSuiteDescriptor {
            adapter: "fixture".into(),
            depends_on: None,
            file: "tests/b.test.js".into(),
            id: "b".into(),
            project: "fixture".into(),
            resource_locks: None,
            tags: None,
        },
    ];
    let changes = match scenario {
        "no-change-skip" | "cached-outcomes-replayed" => Vec::new(),
        "unknown-change-full" => vec!["src/unknown.js".into()],
        "structural-change-full" => vec!["package.json".into()],
        "cross-platform-paths" => vec![r"src\a.js".into()],
        _ => vec!["src/a.js".into()],
    };
    let current_environment_fingerprint = "current-environment";
    let mut graph = json!({
        "complete": true, "environmentFingerprint": current_environment_fingerprint,
        "fingerprint": "fixture-project", "protocolVersion": 1, "suites": catalog,
        "invalidators": [{ "pattern": "package.json", "reason": "package configuration changed" }],
        "observations": [
            { "confidence": "exact", "kind": "import", "source": "src/a.js", "suiteId": "a" },
            { "confidence": "exact", "kind": "import", "source": "src/b.js", "suiteId": "b" }
        ]
    });
    let expected_graph = graph.clone();
    let graph = match scenario {
        "baseline-full" => None,
        "corrupt-graph-full" => Some(json!({ "protocolVersion": 0 })),
        "environment-change-full" => {
            graph["environmentFingerprint"] = json!("previous-environment");
            Some(graph)
        }
        "incomplete-observation-full" | "worker-crash-full" => {
            graph["complete"] = json!(false);
            Some(graph)
        }
        _ if cross_platform => {
            graph["suites"][0]["file"] = json!(r"tests\a.test.js");
            graph["observations"][0]["source"] = json!(r"src\a.js");
            Some(graph)
        }
        _ => Some(graph),
    };
    ScenarioInput {
        catalog,
        changes,
        current_environment_fingerprint: current_environment_fingerprint.into(),
        current_fingerprint: "fixture-project".into(),
        graph,
        policy: ExecutionPolicy::default(),
        expected_graph: Some(expected_graph),
    }
}
