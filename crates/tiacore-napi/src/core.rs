use std::collections::{HashMap, HashSet};

use napi::{bindgen_prelude::Utf16String, Env, Result, Unknown};
use napi_derive::napi;
use serde::Deserialize;
use serde_json::{json, Value};
use tiacore_core::{
    path::{self, PathRejection},
    retention::{self, ArchiveFile, Retention, RetentionOptions, RetentionPolicy},
    select::{
        self as selection, FullCause, GroupReason, ItemReason, Selection, SelectionGroup,
        SelectionItem, SelectionProblem,
    },
    verdict::{self, Guards, Outcome, SuitePhaseOutcomes, VerdictInput, VerdictIssue},
    window::{CoverageEvent, CoverageWindowAcc, WindowError},
};
use tiacore_engine::{host_path, plan::protocol::UnknownChange};

use crate::{decode, invalid, json_to_js};

#[napi]
pub fn normalize_path(value: String) -> Value {
    match path::normalize_path(&value) {
        Ok(path) => json!({ "_tag": "Accepted", "path": path }),
        Err(rejection) => {
            let reason = match rejection {
                PathRejection::Absolute => "absolute",
                PathRejection::Empty => "empty",
                PathRejection::Escape => "escape",
                PathRejection::Nul => "nul",
                PathRejection::TooLong => "too-long",
                PathRejection::Uri => "uri",
            };
            json!({ "_tag": "Rejected", "reason": reason })
        }
    }
}

#[napi]
pub fn is_safe_relative_path(value: String) -> bool {
    path::is_safe_relative_path(&value)
}

#[napi]
pub fn is_safe_runner(value: String) -> bool {
    path::is_safe_runner(&value)
}

#[napi]
pub fn tracked_file(root: String, path: String, repository_root: Option<String>) -> Option<String> {
    host_path::tracked_file(&root, &path, repository_root.as_deref().unwrap_or(&root))
}

#[napi]
pub fn project_relative(root: String, path: String) -> Option<String> {
    host_path::project_relative(&root, &path)
}

#[napi]
pub fn resolve_cache_dir(root: String, path: String) -> String {
    host_path::resolve_cache_dir(&root, &path)
}

#[napi]
pub fn cmp_utf16(a: Utf16String, b: Utf16String) -> i32 {
    // Compare the JS code units directly, including unpaired surrogates.
    (*a).cmp(&b) as i32
}

#[derive(Deserialize)]
struct ItemInput {
    id: String,
    group: String,
    deps: Vec<String>,
    needs: Vec<String>,
    rerun: bool,
}

#[derive(Deserialize)]
struct GroupInput {
    key: String,
    file: Option<String>,
    coarse: Vec<String>,
    exact: bool,
    rerun: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SelectInput {
    items: Vec<ItemInput>,
    groups: Vec<GroupInput>,
    known: Vec<String>,
    structural: HashMap<String, String>,
    on_unknown: UnknownChange,
    changes: Vec<String>,
}

fn group_reason(reason: GroupReason) -> Value {
    match reason {
        GroupReason::Rerun => json!({ "_tag": "Rerun" }),
        GroupReason::File { path } => json!({ "_tag": "File", "path": path }),
        GroupReason::Residue { path } => json!({ "_tag": "Residue", "path": path }),
    }
}

fn item_reason(reason: ItemReason) -> Value {
    match reason {
        ItemReason::Rerun => json!({ "_tag": "Rerun" }),
        ItemReason::Dependency { path } => json!({ "_tag": "Dependency", "path": path }),
        ItemReason::Group { reason } => json!({ "_tag": "Group", "reason": group_reason(reason) }),
        ItemReason::NeededBy { id } => json!({ "_tag": "NeededBy", "id": id }),
    }
}

fn select_value(problem: SelectInput) -> Value {
    let result = selection::select(&SelectionProblem {
        items: problem
            .items
            .into_iter()
            .map(|item| SelectionItem {
                id: item.id,
                group: item.group,
                deps: item.deps,
                needs: item.needs,
                rerun: item.rerun,
            })
            .collect(),
        groups: problem
            .groups
            .into_iter()
            .map(|group| SelectionGroup {
                key: group.key,
                file: group.file,
                coarse: group.coarse,
                exact: group.exact,
                rerun: group.rerun,
            })
            .collect(),
        known: problem.known,
        structural: problem.structural,
        on_unknown: problem.on_unknown.into(),
        changes: problem.changes,
    });
    match result {
        Selection::Full { cause } => {
            let cause = match cause {
                FullCause::Structural { path, reason } => {
                    json!({ "_tag": "Structural", "path": path, "reason": reason })
                }
                FullCause::Unknown { path } => json!({ "_tag": "Unknown", "path": path }),
            };
            json!({ "_tag": "Full", "cause": cause })
        }
        Selection::Only {
            items,
            groups,
            mut item_reasons,
            mut group_reasons,
        } => {
            let item_reasons: serde_json::Map<_, _> = items
                .iter()
                .filter_map(|id| {
                    let reasons = item_reasons
                        .remove(id)?
                        .into_iter()
                        .map(item_reason)
                        .collect();
                    Some((id.clone(), Value::Array(reasons)))
                })
                .collect();
            let group_reasons: serde_json::Map<_, _> = groups
                .iter()
                .filter_map(|key| {
                    let reasons = group_reasons
                        .remove(key)?
                        .into_iter()
                        .map(group_reason)
                        .collect();
                    Some((key.clone(), Value::Array(reasons)))
                })
                .collect();
            json!({
                "_tag": "Only", "items": items, "groups": groups,
                "itemReasons": item_reasons, "groupReasons": group_reasons,
            })
        }
    }
}

#[napi]
pub fn select(env: &Env, problem: Value) -> Result<Unknown<'_>> {
    json_to_js(env, select_value(decode(problem, "selection problem")?))
}

#[napi]
pub fn select_json(problem_json: String) -> Result<String> {
    let problem = serde_json::from_str(&problem_json)
        .map_err(|error| invalid(format!("selection problem: {error}")))?;
    Ok(select_value(problem).to_string())
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SuiteDependencies {
    depends_on: Option<Vec<String>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum SuiteList {
    Descriptors(Vec<SuiteDescriptor>),
    Entries(Vec<(String, SuiteDependencies)>),
    Record(serde_json::Map<String, Value>),
}

#[derive(Deserialize)]
struct SuiteDescriptor {
    id: String,
    #[serde(flatten)]
    dependencies: SuiteDependencies,
}

#[napi]
pub fn find_suite_cycle(suites: Value) -> Result<Option<String>> {
    let suites = match decode(suites, "suites")? {
        SuiteList::Descriptors(suites) => suites
            .into_iter()
            .map(|suite| (suite.id, suite.dependencies))
            .collect(),
        SuiteList::Entries(suites) => suites,
        SuiteList::Record(suites) => suites
            .into_iter()
            .map(|(id, suite)| {
                decode(suite, "suite dependencies").map(|dependencies| (id, dependencies))
            })
            .collect::<Result<_>>()?,
    };
    let suites: Vec<_> = suites
        .into_iter()
        .map(|(id, suite)| (id, suite.depends_on.unwrap_or_default()))
        .collect();
    Ok(tiacore_core::cycle::find_suite_cycle(&suites).map(str::to_owned))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct VerdictArgs {
    expected: Vec<String>,
    executed: Vec<String>,
    selective_complete: bool,
    full_complete: bool,
    outcomes_equal: bool,
    dependencies_equal: bool,
    coverage_checked: bool,
    coverage_equal: bool,
}

#[napi]
pub fn compute_verdict(input: Value) -> Result<Value> {
    let input: VerdictArgs = decode(input, "verdict input")?;
    let result = verdict::compute_verdict(&VerdictInput {
        expected: input.expected,
        executed: input.executed,
        guards: Guards {
            selective_complete: input.selective_complete,
            full_complete: input.full_complete,
            outcomes_equal: input.outcomes_equal,
            dependencies_equal: input.dependencies_equal,
            coverage_checked: input.coverage_checked,
            coverage_equal: input.coverage_equal,
        },
    });
    let issues: Vec<_> = result
        .issues
        .into_iter()
        .map(|issue| match issue {
            VerdictIssue::SelectionMiss => {
                json!({ "code": "selection-miss", "missed": result.missed })
            }
            VerdictIssue::IncompleteSelectiveGraph => {
                json!({ "code": "incomplete-graph", "phase": "selective" })
            }
            VerdictIssue::IncompleteFullGraph => {
                json!({ "code": "incomplete-graph", "phase": "full" })
            }
            VerdictIssue::OutcomeMismatch => json!({ "code": "outcome-mismatch" }),
            VerdictIssue::DependencyMismatch => json!({ "code": "dependency-mismatch" }),
            VerdictIssue::CoverageMismatch => json!({ "code": "coverage-mismatch" }),
        })
        .collect();
    Ok(json!({ "issues": issues, "missed": result.missed, "verified": result.verified }))
}

#[derive(Deserialize)]
struct PhaseInput {
    scope: Vec<String>,
    executed: Vec<String>,
    outcomes: HashMap<String, tiacore_wire::verification::TiaSuiteOutcome>,
}

fn phase(value: Value) -> Result<SuitePhaseOutcomes> {
    use tiacore_wire::verification::TiaSuiteOutcome;
    let input: PhaseInput = decode(value, "suite outcomes")?;
    Ok(SuitePhaseOutcomes {
        scope: input.scope,
        executed: input.executed,
        outcomes: input
            .outcomes
            .into_iter()
            .map(|(id, outcome)| {
                let outcome = match outcome {
                    TiaSuiteOutcome::Passed => Outcome::Passed,
                    TiaSuiteOutcome::Failed => Outcome::Failed,
                    TiaSuiteOutcome::Unknown => Outcome::Unknown,
                };
                (id, outcome)
            })
            .collect(),
    })
}

#[napi]
pub fn suite_outcomes_equal(selective: Value, full: Value) -> Result<bool> {
    Ok(verdict::suite_outcomes_equal(
        &phase(selective)?,
        &phase(full)?,
    ))
}

#[napi]
pub fn archive_key(sha256: String) -> String {
    retention::archive_key(&sha256)
}

#[napi]
pub fn is_archive_key(name: String) -> bool {
    retention::is_archive_key(&name)
}

pub(crate) fn decode_retention(value: &Value) -> Result<Retention> {
    match value {
        Value::Null => Ok(Retention::Default),
        Value::Bool(false) => Ok(Retention::Disabled),
        Value::Object(fields) => {
            let number = |key| {
                fields
                    .get(key)
                    .map(|value| value.as_f64().unwrap_or(f64::NAN))
            };
            Ok(Retention::Options(RetentionOptions {
                keep: number("keep"),
                max_age_days: number("maxAgeDays"),
            }))
        }
        _ => Err(invalid("TIA artifact retention must be an object or false")),
    }
}

#[napi]
pub fn retention_problem(retention: Option<Value>) -> Result<Option<String>> {
    let retention = decode_retention(&retention.unwrap_or_default())?;
    Ok(retention::retention_problem(retention).map(str::to_owned))
}

#[napi]
pub fn resolve_retention(retention: Option<Value>) -> Result<Value> {
    let retention = decode_retention(&retention.unwrap_or_default())?;
    if let Some(problem) = retention::retention_problem(retention) {
        return Err(invalid(problem));
    }
    Ok(match retention::resolve_retention(retention) {
        Some(policy) => match policy.max_age_ms {
            Some(max_age_ms) => json!({ "keep": policy.keep, "maxAgeMs": max_age_ms }),
            None => json!({ "keep": policy.keep }),
        },
        None => Value::Null,
    })
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ArchiveInput {
    key: String,
    modified_ms: f64,
    #[serde(flatten)]
    fields: serde_json::Map<String, Value>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PolicyInput {
    keep: u64,
    max_age_ms: Option<f64>,
}

#[napi]
pub fn prune_candidates(
    env: &Env,
    archives: Value,
    policy: Value,
    now_ms: f64,
    protected_keys: Vec<String>,
) -> Result<Unknown<'_>> {
    let archives: Vec<ArchiveInput> = decode(archives, "archives")?;
    let policy: PolicyInput = decode(policy, "retention policy")?;
    let (files, fields): (Vec<_>, Vec<_>) = archives
        .into_iter()
        .map(|archive| {
            (
                ArchiveFile {
                    key: archive.key,
                    modified_ms: archive.modified_ms,
                },
                archive.fields,
            )
        })
        .unzip();
    let indices: HashMap<_, _> = files
        .iter()
        .enumerate()
        .map(|(index, file)| (std::ptr::from_ref(file), index))
        .collect();
    let protected: HashSet<_> = protected_keys.into_iter().collect();
    let pruned = retention::prune_candidates(
        &files,
        RetentionPolicy {
            keep: policy.keep,
            max_age_ms: policy.max_age_ms,
        },
        now_ms,
        &protected,
    );
    json_to_js(
        env,
        Value::Array(
            pruned
                .into_iter()
                .map(|file| {
                    let mut record = fields[indices[&std::ptr::from_ref(file)]].clone();
                    record.insert("key".into(), json!(file.key));
                    record.insert("modifiedMs".into(), json!(file.modified_ms));
                    Value::Object(record)
                })
                .collect(),
        ),
    )
}

#[napi]
#[allow(clippy::too_many_arguments)]
pub fn gate_denial(
    fresh: bool,
    has_baseline: bool,
    complete: bool,
    coverage_requested: bool,
    coverage_complete: bool,
    fingerprint_match: bool,
    environment_match: bool,
    changes_available: bool,
) -> u8 {
    tiacore_scalar::gate_denial(
        fresh,
        has_baseline,
        complete,
        coverage_requested,
        coverage_complete,
        fingerprint_match,
        environment_match,
        changes_available,
    )
}

#[napi]
pub fn artifact_publishable(complete: bool, partition: bool) -> bool {
    tiacore_scalar::artifact_publishable(complete, partition)
}

#[napi]
pub fn artifact_promotable(
    require_coverage: bool,
    complete: bool,
    partition: bool,
    coverage_complete: bool,
) -> bool {
    tiacore_scalar::artifact_promotable(require_coverage, complete, partition, coverage_complete)
}

#[napi]
pub fn replayable(state: u8, selected_item: bool, selected_group: bool) -> bool {
    tiacore_scalar::replayable(state, selected_item, selected_group)
}

#[napi]
pub fn must_run(state: u8, selected_item: bool, selected_group: bool) -> bool {
    tiacore_scalar::must_run(state, selected_item, selected_group)
}

pub(crate) fn counter(value: f64) -> Result<u64> {
    const MAX_SAFE_INTEGER: f64 = 9_007_199_254_740_991.0;
    if !(0.0..=MAX_SAFE_INTEGER).contains(&value) || value.fract() != 0.0 {
        return Err(invalid("expected a nonnegative safe integer counter"));
    }
    Ok(value as u64)
}

#[napi]
pub fn counter_delta(prev: f64, next: f64) -> Result<f64> {
    Ok(tiacore_scalar::counter_delta(counter(prev)?, counter(next)?) as f64)
}

#[napi]
#[allow(clippy::too_many_arguments)]
pub fn archive_entry_allowed(
    listed: f64,
    max_entries: f64,
    compressed: f64,
    declared: f64,
    entry_limit: f64,
    used_expanded: f64,
    max_expanded: f64,
    ratio_floor: f64,
    max_ratio: f64,
) -> Result<bool> {
    Ok(tiacore_scalar::archive_entry_allowed(
        counter(listed)?,
        counter(max_entries)?,
        counter(compressed)?,
        counter(declared)?,
        counter(entry_limit)?,
        counter(used_expanded)?,
        counter(max_expanded)?,
        counter(ratio_floor)?,
        counter(max_ratio)?,
    ))
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "lowercase")]
enum WindowEvent {
    Gap { after: Vec<f64> },
    Body { id: usize, after: Vec<f64> },
    Leftover { after: Vec<f64> },
}

#[napi]
pub struct NativeCoverageWindow(CoverageWindowAcc);

#[napi]
impl NativeCoverageWindow {
    #[napi(constructor)]
    pub fn new(start: Vec<f64>) -> Result<Self> {
        let start = start.into_iter().map(counter).collect::<Result<_>>()?;
        Ok(Self(CoverageWindowAcc::new(start)))
    }

    #[napi]
    pub fn apply(&mut self, event: Value) -> Result<()> {
        let snapshot = |after: Vec<f64>| after.into_iter().map(counter).collect::<Result<Vec<_>>>();
        let event = match decode(event, "coverage event")? {
            WindowEvent::Gap { after } => CoverageEvent::Gap(snapshot(after)?),
            WindowEvent::Body { id, after } => CoverageEvent::Body {
                id,
                after: snapshot(after)?,
            },
            WindowEvent::Leftover { after } => CoverageEvent::Leftover(snapshot(after)?),
        };
        self.0.apply(event).map_err(|error| {
            invalid(match error {
                WindowError::CounterCount => "coverage event has a different counter count",
                WindowError::CounterDecreased => "coverage event decreased a counter",
            })
        })
    }

    #[napi]
    pub fn boundary(&self) -> Value {
        json!(self.0.boundary())
    }

    #[napi]
    pub fn collection(&self) -> Value {
        json!(self.0.collection())
    }

    #[napi]
    pub fn tests(&self) -> Value {
        Value::Array(
            self.0
                .tests()
                .iter()
                .map(|delta| json!({ "id": delta.id, "counters": delta.counters }))
                .collect(),
        )
    }
}
