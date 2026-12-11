use std::collections::{HashMap, VecDeque};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use indexmap::{IndexMap, IndexSet};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use serde_json::{Map, Value};

use crate::VERSION;

pub const TRACE_FILE_SPAN_LIMIT: usize = 10_000;
pub const MAX_OPEN_SPANS_PER_CLIENT: usize = 1_000;
pub const MAX_SPAN_NAMES: usize = 500;
pub const MAX_METRICS: usize = 1_000;
pub const SLOWEST_SPANS: usize = 20;
pub const FAILED_SPANS: usize = 20;
pub const OTHER_SPANS: &str = "(other spans)";

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SpanStatus {
    Success,
    Failure,
    Interrupted,
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpanContext {
    pub span_id: String,
    pub trace_id: String,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FinishedSpan {
    pub attributes: Map<String, Value>,
    #[serde(rename = "durationMs", with = "milliseconds")]
    pub duration: Duration,
    pub name: String,
    pub parent_span_id: Option<String>,
    #[serde(flatten)]
    pub context: SpanContext,
    #[serde(with = "decimal_nanos")]
    pub start_unix_nanos: u64,
    pub status: SpanStatus,
    #[serde(skip)]
    pub error_message: Option<String>,
}

impl FinishedSpan {
    pub fn duration_ms(&self) -> f64 {
        self.duration.as_secs_f64() * 1_000.0
    }

    pub fn end_unix_nanos(&self) -> u64 {
        self.start_unix_nanos
            .saturating_add(u64::try_from(self.duration.as_nanos()).unwrap_or(u64::MAX))
    }
}

mod decimal_nanos {
    use super::*;

    pub fn serialize<S: Serializer>(nanos: &u64, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(nanos)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<u64, D::Error> {
        String::deserialize(deserializer)?
            .parse()
            .map_err(serde::de::Error::custom)
    }
}

mod milliseconds {
    use super::*;

    pub fn serialize<S: Serializer>(duration: &Duration, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.serialize_f64(duration.as_secs_f64() * 1_000.0)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Duration, D::Error> {
        Duration::try_from_secs_f64(f64::deserialize(deserializer)? / 1_000.0)
            .map_err(serde::de::Error::custom)
    }
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SpanStats {
    pub count: u64,
    pub errors: u64,
    pub max_ms: f64,
    pub name: String,
    pub total_ms: f64,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SlowSpan {
    pub client: u64,
    pub duration_ms: f64,
    pub name: String,
    pub status: SpanStatus,
}

#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct FailedSpan {
    pub client: u64,
    pub duration_ms: f64,
    pub name: String,
    pub message: String,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum MetricKind {
    Counter,
    Frequency,
    Gauge,
    Histogram,
    Summary,
}

#[derive(Clone, Debug, Serialize)]
pub struct MetricRow {
    pub attributes: String,
    pub client: u64,
    pub kind: MetricKind,
    pub name: String,
    pub value: String,
}

#[derive(Clone, Debug, Default, Serialize)]
pub struct SpanSummary {
    pub clients: usize,
    pub connections: u64,
    pub ended: u64,
    pub errors: u64,
    pub failed: Vec<FailedSpan>,
    pub metrics: Vec<MetricRow>,
    pub names: Vec<SpanStats>,
    pub open: usize,
    pub slowest: Vec<SlowSpan>,
    pub started: u64,
}

#[derive(Debug, Deserialize, Serialize)]
#[serde(rename_all = "camelCase")]
pub(crate) struct TraceSnapshot {
    #[serde(skip_serializing_if = "Option::is_none", default)]
    pub process_instance: Option<String>,
    pub spans: Vec<FinishedSpan>,
    pub tiacore: String,
}

/// Finished spans and bounded devtools statistics. Clones share the same book.
#[derive(Clone)]
pub struct SpanBook {
    state: Arc<Mutex<State>>,
    capacity: usize,
}

type MetricsKey = (Option<u64>, String, Vec<(String, String)>);

#[derive(Default)]
struct State {
    spans: VecDeque<FinishedSpan>,
    clients: HashMap<u64, IndexSet<SpanContext>>,
    local_open: IndexSet<SpanContext>,
    names: HashMap<String, SpanStats>,
    slowest: Vec<SlowSpan>,
    failed: VecDeque<FailedSpan>,
    metrics: IndexMap<MetricsKey, MetricRow>,
    connections: u64,
    started: u64,
    ended: u64,
    errors: u64,
}

impl State {
    fn open_spans(&mut self, client: u64) -> Option<&mut IndexSet<SpanContext>> {
        if client == 0 {
            Some(&mut self.local_open)
        } else {
            self.clients.get_mut(&client)
        }
    }
}

impl Default for SpanBook {
    fn default() -> Self {
        Self::new(TRACE_FILE_SPAN_LIMIT)
    }
}

impl SpanBook {
    pub fn new(capacity: usize) -> Self {
        Self {
            state: Arc::default(),
            capacity,
        }
    }

    /// Records a local span under client number zero.
    pub fn record(&self, span: FinishedSpan) {
        self.record_for(0, span);
    }

    /// Returns retained finished spans in completion order, oldest first.
    pub fn snapshot(&self) -> Vec<FinishedSpan> {
        self.state.lock().unwrap().spans.iter().cloned().collect()
    }

    pub fn snapshot_json(&self) -> serde_json::Result<String> {
        serde_json::to_string(&self.trace_snapshot(None))
    }

    pub(crate) fn trace_snapshot(&self, process_instance: Option<String>) -> TraceSnapshot {
        TraceSnapshot {
            process_instance,
            spans: self.snapshot(),
            tiacore: VERSION.into(),
        }
    }

    pub fn summary(&self) -> SpanSummary {
        let state = self.state.lock().unwrap();
        let mut names: Vec<_> = state.names.values().cloned().collect();
        names.sort_by(|left, right| {
            right
                .total_ms
                .total_cmp(&left.total_ms)
                .then_with(|| code_unit_order(&left.name, &right.name))
        });
        let mut metrics: Vec<_> = state.metrics.values().cloned().collect();
        metrics.sort_by(|left, right| {
            code_unit_order(&left.name, &right.name)
                .then_with(|| code_unit_order(&left.attributes, &right.attributes))
                .then_with(|| left.client.cmp(&right.client))
        });
        SpanSummary {
            clients: state.clients.len(),
            connections: state.connections,
            ended: state.ended,
            errors: state.errors,
            failed: state.failed.iter().cloned().collect(),
            metrics,
            names,
            open: state.clients.values().map(IndexSet::len).sum::<usize>() + state.local_open.len(),
            slowest: state.slowest.clone(),
            started: state.started,
        }
    }

    pub(crate) fn connect(&self) -> u64 {
        let mut state = self.state.lock().unwrap();
        state.connections += 1;
        let client = state.connections;
        state.clients.insert(client, IndexSet::new());
        client
    }

    pub(crate) fn disconnect(&self, client: u64) {
        let mut state = self.state.lock().unwrap();
        state.clients.remove(&client);
        let metrics = &mut state.metrics;
        let mut finished = Vec::new();
        metrics.retain(|(owner, name, labels), row| {
            if *owner == Some(client) {
                finished.push(((None, name.clone(), labels.clone()), row.clone()));
                false
            } else {
                true
            }
        });
        for (key, row) in finished {
            metrics.shift_remove(&key);
            metrics.insert(key, row);
        }
    }

    pub(crate) fn start_for(&self, client: u64, span: SpanContext) {
        let mut state = self.state.lock().unwrap();
        state.started += 1;
        if let Some(open) = state.open_spans(client) {
            if open.len() == MAX_OPEN_SPANS_PER_CLIENT {
                open.shift_remove_index(0);
            }
            open.insert(span);
        }
    }

    pub(crate) fn record_for(&self, client: u64, span: FinishedSpan) {
        let mut state = self.state.lock().unwrap();
        let had_started = state
            .open_spans(client)
            .is_some_and(|open| open.shift_remove(&span.context));
        if !had_started {
            state.started += 1;
        }
        state.ended += 1;
        let duration_ms = span.duration_ms();
        let failed = span.status == SpanStatus::Failure;
        let name = if state.names.len() < MAX_SPAN_NAMES || state.names.contains_key(&span.name) {
            span.name.clone()
        } else {
            OTHER_SPANS.into()
        };
        let stats = state.names.entry(name.clone()).or_insert(SpanStats {
            count: 0,
            errors: 0,
            max_ms: 0.0,
            name,
            total_ms: 0.0,
        });
        stats.count += 1;
        stats.errors += u64::from(failed);
        stats.total_ms += duration_ms;
        stats.max_ms = stats.max_ms.max(duration_ms);
        let position = state
            .slowest
            .partition_point(|row| row.duration_ms >= duration_ms);
        if position < SLOWEST_SPANS {
            state.slowest.insert(
                position,
                SlowSpan {
                    client,
                    duration_ms,
                    name: span.name.clone(),
                    status: span.status,
                },
            );
            state.slowest.truncate(SLOWEST_SPANS);
        }
        if failed {
            state.errors += 1;
            state.failed.push_front(FailedSpan {
                client,
                duration_ms,
                name: span.name.clone(),
                message: first_line(span.error_message.as_deref().unwrap_or("")),
            });
            state.failed.truncate(FAILED_SPANS);
        }
        push_bounded(&mut state.spans, self.capacity, span);
    }

    pub(crate) fn record_metric(
        &self,
        client: u64,
        name: String,
        kind: MetricKind,
        mut attributes: Vec<(String, String)>,
        value: String,
    ) {
        attributes.sort_by(|(left, _), (right, _)| code_unit_order(left, right));
        let row = MetricRow {
            attributes: attributes
                .iter()
                .map(|(key, value)| format!("{key}={value}"))
                .collect::<Vec<_>>()
                .join(","),
            client,
            kind,
            name: name.clone(),
            value,
        };
        let key = (Some(client), name, attributes);
        let mut state = self.state.lock().unwrap();
        state.metrics.shift_remove(&key);
        state.metrics.insert(key, row);
        if state.metrics.len() > MAX_METRICS {
            state.metrics.shift_remove_index(0);
        }
    }
}

pub(crate) fn push_bounded<T>(items: &mut VecDeque<T>, capacity: usize, value: T) {
    if capacity > 0 {
        if items.len() == capacity {
            items.pop_front();
        }
        items.push_back(value);
    }
}

fn code_unit_order(left: &str, right: &str) -> std::cmp::Ordering {
    left.encode_utf16().cmp(right.encode_utf16())
}

fn first_line(text: &str) -> String {
    text.lines()
        .map(str::trim)
        .find(|line| !line.is_empty())
        .unwrap_or("")
        .chars()
        .take(200)
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    pub(crate) fn span(number: usize, status: SpanStatus) -> FinishedSpan {
        FinishedSpan {
            attributes: Map::new(),
            duration: Duration::from_millis(number as u64),
            name: format!("tia.{number}"),
            parent_span_id: None,
            context: SpanContext {
                span_id: format!("{number:016x}"),
                trace_id: "1".repeat(32),
            },
            start_unix_nanos: 100,
            status,
            error_message: Some("\n store is locked\nstack trace".into()),
        }
    }

    #[test]
    fn trace_ring_evicts_in_completion_order_at_the_default_limit() {
        let book = SpanBook::default();
        for number in 0..TRACE_FILE_SPAN_LIMIT + 3 {
            book.record(span(number, SpanStatus::Success));
        }
        let snapshot = book.snapshot();
        assert_eq!(snapshot.len(), TRACE_FILE_SPAN_LIMIT);
        assert_eq!(snapshot[0].name, "tia.3");
        assert_eq!(
            snapshot.last().unwrap().name,
            format!("tia.{}", TRACE_FILE_SPAN_LIMIT + 2)
        );
        assert_eq!(book.summary().names.len(), MAX_SPAN_NAMES + 1);
    }

    #[test]
    fn starts_failures_interruptions_and_disconnects_are_counted_separately() {
        let book = SpanBook::new(0);
        let client = book.connect();
        let other = book.connect();
        let failed = span(5, SpanStatus::Failure);
        book.start_for(client, failed.context.clone());
        book.start_for(other, span(1, SpanStatus::Success).context);
        book.record_for(client, failed);
        book.record_for(client, span(7, SpanStatus::Interrupted));
        book.disconnect(other);
        let summary = book.summary();
        assert_eq!((summary.started, summary.ended, summary.open), (3, 2, 0));
        assert_eq!(
            (summary.clients, summary.connections, summary.errors),
            (1, 2, 1)
        );
        assert_eq!(summary.failed[0].message, "store is locked");
        assert_eq!(summary.slowest[0].status, SpanStatus::Interrupted);
        assert!(book.snapshot().is_empty());
    }

    #[test]
    fn keeps_bounded_client_state_and_the_last_disconnected_metric_per_label() {
        let book = SpanBook::new(1);
        let first = book.connect();
        let second = book.connect();
        for number in 0..MAX_OPEN_SPANS_PER_CLIENT + 5 {
            book.start_for(first, span(number, SpanStatus::Success).context);
        }
        assert_eq!(book.summary().open, MAX_OPEN_SPANS_PER_CLIENT);
        for client in [first, second] {
            for number in 0..MAX_METRICS + 5 {
                book.record_metric(
                    client,
                    format!("g{number}"),
                    MetricKind::Gauge,
                    vec![("run".into(), "verify".into())],
                    client.to_string(),
                );
            }
            assert_eq!(book.summary().metrics.len(), MAX_METRICS);
        }
        book.disconnect(first);
        book.disconnect(second);
        assert_eq!(book.summary().open, 0);
        assert!(book
            .summary()
            .metrics
            .iter()
            .all(|row| row.client == second));
    }
}
