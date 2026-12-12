use tiacore_adapters::maestro::{self, Options};
use tiacore_wire::TiaError;

use crate::{dispatch::Invocation, runner, CliIo};

pub(crate) fn run(args: &Invocation, io: &mut CliIo<'_>) -> Result<i32, TiaError> {
    let common = runner::options(args, io, Some("test"))?;
    let max_concurrency = runner::max_concurrency(args)?;
    let roots = runner::roots(args, common, "flow-root", Options::default().flows)?;
    let options: Vec<_> = roots
        .into_iter()
        .map(|(flows, common)| Options {
            common,
            flows,
            include_tags: args.all("include-tag").to_vec(),
            exclude_tags: args.all("exclude-tag").to_vec(),
            max_concurrency,
        })
        .collect();
    runner::execute(
        args,
        io,
        "Maestro flows",
        &options,
        maestro::plan,
        |options| {
            let result = maestro::run(options)?;
            Ok((result.plan, result.status))
        },
    )
}
