use std::collections::{HashMap, HashSet};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use tiacore_core::{
    canonical::{cmp_utf16, sort_utf16},
    path::normalize_path,
    select::{
        select, FullCause, GroupReason, ItemReason, OnUnknown, Selection, SelectionGroup,
        SelectionItem, SelectionProblem,
    },
};
use tiacore_wire::{
    canonical::{invalidator_key, observation_key},
    protocol::{
        decode_impact_graph_for_plan, parse_impact_graph, TiaImpactGraph, TiaImpactPlan,
        TiaImpactPlanMode, TiaSuiteDescriptor, TIA_PROTOCOL_VERSION,
    },
    TiaError,
};

use crate::{glob::GlobMatcher, plural, sorted_unique};

#[derive(Clone, Copy, Debug, Default, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum UnknownChange {
    #[default]
    Full,
    Ignore,
}

impl From<UnknownChange> for OnUnknown {
    fn from(value: UnknownChange) -> Self {
        match value {
            UnknownChange::Full => Self::Full,
            UnknownChange::Ignore => Self::Ignore,
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, Serialize)]
#[serde(default, rename_all = "camelCase")]
pub struct ExecutionPolicy {
    pub allowed_suites: Option<Vec<String>>,
    pub expected_environment_fingerprint: Option<String>,
    pub expected_fingerprint: Option<String>,
    pub force_full: bool,
    pub ignore_changes: Vec<String>,
    pub on_unknown_change: UnknownChange,
}

pub struct ImpactPlanInput<'a, Graph = Value> {
    pub catalog: &'a [TiaSuiteDescriptor],
    pub changes: &'a [String],
    pub current_environment_fingerprint: &'a str,
    pub current_fingerprint: &'a str,
    pub graph: Option<&'a Graph>,
    pub policy: &'a ExecutionPolicy,
}

pub fn normalize_protocol_path(path: &str) -> Result<String, TiaError> {
    normalize_path(path).map_err(|_| {
        TiaError::Invalid(format!(
            "TIA protocol paths must be project-relative: {path}"
        ))
    })
}

pub fn normalize_protocol_paths(paths: &[String]) -> Result<Vec<String>, TiaError> {
    let normalized = paths
        .iter()
        .map(|path| normalize_protocol_path(path))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(sorted_unique(normalized))
}

fn catalog_suites(
    catalog: &[TiaSuiteDescriptor],
) -> Result<HashMap<&str, &TiaSuiteDescriptor>, TiaError> {
    let mut suites = HashMap::with_capacity(catalog.len());
    for suite in catalog {
        if suite
            .id
            .trim_matches(|ch: char| ch.is_whitespace() || ch == '\u{feff}')
            .is_empty()
            || suites.contains_key(suite.id.as_str())
        {
            return Err(TiaError::Invalid(format!(
                "duplicate or empty TIA suite id: {}",
                suite.id
            )));
        }
        normalize_protocol_path(&suite.file)?;
        suites.insert(suite.id.as_str(), suite);
    }
    for suite in catalog {
        for dependency in suite.depends_on.iter().flatten() {
            if !suites.contains_key(dependency.as_str()) {
                return Err(TiaError::Invalid(format!(
                    "TIA suite {} depends on unknown suite {dependency}",
                    suite.id
                )));
            }
        }
    }
    Ok(suites)
}

fn locks(suites: &HashMap<&str, &TiaSuiteDescriptor>, selected: &[String]) -> Vec<String> {
    sorted_unique(
        selected
            .iter()
            .flat_map(|id| suites[id.as_str()].resource_locks.iter().flatten().cloned()),
    )
}

fn plan_all(
    suites: &HashMap<&str, &TiaSuiteDescriptor>,
    changed_files: Vec<String>,
    reason: String,
) -> TiaImpactPlan {
    let selected = sorted_unique(suites.keys().map(|id| (*id).to_owned()));
    TiaImpactPlan {
        cached: Vec::new(),
        changed_files,
        mode: TiaImpactPlanMode::Full,
        protocol_version: TIA_PROTOCOL_VERSION,
        reasons: selected
            .iter()
            .map(|id| (id.clone(), vec![reason.clone()]))
            .collect(),
        reason,
        resource_locks: locks(suites, &selected),
        selected,
    }
}

fn describe(reason: &ItemReason) -> String {
    match reason {
        ItemReason::Dependency { path } => format!("observed dependency changed: {path}"),
        ItemReason::Group {
            reason: GroupReason::File { path },
        } => format!("suite file changed: {path}"),
        ItemReason::NeededBy { id } => format!("dependency of {id}"),
        ItemReason::Rerun | ItemReason::Group { .. } => "previous run failed".into(),
    }
}

pub fn create_impact_plan(input: ImpactPlanInput<'_>) -> Result<TiaImpactPlan, TiaError> {
    plan(input, |graph| {
        decode_impact_graph_for_plan(graph)
            .map(std::borrow::Cow::Owned)
            .map_err(protocol_diagnostic)
    })
}

fn protocol_diagnostic(error: TiaError) -> TiaError {
    const SUBJECT: &str = "TIA impact graph";
    let TiaError::Invalid(message) = &error else {
        return error;
    };
    let Some(detail) = message.strip_prefix("TIA impact graph ") else {
        return error;
    };
    let (path, cause) = detail.split_once(": ").unwrap_or(("", detail));
    for (prefix, description) in [
        ("missing field `", "is required"),
        ("unknown field `", "has an unknown field"),
    ] {
        if let Some((field, _)) = cause
            .strip_prefix(prefix)
            .and_then(|value| value.split_once('`'))
        {
            let location = if prefix == "unknown field `" && path != "." && !path.is_empty() {
                path.to_owned()
            } else if path == "." || path.is_empty() {
                field.to_owned()
            } else {
                format!("{path}.{field}")
            };
            return TiaError::Invalid(format!("{SUBJECT} {location} {description}"));
        }
    }
    if cause.starts_with("is ") && !path.is_empty() {
        return TiaError::Invalid(format!("{SUBJECT} {path} {cause}"));
    }
    error
}

pub fn plan_validated_graph(
    input: ImpactPlanInput<'_, TiaImpactGraph>,
) -> Result<TiaImpactPlan, TiaError> {
    plan(input, |graph| Ok(std::borrow::Cow::Borrowed(graph)))
}

fn plan<'a, Graph>(
    input: ImpactPlanInput<'a, Graph>,
    decode: impl FnOnce(&'a Graph) -> Result<std::borrow::Cow<'a, TiaImpactGraph>, TiaError>,
) -> Result<TiaImpactPlan, TiaError> {
    let mut suites = catalog_suites(input.catalog)?;
    let policy = input.policy;
    if let Some(allowed) = &policy.allowed_suites {
        for id in allowed {
            if !suites.contains_key(id.as_str()) {
                return Err(TiaError::Invalid(format!(
                    "TIA policy allows unknown suite {id}"
                )));
            }
        }
        let allowed: HashSet<_> = allowed.iter().map(String::as_str).collect();
        suites.retain(|id, _| allowed.contains(id));
    }
    let changed_files = normalize_protocol_paths(input.changes)?;
    let full = |reason: &str| Ok(plan_all(&suites, changed_files.clone(), reason.into()));
    if policy.force_full {
        return full("policy requires a full run");
    }
    let Some(graph) = input.graph else {
        return full("no compatible impact graph found");
    };
    let graph = match decode(graph) {
        Ok(graph) => graph,
        Err(error) => return full(&format!("invalid impact graph: {error}")),
    };
    if !graph.complete {
        return full("the previous impact graph is incomplete");
    }
    if graph.fingerprint != input.current_fingerprint
        || policy
            .expected_fingerprint
            .as_ref()
            .is_some_and(|value| *value != graph.fingerprint)
    {
        return full("project structure changed");
    }
    if graph.environment_fingerprint != input.current_environment_fingerprint
        || policy
            .expected_environment_fingerprint
            .as_ref()
            .is_some_and(|value| *value != graph.environment_fingerprint)
    {
        return full("execution environment changed");
    }

    let ignored = GlobMatcher::new(&policy.ignore_changes);
    let changes: Vec<_> = changed_files
        .iter()
        .filter(|path| !ignored.is_match(path))
        .cloned()
        .collect();
    let invalidators: Vec<_> = graph
        .invalidators
        .iter()
        .flatten()
        .map(|value| (GlobMatcher::new(&[&value.pattern]), &value.reason))
        .collect();
    let structural = changes
        .iter()
        .filter_map(|path| {
            invalidators
                .iter()
                .find(|(glob, _)| glob.is_match(path))
                .map(|(_, reason)| (path.clone(), (*reason).clone()))
        })
        .collect();

    let changed: HashSet<_> = changes.iter().map(String::as_str).collect();
    let mut known: HashSet<_> = graph
        .known_sources
        .iter()
        .flatten()
        .filter(|path| changed.contains(path.as_str()))
        .cloned()
        .collect();
    let mut deps = HashMap::<&str, Vec<String>>::new();
    for observation in &graph.observations {
        if changed.contains(observation.source.as_str()) {
            known.insert(observation.source.clone());
            if suites.contains_key(observation.suite_id.as_str()) {
                deps.entry(&observation.suite_id)
                    .or_default()
                    .push(observation.source.clone());
            }
        }
    }
    let mut groups = Vec::new();
    for suite in &graph.suites {
        if changed.contains(suite.file.as_str()) {
            known.insert(suite.file.clone());
            if suites.contains_key(suite.id.as_str()) {
                groups.push(SelectionGroup {
                    coarse: Vec::new(),
                    exact: true,
                    file: Some(suite.file.clone()),
                    key: suite.id.clone(),
                    rerun: false,
                });
                deps.entry(&suite.id).or_default();
            }
        }
    }
    // The selector interns prerequisites even when they have no row of their own.
    let items = input
        .catalog
        .iter()
        .filter(|suite| suites.contains_key(suite.id.as_str()))
        .filter_map(|suite| {
            let sources = deps.remove(suite.id.as_str());
            let needs = suite.depends_on.as_deref().unwrap_or_default();
            if sources.is_none() && needs.is_empty() {
                return None;
            }
            Some(SelectionItem {
                deps: sources.unwrap_or_default(),
                group: suite.id.clone(),
                id: suite.id.clone(),
                needs: needs
                    .iter()
                    .filter(|id| suites.contains_key(id.as_str()))
                    .cloned()
                    .collect(),
                rerun: false,
            })
        })
        .collect();
    let selection = select(&SelectionProblem {
        changes,
        groups,
        items,
        known: known.into_iter().collect(),
        on_unknown: policy.on_unknown_change.into(),
        structural,
    });
    let (selected, reasons) = match selection {
        Selection::Full { cause } => {
            return match cause {
                FullCause::Structural { path, reason } => full(&format!("{reason}: {path}")),
                FullCause::Unknown { path } => full(&format!(
                    "changed file is unknown to the impact graph: {path}"
                )),
            }
        }
        Selection::Only {
            items,
            item_reasons,
            ..
        } => (items, item_reasons),
    };
    let chosen: HashSet<_> = selected.iter().map(String::as_str).collect();
    let cached = sorted_unique(
        suites
            .keys()
            .filter(|id| !chosen.contains(**id))
            .map(|id| (*id).to_owned()),
    );
    let reasons = selected
        .iter()
        .map(|id| {
            (
                id.clone(),
                sorted_unique(reasons.get(id).into_iter().flatten().map(describe)),
            )
        })
        .collect();
    let (mode, reason) = if selected.is_empty() {
        (TiaImpactPlanMode::Skip, "no suites are affected".into())
    } else {
        (
            TiaImpactPlanMode::Selective,
            plural(selected.len(), "affected suite"),
        )
    };
    Ok(TiaImpactPlan {
        cached,
        changed_files,
        mode,
        protocol_version: TIA_PROTOCOL_VERSION,
        reason,
        reasons,
        resource_locks: locks(&suites, &selected),
        selected,
    })
}

fn ordered_values<T>(map: HashMap<String, T>) -> Vec<T> {
    let mut entries: Vec<_> = map.into_iter().collect();
    entries.sort_by(|(left, _), (right, _)| cmp_utf16(left, right));
    entries.into_iter().map(|(_, value)| value).collect()
}

pub fn merge_impact_graphs(graphs: &[Value]) -> Result<TiaImpactGraph, TiaError> {
    let parsed = graphs
        .iter()
        .map(parse_impact_graph)
        .collect::<Result<Vec<_>, _>>()?;
    let Some(first) = parsed.first() else {
        return Err(TiaError::Invalid(
            "at least one TIA impact graph is required".into(),
        ));
    };
    let mut suites = HashMap::new();
    let mut observations = HashMap::new();
    let mut invalidators = HashMap::new();
    let mut known_sources = Vec::new();
    for graph in &parsed {
        if graph.fingerprint != first.fingerprint
            || graph.environment_fingerprint != first.environment_fingerprint
        {
            return Err(TiaError::Invalid(
                "TIA impact graphs have incompatible fingerprints".into(),
            ));
        }
        for suite in &graph.suites {
            if suites
                .insert(suite.id.clone(), suite.clone())
                .is_some_and(|previous| previous != *suite)
            {
                return Err(TiaError::Invalid(format!(
                    "TIA suite {} differs between graph partitions",
                    suite.id
                )));
            }
        }
        for observation in &graph.observations {
            observations.insert(observation_key(observation), observation.clone());
        }
        for invalidator in graph.invalidators.iter().flatten() {
            invalidators.insert(invalidator_key(invalidator), invalidator.clone());
        }
        known_sources.extend(graph.known_sources.iter().flatten().cloned());
    }
    sort_utf16(&mut known_sources);
    known_sources.dedup();
    Ok(TiaImpactGraph {
        complete: parsed.iter().all(|graph| graph.complete),
        environment_fingerprint: first.environment_fingerprint.clone(),
        fingerprint: first.fingerprint.clone(),
        invalidators: Some(ordered_values(invalidators)),
        known_sources: Some(known_sources),
        observations: ordered_values(observations),
        protocol_version: TIA_PROTOCOL_VERSION,
        suites: ordered_values(suites),
    })
}
