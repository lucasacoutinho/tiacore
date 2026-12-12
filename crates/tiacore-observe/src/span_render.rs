use std::collections::HashMap;
use std::fmt::Write;

use crate::span_book::{FinishedSpan, MetricKind, SpanStatus, SpanSummary};

pub struct RenderOptions<'a> {
    pub title: &'a str,
    pub footer: Option<&'a str>,
    pub rows: usize,
}

impl<'a> RenderOptions<'a> {
    pub fn new(title: &'a str) -> Self {
        Self {
            title,
            footer: None,
            rows: 10,
        }
    }
}

pub fn format_duration(milliseconds: f64) -> String {
    if milliseconds >= 60_000.0 {
        format!("{} min", fixed(milliseconds / 60_000.0, 1))
    } else if milliseconds >= 1_000.0 {
        format!("{} s", fixed(milliseconds / 1_000.0, 2))
    } else if milliseconds >= 10.0 {
        format!("{:.0} ms", milliseconds.round())
    } else {
        format!("{} ms", fixed(milliseconds, 2))
    }
}

fn fixed(value: f64, digits: usize) -> String {
    // A binary-exact halfway value rounds up in JavaScript's toFixed.
    let binary_scale = (1 << digits) as f64;
    let value = if (value * binary_scale).fract() == 0.5 {
        let decimal_scale = 10_f64.powi(digits as i32);
        (value * decimal_scale).round() / decimal_scale
    } else {
        value
    };
    format!("{value:.digits$}")
}

fn pad(text: &str, width: usize) -> String {
    let spaces = width.saturating_sub(text.encode_utf16().count());
    format!("{text}{:spaces$}", "")
}

fn pad_start(text: &str, width: usize) -> String {
    let spaces = width.saturating_sub(text.encode_utf16().count());
    format!("{:spaces$}{text}", "")
}

fn status_suffix(status: SpanStatus) -> &'static str {
    match status {
        SpanStatus::Success => "",
        SpanStatus::Failure => "  failure",
        SpanStatus::Interrupted => "  interrupted",
    }
}

pub fn render_summary(summary: &SpanSummary, options: RenderOptions<'_>) -> String {
    let rows = options.rows;
    let mut out = format!(
        "{}   clients {}/{}   spans {} done, {} open   errors {}\n",
        options.title,
        summary.clients,
        summary.connections,
        summary.ended,
        summary.open,
        summary.errors,
    );
    if rows > 0 && !summary.slowest.is_empty() {
        out.push_str("\nSlowest spans\n");
        for span in summary.slowest.iter().take(rows) {
            let _ = writeln!(
                out,
                "  {}  {} #{}{}",
                pad_start(&format_duration(span.duration_ms), 10),
                pad(&span.name, 34),
                span.client,
                status_suffix(span.status)
            );
        }
    }
    if rows > 0 && !summary.names.is_empty() {
        let names = summary.names.iter().take(rows);
        let width = names
            .clone()
            .map(|s| s.name.encode_utf16().count())
            .max()
            .unwrap_or(4)
            .clamp(4, 40);
        out.push_str("\nTime by span name\n");
        let _ = writeln!(
            out,
            "  {}  {:>6}  {:>10}  {:>10}  {:>6}",
            pad("name", width),
            "count",
            "total",
            "max",
            "errors"
        );
        for stats in names {
            let _ = writeln!(
                out,
                "  {}  {:>6}  {:>10}  {:>10}  {:>6}",
                pad(&stats.name, width),
                stats.count,
                format_duration(stats.total_ms),
                format_duration(stats.max_ms),
                stats.errors
            );
        }
    }
    if rows > 0 && !summary.failed.is_empty() {
        out.push_str("\nFailed spans\n");
        for span in summary.failed.iter().take(rows) {
            let _ = writeln!(
                out,
                "  {} {}  #{}  {}",
                pad(&span.name, 34),
                pad_start(&format_duration(span.duration_ms), 10),
                span.client,
                span.message
            );
        }
    }
    if !summary.metrics.is_empty() {
        out.push_str("\nMetrics\n");
        for metric in summary.metrics.iter().take(rows) {
            let kind = match metric.kind {
                MetricKind::Counter => "counter",
                MetricKind::Frequency => "frequency",
                MetricKind::Gauge => "gauge",
                MetricKind::Histogram => "histogram",
                MetricKind::Summary => "summary",
            };
            let _ = write!(
                out,
                "  {} {kind:<10} {}  #{}",
                pad(&metric.name, 34),
                metric.value,
                metric.client
            );
            if !metric.attributes.is_empty() {
                let _ = write!(out, "  {{{}}}", metric.attributes);
            }
            out.push('\n');
        }
        let hidden = summary.metrics.len().saturating_sub(rows);
        if hidden > 0 {
            let _ = writeln!(out, "  ... and {hidden} more");
        }
    }
    if summary.ended == 0 && summary.metrics.is_empty() {
        out.push_str("\nWaiting for spans.\n");
    }
    if let Some(footer) = options.footer {
        let _ = writeln!(out, "\n{footer}");
    }
    out
}

/// Shows each retained span's offset from the first start time and its parent
/// when both spans are present. Evicted parents leave their children at the root.
pub fn render_timeline(spans: &[FinishedSpan]) -> String {
    let mut order: Vec<_> = (0..spans.len()).collect();
    order.sort_by_key(|&index| spans[index].start_unix_nanos);
    let Some(&first) = order.first() else {
        return "Waiting for spans.\n".into();
    };
    let origin = spans[first].start_unix_nanos;
    let mut by_id = HashMap::new();
    for &index in &order {
        let context = &spans[index].context;
        by_id
            .entry((context.trace_id.as_str(), context.span_id.as_str()))
            .or_insert(index);
    }

    let mut children = vec![Vec::new(); spans.len()];
    let mut roots = Vec::new();
    for &index in &order {
        let span = &spans[index];
        let parent = span
            .parent_span_id
            .as_deref()
            .and_then(|id| by_id.get(&(span.context.trace_id.as_str(), id)))
            .filter(|&&parent| parent != index);
        if let Some(&parent) = parent {
            children[parent].push(index);
        } else {
            roots.push(index);
        }
    }

    let mut output = String::new();
    let mut visited = vec![false; spans.len()];
    let mut stack = Vec::new();
    for root in roots.into_iter().chain(order) {
        stack.push((root, 0_usize));
        while let Some((index, depth)) = stack.pop() {
            if std::mem::replace(&mut visited[index], true) {
                continue;
            }
            let span = &spans[index];
            let offset = (span.start_unix_nanos - origin) as f64 / 1_000_000.0;
            let indent = depth.min(32) * 2;
            let _ = writeln!(
                output,
                "+{:>10}  {:indent$}{}  {}{}",
                format_duration(offset),
                "",
                span.name,
                format_duration(span.duration_ms()),
                status_suffix(span.status)
            );
            stack.extend(
                children[index]
                    .iter()
                    .rev()
                    .map(|&child| (child, depth + 1)),
            );
        }
    }
    output
}
