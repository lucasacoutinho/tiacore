use std::collections::{BTreeMap, HashMap, VecDeque};
use std::env;
use std::fs::{self, OpenOptions};
use std::io::Read;
use std::panic::{self, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex};
use std::time::{Duration, Instant, SystemTime};

use chrono::{DateTime, Utc};
use serde_json::{Map, Value};
use tiacore_wire::TiaError;
use uuid::Uuid;

use crate::crash::{redact_url, write_atomic, write_crash_report_with_headers, CrashReportOptions};
use crate::devtools_server::{
    send_telemetry, server_reachable, DevtoolsServer, DevtoolsServerOptions, DEFAULT_DEVTOOLS_PORT,
};
use crate::metrics::{MetricsRegistry, RunOutcome};
use crate::otlp::{parse_headers, send_traces};
use crate::span_book::{
    push_bounded, FinishedSpan, SpanBook, SpanContext, SpanStatus, TraceSnapshot,
    TRACE_FILE_SPAN_LIMIT,
};

const EXPORT_TIMEOUT: Duration = Duration::from_secs(1);

pub struct ObservabilityConfig {
    /// An upstream Effect devtools WebSocket URL.
    pub devtools: Option<String>,
    pub metrics_file: Option<PathBuf>,
    pub otlp_url: Option<String>,
    pub otlp_headers: BTreeMap<String, String>,
    pub trace_file: Option<PathBuf>,
    pub crash_directory: PathBuf,
}

impl Default for ObservabilityConfig {
    fn default() -> Self {
        Self {
            devtools: None,
            metrics_file: None,
            otlp_url: None,
            otlp_headers: BTreeMap::new(),
            trace_file: None,
            crash_directory: PathBuf::from(".tia/crashes"),
        }
    }
}

impl ObservabilityConfig {
    pub fn from_env() -> Self {
        Self::from_lookup(|name| env::var(name).ok())
    }

    pub fn from_lookup(mut get: impl FnMut(&str) -> Option<String>) -> Self {
        let mut setting = |name| {
            get(name)
                .map(|value| value.trim().to_owned())
                .filter(|value| !value.is_empty())
        };
        let devtools =
            setting("TIACORE_DEVTOOLS").map(|value| match value.to_ascii_lowercase().as_str() {
                "1" | "on" | "true" | "yes" => format!("ws://localhost:{DEFAULT_DEVTOOLS_PORT}"),
                _ => value,
            });
        let metrics_file = setting("TIACORE_METRICS_FILE").map(PathBuf::from);
        let otlp_url = setting("TIACORE_OTLP_URL");
        let otlp_headers = otlp_url
            .as_ref()
            .and_then(|_| setting("TIACORE_OTLP_HEADERS"))
            .map(|value| parse_headers(&value))
            .unwrap_or_default();
        let trace_file = setting("TIACORE_TRACE_FILE").map(PathBuf::from);
        let crash_directory =
            get("TIACORE_CRASH_DIR").map_or_else(|| PathBuf::from(".tia/crashes"), PathBuf::from);
        Self {
            devtools,
            metrics_file,
            otlp_url,
            otlp_headers,
            trace_file,
            crash_directory,
        }
    }
}

/// A runtime's observability state. File and network exporters flush explicitly
/// or when the observer drops. Rust's process::exit bypasses destructors.
pub struct Observer {
    config: ObservabilityConfig,
    spans: SpanBook,
    metrics: MetricsRegistry,
    pending: Option<Mutex<VecDeque<FinishedSpan>>>,
    export: Mutex<ExportState>,
}

#[derive(Default)]
struct ExportState {
    devtools_absent: bool,
    last_devtools_metrics: Option<Value>,
}

impl Observer {
    pub fn new(mut config: ObservabilityConfig) -> Self {
        if let Some(path) = &mut config.trace_file
            && let Ok(absolute) = std::path::absolute(&*path)
        {
            *path = absolute;
        }
        let spans = config
            .trace_file
            .as_deref()
            .map_or_else(SpanBook::default, |path| {
                TRACE_HISTORY.lock().unwrap().acquire(path)
            });
        let pending = (config.otlp_url.is_some() || config.devtools.is_some()).then(Mutex::default);
        Self {
            config,
            spans,
            metrics: MetricsRegistry::default(),
            pending,
            export: Mutex::default(),
        }
    }

    pub fn spans(&self) -> &SpanBook {
        &self.spans
    }

    pub fn metrics(&self) -> &MetricsRegistry {
        &self.metrics
    }

    pub fn start_devtools(&self, port: u16) -> Result<DevtoolsServer, TiaError> {
        DevtoolsServer::start(DevtoolsServerOptions::new(
            port,
            self.spans.clone(),
            self.metrics.clone(),
        ))
    }

    pub fn start_span(&self, name: impl Into<String>, parent: Option<&SpanContext>) -> Span<'_> {
        let span = Span {
            observer: self,
            context: SpanContext {
                span_id: Uuid::new_v4().simple().to_string()[..16].into(),
                trace_id: parent.map_or_else(
                    || Uuid::new_v4().simple().to_string(),
                    |parent| parent.trace_id.clone(),
                ),
            },
            parent_span_id: parent.map(|parent| parent.span_id.clone()),
            start: Instant::now(),
            start_unix_nanos: crate::unix_nanos(SystemTime::now()),
            name: name.into(),
            attributes: Map::new(),
            finished: false,
        };
        self.spans.start_for(0, span.context.clone());
        span
    }

    pub fn record_span(&self, span: FinishedSpan) {
        if let Some(pending) = &self.pending {
            let mut pending = pending.lock().unwrap();
            self.spans.record(span.clone());
            push_bounded(&mut pending, TRACE_FILE_SPAN_LIMIT, span);
        } else {
            self.spans.record(span);
        }
    }

    pub fn record_run(
        &self,
        outcome: RunOutcome,
        duration: Duration,
        heap_used_bytes: Option<u64>,
    ) {
        self.metrics.record_run(outcome, duration, heap_used_bytes);
    }

    pub fn report_defect(&self, cause: &str, argv: &[String]) -> Option<PathBuf> {
        write_crash_report_with_headers(
            cause,
            CrashReportOptions {
                argv,
                directory: &self.config.crash_directory,
                now: DateTime::<Utc>::from(SystemTime::now()),
            },
            &self.config.otlp_headers,
        )
    }

    /// Measures a host call, writing a crash report if it panics and resuming
    /// the original unwind. Use record_run for a caller-managed interruption.
    pub fn run<T, E>(
        &self,
        heap_used_bytes: Option<u64>,
        body: impl FnOnce() -> Result<T, E>,
    ) -> Result<T, E> {
        let start = Instant::now();
        match panic::catch_unwind(AssertUnwindSafe(body)) {
            Ok(result) => {
                let outcome = if result.is_ok() {
                    RunOutcome::Success
                } else {
                    RunOutcome::Failure
                };
                self.record_run(outcome, start.elapsed(), heap_used_bytes);
                result
            }
            Err(payload) => {
                self.record_run(RunOutcome::Defect, start.elapsed(), heap_used_bytes);
                let message = payload
                    .downcast_ref::<String>()
                    .map(String::as_str)
                    .or_else(|| payload.downcast_ref::<&str>().copied())
                    .unwrap_or("host panicked");
                let argv: Vec<_> = env::args_os()
                    .skip(1)
                    .map(|arg| arg.to_string_lossy().into_owned())
                    .collect();
                if let Some(path) = self.report_defect(message, &argv) {
                    warn(format_args!(
                        "TIA crash report written to {}",
                        path.display()
                    ));
                }
                panic::resume_unwind(payload)
            }
        }
    }

    /// Flushes current file snapshots and drains pending network spans. Export
    /// errors do not change the observed run's outcome.
    pub fn flush(&self) {
        let mut export = self.export.lock().unwrap();
        let pending = self.pending.as_ref().map_or_else(VecDeque::new, |pending| {
            std::mem::take(&mut *pending.lock().unwrap())
        });
        if let Some(path) = &self.config.trace_file {
            TRACE_HISTORY.lock().unwrap().write(path, &self.spans);
        }
        if let Some(path) = &self.config.metrics_file {
            let _ = write_atomic(path, self.metrics.render_prometheus().as_bytes());
        }
        if let Some(url) = &self.config.otlp_url {
            send_traces(url, &self.config.otlp_headers, &pending, EXPORT_TIMEOUT);
        }
        if let Some(url) = &self.config.devtools {
            self.flush_devtools(url, &pending, &mut export);
        }
    }

    fn flush_devtools(&self, url: &str, spans: &VecDeque<FinishedSpan>, state: &mut ExportState) {
        if state.devtools_absent {
            return;
        }
        let metrics = self.metrics.devtools_snapshot();
        if spans.is_empty() && state.last_devtools_metrics.as_ref() == Some(&metrics) {
            return;
        }
        if state.last_devtools_metrics.is_none() && !server_reachable(url, EXPORT_TIMEOUT) {
            state.devtools_absent = true;
            warn(format_args!("tiacore: no devtools server at {}; spans are not sent. Start one with `tiacore devtools`.", redact_url(url)));
            return;
        }
        if send_telemetry(url, spans, Some(metrics.clone()), EXPORT_TIMEOUT) {
            state.last_devtools_metrics = Some(metrics);
        }
    }
}

impl Drop for Observer {
    fn drop(&mut self) {
        self.flush();
        if let Some(path) = &self.config.trace_file {
            TRACE_HISTORY.lock().unwrap().release(path);
        }
    }
}

fn warn(message: std::fmt::Arguments<'_>) {
    use std::io::Write;
    let _ = writeln!(std::io::stderr().lock(), "{message}");
}

/// A span measures elapsed time monotonically and records once when finished.
#[must_use = "keep the span alive for the operation being measured"]
pub struct Span<'a> {
    observer: &'a Observer,
    context: SpanContext,
    parent_span_id: Option<String>,
    start: Instant,
    start_unix_nanos: u64,
    name: String,
    attributes: Map<String, Value>,
    finished: bool,
}

impl Span<'_> {
    pub fn context(&self) -> &SpanContext {
        &self.context
    }

    pub fn attribute(&mut self, key: impl Into<String>, value: impl Into<Value>) {
        self.attributes.insert(key.into(), value.into());
    }

    pub fn finish(mut self, status: SpanStatus) {
        self.record(status, None);
    }

    pub fn fail(mut self, message: impl Into<String>) {
        self.record(SpanStatus::Failure, Some(message.into()));
    }

    fn record(&mut self, status: SpanStatus, error_message: Option<String>) {
        self.finished = true;
        self.observer.record_span(FinishedSpan {
            attributes: std::mem::take(&mut self.attributes),
            duration: self.start.elapsed(),
            name: std::mem::take(&mut self.name),
            parent_span_id: self.parent_span_id.take(),
            context: self.context.clone(),
            start_unix_nanos: self.start_unix_nanos,
            status,
            error_message,
        });
    }
}

impl Drop for Span<'_> {
    fn drop(&mut self) {
        if !self.finished {
            let status = if std::thread::panicking() {
                SpanStatus::Failure
            } else {
                SpanStatus::Interrupted
            };
            self.record(status, None);
        }
    }
}

static TRACE_HISTORY: LazyLock<Mutex<TraceHistory>> = LazyLock::new(|| {
    Mutex::new(TraceHistory {
        instance: Uuid::new_v4().to_string(),
        active: HashMap::new(),
        recent: None,
        largest_write: 0,
    })
});

struct TraceHistory {
    instance: String,
    active: HashMap<PathBuf, (SpanBook, usize)>,
    recent: Option<(PathBuf, SpanBook)>,
    largest_write: usize,
}

impl TraceHistory {
    fn acquire(&mut self, path: &Path) -> SpanBook {
        if let Some((book, users)) = self.active.get_mut(path) {
            *users += 1;
            return book.clone();
        }
        let book = if self
            .recent
            .as_ref()
            .is_some_and(|(recent, _)| recent == path)
        {
            self.recent.take().unwrap().1
        } else {
            let book = SpanBook::default();
            if let Some(history) = self.read(path) {
                for span in history
                    .spans
                    .into_iter()
                    .rev()
                    .take(TRACE_FILE_SPAN_LIMIT)
                    .rev()
                {
                    book.record(span);
                }
            }
            book
        };
        self.active.insert(path.into(), (book.clone(), 1));
        book
    }

    fn read(&self, path: &Path) -> Option<TraceSnapshot> {
        if self.largest_write == 0 || !fs::symlink_metadata(path).ok()?.is_file() {
            return None;
        }
        let mut options = OpenOptions::new();
        options.read(true);
        #[cfg(unix)]
        {
            use std::os::unix::fs::OpenOptionsExt;
            options.custom_flags(libc::O_NONBLOCK | libc::O_NOFOLLOW);
        }
        let file = options.open(path).ok()?;
        let metadata = file.metadata().ok()?;
        let limit = self.largest_write as u64;
        if !metadata.is_file() || metadata.len() > limit {
            return None;
        }
        let mut bytes = Vec::new();
        file.take(limit.saturating_add(1))
            .read_to_end(&mut bytes)
            .ok()?;
        if bytes.len() > self.largest_write {
            return None;
        }
        let prefix = format!("{{\n  \"processInstance\": \"{}\",\n", self.instance);
        if !bytes.starts_with(prefix.as_bytes()) {
            return None;
        }
        let snapshot: TraceSnapshot = serde_json::from_slice(&bytes).ok()?;
        (snapshot.process_instance.as_deref() == Some(&self.instance)).then_some(snapshot)
    }

    fn write(&mut self, path: &Path, book: &SpanBook) {
        let snapshot = book.trace_snapshot(Some(self.instance.clone()));
        if let Ok(mut bytes) = serde_json::to_vec_pretty(&snapshot) {
            bytes.push(b'\n');
            if write_atomic(path, &bytes).is_ok() {
                self.largest_write = self.largest_write.max(bytes.len());
            }
        }
    }

    fn release(&mut self, path: &Path) {
        if let Some((_, users)) = self.active.get_mut(path) {
            *users -= 1;
            if *users == 0 {
                self.recent = self
                    .active
                    .remove_entry(path)
                    .map(|(path, (book, _))| (path, book));
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn config_ignores_empty_settings_and_parses_only_tiacore_headers_with_a_collector() {
        let settings = BTreeMap::from([
            ("TIACORE_DEVTOOLS", "  oN "),
            ("TIACORE_METRICS_FILE", "  metrics.prom "),
            ("TIACORE_TRACE_FILE", " "),
            ("TIACORE_OTLP_URL", " http://collector:4318 "),
            (
                "TIACORE_OTLP_HEADERS",
                " Authorization = Basic%20dTpw ,x-tenant=a%2Cb,,broken,=nokey,bad=%E0%A4%A",
            ),
            (
                "OTEL_EXPORTER_OTLP_HEADERS",
                "authorization=Bearer other-vendor",
            ),
            ("TIACORE_CRASH_DIR", "crashes"),
        ]);
        let config =
            ObservabilityConfig::from_lookup(|key| settings.get(key).map(ToString::to_string));
        assert_eq!(config.devtools.as_deref(), Some("ws://localhost:34437"));
        assert_eq!(
            config.metrics_file.as_deref(),
            Some(Path::new("metrics.prom"))
        );
        assert!(config.trace_file.is_none());
        assert_eq!(config.crash_directory, Path::new("crashes"));
        assert_eq!(
            config.otlp_headers,
            BTreeMap::from([
                ("Authorization".into(), "Basic dTpw".into()),
                ("x-tenant".into(), "a,b".into()),
            ])
        );
        let config = ObservabilityConfig::from_lookup(|key| {
            (key == "TIACORE_OTLP_HEADERS").then(|| "a=b".into())
        });
        assert!(config.otlp_headers.is_empty());
        assert!(config.otlp_url.is_none());
    }
}
