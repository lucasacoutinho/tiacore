use tiacore_adapters::gradle::{self, Options};
use tiacore_wire::TiaError;

use crate::{dispatch::Invocation, runner, CliIo};

pub(crate) fn run(args: &Invocation, io: &mut CliIo<'_>) -> Result<i32, TiaError> {
    let mut options = Options {
        common: runner::options(args, io, None)?,
        ..Options::default()
    };
    if let Some(task) = args.get("task") {
        options.task = task.into();
    }
    if args.get("test-root").is_some() {
        options.tests = args.all("test-root").to_vec();
    }
    if args.get("source-root").is_some() {
        options.sources = args.all("source-root").to_vec();
    }
    if args.get("reports-dir").is_some() {
        options.reports = args
            .all("reports-dir")
            .iter()
            .map(|path| match path.trim_end_matches('/') {
                "." => "**/*.xml".into(),
                dir => format!("{dir}/**/*.xml"),
            })
            .collect();
    }
    options.require_reports = args.enabled("require-reports", options.require_reports);
    runner::execute(
        args,
        io,
        "Gradle tests",
        &[options],
        gradle::plan,
        |options| {
            let result = gradle::run(options)?;
            Ok((result.plan, result.status))
        },
    )
}
