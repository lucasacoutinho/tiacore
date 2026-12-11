use std::collections::BTreeMap;
use std::fs;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, TcpStream};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::thread;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use serde_json::{json, Value};
use tiacore_observe::crash::{write_crash_report, CrashReportOptions, MAX_CRASH_REPORTS};
use tiacore_observe::devtools_server::{
    probe_websocket, server_reachable, DevtoolsServer, DevtoolsServerOptions,
};
use tiacore_observe::metrics::{Labels, MetricsRegistry, RunOutcome};
use tiacore_observe::otlp::{build_trace_payload, send_traces};
use tiacore_observe::span_book::{FinishedSpan, SpanBook, SpanStatus, FAILED_SPANS};
use tiacore_observe::span_render::{
    format_duration, render_summary, render_timeline, RenderOptions,
};
use tiacore_observe::{ObservabilityConfig, Observer, VERSION};
use tiacore_wire::TiaError;
use tungstenite::{client, Message};

const TIMEOUT: Duration = Duration::from_secs(3);

fn record(observer: &Observer, name: &str) {
    observer.start_span(name, None).finish(SpanStatus::Success);
}

fn trace_names(path: &std::path::Path) -> Vec<String> {
    let body: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    body["spans"]
        .as_array()
        .unwrap()
        .iter()
        .map(|span| span["name"].as_str().unwrap().to_owned())
        .collect()
}

fn tcp(address: SocketAddr) -> TcpStream {
    let socket = TcpStream::connect_timeout(&address, TIMEOUT).unwrap();
    socket.set_read_timeout(Some(TIMEOUT)).unwrap();
    socket.set_write_timeout(Some(TIMEOUT)).unwrap();
    socket
}

fn get(server: &DevtoolsServer, path: &str) -> (String, String) {
    let mut socket = tcp(server.address());
    write!(
        socket,
        "GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"
    )
    .unwrap();
    let mut response = String::new();
    socket.read_to_string(&mut response).unwrap();
    let (head, body) = response.split_once("\r\n\r\n").unwrap();
    (head.into(), body.into())
}

#[test]
fn snapshot_preserves_trace_parent_attributes_status_and_completion_order() {
    let observer = Observer::new(ObservabilityConfig::default());
    let root = observer.start_span("tia.prepare", None);
    let mut child = observer.start_span("tia.store.snapshot", Some(root.context()));
    assert_eq!(observer.spans().summary().open, 2);
    child.attribute("files", 21);
    child.fail("store is locked");
    let root_context = root.context().clone();
    root.finish(SpanStatus::Success);
    drop(observer.start_span("tia.cancelled", None));

    let spans = observer.spans().snapshot();
    assert_eq!(
        spans[0].parent_span_id.as_ref(),
        Some(&root_context.span_id)
    );
    assert_eq!(spans[0].context.trace_id, root_context.trace_id);
    assert_eq!(spans[0].attributes["files"], 21);
    assert_eq!(spans[0].status, SpanStatus::Failure);
    assert_eq!(spans[1].name, "tia.prepare");
    assert_eq!(spans[2].status, SpanStatus::Interrupted);

    let json: Value = serde_json::from_str(&observer.spans().snapshot_json().unwrap()).unwrap();
    assert_eq!(json["tiacore"], VERSION);
    assert_eq!(json["spans"][0]["parentSpanId"], root_context.span_id);
    assert!(json["spans"][0]["startUnixNanos"].is_string());
    assert!(json["spans"][0]["durationMs"].is_number());
    assert!(json["spans"][1]["parentSpanId"].is_null());
    let round_trip: FinishedSpan = serde_json::from_value(json["spans"][0].clone()).unwrap();
    assert_eq!(round_trip.duration, spans[0].duration);
}

#[test]
fn timeline_and_summary_render_failures_and_waiting_state() {
    let observer = Observer::new(ObservabilityConfig::default());
    let root = observer.start_span("tia.prepare", None);
    for _ in 0..FAILED_SPANS + 5 {
        observer
            .start_span("tia.commit", Some(root.context()))
            .fail("boom\nstack");
    }
    root.finish(SpanStatus::Success);
    let summary = observer.spans().summary();
    assert_eq!(summary.failed.len(), FAILED_SPANS);
    let rendered = render_summary(
        &summary,
        RenderOptions {
            title: "devtools",
            footer: Some("Press Ctrl-C to stop."),
            rows: 2,
        },
    );
    for section in [
        "Slowest spans",
        "Time by span name",
        "Failed spans",
        "errors 25",
        "boom",
    ] {
        assert!(rendered.contains(section));
    }
    assert!(!rendered.contains("stack"));
    assert!(rendered.ends_with("Press Ctrl-C to stop.\n"));
    let timeline = render_timeline(&observer.spans().snapshot());
    let lines: Vec<_> = timeline.lines().collect();
    assert!(lines[0].contains("0.00 ms  tia.prepare"));
    assert!(lines[1].contains("    tia.commit"));
    assert!(lines[1].ends_with("failure"));
    assert!(render_summary(
        &SpanBook::default().summary(),
        RenderOptions::new("devtools")
    )
    .contains("Waiting for spans."));
    for (duration, expected) in [
        (0.5, "0.50 ms"),
        (12.5, "13 ms"),
        (1125.0, "1.13 s"),
        (1500.0, "1.50 s"),
        (90_000.0, "1.5 min"),
    ] {
        assert_eq!(format_duration(duration), expected);
    }
}

#[test]
fn files_flush_on_drop_and_ignore_an_earlier_process_trace() {
    let dir = tempfile::tempdir().unwrap();
    let trace = dir.path().join("outputs/trace.json");
    let metrics = dir.path().join("metrics.prom");
    let observer = Observer::new(ObservabilityConfig {
        trace_file: Some(trace.clone()),
        metrics_file: Some(metrics.clone()),
        ..ObservabilityConfig::default()
    });
    record(&observer, "tia.prepare");
    observer.run(Some(700), || Ok::<_, ()>(21)).unwrap();
    observer
        .metrics()
        .set_gauge("tia_test_gauge", "", Labels::new(), 7.0)
        .unwrap();
    assert!(!trace.exists());
    drop(observer);
    assert_eq!(trace_names(&trace), ["tia.prepare"]);
    let text = fs::read_to_string(metrics).unwrap();
    assert!(text.contains("tia_runs_total{outcome=\"success\"} 1\n"));
    assert!(text.contains("tia_test_gauge 7\n"));
    assert!(text.contains("tia_heap_used_bytes 700\n"));

    let other_trace = dir.path().join("earlier.json");
    let mut older: Value = serde_json::from_slice(&fs::read(&trace).unwrap()).unwrap();
    older["processInstance"] = json!("earlier");
    fs::write(&other_trace, serde_json::to_vec_pretty(&older).unwrap()).unwrap();
    let observer = Observer::new(ObservabilityConfig {
        trace_file: Some(other_trace.clone()),
        ..ObservabilityConfig::default()
    });
    record(&observer, "tia.fresh");
    drop(observer);
    assert_eq!(trace_names(&other_trace), ["tia.fresh"]);
}

#[test]
fn trace_history_survives_concurrent_and_reopened_observers() {
    let dir = tempfile::tempdir().unwrap();
    let trace = dir.path().join("trace.json");
    let config = || ObservabilityConfig {
        trace_file: Some(trace.clone()),
        ..ObservabilityConfig::default()
    };
    let first = Observer::new(config());
    let second = Observer::new(config());
    record(&first, "first");
    record(&second, "second");
    drop(first);
    record(&second, "third");
    drop(second);

    let other = Observer::new(ObservabilityConfig {
        trace_file: Some(dir.path().join("other.json")),
        ..ObservabilityConfig::default()
    });
    record(&other, "other");
    drop(other);

    thread::scope(|scope| {
        scope.spawn(|| record(&Observer::new(config()), "fourth"));
        scope.spawn(|| record(&Observer::new(config()), "fifth"));
    });
    let mut names = trace_names(&trace);
    assert_eq!(
        names.drain(..3).collect::<Vec<_>>(),
        ["first", "second", "third"]
    );
    names.sort();
    assert_eq!(names, ["fifth", "fourth"]);
}

#[test]
fn special_output_path_and_failed_export_leave_the_run_outcome_intact() {
    let dir = tempfile::tempdir().unwrap();
    let occupied = dir.path().join("directory");
    fs::create_dir(&occupied).unwrap();
    let observer = Observer::new(ObservabilityConfig {
        trace_file: Some(occupied.clone()),
        metrics_file: Some(occupied.clone()),
        otlp_url: Some("not a url".into()),
        ..ObservabilityConfig::default()
    });
    assert_eq!(observer.run(None, || Ok::<_, ()>(42)), Ok(42));
    record(&observer, "tia.work");
    drop(observer);
    assert!(occupied.is_dir());
}

#[test]
fn only_an_unexpected_panic_writes_a_crash_report_and_the_payload_survives() {
    let dir = tempfile::tempdir().unwrap();
    let observer = Observer::new(ObservabilityConfig {
        crash_directory: dir.path().into(),
        ..ObservabilityConfig::default()
    });
    assert_eq!(
        observer.run(None, || Err::<(), _>("invalid")),
        Err("invalid")
    );
    observer.record_run(RunOutcome::Interrupted, Duration::ZERO, None);
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 0);
    let error = catch_unwind(AssertUnwindSafe(|| {
        observer.run::<(), ()>(None, || panic!("unexpected boom"))
    }))
    .unwrap_err();
    assert_eq!(error.downcast_ref::<&str>(), Some(&"unexpected boom"));
    let files: Vec<_> = fs::read_dir(dir.path())
        .unwrap()
        .map(|entry| entry.unwrap().path())
        .collect();
    assert_eq!(files.len(), 1);
    let report: Value = serde_json::from_slice(&fs::read(&files[0]).unwrap()).unwrap();
    assert_eq!(report["cause"], "unexpected boom");
    let metrics = observer.metrics().render_prometheus();
    for outcome in ["failure", "interrupted", "defect"] {
        assert!(metrics.contains(&format!("tia_runs_total{{outcome=\"{outcome}\"}} 1")));
    }
}

#[test]
fn observer_scrubs_collector_credentials_in_a_defect() {
    let dir = tempfile::tempdir().unwrap();
    let observer = Observer::new(ObservabilityConfig {
        crash_directory: dir.path().into(),
        otlp_headers: BTreeMap::from([("Authorization".into(), "Bearer collector-token".into())]),
        ..ObservabilityConfig::default()
    });
    let path = observer
        .report_defect("collector rejected collector-token", &[])
        .unwrap();
    let report: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(report["cause"], "collector rejected <redacted>");
}

#[test]
fn crash_reports_keep_the_newest_and_leave_unrelated_entries() {
    let dir = tempfile::tempdir().unwrap();
    let start: DateTime<Utc> = "2026-10-25T01:02:03.000Z".parse().unwrap();
    let unrelated = dir.path().join("data.json");
    let directory = dir.path().join("crash-subdirectory.json");
    fs::write(&unrelated, "preserve").unwrap();
    fs::create_dir(&directory).unwrap();
    let paths: Vec<_> = (0..MAX_CRASH_REPORTS + 5)
        .map(|index| {
            write_crash_report(
                "boom",
                CrashReportOptions {
                    argv: &[],
                    directory: dir.path(),
                    now: start + chrono::Duration::seconds(index as i64),
                },
            )
            .unwrap()
        })
        .collect();
    for (index, path) in paths.iter().enumerate() {
        assert_eq!(path.exists(), index >= 5);
    }
    assert_eq!(fs::read_to_string(unrelated).unwrap(), "preserve");
    assert!(directory.is_dir());
    assert!(write_crash_report(
        "boom",
        CrashReportOptions {
            argv: &[],
            directory: paths.last().unwrap(),
            now: start
        }
    )
    .is_none());
}

#[test]
fn crash_reports_with_the_same_timestamp_are_published_separately() {
    let dir = tempfile::tempdir().unwrap();
    let dir_path = dir.path();
    let now = "2026-10-25T01:02:03.000Z".parse().unwrap();
    let paths = thread::scope(|scope| {
        let reports: Vec<_> = (0..8)
            .map(|index| {
                scope.spawn(move || {
                    write_crash_report(
                        &format!("defect {index}"),
                        CrashReportOptions {
                            argv: &[],
                            directory: dir_path,
                            now,
                        },
                    )
                    .unwrap()
                })
            })
            .collect();
        reports
            .into_iter()
            .map(|worker| worker.join().unwrap())
            .collect::<Vec<_>>()
    });
    assert_eq!(fs::read_dir(dir.path()).unwrap().count(), paths.len());
    for (index, path) in paths.iter().enumerate() {
        let body: Value = serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
        assert_eq!(body["cause"], format!("defect {index}"));
    }
}

#[test]
fn otlp_json_encodes_resources_span_context_attributes_and_exit_statuses() {
    let observer = Observer::new(ObservabilityConfig::default());
    let root = observer.start_span("root", None);
    let mut child = observer.start_span("child", Some(root.context()));
    child.attribute("int", json!(i64::MAX));
    child.attribute("array", json!([21, true, 1.5, "token"]));
    child.fail("locked");
    drop(observer.start_span("cancelled", None));
    root.finish(SpanStatus::Success);
    let spans = observer.spans().snapshot();
    let payload = build_trace_payload(&spans);
    let resource = &payload["resourceSpans"][0];
    assert_eq!(
        resource["resource"]["attributes"][0],
        json!({"key":"service.name","value":{"stringValue":"tiacore"}})
    );
    assert_eq!(
        resource["resource"]["attributes"][1]["value"]["stringValue"],
        VERSION
    );
    let rows = resource["scopeSpans"][0]["spans"].as_array().unwrap();
    assert_eq!(rows[0]["traceId"], rows[2]["traceId"]);
    assert_eq!(rows[0]["parentSpanId"], rows[2]["spanId"]);
    assert_eq!(
        rows[0]["startTimeUnixNano"],
        spans[0].start_unix_nanos.to_string()
    );
    assert_eq!(
        rows[0]["endTimeUnixNano"],
        spans[0].end_unix_nanos().to_string()
    );
    assert_eq!(rows[0]["status"], json!({"code":2,"message":"locked"}));
    assert_eq!(
        rows[0]["attributes"][0]["value"]["intValue"],
        i64::MAX.to_string()
    );
    assert_eq!(
        rows[0]["attributes"][1]["value"]["arrayValue"]["values"],
        json!([{"intValue":21},{"boolValue":true},{"doubleValue":1.5},{"stringValue":"token"}])
    );
    assert_eq!(rows[1]["status"]["code"], 0);
    assert_eq!(rows[1]["attributes"][0]["key"], "effect.fiber.interrupted");
    assert_eq!(rows[2]["status"]["code"], 1);
    assert!(rows[2].get("parentSpanId").is_none());
}

fn fake_collector(status: u16) -> (String, thread::JoinHandle<(Vec<String>, Value)>) {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    listener.set_nonblocking(true).unwrap();
    let base_url = format!("http://{}/ingest/", listener.local_addr().unwrap());
    let worker = thread::spawn(move || {
        let now = Instant::now();
        let mut socket = loop {
            match listener.accept() {
                Ok((socket, _)) => break socket,
                Err(error)
                    if error.kind() == std::io::ErrorKind::WouldBlock
                        && now.elapsed() < TIMEOUT =>
                {
                    thread::sleep(Duration::from_millis(5))
                }
                Err(error) => panic!("collector did not receive a connection: {error}"),
            }
        };
        socket.set_read_timeout(Some(TIMEOUT)).unwrap();
        let mut reader = BufReader::new(&mut socket);
        let mut headers = Vec::new();
        loop {
            let mut line = String::new();
            assert!(reader.read_line(&mut line).unwrap() > 0);
            if line == "\r\n" {
                break;
            }
            headers.push(line.trim_end().to_ascii_lowercase());
        }
        let length = headers
            .iter()
            .find_map(|line| line.strip_prefix("content-length: "))
            .unwrap();
        let mut bytes = vec![0; length.parse().unwrap()];
        reader.read_exact(&mut bytes).unwrap();
        write!(
            socket,
            "HTTP/1.1 {status} Test\r\nContent-Length: 2\r\nConnection: close\r\n\r\n{{}}"
        )
        .unwrap();
        (headers, serde_json::from_slice(&bytes).unwrap())
    });
    (base_url, worker)
}

#[test]
fn otlp_posts_json_with_headers_on_drop_and_reports_a_collector_failure() {
    let (url, worker) = fake_collector(200);
    let observer = Observer::new(ObservabilityConfig {
        otlp_url: Some(url),
        otlp_headers: BTreeMap::from([
            ("authorization".into(), "Bearer abc".into()),
            ("x-tenant".into(), "team a".into()),
        ]),
        ..ObservabilityConfig::default()
    });
    record(&observer, "tia.export");
    drop(observer);
    let (headers, body) = worker.join().unwrap();
    assert_eq!(headers[0], "post /ingest/v1/traces http/1.1");
    assert!(headers.contains(&"content-type: application/json".into()));
    assert!(headers.contains(&"authorization: bearer abc".into()));
    assert!(headers.contains(&"x-tenant: team a".into()));
    assert_eq!(
        body["resourceSpans"][0]["scopeSpans"][0]["spans"][0]["name"],
        "tia.export"
    );

    let (url, worker) = fake_collector(503);
    let observer = Observer::new(ObservabilityConfig::default());
    record(&observer, "tia.down");
    assert!(!send_traces(
        &url,
        &BTreeMap::new(),
        &observer.spans().snapshot(),
        TIMEOUT
    ));
    assert_eq!(
        worker.join().unwrap().1["resourceSpans"][0]["scopeSpans"][0]["spans"][0]["name"],
        "tia.down"
    );
}

#[test]
fn live_devtools_serves_http_and_effect_websocket_payloads() {
    let observer = Observer::new(ObservabilityConfig::default());
    record(&observer, "tia.local");
    observer.record_run(RunOutcome::Success, Duration::from_millis(2), Some(128));
    let mut server = observer.start_devtools(0).unwrap();
    let url = server.websocket_url();
    assert_eq!(server.address().ip(), Ipv4Addr::LOCALHOST);
    assert_ne!(server.port(), 0);
    assert!(server_reachable(&url, TIMEOUT));
    assert!(probe_websocket(&url, TIMEOUT));
    let (mut ws, _) = client(url.as_str(), tcp(server.address())).unwrap();
    assert!(ws
        .read()
        .unwrap()
        .into_text()
        .unwrap()
        .contains("MetricsRequest"));
    let start = json!({"_tag":"Span","spanId":"parent","traceId":"t","name":"tia.remote","sampled":true,
        "attributes":[],"status":{"_tag":"Started","startTime":"100"},"parent":{"_tag":"None"}});
    let end = json!({"_tag":"Span","spanId":"child","traceId":"t","name":"tia.remote.child","sampled":true,
        "attributes":[["job","verify"]],"status":{"_tag":"Ended","startTime":"100","endTime":"12000100",
            "exit":{"_tag":"Failure","cause":[{"_tag":"Fail","error":{"name":"Error","message":"store locked\nframe"}}]}},
        "parent":{"_tag":"Some","value":{"_tag":"ExternalSpan","spanId":"parent","traceId":"t","sampled":true}}});
    let metrics = json!({"_tag":"MetricsSnapshot","metrics":[{"id":"remote_gauge","type":"Gauge",
        "description":null,"attributes":{"run":"verify"},"state":{"value":9}}]});
    let encoded = format!("{start}\n{end}\n{metrics}\n{{\"_tag\":\"Ping\"}}\n");
    let (first, rest) = encoded.split_at(20);
    ws.send(Message::text(first)).unwrap();
    ws.send(Message::binary(rest.as_bytes().to_vec())).unwrap();
    loop {
        let data = ws.read().unwrap().into_text().unwrap();
        if data.contains("Pong") {
            break;
        }
    }

    let (headers, body) = get(&server, "/spans");
    assert!(headers.starts_with("HTTP/1.1 200 OK"));
    assert!(headers.contains("Content-Type: application/json"));
    let body: Value = serde_json::from_str(&body).unwrap();
    assert_eq!(body["spans"][1]["parentSpanId"], "parent");
    assert_eq!(body["spans"][1]["attributes"]["job"], "verify");
    assert!(get(&server, "/metrics")
        .1
        .contains("tia_runs_total{outcome=\"success\"} 1"));
    assert!(get(&server, "/missing").0.contains("404 Not Found"));
    let summary: Value = serde_json::from_str(&get(&server, "/summary").1).unwrap();
    assert_eq!(summary["clients"], 1);
    assert_eq!(summary["open"], 1);
    assert_eq!(summary["failed"][0]["message"], "store locked");
    assert_eq!(summary["metrics"][0]["value"], "9");
    let mut stalled_http = tcp(server.address());
    stalled_http.write_all(b"GET /spans HTTP/1.1\r\n").unwrap();
    server.close();
    server.close();
    assert!(!server_reachable(&url, TIMEOUT));
    loop {
        if ws.read().unwrap().is_close() {
            break;
        }
    }
    assert_eq!(observer.spans().summary().clients, 0);
    assert_eq!(observer.spans().summary().open, 0);
}

#[test]
fn observer_pushes_spans_and_metrics_to_a_second_observers_server() {
    let receiver = Observer::new(ObservabilityConfig::default());
    let server = receiver.start_devtools(0).unwrap();
    let sender = Observer::new(ObservabilityConfig {
        devtools: Some(server.websocket_url()),
        ..ObservabilityConfig::default()
    });
    let span = sender.start_span("tia.run", None);
    sender
        .start_span("tia.commit", Some(span.context()))
        .finish(SpanStatus::Success);
    span.finish(SpanStatus::Success);
    sender.record_run(RunOutcome::Success, Duration::from_millis(2), Some(64));
    sender.flush();
    drop(sender);
    let spans = receiver.spans().snapshot();
    assert_eq!(spans.len(), 2);
    assert_eq!(
        spans[0].parent_span_id.as_ref(),
        Some(&spans[1].context.span_id)
    );
    let summary = receiver.spans().summary();
    assert_eq!(summary.clients, 0);
    assert_eq!(summary.connections, 1);
    assert!(summary
        .metrics
        .iter()
        .any(|metric| metric.name == "tia_runs_total" && metric.value == "1"));
    assert!(summary
        .metrics
        .iter()
        .any(|metric| metric.name == "tia_run_duration_ms"
            && metric.value == "n=1 mean=2.00 min=2 max=2"));
}

#[test]
fn devtools_reports_a_port_in_use_and_drop_closes_the_listener() {
    let server = DevtoolsServer::start(DevtoolsServerOptions::new(
        0,
        SpanBook::default(),
        MetricsRegistry::default(),
    ))
    .unwrap();
    let url = server.websocket_url();
    let error = DevtoolsServer::start(DevtoolsServerOptions::new(
        server.port(),
        SpanBook::default(),
        MetricsRegistry::default(),
    ))
    .err()
    .unwrap();
    assert!(matches!(error, TiaError::Io { .. }));
    assert!(error
        .to_string()
        .contains(&format!("cannot listen on 127.0.0.1:{}", server.port())));
    drop(server);
    assert!(!probe_websocket(&url, TIMEOUT));
}

#[test]
fn devtools_releases_many_disconnected_clients() {
    let observer = Observer::new(ObservabilityConfig::default());
    let server = observer.start_devtools(0).unwrap();
    let url = server.websocket_url();
    for _ in 0..48 {
        assert!(probe_websocket(&url, TIMEOUT));
    }
    let summary = observer.spans().summary();
    assert_eq!(summary.connections, 48);
    assert_eq!(summary.clients, 0);
    assert_eq!(summary.open, 0);
}

#[test]
fn reachability_uses_an_ephemeral_closed_port_and_distinguishes_tcp_from_websocket() {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let url = format!("ws://{}", listener.local_addr().unwrap());
    assert!(server_reachable(&url, TIMEOUT));
    assert!(!probe_websocket(&url, Duration::from_millis(50)));
    drop(listener);
    assert!(!server_reachable(&url, TIMEOUT));
    assert!(!server_reachable("this is not a URL", TIMEOUT));
}
