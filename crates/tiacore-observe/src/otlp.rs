use std::collections::BTreeMap;
use std::time::Duration;

use serde_json::{json, Value};
use url::Url;

use crate::span_book::{FinishedSpan, SpanStatus};
use crate::VERSION;

pub(crate) fn parse_headers(value: &str) -> BTreeMap<String, String> {
    value
        .split(',')
        .filter_map(|pair| {
            let (key, value) = pair.split_once('=')?;
            let key = key.trim();
            if key.is_empty() {
                return None;
            }
            Some((key.into(), decode_header_value(value.trim())?))
        })
        .collect()
}

fn decode_header_value(value: &str) -> Option<String> {
    let mut bytes = value.bytes();
    let mut decoded = Vec::with_capacity(value.len());
    while let Some(byte) = bytes.next() {
        let byte = if byte == b'%' {
            let high = char::from(bytes.next()?).to_digit(16)?;
            let low = char::from(bytes.next()?).to_digit(16)?;
            (high * 16 + low) as u8
        } else {
            byte
        };
        decoded.push(byte);
    }
    String::from_utf8(decoded).ok()
}

/// Builds an OTLP/HTTP JSON ExportTraceServiceRequest.
pub fn build_trace_payload<'a>(spans: impl IntoIterator<Item = &'a FinishedSpan>) -> Value {
    let spans: Vec<_> = spans.into_iter().map(otlp_span).collect();
    json!({
        "resourceSpans": [{
            "resource": { "attributes": [
                { "key": "service.name", "value": { "stringValue": "tiacore" } },
                { "key": "service.version", "value": { "stringValue": VERSION } }
            ], "droppedAttributesCount": 0 },
            "scopeSpans": [{ "scope": { "name": "tiacore", "version": VERSION }, "spans": spans }]
        }]
    })
}

fn otlp_span(span: &FinishedSpan) -> Value {
    let mut attributes: Vec<_> = span
        .attributes
        .iter()
        .map(|(key, value)| json!({ "key": key, "value": attribute_value(value) }))
        .collect();
    let status = match span.status {
        SpanStatus::Success => json!({ "code": 1 }),
        SpanStatus::Interrupted => {
            attributes.retain(|attribute| attribute["key"] != "effect.fiber.interrupted");
            attributes.push(json!({
                "key": "effect.fiber.interrupted", "value": { "boolValue": true }
            }));
            json!({ "code": 0 })
        }
        SpanStatus::Failure => match &span.error_message {
            Some(message) => json!({ "code": 2, "message": message }),
            None => json!({ "code": 2 }),
        },
    };
    let mut result = json!({
        "traceId": format!("{:0>32}", span.context.trace_id),
        "spanId": span.context.span_id,
        "name": span.name,
        "kind": 1,
        "startTimeUnixNano": span.start_unix_nanos.to_string(),
        "endTimeUnixNano": span.end_unix_nanos().to_string(),
        "attributes": attributes,
        "droppedAttributesCount": 0,
        "events": [],
        "droppedEventsCount": 0,
        "status": status,
        "links": [],
        "droppedLinksCount": 0
    });
    if let Some(parent) = &span.parent_span_id {
        result["parentSpanId"] = json!(parent);
    }
    result
}

fn attribute_value(value: &Value) -> Value {
    match value {
        Value::String(value) => json!({ "stringValue": value }),
        Value::Bool(value) => json!({ "boolValue": value }),
        Value::Number(value) => {
            const MAX_SAFE_INTEGER: u64 = (1 << 53) - 1;
            if let Some(integer) = value.as_i64() {
                if integer.unsigned_abs() <= MAX_SAFE_INTEGER {
                    json!({ "intValue": integer })
                } else {
                    json!({ "intValue": integer.to_string() })
                }
            } else if let Some(float) = value.as_f64() {
                if float.fract() == 0.0 && float >= i64::MIN as f64 && float < -(i64::MIN as f64) {
                    attribute_value(&json!(float as i64))
                } else {
                    json!({ "doubleValue": float })
                }
            } else {
                json!({ "stringValue": value.to_string() })
            }
        }
        Value::Array(values) => {
            let values: Vec<_> = values.iter().map(attribute_value).collect();
            json!({ "arrayValue": { "values": values } })
        }
        Value::Null | Value::Object(_) => json!({ "stringValue": value.to_string() }),
    }
}

/// Posts to `<base URL>/v1/traces`. Returns whether the collector accepted the
/// batch. A failed request is dropped and never retried automatically.
pub fn send_traces<'a>(
    base_url: &str,
    headers: &BTreeMap<String, String>,
    spans: impl IntoIterator<Item = &'a FinishedSpan>,
    timeout: Duration,
) -> bool {
    let Ok(mut endpoint) = Url::parse(base_url) else {
        return false;
    };
    if !matches!(endpoint.scheme(), "http" | "https") {
        return false;
    }
    let Ok(mut path) = endpoint.path_segments_mut() else {
        return false;
    };
    path.pop_if_empty().extend(["v1", "traces"]);
    drop(path);
    endpoint.set_fragment(None);

    let mut spans = spans.into_iter().peekable();
    if spans.peek().is_none() {
        return true;
    }
    let Ok(payload) = serde_json::to_vec(&build_trace_payload(spans)) else {
        return false;
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(timeout))
        .max_redirects(0)
        .http_status_as_error(false)
        .build()
        .into();
    let mut request = agent.post(endpoint.as_str());
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("content-type") {
            request = request.header(name.as_str(), value.as_str());
        }
    }
    request
        .header("content-type", "application/json")
        .send(payload.as_slice())
        .is_ok_and(|response| response.status().is_success())
}
