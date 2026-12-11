use std::{
    collections::{BTreeMap, HashMap},
    fs,
    path::Path,
    sync::Arc,
    time::Instant,
};

use serde::Serialize;
use tiacore_engine::{
    baseline::{fingerprint::FingerprintEnvironment, LiveBaselines},
    core::{TiaCore, TiaCoreOptions, TiaObservation},
};
use tiacore_observe::{
    span_book::{FinishedSpan, SpanContext, SpanStatus},
    Observer,
};
use tiacore_store::FileGraphStore;
use tiacore_wire::{
    ports::{BaselineBackend, GraphCommit, GraphCommitResult, GraphStore, StoredGraph},
    runtime_graph::{Baseline, CachedTestState},
    TiaError,
};

use crate::{
    io::{io_error, path_text},
    process::status_code,
    CliIo,
};

const TEST_FILES: usize = 40;

#[derive(Serialize)]
pub(crate) struct PerfReport {
    pub phases: Vec<PerfPhase>,
    pub project: Project,
    pub spans: Vec<PerfSpan>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct Project {
    pub test_files: usize,
}

#[derive(Serialize)]
pub(crate) struct PerfPhase {
    pub milliseconds: f64,
    pub name: String,
}

#[derive(Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct PerfSpan {
    pub count: usize,
    pub max_milliseconds: f64,
    pub name: String,
    pub total_milliseconds: f64,
}

fn summarize(spans: impl Iterator<Item = FinishedSpan>) -> Vec<PerfSpan> {
    let mut names = HashMap::new();
    for span in spans {
        let duration_ms = span.duration_ms();
        let stats = names.entry(span.name.clone()).or_insert(PerfSpan {
            count: 0,
            max_milliseconds: 0.0,
            name: span.name,
            total_milliseconds: 0.0,
        });
        stats.count += 1;
        stats.max_milliseconds = stats.max_milliseconds.max(duration_ms);
        stats.total_milliseconds += duration_ms;
    }
    let mut spans: Vec<_> = names.into_values().collect();
    spans.sort_by(|left, right| {
        right
            .total_milliseconds
            .total_cmp(&left.total_milliseconds)
            .then_with(|| left.name.cmp(&right.name))
    });
    spans
}

pub(crate) fn measure(
    io: &CliIo<'_>,
    observer: &Arc<Observer>,
    parent: &SpanContext,
) -> Result<PerfReport, TiaError> {
    let temp = io
        .env("TMPDIR")
        .or_else(|| io.env("TEMP"))
        .map(|directory| io.path(directory))
        .unwrap_or_else(std::env::temp_dir);
    let project = tempfile::Builder::new()
        .prefix("tiacore-doctor-")
        .tempdir_in(temp)
        .map_err(io_error)?;
    let root = project.path();
    let mut phases = Vec::new();
    let setup = Instant::now();
    let observations = write_project(root).map_err(io_error)?;
    for args in [
        &["init", "-q", "--template="][..],
        &["add", "."],
        &["commit", "-q", "-m", "baseline"],
    ] {
        git(io, root, args)?;
    }
    phases.push(PerfPhase {
        name: "project setup (git init and commit)".into(),
        milliseconds: setup.elapsed().as_secs_f64() * 1000.0,
    });
    let files: Vec<_> = observations.iter().map(|item| item.file.clone()).collect();
    let trace = Trace {
        observer: Arc::clone(observer),
        parent: parent.clone(),
    };
    let core = || {
        TiaCore::with_backends(
            TiaCoreOptions {
                root: Some(path_text(root)?.into()),
                fresh: Some(false),
                log: Some(false),
                test_files: Some(files.clone()),
                runtime: Some(FingerprintEnvironment::host(
                    io.node_version.as_deref().unwrap_or_default(),
                    io.bun_version.clone(),
                )),
                ..TiaCoreOptions::new("doctor", files.clone())
            },
            BTreeMap::new(),
            Box::new(TimedStore {
                trace: trace.clone(),
                store: FileGraphStore::new(),
            }),
            Box::new(TimedBaseline(trace.clone())),
        )
    };
    let mut cold = core()?;
    trace.time(
        &mut phases,
        "tia.prepare",
        "prepare (cold, no stored graph)",
        || cold.prepare().map(|_| ()),
    )?;
    trace.time(
        &mut phases,
        "tia.commit",
        &format!("commit ({TEST_FILES} tests)"),
        || {
            cold.commit(&observations, &files).and_then(|graph| {
                graph
                    .map(|_| ())
                    .ok_or_else(|| io_error("perf probe could not commit the graph"))
            })
        },
    )?;
    fs::write(root.join("src/m0.mjs"), "export const value = -1\n").map_err(io_error)?;
    let mut warm = core()?;
    trace.time(
        &mut phases,
        "tia.prepare",
        "prepare (warm, one source file changed)",
        || warm.prepare().map(|_| ()),
    )?;
    phases.sort_by(|left, right| right.milliseconds.total_cmp(&left.milliseconds));
    let spans = summarize(
        observer
            .spans()
            .snapshot()
            .into_iter()
            .filter(|span| span.context.trace_id == parent.trace_id),
    );
    Ok(PerfReport {
        phases,
        project: Project {
            test_files: TEST_FILES,
        },
        spans,
    })
}

fn write_project(root: &Path) -> std::io::Result<Vec<TiaObservation>> {
    fs::create_dir(root.join("src"))?;
    fs::create_dir(root.join("test"))?;
    fs::write(root.join(".gitignore"), ".tia/\n")?;
    fs::write(root.join("package.json"), "{\"type\":\"module\"}\n")?;
    (0..TEST_FILES)
        .map(|index| {
            let file = format!("test/m{index}.test.mjs");
            let source = format!("src/m{index}.mjs");
            let name = format!("m{index}");
            fs::write(
                root.join(&source),
                format!("export const value = {index}\n"),
            )?;
            fs::write(
                root.join(&file),
                format!("import {{ value }} from '../{source}'\nvalue\n"),
            )?;
            Ok(TiaObservation {
                duration: None,
                id: format!("{file}::{name}"),
                file,
                files: vec![source],
                full_name: name,
                state: CachedTestState::Passed,
            })
        })
        .collect()
}

fn git(io: &CliIo<'_>, cwd: &Path, args: &[&str]) -> Result<(), TiaError> {
    let mut command = io.command("git", cwd);
    for key in io
        .env
        .keys()
        .filter(|key| key.to_string_lossy().starts_with("GIT_"))
    {
        command.env_remove(key);
    }
    let result = command
        .args([
            "-c",
            "user.name=tiacore",
            "-c",
            "user.email=doctor@tiacore.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.hooksPath=.git/hooks",
            "-c",
            "core.fsmonitor=false",
        ])
        .args(args)
        .output()
        .map_err(io_error)?;
    if result.status.success() {
        Ok(())
    } else {
        Err(io_error(format!(
            "git {} exited with {}",
            args.join(" "),
            status_code(result.status)
        )))
    }
}

#[derive(Clone)]
struct Trace {
    observer: Arc<Observer>,
    parent: SpanContext,
}

impl Trace {
    fn time(
        &self,
        phases: &mut Vec<PerfPhase>,
        span: &str,
        phase: &str,
        execute: impl FnOnce() -> Result<(), TiaError>,
    ) -> Result<(), TiaError> {
        let start = Instant::now();
        let span = self.observer.start_span(span, Some(&self.parent));
        let result = execute();
        phases.push(PerfPhase {
            name: phase.into(),
            milliseconds: start.elapsed().as_secs_f64() * 1000.0,
        });
        match &result {
            Ok(()) => span.finish(SpanStatus::Success),
            Err(error) => span.fail(error.to_string()),
        }
        result
    }
}

struct TimedBaseline(Trace);

impl BaselineBackend for TimedBaseline {
    fn capture(&self, root: &str, ignored: &[String]) -> Option<Baseline> {
        let span = self
            .0
            .observer
            .start_span("tia.baseline.snapshot", Some(&self.0.parent));
        let result = LiveBaselines.capture(root, ignored);
        span.finish(SpanStatus::Success);
        result
    }

    fn changed_since(
        &self,
        root: &str,
        baseline: &Baseline,
        ignored: &[String],
    ) -> Option<Vec<String>> {
        LiveBaselines.changed_since(root, baseline, ignored)
    }

    fn current_sha(&self, root: &str) -> Option<String> {
        LiveBaselines.current_sha(root)
    }

    fn is_ancestor(&self, root: &str, ancestor: &str, head: &str) -> bool {
        LiveBaselines.is_ancestor(root, ancestor, head)
    }
}

struct TimedStore {
    store: FileGraphStore,
    trace: Trace,
}

impl GraphStore for TimedStore {
    fn read(&self, cache_dir: &str) -> StoredGraph {
        self.store.read(cache_dir)
    }

    fn commit(&self, cache_dir: &str, input: GraphCommit) -> Result<GraphCommitResult, TiaError> {
        let span = self
            .trace
            .observer
            .start_span("tia.store.commit", Some(&self.trace.parent));
        let result = self.store.commit(cache_dir, input);
        match &result {
            Ok(_) => span.finish(SpanStatus::Success),
            Err(error) => span.fail(error.to_string()),
        }
        result
    }

    fn purge(&self, cache_dir: &str) -> Result<(), TiaError> {
        self.store.purge(cache_dir)
    }
}

#[cfg(test)]
mod tests {
    use super::summarize;
    use serde_json::json;
    use tiacore_observe::span_book::FinishedSpan;

    #[test]
    fn summarizes_spans_by_name_and_sorts_by_total() {
        let spans: Vec<FinishedSpan> = [("a", 5), ("b", 20), ("a", 30), ("c", 35)]
            .into_iter()
            .map(|(name, duration)| {
                serde_json::from_value(json!({
                    "attributes": {}, "durationMs": duration, "name": name,
                    "parentSpanId": null, "spanId": "s", "startUnixNanos": "0",
                    "status": "success", "traceId": "t"
                }))
                .unwrap()
            })
            .collect();
        assert_eq!(
            serde_json::to_value(summarize(spans.into_iter())).unwrap(),
            json!([
                {"count": 2, "maxMilliseconds": 30.0, "name": "a", "totalMilliseconds": 35.0},
                {"count": 1, "maxMilliseconds": 35.0, "name": "c", "totalMilliseconds": 35.0},
                {"count": 1, "maxMilliseconds": 20.0, "name": "b", "totalMilliseconds": 20.0}
            ])
        );
    }
}
