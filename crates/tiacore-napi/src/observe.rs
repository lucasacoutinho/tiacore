use std::{
    collections::BTreeMap,
    path::PathBuf,
    time::{Duration, SystemTime},
};

use chrono::{DateTime, Utc};
use napi::{Env, Result, Unknown};
use napi_derive::napi;
use serde::Deserialize;
use serde_json::Value;
use tiacore_observe::{
    crash::{self, CrashReportOptions},
    devtools_server::{self, DevtoolsServer, DevtoolsServerOptions, DEFAULT_DEVTOOLS_PORT},
    metrics::{MetricsRegistry, RunOutcome},
    span_book::{FinishedSpan, SpanBook},
    span_render::{self, RenderOptions},
    ObservabilityConfig, Observer,
};

use crate::{decode, encode, encode_js, invalid, native_error};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ObserverInput {
    crash_directory: Option<PathBuf>,
    devtools: Option<String>,
    metrics_file: Option<PathBuf>,
    #[serde(default)]
    otlp_headers: BTreeMap<String, String>,
    otlp_url: Option<String>,
    trace_file: Option<PathBuf>,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum Outcome {
    Defect,
    Failure,
    Interrupted,
    Success,
}

fn duration(milliseconds: f64) -> Result<Duration> {
    Duration::try_from_secs_f64(milliseconds / 1000.0)
        .map_err(|_| invalid("expected a finite nonnegative duration in milliseconds"))
}

fn decode_finished_span(mut span: Value) -> Result<FinishedSpan> {
    let error_message = span
        .get_mut("errorMessage")
        .map(Value::take)
        .map(|message| decode::<Option<String>>(message, "span error message"))
        .transpose()?
        .flatten();
    let mut span: FinishedSpan = decode(span, "finished span")?;
    span.error_message = error_message;
    Ok(span)
}

fn decode_finished_spans(spans: Value) -> Result<Vec<FinishedSpan>> {
    let spans: Vec<Value> = decode(spans, "finished spans")?;
    spans.into_iter().map(decode_finished_span).collect()
}

fn encode_finished_spans(spans: Vec<FinishedSpan>) -> Result<Value> {
    let mut values = Vec::with_capacity(spans.len());
    for span in spans {
        let mut value = encode(&span)?;
        if let (Some(error), Some(object)) = (span.error_message, value.as_object_mut()) {
            object.insert("errorMessage".into(), Value::String(error));
        }
        values.push(value);
    }
    Ok(Value::Array(values))
}

#[napi]
pub struct NativeObserver(Observer);

#[napi]
impl NativeObserver {
    #[napi(constructor)]
    pub fn new(config: Option<Value>) -> Result<Self> {
        let config = if let Some(config) = config {
            let config: ObserverInput = decode(config, "observer options")?;
            ObservabilityConfig {
                crash_directory: config
                    .crash_directory
                    .unwrap_or_else(|| ObservabilityConfig::default().crash_directory),
                devtools: config.devtools,
                metrics_file: config.metrics_file,
                otlp_headers: config.otlp_headers,
                otlp_url: config.otlp_url,
                trace_file: config.trace_file,
            }
        } else {
            ObservabilityConfig::from_env()
        };
        Ok(Self(Observer::new(config)))
    }

    #[napi]
    pub fn record_span(&self, span: Value) -> Result<()> {
        self.0.record_span(decode_finished_span(span)?);
        Ok(())
    }

    #[napi]
    pub fn record_run(
        &self,
        outcome: String,
        duration_ms: f64,
        heap_used_bytes: Option<f64>,
    ) -> Result<()> {
        let outcome = match decode(Value::String(outcome), "run outcome")? {
            Outcome::Defect => RunOutcome::Defect,
            Outcome::Failure => RunOutcome::Failure,
            Outcome::Interrupted => RunOutcome::Interrupted,
            Outcome::Success => RunOutcome::Success,
        };
        let heap_used_bytes = heap_used_bytes.map(super::core::counter).transpose()?;
        self.0
            .record_run(outcome, duration(duration_ms)?, heap_used_bytes);
        Ok(())
    }

    #[napi]
    pub fn snapshot<'env>(&self, env: &'env Env) -> Result<Unknown<'env>> {
        encode_js(env, encode_finished_spans(self.0.spans().snapshot())?)
    }

    #[napi]
    pub fn summary(&self) -> Result<Value> {
        encode(self.0.spans().summary())
    }

    #[napi]
    pub fn metrics_text(&self) -> String {
        self.0.metrics().render_prometheus()
    }

    #[napi]
    pub fn flush(&self) {
        self.0.flush();
    }

    #[napi]
    pub fn start_devtools(&self, port: Option<u16>) -> Result<NativeDevtoolsServer> {
        let server = self
            .0
            .start_devtools(port.unwrap_or(DEFAULT_DEVTOOLS_PORT))
            .map_err(native_error)?;
        Ok(NativeDevtoolsServer {
            server,
            book: self.0.spans().clone(),
            metrics: self.0.metrics().clone(),
        })
    }
}

#[napi]
pub struct NativeDevtoolsServer {
    server: DevtoolsServer,
    book: SpanBook,
    metrics: MetricsRegistry,
}

#[napi]
impl NativeDevtoolsServer {
    #[napi(factory)]
    pub fn start(port: Option<u16>, metrics_interval_ms: Option<f64>) -> Result<Self> {
        let book = SpanBook::default();
        let metrics = MetricsRegistry::default();
        let mut options = DevtoolsServerOptions::new(
            port.unwrap_or(DEFAULT_DEVTOOLS_PORT),
            book.clone(),
            metrics.clone(),
        );
        if let Some(interval) = metrics_interval_ms {
            options.metrics_interval = duration(interval)?;
        }
        let server = DevtoolsServer::start(options).map_err(native_error)?;
        Ok(Self {
            server,
            book,
            metrics,
        })
    }

    #[napi]
    pub fn url(&self) -> String {
        self.server.websocket_url()
    }

    #[napi]
    pub fn snapshot<'env>(&self, env: &'env Env) -> Result<Unknown<'env>> {
        encode_js(env, encode_finished_spans(self.book.snapshot())?)
    }

    #[napi]
    pub fn metrics_text(&self) -> String {
        self.metrics.render_prometheus()
    }

    #[napi]
    pub fn close(&mut self) {
        self.server.close();
    }
}

#[derive(Default, Deserialize)]
#[serde(default)]
struct CrashInput {
    argv: Vec<String>,
    directory: Option<PathBuf>,
    now: Option<DateTime<Utc>>,
}

#[napi]
pub fn write_crash_report(cause: String, options: Option<Value>) -> Result<Option<String>> {
    let options: CrashInput = options.map_or_else(
        || Ok(CrashInput::default()),
        |options| decode(options, "crash report options"),
    )?;
    let directory = options
        .directory
        .unwrap_or_else(|| ObservabilityConfig::from_env().crash_directory);
    let now = options
        .now
        .unwrap_or_else(|| DateTime::<Utc>::from(SystemTime::now()));
    Ok(crash::write_crash_report(
        &cause,
        CrashReportOptions {
            argv: &options.argv,
            directory: &directory,
            now,
        },
    )
    .map(|path| path.to_string_lossy().into_owned()))
}

#[derive(Default, Deserialize)]
struct SpanRenderInput {
    title: Option<String>,
    footer: Option<String>,
    rows: Option<usize>,
}

#[napi]
pub fn render_span_tree(spans: Value, options: Option<Value>) -> Result<String> {
    let spans = decode_finished_spans(spans)?;
    let options: SpanRenderInput = options.map_or_else(
        || Ok(SpanRenderInput::default()),
        |options| decode(options, "span render options"),
    )?;
    let book = SpanBook::new(spans.len().max(1));
    for span in spans {
        book.record(span);
    }
    let mut render = RenderOptions::new(options.title.as_deref().unwrap_or("TIA spans"));
    render.footer = options.footer.as_deref();
    if let Some(rows) = options.rows {
        render.rows = rows;
    }
    Ok(span_render::render_summary(&book.summary(), render))
}

#[napi]
pub fn render_span_timeline(spans: Value) -> Result<String> {
    let spans = decode_finished_spans(spans)?;
    Ok(span_render::render_timeline(&spans))
}

#[napi]
pub fn probe_devtools_reachable(url: String, timeout_ms: Option<f64>) -> Result<bool> {
    Ok(devtools_server::server_reachable(
        &url,
        duration(timeout_ms.unwrap_or(1000.0))?,
    ))
}

#[cfg(test)]
mod tests {
    use super::{decode_finished_spans, encode_finished_spans, render_span_tree};
    use serde_json::json;

    #[test]
    fn render_preserves_failed_span_error_message() {
        let spans = json!([{
            "attributes": {}, "durationMs": 3, "name": "tia.commit",
            "spanId": "s", "traceId": "t", "startUnixNanos": "0",
            "status": "failure", "errorMessage": "store is locked\nstack"
        }]);
        let round_trip = encode_finished_spans(decode_finished_spans(spans).unwrap()).unwrap();
        assert_eq!(round_trip[0]["errorMessage"], "store is locked\nstack");
        let text = render_span_tree(round_trip, None).unwrap();
        assert!(text.contains("store is locked"), "{text}");
        assert!(!text.contains("stack"), "{text}");
    }
}
