use std::collections::BTreeMap;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Map, Value};

use crate::span_book::{FinishedSpan, MetricKind, SpanBook, SpanContext, SpanStatus};

pub(super) const METRICS_REQUEST: &str = "{\"_tag\":\"MetricsRequest\"}\n";
pub(super) const PONG: &str = "{\"_tag\":\"Pong\"}\n";

#[derive(Deserialize)]
#[serde(tag = "_tag", rename_all_fields = "camelCase")]
pub(super) enum Request {
    Ping,
    Span {
        #[serde(flatten)]
        context: SpanContext,
        name: String,
        attributes: Vec<(String, Value)>,
        parent: Parent,
        status: Status,
    },
    SpanEvent,
    MetricsSnapshot {
        metrics: Vec<Metric>,
    },
}

#[derive(Deserialize)]
#[serde(tag = "_tag")]
pub(super) enum Parent {
    None,
    Some { value: ParentContext },
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct ParentContext {
    span_id: String,
}

#[derive(Deserialize)]
#[serde(tag = "_tag", rename_all_fields = "camelCase")]
pub(super) enum Status {
    Started,
    Ended {
        start_time: String,
        end_time: String,
        exit: Exit,
    },
}

#[derive(Deserialize)]
#[serde(tag = "_tag")]
pub(super) enum Exit {
    Success,
    Failure { cause: Vec<Cause> },
}

#[derive(Deserialize)]
#[serde(tag = "_tag")]
pub(super) enum Cause {
    Interrupt,
    Fail { error: Value },
    Die { defect: Value },
}

#[derive(Deserialize)]
pub(super) struct Metric {
    id: String,
    #[serde(rename = "type")]
    kind: MetricKind,
    attributes: Option<BTreeMap<String, String>>,
    state: Value,
}

pub(super) enum Action {
    Pong,
    SpanEnded,
    None,
}

impl Request {
    pub(super) fn apply(self, book: &SpanBook, client: u64) -> Action {
        match self {
            Self::Ping => Action::Pong,
            Self::Span {
                context,
                status: Status::Started,
                ..
            } => {
                book.start_for(client, context);
                Action::None
            }
            Self::Span {
                context,
                name,
                attributes,
                parent,
                status:
                    Status::Ended {
                        start_time,
                        end_time,
                        exit,
                    },
            } => {
                let (Ok(start), Ok(end)) = (start_time.parse::<u64>(), end_time.parse::<u64>())
                else {
                    return Action::None;
                };
                let (status, error_message) = exit.status();
                book.record_for(
                    client,
                    FinishedSpan {
                        attributes: Map::from_iter(attributes),
                        duration: Duration::from_nanos(end.saturating_sub(start)),
                        name,
                        parent_span_id: match parent {
                            Parent::None => None,
                            Parent::Some { value } => Some(value.span_id),
                        },
                        context,
                        start_unix_nanos: start,
                        status,
                        error_message,
                    },
                );
                Action::SpanEnded
            }
            Self::SpanEvent => Action::None,
            Self::MetricsSnapshot { metrics } => {
                for metric in metrics {
                    let value = metric.format_value();
                    book.record_metric(
                        client,
                        metric.id,
                        metric.kind,
                        metric.attributes.into_iter().flatten().collect(),
                        value,
                    );
                }
                Action::None
            }
        }
    }
}

impl Exit {
    fn status(self) -> (SpanStatus, Option<String>) {
        match self {
            Self::Success => (SpanStatus::Success, None),
            Self::Failure { cause }
                if cause.iter().any(|item| matches!(item, Cause::Interrupt)) =>
            {
                (SpanStatus::Interrupted, None)
            }
            Self::Failure { cause } => (
                SpanStatus::Failure,
                cause.into_iter().find_map(|item| match item {
                    Cause::Fail { error } | Cause::Die { defect: error } => Some(
                        error
                            .get("message")
                            .and_then(Value::as_str)
                            .map_or_else(|| value_text(&error), str::to_string),
                    ),
                    Cause::Interrupt => None,
                }),
            ),
        }
    }
}

impl Metric {
    fn format_value(&self) -> String {
        match self.kind {
            MetricKind::Counter => value_text(&self.state["count"]),
            MetricKind::Gauge => value_text(&self.state["value"]),
            MetricKind::Frequency => self.state["occurrences"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|entry| format!("{}={}", value_text(&entry[0]), value_text(&entry[1])))
                .collect::<Vec<_>>()
                .join(" "),
            MetricKind::Histogram | MetricKind::Summary => {
                let count = self.state["count"].as_u64().unwrap_or(0);
                let mean = if count == 0 {
                    0.0
                } else {
                    self.state["sum"]
                        .as_f64()
                        .or_else(|| self.state["sum"].as_str()?.parse().ok())
                        .unwrap_or(0.0)
                        / count as f64
                };
                format!(
                    "n={count} mean={mean:.2} min={} max={}",
                    value_text(&self.state["min"]),
                    value_text(&self.state["max"])
                )
            }
        }
    }
}

fn value_text(value: &Value) -> String {
    if let Some(text) = value.as_str() {
        text.into()
    } else if value.is_f64() {
        value.as_f64().unwrap_or_default().to_string()
    } else {
        value.to_string()
    }
}

pub(super) fn encode_span(span: &FinishedSpan) -> Value {
    let exit = match span.status {
        SpanStatus::Success => json!({ "_tag": "Success", "value": null }),
        SpanStatus::Failure => json!({ "_tag": "Failure", "cause": [
            { "_tag": "Fail", "error": { "name": "Error", "message": span.error_message.as_deref().unwrap_or("span failed") }}
        ]}),
        SpanStatus::Interrupted => json!({ "_tag": "Failure", "cause": [
            { "_tag": "Interrupt", "fiberId": 0 }
        ]}),
    };
    let parent = span.parent_span_id.as_ref().map_or_else(|| json!({ "_tag": "None" }), |id| {
        json!({ "_tag": "Some", "value": {
            "_tag": "ExternalSpan", "spanId": id, "traceId": span.context.trace_id, "sampled": true
        }})
    });
    json!({
        "_tag": "Span", "spanId": span.context.span_id, "traceId": span.context.trace_id,
        "name": span.name, "sampled": true, "attributes": span.attributes.iter().collect::<Vec<_>>(),
        "parent": parent, "status": {
            "_tag": "Ended", "startTime": span.start_unix_nanos.to_string(),
            "endTime": span.end_unix_nanos().to_string(), "exit": exit
        }
    })
}
