use std::{
    collections::{HashMap, HashSet},
    sync::LazyLock,
};

use regex::Regex;
use serde::{Deserialize, Serialize};
use tiacore_core::{
    canonical::{cmp_utf16, sort_utf16},
    select::{
        select, FullCause, GroupReason, ItemReason, Selection, SelectionGroup, SelectionItem,
        SelectionProblem,
    },
};
use tiacore_scalar::{
    gate_denial, GATE_ADMITTED, GATE_CHANGES_UNAVAILABLE, GATE_COVERAGE_INCOMPLETE,
    GATE_ENVIRONMENT, GATE_FINGERPRINT, GATE_FRESH, GATE_INCOMPLETE, GATE_NO_GRAPH,
};
use tiacore_wire::{
    runtime_graph::{CachedTestResult, CachedTestState, TiaRuntimeGraph},
    verification::{RunMode, RunPlanBaseline, RunPlanDecision, TiaReplayRunEvent},
};

use super::protocol::UnknownChange;
use crate::{
    baseline::fingerprint::is_structural_file, glob::GlobMatcher, plural, replay::ReplaySelection,
    sorted_unique,
};

static TEST_FILE_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?:^|/)(?:__tests__/.*|[^/]+\.(?:test|spec))\.(?:[cm]?[jt]sx?)$").unwrap()
});

#[derive(Clone, Debug, Default)]
pub struct RuntimePlanOptions {
    pub fresh: bool,
    pub ignore_changes: Vec<String>,
    pub on_unknown_change: UnknownChange,
}

pub struct RuntimePlanInput<'a> {
    pub baseline: &'a RunPlanBaseline,
    pub coverage_requested: bool,
    /// Hosts with a separate environment fingerprint can supply its comparison.
    pub environment_matches: bool,
    pub fingerprint: &'a str,
    pub graph: Option<&'a TiaRuntimeGraph>,
    pub options: &'a RuntimePlanOptions,
    pub test_files: Option<&'a [String]>,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct RunPlan {
    #[serde(flatten)]
    pub event: TiaReplayRunEvent,
    pub graph: Option<TiaRuntimeGraph>,
}

impl std::ops::Deref for RunPlan {
    type Target = TiaReplayRunEvent;

    fn deref(&self) -> &Self::Target {
        &self.event
    }
}

fn full_run(
    reason: impl Into<String>,
    input: &RuntimePlanInput<'_>,
    changed_files: Vec<String>,
) -> RunPlan {
    let reason = reason.into();
    RunPlan {
        event: TiaReplayRunEvent {
            affected_test_ids: Vec::new(),
            affected_tests: Vec::new(),
            baseline: input.baseline.clone(),
            changed_files,
            decisions: vec![RunPlanDecision::Run {
                reasons: vec![reason.clone()],
            }],
            mode: RunMode::Record,
            reason,
            replayed_tests: 0,
            whole_test_files: Vec::new(),
        },
        graph: input.graph.cloned(),
    }
}

fn denial(input: &RuntimePlanInput<'_>, changes_available: bool) -> Option<&'static str> {
    let graph = input.graph;
    match gate_denial(
        input.options.fresh,
        graph.is_some(),
        graph.is_some_and(|graph| graph.complete),
        input.coverage_requested,
        graph.is_some_and(|graph| graph.coverage_complete),
        graph.is_some_and(|graph| graph.fingerprint == input.fingerprint),
        input.environment_matches,
        changes_available,
    ) {
        GATE_ADMITTED => None,
        GATE_FRESH => Some("fresh graph requested"),
        GATE_NO_GRAPH => Some("no compatible graph found"),
        GATE_INCOMPLETE => Some("the previous graph is incomplete"),
        GATE_COVERAGE_INCOMPLETE => Some("the cached coverage graph is incomplete"),
        GATE_FINGERPRINT => Some("project structure changed"),
        GATE_ENVIRONMENT => Some("execution environment changed"),
        GATE_CHANGES_UNAVAILABLE => Some("the recorded commit is unavailable"),
        _ => unreachable!("unknown scalar admission code"),
    }
}

pub fn gate_runtime_plan(input: &RuntimePlanInput<'_>) -> Option<RunPlan> {
    denial(input, true).map(|reason| full_run(reason, input, Vec::new()))
}

pub fn changes_unavailable_plan(input: &RuntimePlanInput<'_>) -> RunPlan {
    full_run(
        denial(input, false).expect("changes are unavailable"),
        input,
        Vec::new(),
    )
}

pub fn plan_runtime(
    input: &RuntimePlanInput<'_>,
    changes: Option<&[String]>,
    exists: impl Fn(&str) -> bool,
) -> RunPlan {
    if let Some(reason) = denial(input, changes.is_some()) {
        return full_run(reason, input, Vec::new());
    }
    plan_runtime_changes(input, changes.expect("admitted changes"), exists)
}

pub fn runtime_plan_candidates(graph: &TiaRuntimeGraph, changes: &[String]) -> Vec<String> {
    sorted_unique(
        graph
            .edges
            .keys()
            .cloned()
            .chain(graph.test_edges.values().map(|edge| edge.file.clone()))
            .chain(graph.results.values().map(|result| result.file.clone()))
            .chain(
                changes
                    .iter()
                    .filter(|file| TEST_FILE_PATTERN.is_match(file))
                    .cloned(),
            ),
    )
}

pub fn plan_runtime_changes(
    input: &RuntimePlanInput<'_>,
    changes: &[String],
    exists: impl Fn(&str) -> bool,
) -> RunPlan {
    let Some(graph) = input.graph else {
        return full_run("no compatible graph found", input, Vec::new());
    };
    let direct = input.test_files.map(GlobMatcher::new);
    let ignored = GlobMatcher::new(&input.options.ignore_changes);
    let inexact: HashSet<_> = graph
        .results
        .values()
        .filter(|result| {
            result.state != CachedTestState::Skipped
                && !result.id.starts_with("module:")
                && !graph.test_edges.contains_key(&result.id)
        })
        .map(|result| result.file.as_str())
        .collect();
    let present = runtime_plan_candidates(graph, changes);
    let present: HashSet<_> = present
        .iter()
        .map(String::as_str)
        .filter(|file| exists(file))
        .collect();
    let mut group_failures = HashMap::<&str, Vec<&CachedTestResult>>::new();
    let mut case_failures = HashMap::new();
    for result in graph.results.values().filter(|result| {
        result.state == CachedTestState::Failed && present.contains(result.file.as_str())
    }) {
        if result.id.starts_with("module:") || inexact.contains(result.file.as_str()) {
            group_failures.entry(&result.file).or_default().push(result);
        } else {
            case_failures.insert(result.id.as_str(), result);
        }
    }
    let changed_tests: HashSet<_> = changes
        .iter()
        .filter(|file| TEST_FILE_PATTERN.is_match(file))
        .map(String::as_str)
        .collect();
    let groups = present
        .iter()
        .map(|&file| {
            let selects_itself = changed_tests.contains(file)
                && direct.as_ref().is_none_or(|matcher| matcher.is_match(file));
            let coarse = graph
                .edges
                .get(file)
                .into_iter()
                .flatten()
                .filter(|source| !selects_itself || source.as_str() != file)
                .cloned()
                .collect();
            SelectionGroup {
                coarse,
                exact: !inexact.contains(file),
                file: selects_itself.then(|| file.to_owned()),
                key: file.to_owned(),
                rerun: group_failures.contains_key(file),
            }
        })
        .collect();
    let items = graph
        .test_edges
        .iter()
        .filter(|(_, edge)| present.contains(edge.file.as_str()))
        .map(|(id, edge)| SelectionItem {
            deps: edge.files.clone(),
            group: edge.file.clone(),
            id: id.clone(),
            needs: Vec::new(),
            rerun: case_failures.contains_key(id.as_str()),
        })
        .collect();
    let structural = changes
        .iter()
        .filter(|file| is_structural_file(file))
        .map(|file| (file.clone(), "structural file changed".into()))
        .collect();
    let known = graph
        .edges
        .values()
        .flatten()
        .cloned()
        .chain(
            changes
                .iter()
                .filter(|file| changed_tests.contains(file.as_str()) || ignored.is_match(file))
                .cloned(),
        )
        .collect();
    let (affected, whole_test_files, item_reasons, group_reasons) =
        match select(&SelectionProblem {
            changes: changes.to_vec(),
            groups,
            items,
            known,
            on_unknown: input.options.on_unknown_change.into(),
            structural,
        }) {
            Selection::Full { cause } => {
                let reason = match cause {
                    FullCause::Structural { path, reason } => format!("{reason}: {path}"),
                    FullCause::Unknown { path } => {
                        format!("changed file is unknown to the graph: {path}")
                    }
                };
                return full_run(reason, input, changes.to_vec());
            }
            Selection::Only {
                items,
                groups,
                item_reasons,
                group_reasons,
            } => (items, groups, item_reasons, group_reasons),
        };

    let whole: HashSet<_> = whole_test_files.iter().map(String::as_str).collect();
    let affected_tests = sorted_unique(
        whole_test_files.iter().cloned().chain(
            affected
                .iter()
                .filter_map(|id| graph.test_edges.get(id))
                .map(|edge| edge.file.clone()),
        ),
    );
    let affected_test_ids: Vec<_> = affected
        .into_iter()
        .filter(|id| !whole.contains(graph.test_edges[id].file.as_str()))
        .collect();
    let mut decisions = Vec::new();
    for file in &whole_test_files {
        let failures = group_failures
            .get(file.as_str())
            .map(Vec::as_slice)
            .unwrap_or_default();
        let reasons =
            group_reasons
                .get(file)
                .into_iter()
                .flatten()
                .flat_map(|reason| match reason {
                    GroupReason::File { path } => vec![format!("test file changed: {path}")],
                    GroupReason::Rerun => failures
                        .iter()
                        .map(|result| format!("previous test failed: {}", result.full_name))
                        .collect(),
                    GroupReason::Residue { path } => vec![
                        format!("observed dependency changed: {path}"),
                        format!("test-level dependency metadata is incomplete for change: {path}"),
                    ],
                });
        decisions.push(RunPlanDecision::TestFile {
            file: file.clone(),
            reasons: sorted_unique(reasons),
        });
    }
    for id in &affected_test_ids {
        let reasons =
            item_reasons
                .get(id)
                .into_iter()
                .flatten()
                .filter_map(|reason| match reason {
                    ItemReason::Dependency { path } => {
                        Some(format!("observed dependency changed: {path}"))
                    }
                    ItemReason::Rerun => case_failures
                        .get(id.as_str())
                        .map(|result| format!("previous test failed: {}", result.full_name)),
                    _ => None,
                });
        decisions.push(RunPlanDecision::TestCase {
            file: graph.test_edges[id].file.clone(),
            id: id.clone(),
            reasons: sorted_unique(reasons),
        });
    }
    decisions.sort_by(|a, b| cmp_utf16(&decision_key(a), &decision_key(b)));
    let reason = if affected_tests.is_empty() {
        "no affected test files".to_owned()
    } else {
        let cases = plural(affected_test_ids.len(), "affected test case");
        let files = plural(affected_tests.len(), "test file");
        let mut reason = format!("{cases} in {files}");
        if !whole_test_files.is_empty() {
            reason.push_str(&format!(
                "; {}",
                plural(whole_test_files.len(), "whole-file fallback")
            ));
        }
        reason
    };
    let mut graph = graph.clone();
    graph
        .results
        .retain(|_, result| present.contains(result.file.as_str()));
    let replay = ReplaySelection::new(&affected_test_ids, &whole_test_files);
    let replayed_tests = graph
        .results
        .values()
        .filter(|result| replay.replayable(result))
        .count() as u64;
    let mut whole_test_files = whole_test_files;
    sort_utf16(&mut whole_test_files);
    RunPlan {
        event: TiaReplayRunEvent {
            affected_test_ids,
            affected_tests,
            baseline: input.baseline.clone(),
            changed_files: changes.to_vec(),
            decisions,
            mode: RunMode::Replay,
            reason,
            replayed_tests,
            whole_test_files,
        },
        graph: Some(graph),
    }
}

fn decision_key(decision: &RunPlanDecision) -> String {
    match decision {
        RunPlanDecision::Run { .. } => "run\0\0".into(),
        RunPlanDecision::TestCase { file, id, .. } => format!("test-case\0{file}\0{id}"),
        RunPlanDecision::TestFile { file, .. } => format!("test-file\0{file}\0"),
    }
}
