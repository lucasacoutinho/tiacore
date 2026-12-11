use std::collections::HashSet;

use tiacore_core::canonical::cmp_utf16;
use tiacore_scalar::{must_run, replayable, STATE_FAILED, STATE_PASSED, STATE_SKIPPED};
use tiacore_wire::{
    runtime_graph::{CachedTestResult, CachedTestState},
    verification::{RunMode, TiaReplayRunEvent},
};

use crate::plan::runtime::RunPlan;

pub struct ReplaySelection<'a> {
    items: HashSet<&'a str>,
    files: HashSet<&'a str>,
}

fn state_code(state: CachedTestState) -> u8 {
    match state {
        CachedTestState::Failed => STATE_FAILED,
        CachedTestState::Passed => STATE_PASSED,
        CachedTestState::Skipped => STATE_SKIPPED,
    }
}

impl<'a> ReplaySelection<'a> {
    pub fn new(items: &'a [String], files: &'a [String]) -> Self {
        Self {
            items: items.iter().map(String::as_str).collect(),
            files: files.iter().map(String::as_str).collect(),
        }
    }

    pub fn replayable(&self, result: &CachedTestResult) -> bool {
        replayable(
            state_code(result.state),
            self.items.contains(result.id.as_str()),
            self.files.contains(result.file.as_str()),
        )
    }

    pub fn must_run(&self, result: &CachedTestResult) -> bool {
        must_run(
            state_code(result.state),
            self.items.contains(result.id.as_str()),
            self.files.contains(result.file.as_str()),
        )
    }
}

pub fn replayed_results(plan: &RunPlan) -> Vec<&CachedTestResult> {
    let Some(graph) = plan.graph.as_ref().filter(|_| plan.mode == RunMode::Replay) else {
        return Vec::new();
    };
    let selection = ReplaySelection::new(&plan.affected_test_ids, &plan.whole_test_files);
    let mut results: Vec<_> = graph
        .results
        .values()
        .filter(|result| selection.replayable(result))
        .collect();
    results.sort_by(|a, b| cmp_utf16(&a.id, &b.id));
    results
}

pub fn replay_run_event(plan: &RunPlan) -> TiaReplayRunEvent {
    plan.event.clone()
}

pub trait ReplayAdapter {
    fn on_run_start(&self, _plan: &TiaReplayRunEvent) -> Result<(), String> {
        Ok(())
    }
    fn on_test_replayed(&self, _result: &CachedTestResult) -> Result<(), String> {
        Ok(())
    }
    fn on_run_complete(&self, _event: &ReplayComplete<'_>) -> Result<(), String> {
        Ok(())
    }
}

pub struct ReplayComplete<'a> {
    pub plan: &'a TiaReplayRunEvent,
    pub executed_test_files: &'a [String],
    pub coverage_report_directory: Option<&'a str>,
}

fn notify<T: ReplayAdapter + ?Sized>(
    adapters: &[impl AsRef<T>],
    name: &str,
    call: impl Fn(&T) -> Result<(), String>,
    warn: &impl Fn(String),
) {
    for adapter in adapters {
        if let Err(error) = call(adapter.as_ref()) {
            warn(format!("TIA replay adapter {name} failed: {error}"));
        }
    }
}

pub fn notify_run_start<T: ReplayAdapter + ?Sized>(
    adapters: &[impl AsRef<T>],
    plan: &RunPlan,
    warn: impl Fn(String),
) {
    notify(
        adapters,
        "onRunStart",
        |adapter| adapter.on_run_start(&plan.event),
        &warn,
    );
    for result in replayed_results(plan) {
        notify(
            adapters,
            "onTestReplayed",
            |adapter| adapter.on_test_replayed(result),
            &warn,
        );
    }
}

pub fn notify_run_complete<T: ReplayAdapter + ?Sized>(
    adapters: &[impl AsRef<T>],
    event: &ReplayComplete<'_>,
    warn: impl Fn(String),
) {
    notify(
        adapters,
        "onRunComplete",
        |adapter| adapter.on_run_complete(event),
        &warn,
    );
}
