use std::{fmt::Write as _, sync::Arc};

use serde::Serialize;
use tiacore_observe::{
    span_book::SpanContext, span_render::format_duration, ObservabilityConfig, Observer,
};
use tiacore_wire::TiaError;

use crate::{
    dispatch::Invocation,
    doctor_checks::{self, Check, Status},
    doctor_perf::{self, PerfReport},
    io::{io_error, resolve},
    protocol, CliIo, VERSION,
};

#[derive(Serialize)]
struct DoctorReport {
    checks: Vec<Check>,
    ok: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    perf: Option<PerfReport>,
    tiacore: &'static str,
}

pub(crate) fn run(
    args: &Invocation,
    io: &mut CliIo<'_>,
    mut config: ObservabilityConfig,
    observer: &Arc<Observer>,
    span: &SpanContext,
) -> Result<(), TiaError> {
    if args.get("graph").is_some() {
        return protocol::run(args, io);
    }
    let output = args.get("output");
    config.crash_directory = resolve(&io.cwd, &config.crash_directory);
    let mut checks = doctor_checks::self_check(
        io,
        &io.path(args.get("cache-dir").unwrap_or(".tia")),
        &config,
    );
    let perf = if args.enabled("perf", false) {
        match doctor_perf::measure(io, observer, span) {
            Ok(report) => Some(report),
            Err(error) => {
                checks.push(Check::new(
                    "perf",
                    "Performance",
                    Status::Warn,
                    format!("skipped: {error}"),
                ));
                None
            }
        }
    } else {
        None
    };
    let ok = checks.iter().all(|check| check.status != Status::Fail);
    let report = DoctorReport {
        checks,
        ok,
        perf,
        tiacore: VERSION,
    };
    if args.enabled("json", false) || output.is_some() {
        io.emit_json(&report, output)?;
    } else {
        io.stdout
            .write_all(render(&report).as_bytes())
            .map_err(io_error)?;
    }
    if ok {
        Ok(())
    } else {
        io.failed_receipt("tiacore doctor found problems", output)
    }
}

fn render(report: &DoctorReport) -> String {
    let mut text = format!("tiacore doctor {}\n\n", report.tiacore);
    let width = report
        .checks
        .iter()
        .map(|check| check.title.len())
        .max()
        .unwrap_or(0);
    for check in &report.checks {
        let mark = match check.status {
            Status::Fail => "FAIL",
            Status::Info => "info",
            Status::Ok => "ok",
            Status::Warn => "warn",
        };
        let _ = writeln!(text, "{mark:5} {:width$}  {}", check.title, check.detail);
    }
    if let Some(perf) = &report.perf {
        let _ = write!(
            text,
            "\nPerformance on a throwaway project ({} test files)\n\n  Slowest phases\n",
            perf.project.test_files
        );
        for phase in &perf.phases {
            let _ = writeln!(
                text,
                "  {:>10}  {}",
                format_duration(phase.milliseconds),
                phase.name
            );
        }
        if !perf.spans.is_empty() {
            let _ = write!(
                text,
                "\n  Time inside the engine, by span\n  {:28} {:>5} {:>10} {:>10}\n",
                "span", "count", "total", "max"
            );
            for span in &perf.spans {
                let _ = writeln!(
                    text,
                    "  {:28} {:>5} {:>10} {:>10}",
                    span.name,
                    span.count,
                    format_duration(span.total_milliseconds),
                    format_duration(span.max_milliseconds)
                );
            }
        }
    }
    let end = if report.ok {
        "No problems found."
    } else {
        "Problems found. Fix the lines marked FAIL."
    };
    let _ = writeln!(text, "\n{end}");
    text
}

#[cfg(test)]
mod tests {
    use super::{render, Check, DoctorReport, Status};

    #[test]
    fn renders_failed_checks_visibly() {
        let report = DoctorReport {
            checks: vec![
                Check::new("node", "Node.js", Status::Fail, "unsupported"),
                Check::new("git", "git", Status::Ok, "git version 2"),
            ],
            ok: false,
            perf: None,
            tiacore: "test",
        };
        let text = render(&report);
        assert!(text.contains("FAIL  Node.js"));
        assert!(text.contains("ok    git"));
        assert!(text.contains("Problems found."));
    }
}
