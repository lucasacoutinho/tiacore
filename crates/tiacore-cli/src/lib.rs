//! The tiacore command line, with caller-provided streams and runtime context.

#![forbid(unsafe_code)]

mod artifacts;
mod cargo;
mod certify;
mod devtools;
mod dispatch;
mod doctor;
mod doctor_checks;
mod doctor_perf;
mod go;
mod gradle;
mod io;
mod k6;
mod maestro;
mod observe;
mod process;
mod protocol;
mod run;
mod runner;
mod semver_range;
mod verify;
mod workspace_config;

pub use io::CliIo;
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

use std::{
    panic::{catch_unwind, AssertUnwindSafe},
    sync::Arc,
    time::{Instant, SystemTime},
};

use tiacore_observe::{metrics::RunOutcome, span_book::SpanStatus, Observer};
use tiacore_wire::TiaError;

use dispatch::{Action, Invocation, Parsed};

/// Run the CLI and return its exit code. The same code is stored in `io.exit_code`.
/// Expected failures are reported through the provided streams.
pub fn run_cli(argv: impl IntoIterator<Item = impl AsRef<str>>, io: &mut CliIo<'_>) -> i32 {
    io.silent_failure = false;
    let argv: Vec<_> = argv
        .into_iter()
        .map(|arg| arg.as_ref().to_owned())
        .collect();
    let args: Vec<_> = argv.iter().map(String::as_str).collect();
    let result = match dispatch::parse(&args) {
        Parsed::Run(args) => execute(&argv, &args, io),
        Parsed::Print(text) => io.stdout.write_all(text.as_bytes()).map(|()| 0),
        Parsed::Usage(text) => io.stderr.write_all(text.as_bytes()).map(|()| 1),
        Parsed::Error(message) => writeln!(io.stderr, "{message}").map(|()| 1),
        Parsed::Wizard(invocation) => match dispatch::wizard(invocation, io) {
            Ok(command) => return run_cli(command, io),
            Err(error) => report(io, error),
        },
    };
    io.exit_code = result.unwrap_or_else(|error| {
        let _ = writeln!(io.stderr, "{error}");
        1
    });
    io.exit_code
}

fn execute(argv: &[String], args: &Invocation, io: &mut CliIo<'_>) -> std::io::Result<i32> {
    let config = observe::exporter_config(io);
    let otlp = config
        .otlp_url
        .clone()
        .map(|url| (url, config.otlp_headers.clone()));
    let observer = Arc::new(Observer::new(config));
    let span = observer.start_span(args.span_name(), None);
    let started = SystemTime::now();
    let clock = Instant::now();
    let result = catch_unwind(AssertUnwindSafe(|| {
        match args.action() {
            Action::Plan
            | Action::Merge
            | Action::Inspect
            | Action::Validate
            | Action::Canonicalize => protocol::run(args, io),
            Action::Publish | Action::Promote => artifacts::run(args, io),
            Action::Adapter | Action::Execute => certify::run(args, io),
            Action::Devtools => devtools::run(args, io),
            Action::Doctor => doctor::run(args, io, observe::config(io), &observer, span.context()),
            Action::Run => run::run(args, io),
            Action::Verify => verify::run(args, io),
            Action::Cargo => return cargo::run(args, io),
            Action::Go => return go::run(args, io),
            Action::Gradle => return gradle::run(args, io),
            Action::K6 => return k6::run(args, io),
            Action::Maestro => return maestro::run(args, io),
            Action::Group => unreachable!("parser handles command groups"),
        }
        .map(|()| 0)
    }));
    let (outcome, result) = match result {
        Ok(Ok(0)) => {
            span.finish(SpanStatus::Success);
            (RunOutcome::Success, Ok(0))
        }
        Ok(Ok(status)) => {
            span.finish(SpanStatus::Failure);
            (RunOutcome::Failure, Ok(status))
        }
        Ok(Err(error)) => {
            span.finish(SpanStatus::Failure);
            (RunOutcome::Failure, report(io, error))
        }
        Err(payload) => {
            let cause = payload
                .downcast_ref::<String>()
                .map(String::as_str)
                .or_else(|| payload.downcast_ref::<&str>().copied())
                .unwrap_or("tiacore panicked");
            span.finish(SpanStatus::Failure);
            let path = observer.report_defect(cause, argv);
            let result = (|| {
                writeln!(io.stderr, "{cause}")?;
                if let Some(path) = path {
                    writeln!(io.stderr, "TIA crash report written to {}", path.display())?;
                }
                Ok(1)
            })();
            (RunOutcome::Defect, result)
        }
    };
    let duration = clock.elapsed();
    observer.record_run(outcome, duration, None);
    drop(observer);
    if let Some((url, headers)) = otlp {
        observe::export_run_metrics(&url, &headers, started, outcome, duration);
    }
    result
}

fn report(io: &mut CliIo<'_>, error: TiaError) -> std::io::Result<i32> {
    io.silent_failure = matches!(error, TiaError::Failed { silent: true, .. });
    if !io.silent_failure {
        writeln!(io.stderr, "{error}")?;
    }
    Ok(1)
}
