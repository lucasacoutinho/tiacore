use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use crate::{decode, protocol::TIA_PROTOCOL_VERSION};

pub const TIA_ADAPTER_CONFORMANCE_VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TiaAdapterCapabilityLevel {
    ObservedFileTia,
    RuntimeTia,
    StaticImpact,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TiaAdapterFeature {
    CachedOutcomes,
    CoverageReconstruction,
    Parallelism,
    Partitions,
    SubprocessObservation,
    Worktrees,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "kebab-case")]
pub enum TiaAdapterSelectionGranularity {
    Flow,
    Package,
    Profile,
    TestCase,
    TestFile,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaAdapterScenarioEvidence {
    pub assertions: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub command: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration_ms: Option<f64>,
    pub fixture: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TiaAdapterScenarioResult {
    pub evidence: TiaAdapterScenarioEvidence,
    pub id: String,
    pub passed: bool,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaAdapterEnvironment {
    pub architecture: String,
    pub operating_system: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TiaAdapterRunner {
    pub name: String,
    pub version: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaAdapterCertificationReceipt {
    pub adapter: String,
    pub capability_level: TiaAdapterCapabilityLevel,
    #[serde(deserialize_with = "decode::version::<TIA_ADAPTER_CONFORMANCE_VERSION, _>")]
    pub contract_version: u8,
    pub environment: TiaAdapterEnvironment,
    pub features: Vec<TiaAdapterFeature>,
    pub generated_at: String,
    #[serde(deserialize_with = "decode::version::<TIA_PROTOCOL_VERSION, _>")]
    pub protocol_version: u8,
    pub runner: TiaAdapterRunner,
    pub scenarios: Vec<TiaAdapterScenarioResult>,
    pub selection_granularity: TiaAdapterSelectionGranularity,
    pub source_revision: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaAdapterCertification {
    pub adapter: String,
    pub capability_level: TiaAdapterCapabilityLevel,
    pub features: Vec<TiaAdapterFeature>,
    pub passed_scenarios: usize,
    pub required_scenarios: Vec<String>,
    pub runner: String,
    pub source_revision: String,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaAdapterScenarioDefinition {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub capability_levels: Option<&'static [TiaAdapterCapabilityLevel]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub feature: Option<TiaAdapterFeature>,
    pub id: &'static str,
}

impl TiaAdapterScenarioDefinition {
    const fn new(id: &'static str) -> Self {
        Self {
            id,
            capability_levels: None,
            feature: None,
        }
    }

    const fn for_capabilities(
        id: &'static str,
        levels: &'static [TiaAdapterCapabilityLevel],
    ) -> Self {
        Self {
            capability_levels: Some(levels),
            ..Self::new(id)
        }
    }

    const fn for_feature(id: &'static str, feature: TiaAdapterFeature) -> Self {
        Self {
            feature: Some(feature),
            ..Self::new(id)
        }
    }
}

use TiaAdapterCapabilityLevel::{ObservedFileTia, RuntimeTia};
use TiaAdapterFeature::{
    CachedOutcomes, CoverageReconstruction, Parallelism, Partitions, SubprocessObservation,
    Worktrees,
};
use TiaAdapterScenarioDefinition as Scenario;

const OBSERVED: &[TiaAdapterCapabilityLevel] = &[ObservedFileTia, RuntimeTia];

pub const TIA_ADAPTER_CONFORMANCE_SCENARIOS: &[TiaAdapterScenarioDefinition] = &[
    Scenario::new("baseline-full"),
    Scenario::new("no-change-skip"),
    Scenario::new("affected-selective"),
    Scenario::new("unknown-change-full"),
    Scenario::new("structural-change-full"),
    Scenario::new("corrupt-graph-full"),
    Scenario::new("environment-change-full"),
    Scenario::new("cross-platform-paths"),
    Scenario::new("resource-locks"),
    Scenario::for_capabilities("incomplete-observation-full", OBSERVED),
    Scenario::for_capabilities("worker-crash-full", OBSERVED),
    Scenario::for_capabilities("previous-failure-rerun", &[RuntimeTia]),
    Scenario::for_feature("cached-outcomes-replayed", CachedOutcomes),
    Scenario::for_feature("coverage-reconstructed", CoverageReconstruction),
    Scenario::for_feature("parallel-plan-deterministic", Parallelism),
    Scenario::for_feature("partitions-complete-before-promotion", Partitions),
    Scenario::for_feature("subprocess-boundary-safe", SubprocessObservation),
    Scenario::for_feature("worktree-ancestry-safe", Worktrees),
];

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaExecutableScenario {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub arguments: Option<Vec<String>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub assertions: Option<f64>,
    pub command: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub cwd: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub environment: Option<BTreeMap<String, String>>,
    pub fixture: String,
    pub id: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout_ms: Option<f64>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct TiaExecutableCertificationOptions {
    pub adapter: String,
    pub capability_level: TiaAdapterCapabilityLevel,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub features: Option<Vec<TiaAdapterFeature>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub root: Option<String>,
    pub runner: TiaAdapterRunner,
    pub scenarios: Vec<TiaExecutableScenario>,
    pub selection_granularity: TiaAdapterSelectionGranularity,
    pub source_revision: String,
}
