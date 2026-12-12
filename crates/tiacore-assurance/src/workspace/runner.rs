use std::{
    collections::{BTreeSet, HashMap, HashSet},
    path::Path,
    sync::mpsc,
    thread,
    time::Instant,
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tiacore_core::cycle::indexed_cycle;
use tiacore_engine::scheduling::normalized_concurrency;
use tiacore_wire::TiaError;

use crate::{format_json, invalid, io_error, milliseconds, process, trim_text, write_json};

use super::options::{TiaWorkspaceLane, TiaWorkspaceOptions};

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum LaneStatus {
    Blocked,
    Failed,
    Passed,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TiaWorkspaceLaneResult {
    pub duration: f64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub error: Option<String>,
    pub id: String,
    #[serde(
        default,
        deserialize_with = "present_value",
        skip_serializing_if = "Option::is_none"
    )]
    pub result: Option<Value>,
    pub status: LaneStatus,
}

fn present_value<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<Value>, D::Error> {
    Value::deserialize(deserializer).map(Some)
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct TiaWorkspaceResult {
    pub lanes: Vec<TiaWorkspaceLaneResult>,
    pub success: bool,
}

impl TiaWorkspaceResult {
    pub fn format_json(&self) -> Result<String, TiaError> {
        format_json(self)
    }

    pub fn write(&self, path: impl AsRef<Path>) -> Result<(), TiaError> {
        write_json(path.as_ref(), self)
    }
}

fn dependency_graph(lanes: &[TiaWorkspaceLane]) -> Result<Vec<Vec<usize>>, TiaError> {
    let mut names = HashMap::new();
    for (index, lane) in lanes.iter().enumerate() {
        if trim_text(&lane.id).is_empty() || names.insert(lane.id.as_str(), index).is_some() {
            return Err(invalid(format!(
                "duplicate or empty TIA workspace lane id: {}",
                lane.id
            )));
        }
        if trim_text(&lane.command).is_empty() {
            return Err(invalid(format!(
                "TIA workspace lane {} command cannot be empty",
                lane.id
            )));
        }
    }
    let graph: Vec<Vec<_>> = lanes
        .iter()
        .map(|lane| {
            lane.depends_on
                .iter()
                .map(|dependency| {
                    names.get(dependency.as_str()).copied().ok_or_else(|| {
                        invalid(format!(
                            "TIA workspace lane {} depends on unknown lane {dependency}",
                            lane.id
                        ))
                    })
                })
                .collect()
        })
        .collect::<Result<_, _>>()?;
    if let Some(index) = indexed_cycle(&graph) {
        return Err(invalid(format!(
            "TIA workspace lane dependency cycle includes {}",
            lanes[index].id
        )));
    }
    Ok(graph)
}

pub struct TiaWorkspaceRunner {
    options: TiaWorkspaceOptions,
    dependencies: Vec<Vec<usize>>,
    concurrency: usize,
}

impl TiaWorkspaceRunner {
    pub fn new(options: TiaWorkspaceOptions) -> Result<Self, TiaError> {
        let concurrency = normalized_concurrency(options.concurrency)?;
        let dependencies = dependency_graph(&options.lanes)?;
        Ok(Self {
            options,
            dependencies,
            concurrency,
        })
    }

    pub fn run(&self) -> Result<TiaWorkspaceResult, TiaError> {
        self.run_with(run_command_lane)
    }

    /// Uses a caller-provided executor. Ready lanes are considered in lane ID order.
    /// A false `success` or nonzero `status` fails a lane.
    pub fn run_with(
        &self,
        execute: impl Fn(&TiaWorkspaceLane, &Path) -> Result<Value, TiaError> + Sync,
    ) -> Result<TiaWorkspaceResult, TiaError> {
        let root =
            std::path::absolute(self.options.root.as_deref().unwrap_or(".")).map_err(io_error)?;
        let lanes = &self.options.lanes;
        let mut schedule = Schedule::new(&self.dependencies, lanes);
        thread::scope(|scope| {
            let (send, receive) = mpsc::channel();
            loop {
                for (index, outcome) in receive.try_iter() {
                    schedule.finish(index, outcome, lanes);
                }
                let next = schedule.ready.iter().copied().find(|&(_, index)| {
                    schedule
                        .block_reason(index, lanes, self.options.fail_fast)
                        .is_some()
                        || (schedule.active < self.concurrency
                            && lanes[index]
                                .resource_locks
                                .iter()
                                .all(|lock| !schedule.locks.contains(lock.as_str())))
                });
                if let Some(entry @ (_, index)) = next {
                    schedule.ready.remove(&entry);
                    let lane = &lanes[index];
                    if let Some(error) = schedule.block_reason(index, lanes, self.options.fail_fast)
                    {
                        schedule.record(
                            index,
                            TiaWorkspaceLaneResult {
                                duration: 0.0,
                                error: Some(error),
                                id: lane.id.clone(),
                                result: None,
                                status: LaneStatus::Blocked,
                            },
                            lanes,
                        );
                        continue;
                    }
                    let send = send.clone();
                    let execute = &execute;
                    let cwd = root.join(lane.cwd.as_deref().unwrap_or("."));
                    schedule.active += 1;
                    schedule
                        .locks
                        .extend(lane.resource_locks.iter().map(String::as_str));
                    let launch = thread::Builder::new().spawn_scoped(scope, move || {
                        let started = Instant::now();
                        let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                            execute(lane, &cwd)
                        }))
                        .unwrap_or_else(|panic| {
                            let message = panic
                                .downcast_ref::<String>()
                                .map(String::as_str)
                                .or_else(|| panic.downcast_ref::<&str>().copied())
                                .unwrap_or("TIA workspace lane executor panicked");
                            Err(invalid(message))
                        });
                        let result = lane_result(lane, milliseconds(started.elapsed()), result);
                        let _ = send.send((index, result));
                    });
                    if let Err(error) = launch {
                        schedule.finish(index, lane_result(lane, 0.0, Err(io_error(error))), lanes);
                    }
                } else if schedule.active == 0 {
                    break;
                } else {
                    let (index, outcome) = receive
                        .recv()
                        .expect("active workspace lane reports completion");
                    schedule.finish(index, outcome, lanes);
                }
            }
        });
        let lanes = schedule
            .results
            .into_iter()
            .collect::<Option<Vec<_>>>()
            .ok_or_else(|| TiaError::Failed {
                message: "TIA workspace scheduler could not make progress".into(),
                silent: false,
            })?;
        let success = lanes.iter().all(|lane| lane.status == LaneStatus::Passed);
        Ok(TiaWorkspaceResult { lanes, success })
    }
}

/// Executes a configured command lane with inherited terminal output.
pub fn run_command_lane(lane: &TiaWorkspaceLane, cwd: &Path) -> Result<Value, TiaError> {
    let environment = lane
        .environment
        .iter()
        .map(|(key, value)| (key.clone(), value.as_deref().map(Into::into)))
        .collect();
    let status = process::terminal(&lane.command, &lane.arguments, cwd, &environment)?;
    Ok(json!({ "status": status }))
}

fn lane_result(
    lane: &TiaWorkspaceLane,
    duration: f64,
    outcome: Result<Value, TiaError>,
) -> TiaWorkspaceLaneResult {
    let (error, result, passed) = match outcome {
        Ok(value) => {
            let passed = value.get("success") != Some(&Value::Bool(false))
                && value
                    .get("status")
                    .is_none_or(|status| status.as_f64() == Some(0.0));
            (None, Some(value), passed)
        }
        Err(error) => (Some(error.to_string()), None, false),
    };
    TiaWorkspaceLaneResult {
        duration,
        error,
        id: lane.id.clone(),
        result,
        status: if passed {
            LaneStatus::Passed
        } else {
            LaneStatus::Failed
        },
    }
}

struct Schedule<'a> {
    dependencies: &'a [Vec<usize>],
    dependents: Vec<Vec<usize>>,
    remaining: Vec<usize>,
    ready: BTreeSet<(&'a str, usize)>,
    results: Vec<Option<TiaWorkspaceLaneResult>>,
    locks: HashSet<&'a str>,
    active: usize,
    failed: bool,
}

impl<'a> Schedule<'a> {
    fn new(dependencies: &'a [Vec<usize>], lanes: &'a [TiaWorkspaceLane]) -> Self {
        let mut dependents = vec![Vec::new(); dependencies.len()];
        for (index, deps) in dependencies.iter().enumerate() {
            for &dep in deps {
                dependents[dep].push(index);
            }
        }
        Self {
            dependencies,
            dependents,
            remaining: dependencies.iter().map(Vec::len).collect(),
            ready: dependencies
                .iter()
                .enumerate()
                .filter_map(|(index, deps)| {
                    deps.is_empty().then_some((lanes[index].id.as_str(), index))
                })
                .collect(),
            results: vec![None; dependencies.len()],
            locks: HashSet::new(),
            active: 0,
            failed: false,
        }
    }

    fn block_reason(
        &self,
        index: usize,
        lanes: &[TiaWorkspaceLane],
        fail_fast: bool,
    ) -> Option<String> {
        self.dependencies[index]
            .iter()
            .find(|&&dep| {
                self.results[dep]
                    .as_ref()
                    .is_some_and(|result| result.status != LaneStatus::Passed)
            })
            .map(|&dep| format!("dependency {} did not pass", lanes[dep].id))
            .or_else(|| {
                (fail_fast && self.failed)
                    .then(|| "workspace stopped after an earlier lane failed".into())
            })
    }

    fn record(
        &mut self,
        index: usize,
        result: TiaWorkspaceLaneResult,
        lanes: &'a [TiaWorkspaceLane],
    ) {
        self.failed |= result.status == LaneStatus::Failed;
        self.results[index] = Some(result);
        for &dependent in &self.dependents[index] {
            self.remaining[dependent] -= 1;
            if self.remaining[dependent] == 0 {
                self.ready.insert((lanes[dependent].id.as_str(), dependent));
            }
        }
    }

    fn finish(
        &mut self,
        index: usize,
        result: TiaWorkspaceLaneResult,
        lanes: &'a [TiaWorkspaceLane],
    ) {
        self.active -= 1;
        for lock in &lanes[index].resource_locks {
            self.locks.remove(lock.as_str());
        }
        self.record(index, result, lanes);
    }
}
