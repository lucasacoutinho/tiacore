use std::{
    collections::BTreeMap,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde_json::json;
use tiacore_observe::{
    crash::redact_url, devtools_server::server_reachable, metrics::RunOutcome, ObservabilityConfig,
};
use url::Url;

use crate::CliIo;

pub(crate) fn config(io: &CliIo<'_>) -> ObservabilityConfig {
    ObservabilityConfig::from_lookup(|name| {
        let preferred = match name {
            "TIACORE_DEVTOOLS" => "TIACORE_DEVTOOLS_URL",
            "TIACORE_METRICS_FILE" => "TIACORE_METRICS_OUT",
            "TIACORE_OTLP_URL" => "TIACORE_OTLP_ENDPOINT",
            "TIACORE_TRACE_FILE" => "TIACORE_TRACE_OUT",
            _ => name,
        };
        io.env(preferred)
            .filter(|value| !value.trim().is_empty())
            .or_else(|| io.env(name))
            .map(str::to_owned)
    })
}

pub(crate) fn exporter_config(io: &mut CliIo<'_>) -> ObservabilityConfig {
    let mut config = config(io);
    for path in [&mut config.metrics_file, &mut config.trace_file]
        .into_iter()
        .flatten()
    {
        *path = io.path(&*path);
    }
    config.crash_directory = io.path(&config.crash_directory);
    if let Some(url) = &config.devtools
        && !server_reachable(url, Duration::from_secs(1))
    {
        let _ = writeln!(io.stderr, "tiacore: no devtools server at {}; spans are not sent. Start one with `tiacore devtools`.", redact_url(url));
        config.devtools = None;
    }
    config
}

// Observer owns the trace exporter. The CLI's run metrics form one delta
// datapoint per invocation when an OTLP collector is configured.
pub(crate) fn export_run_metrics(
    base: &str,
    headers: &BTreeMap<String, String>,
    started: SystemTime,
    outcome: RunOutcome,
    duration: Duration,
) {
    let Ok(mut endpoint) = Url::parse(base) else {
        return;
    };
    if !matches!(endpoint.scheme(), "http" | "https") {
        return;
    }
    let Ok(mut segments) = endpoint.path_segments_mut() else {
        return;
    };
    segments.pop_if_empty().extend(["v1", "metrics"]);
    drop(segments);
    endpoint.set_fragment(None);

    let timestamp = |time: SystemTime| {
        time.duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_nanos()
            .to_string()
    };
    let start = timestamp(started);
    let end = timestamp(SystemTime::now());
    let payload = json!({"resourceMetrics": [{
        "resource": { "attributes": [{"key": "service.name", "value": {"stringValue": "tiacore"}}] },
        "scopeMetrics": [{ "scope": {"name": "tiacore", "version": crate::VERSION}, "metrics": [
            { "name": "tia_runs_total", "sum": {
                "aggregationTemporality": 1, "isMonotonic": true, "dataPoints": [{
                    "startTimeUnixNano": start, "timeUnixNano": end, "asInt": "1",
                    "attributes": [{"key": "outcome", "value": {"stringValue": outcome.as_str()}}],
                }],
            }},
            { "name": "tia_run_duration_ms", "unit": "ms", "histogram": {
                "aggregationTemporality": 1, "dataPoints": [{
                    "startTimeUnixNano": start, "timeUnixNano": end, "count": "1",
                    "sum": duration.as_secs_f64() * 1000.0, "bucketCounts": ["1"], "explicitBounds": [],
                }],
            }},
        ] }],
    }]});
    let Ok(body) = serde_json::to_vec(&payload) else {
        return;
    };
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(1)))
        .max_redirects(0)
        .build()
        .into();
    let mut request = agent
        .post(endpoint.as_str())
        .header("content-type", "application/json");
    for (name, value) in headers {
        if !name.eq_ignore_ascii_case("content-type") {
            request = request.header(name, value);
        }
    }
    let _ = request.send(body.as_slice());
}
