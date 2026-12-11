use std::{
    collections::{BTreeSet, HashMap, HashSet},
    sync::mpsc,
    thread,
};

use tiacore_core::{canonical::cmp_utf16, cycle::indexed_cycle};
use tiacore_wire::{protocol::TiaSuiteDescriptor, TiaError};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SuiteExecution {
    pub suite_id: String,
    pub status: i32,
}

pub fn normalized_concurrency(value: Option<f64>) -> Result<usize, TiaError> {
    let Some(value) = value else {
        return Ok(thread::available_parallelism().map_or(1, |count| count.get().min(4)));
    };
    if !value.is_finite() {
        return Err(TiaError::Invalid(
            "TIA concurrency must be a finite number".into(),
        ));
    }
    Ok(value.floor().max(1.0) as usize)
}

/// Tracks runnable suites in input order. Dependencies outside the supplied
/// selection are already handled by the caller's plan and policy.
pub struct SuiteScheduler<'a> {
    suites: &'a [TiaSuiteDescriptor],
    remaining: Vec<usize>,
    dependents: Vec<Vec<usize>>,
    ready: BTreeSet<usize>,
    active: HashSet<usize>,
    locks: HashSet<&'a str>,
    max_concurrency: usize,
}

impl<'a> SuiteScheduler<'a> {
    pub fn new(suites: &'a [TiaSuiteDescriptor], max_concurrency: usize) -> Result<Self, TiaError> {
        if max_concurrency == 0 {
            return Err(TiaError::Invalid(
                "TIA adapter maxConcurrency must be a positive integer".into(),
            ));
        }
        let mut indices = HashMap::new();
        for (index, suite) in suites.iter().enumerate() {
            if indices.insert(suite.id.as_str(), index).is_some() {
                return Err(TiaError::Invalid(format!(
                    "duplicate TIA suite id: {}",
                    suite.id
                )));
            }
        }
        let graph: Vec<Vec<_>> = suites
            .iter()
            .map(|suite| {
                suite
                    .depends_on
                    .iter()
                    .flatten()
                    .filter_map(|id| indices.get(id.as_str()).copied())
                    .collect::<BTreeSet<_>>()
                    .into_iter()
                    .collect()
            })
            .collect();
        if let Some(cycle) = indexed_cycle(&graph) {
            return Err(TiaError::Invalid(format!(
                "TIA suite dependency cycle at {}",
                suites[cycle].id
            )));
        }
        let mut dependents = vec![Vec::new(); suites.len()];
        for (suite, dependencies) in graph.iter().enumerate() {
            for dependency in dependencies {
                dependents[*dependency].push(suite);
            }
        }
        let ready = graph
            .iter()
            .enumerate()
            .filter_map(|(index, deps)| deps.is_empty().then_some(index))
            .collect();
        let remaining = graph.iter().map(Vec::len).collect();
        Ok(Self {
            suites,
            remaining,
            dependents,
            ready,
            active: HashSet::new(),
            locks: HashSet::new(),
            max_concurrency,
        })
    }

    pub fn start_ready(&mut self) -> Vec<(usize, &'a TiaSuiteDescriptor)> {
        let mut started = Vec::new();
        while self.active.len() < self.max_concurrency {
            let next = self
                .ready
                .iter()
                .find(|&&index| {
                    self.suites[index]
                        .resource_locks
                        .iter()
                        .flatten()
                        .all(|lock| !self.locks.contains(lock.as_str()))
                })
                .copied();
            let Some(index) = next else {
                break;
            };
            self.ready.remove(&index);
            self.active.insert(index);
            let suite = &self.suites[index];
            self.locks
                .extend(suite.resource_locks.iter().flatten().map(String::as_str));
            started.push((index, suite));
        }
        started
    }

    pub fn finish(&mut self, index: usize) -> Result<(), TiaError> {
        if !self.active.remove(&index) {
            return Err(TiaError::Invalid("TIA suite is not running".into()));
        }
        for lock in self.suites[index].resource_locks.iter().flatten() {
            self.locks.remove(lock.as_str());
        }
        for &dependent in &self.dependents[index] {
            self.remaining[dependent] -= 1;
            if self.remaining[dependent] == 0 {
                self.ready.insert(dependent);
            }
        }
        Ok(())
    }

    pub fn is_finished(&self) -> bool {
        self.ready.is_empty() && self.active.is_empty()
    }
}

pub fn execute_suites(
    suites: &[TiaSuiteDescriptor],
    max_concurrency: usize,
    run: impl Fn(&TiaSuiteDescriptor) -> Result<i32, TiaError> + Sync,
) -> Result<Vec<SuiteExecution>, TiaError> {
    let mut schedule = SuiteScheduler::new(suites, max_concurrency)?;
    let mut executions = thread::scope(|scope| {
        let (send, receive) = mpsc::channel();
        let mut executions = Vec::new();
        while !schedule.is_finished() {
            for (index, suite) in schedule.start_ready() {
                let send = send.clone();
                let run = &run;
                scope.spawn(move || {
                    let status =
                        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| run(suite)));
                    let _ = send.send((index, status));
                });
            }
            let (index, status) = receive.recv().expect("active suite reports completion");
            let status = status.unwrap_or_else(|panic| std::panic::resume_unwind(panic))?;
            schedule.finish(index)?;
            executions.push(SuiteExecution {
                suite_id: suites[index].id.clone(),
                status,
            });
        }
        Ok::<_, TiaError>(executions)
    })?;
    executions.sort_by(|a, b| cmp_utf16(&a.suite_id, &b.suite_id));
    Ok(executions)
}

pub fn aggregate_status(executions: &[SuiteExecution]) -> i32 {
    executions
        .iter()
        .find(|execution| execution.status != 0)
        .map_or(0, |execution| execution.status)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn normalizes_only_finite_worker_counts() {
        assert!((1..=4).contains(&normalized_concurrency(None).unwrap()));
        assert_eq!(normalized_concurrency(Some(3.7)), Ok(3));
        assert_eq!(normalized_concurrency(Some(-2.0)), Ok(1));
        assert!(normalized_concurrency(Some(f64::INFINITY)).is_err());
        assert!(normalized_concurrency(Some(f64::NAN)).is_err());
    }
}
