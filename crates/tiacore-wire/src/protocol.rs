use std::{collections::HashSet, hash::Hash};

use serde::{de, Deserialize, Deserializer, Serialize};
use serde_json::Value;
use tiacore_core::{cycle::find_suite_cycle, path::normalize_path};

use crate::{
    canonical::{canonical_graph, invalidator_key, observation_key, sort_invalidators},
    decode::{self, Object},
    TiaError,
};

pub const TIA_PROTOCOL_VERSION: u8 = 1;

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct ProtocolLimits {
    pub invalidators: usize,
    pub known_sources: usize,
    pub observations: usize,
    pub path_length: usize,
    pub relations_per_suite: usize,
    pub string_length: usize,
    pub suites: usize,
}

pub const TIA_PROTOCOL_LIMITS: ProtocolLimits = ProtocolLimits {
    invalidators: 10_000,
    known_sources: 1_000_000,
    observations: 1_000_000,
    path_length: 4_096,
    relations_per_suite: 100_000,
    string_length: 8_192,
    suites: 100_000,
};

const LIMITS: ProtocolLimits = TIA_PROTOCOL_LIMITS;

macro_rules! edge_enum {
    ($name:ident { $($variant:ident => $wire:literal),+ $(,)? }) => {
        #[derive(Clone, Copy, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
        pub enum $name {
            $(#[serde(rename = $wire)] $variant),+
        }

        impl $name {
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$variant => $wire),+
                }
            }
        }
    };
}

edge_enum!(EdgeKind {
    Capability => "capability",
    Configuration => "configuration",
    Conservative => "conservative",
    Database => "database",
    Executed => "executed",
    Fixture => "fixture",
    Import => "import",
    Lazy => "lazy",
    Route => "route",
    View => "view",
});

edge_enum!(EdgeConfidence {
    Conservative => "conservative",
    Exact => "exact",
    Inferred => "inferred",
    Observed => "observed",
});

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaSuiteDescriptor {
    pub adapter: String,
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub depends_on: Option<Vec<String>>,
    pub file: String,
    pub id: String,
    pub project: String,
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub resource_locks: Option<Vec<String>>,
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub tags: Option<Vec<String>>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaDependencyObservation {
    pub confidence: EdgeConfidence,
    pub kind: EdgeKind,
    pub source: String,
    pub suite_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TiaInvalidator {
    pub pattern: String,
    pub reason: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaImpactGraph {
    pub complete: bool,
    pub environment_fingerprint: String,
    pub fingerprint: String,
    #[serde(
        default,
        deserialize_with = "optional_invalidators",
        skip_serializing_if = "Option::is_none"
    )]
    pub invalidators: Option<Vec<TiaInvalidator>>,
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub known_sources: Option<Vec<String>>,
    #[serde(deserialize_with = "decode::objects")]
    pub observations: Vec<TiaDependencyObservation>,
    #[serde(deserialize_with = "protocol_version")]
    pub protocol_version: u8,
    #[serde(deserialize_with = "decode::objects")]
    pub suites: Vec<TiaSuiteDescriptor>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TiaPartition {
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub group: Option<String>,
    #[serde(deserialize_with = "decode::safe_integer")]
    pub index: i64,
    #[serde(deserialize_with = "decode::safe_integer")]
    pub total: i64,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaArtifactEnvelope {
    pub adapter: String,
    pub artifact_id: String,
    #[serde(deserialize_with = "decode::object")]
    pub graph: TiaImpactGraph,
    #[serde(
        default,
        deserialize_with = "decode::optional_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub partition: Option<TiaPartition>,
    pub run_id: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum TiaImpactPlanMode {
    Full,
    Selective,
    Skip,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaImpactPlan {
    pub cached: Vec<String>,
    pub changed_files: Vec<String>,
    pub mode: TiaImpactPlanMode,
    #[serde(deserialize_with = "protocol_version")]
    pub protocol_version: u8,
    pub reason: String,
    pub reasons: std::collections::BTreeMap<String, Vec<String>>,
    pub resource_locks: Vec<String>,
    pub selected: Vec<String>,
}

fn protocol_version<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u8, D::Error> {
    decode::version::<TIA_PROTOCOL_VERSION, _>(deserializer)
        .map_err(|_| de::Error::custom("is an unsupported TIA protocol version"))
}

fn optional_invalidators<'de, D: Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Vec<TiaInvalidator>>, D::Error> {
    decode::objects(deserializer).map(Some)
}

fn check_length(length: usize, limit: usize, field: &str) -> Result<(), String> {
    if length > limit {
        Err(format!("{field} exceeds the limit of {limit}"))
    } else {
        Ok(())
    }
}

fn bounded_text(value: &str, field: &str) -> Result<(), String> {
    check_length(value.encode_utf16().count(), LIMITS.string_length, field)
}

fn text(value: &str, field: &str) -> Result<(), String> {
    // ECMAScript trim includes the BOM and excludes NEXT LINE.
    if value
        .trim_matches(|ch: char| ch == '\u{feff}' || (ch.is_whitespace() && ch != '\u{0085}'))
        .is_empty()
    {
        return Err(format!("{field} must not be empty"));
    }
    bounded_text(value, field)
}

fn project_path(value: &mut String, field: &str) -> Result<(), String> {
    check_length(value.encode_utf16().count(), LIMITS.path_length, field)?;
    *value =
        normalize_path(value).map_err(|_| format!("{field} must be project-relative: {value}"))?;
    Ok(())
}

fn distinct<'a, T, K: Eq + Hash>(
    values: &'a [T],
    key: impl Fn(&'a T) -> K,
    field: &str,
) -> Result<(), String> {
    let mut seen = HashSet::with_capacity(values.len());
    if values.iter().all(|value| seen.insert(key(value))) {
        Ok(())
    } else {
        Err(format!("{field} contains duplicate values"))
    }
}

fn validate_suite(suite: &mut TiaSuiteDescriptor) -> Result<(), String> {
    text(&suite.adapter, "adapter")?;
    project_path(&mut suite.file, "file")?;
    text(&suite.id, "id")?;
    text(&suite.project, "project")?;
    for (field, values) in [
        ("dependsOn", suite.depends_on.as_deref()),
        ("resourceLocks", suite.resource_locks.as_deref()),
        ("tags", suite.tags.as_deref()),
    ] {
        if let Some(values) = values {
            check_length(values.len(), LIMITS.relations_per_suite, field)?;
            for value in values {
                text(value, field)?;
            }
            distinct(values, String::as_str, field)?;
        }
    }
    Ok(())
}

fn validate_references(graph: &TiaImpactGraph) -> Result<(), String> {
    let mut ids = HashSet::with_capacity(graph.suites.len());
    for suite in &graph.suites {
        if !ids.insert(suite.id.as_str()) {
            return Err("suites contains duplicate values".into());
        }
    }
    let mut has_dependencies = false;
    for suite in &graph.suites {
        for dependency in suite.depends_on.iter().flatten() {
            has_dependencies = true;
            if !ids.contains(dependency.as_str()) {
                return Err(format!(
                    "suite {} depends on unknown suite {dependency}",
                    suite.id
                ));
            }
        }
    }
    if has_dependencies {
        let suites: Vec<_> = graph
            .suites
            .iter()
            .map(|suite| {
                let dependencies = suite
                    .depends_on
                    .iter()
                    .flatten()
                    .map(String::as_str)
                    .collect();
                (suite.id.as_str(), dependencies)
            })
            .collect();
        if let Some(cycle) = find_suite_cycle(&suites) {
            return Err(format!("suite dependency cycle includes {cycle}"));
        }
    }
    for observation in &graph.observations {
        if !ids.contains(observation.suite_id.as_str()) {
            return Err(format!(
                "observation references unknown suite {}",
                observation.suite_id
            ));
        }
    }
    Ok(())
}

fn validate_graph(graph: &mut TiaImpactGraph) -> Result<(), String> {
    bounded_text(&graph.environment_fingerprint, "environmentFingerprint")?;
    text(&graph.fingerprint, "fingerprint")?;
    if let Some(invalidators) = &graph.invalidators {
        for invalidator in invalidators {
            text(&invalidator.pattern, "invalidators.pattern")?;
            text(&invalidator.reason, "invalidators.reason")?;
        }
        distinct(invalidators, invalidator_key, "invalidators")?;
    }
    if let Some(sources) = &mut graph.known_sources {
        for source in &mut *sources {
            project_path(source, "knownSources")?;
        }
        distinct(sources, String::as_str, "knownSources")?;
    }
    for suite in &mut graph.suites {
        validate_suite(suite)?;
    }
    for observation in &mut graph.observations {
        text(&observation.suite_id, "observations.suiteId")?;
        project_path(&mut observation.source, "observations.source")?;
    }
    distinct(&graph.observations, observation_key, "observations")?;
    validate_references(graph)
}

fn check_graph_sizes(value: &Value) -> Result<(), String> {
    for (field, limit) in [
        ("invalidators", LIMITS.invalidators),
        ("knownSources", LIMITS.known_sources),
        ("observations", LIMITS.observations),
        ("suites", LIMITS.suites),
    ] {
        if let Some(items) = value.get(field).and_then(Value::as_array) {
            check_length(items.len(), limit, field)?;
        }
    }
    Ok(())
}

fn validated_graph(value: &Value) -> Result<TiaImpactGraph, TiaError> {
    const SUBJECT: &str = "TIA impact graph";
    check_graph_sizes(value).map_err(|error| TiaError::Invalid(format!("{SUBJECT} {error}")))?;
    let Object(mut graph) = serde_path_to_error::deserialize::<_, Object<TiaImpactGraph>>(value)
        .map_err(|error| TiaError::Invalid(format!("{SUBJECT} {error}")))?;
    validate_graph(&mut graph).map_err(|error| TiaError::Invalid(format!("{SUBJECT} {error}")))?;
    Ok(graph)
}

/// Validates the graph, normalizes its paths, and puts its collections in canonical order.
pub fn parse_impact_graph(value: &Value) -> Result<TiaImpactGraph, TiaError> {
    validated_graph(value).map(canonical_graph)
}

/// Validates the graph and orders invalidators for first-match precedence.
pub fn decode_impact_graph_for_plan(value: &Value) -> Result<TiaImpactGraph, TiaError> {
    let mut graph = validated_graph(value)?;
    sort_invalidators(&mut graph);
    Ok(graph)
}

pub fn parse_artifact_envelope(value: &Value) -> Result<TiaArtifactEnvelope, TiaError> {
    const SUBJECT: &str = "TIA artifact envelope";
    let invalid = |error| TiaError::Invalid(format!("{SUBJECT} {error}"));
    if let Some(graph) = value.get("graph") {
        check_graph_sizes(graph).map_err(invalid)?;
    }
    let Object(mut envelope) =
        serde_path_to_error::deserialize::<_, Object<TiaArtifactEnvelope>>(value)
            .map_err(|error| invalid(error.to_string()))?;
    text(&envelope.adapter, "adapter").map_err(invalid)?;
    text(&envelope.artifact_id, "artifactId").map_err(invalid)?;
    text(&envelope.run_id, "runId").map_err(invalid)?;
    if let Some(partition) = &envelope.partition {
        if let Some(group) = &partition.group {
            text(group, "partition.group").map_err(invalid)?;
        }
        if partition.index < 1 || partition.index > partition.total {
            return Err(invalid(
                "index and total must describe a one-based partition".into(),
            ));
        }
    }
    validate_graph(&mut envelope.graph).map_err(invalid)?;
    envelope.graph = canonical_graph(envelope.graph);
    Ok(envelope)
}
