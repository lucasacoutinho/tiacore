use tiacore_adapters::cargo::{self, CargoOptions};
use tiacore_wire::TiaError;

use crate::{dispatch::Invocation, io::io_error, runner, CliIo};

pub(crate) fn run(args: &Invocation, io: &mut CliIo<'_>) -> Result<i32, TiaError> {
    let mut options = CargoOptions {
        root: io.cwd.join(args.get("root").unwrap_or(".")),
        project: args.get("project").map(str::to_owned),
        packages: args.all("packages").to_vec(),
        test_arguments: args.arguments.clone(),
        environment_allowlist: args.all("env-allow").to_vec(),
        environment_fingerprint_suffix: args
            .get("env-fingerprint-suffix")
            .unwrap_or_default()
            .into(),
        force_full: args.enabled("force", false),
        ignore_changes: args.all("ignore-change").to_vec(),
        on_unknown_change: runner::on_unknown_change(args)?,
        json_plan: args.enabled("json", false),
        ..CargoOptions::default()
    };
    if let Some(path) = args.get("cache-dir").filter(|path| !path.is_empty()) {
        options.cache_directory = path.into();
    }
    if let Some(binary) = args.get("cargo").filter(|binary| !binary.is_empty()) {
        options.cargo_binary = binary.into();
    }
    cargo::run(&options, &io.env, io.stdout, io.stderr)
        .map_err(|error| io_error(format!("tiacore-cargo: {error}")))
}
