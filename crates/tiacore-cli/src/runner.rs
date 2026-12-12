use std::{ffi::OsString, path::PathBuf};

use serde::Serialize;
use tiacore_adapters::RunOptions;
use tiacore_engine::{baseline::fingerprint::hash_bytes, plan::protocol::UnknownChange};
use tiacore_wire::{
    protocol::{TiaImpactPlan, TiaImpactPlanMode},
    TiaError,
};

use crate::{
    dispatch::Invocation,
    io::{invalid, io_error},
    CliIo,
};

pub(crate) fn on_unknown_change(args: &Invocation) -> Result<UnknownChange, TiaError> {
    match args.get("on-unknown-change").unwrap_or("full") {
        "full" => Ok(UnknownChange::Full),
        "ignore" => Ok(UnknownChange::Ignore),
        other => Err(invalid(format!(
            "--on-unknown-change must be full or ignore, got {other:?}"
        ))),
    }
}

fn cache_file(args: &Invocation) -> &'static str {
    if args.get("change").is_some() {
        "graph.json"
    } else {
        "state.json"
    }
}

pub(crate) fn options(
    args: &Invocation,
    io: &CliIo<'_>,
    subcommand: Option<&str>,
) -> Result<RunOptions, TiaError> {
    let graph_path = match (args.get("graph"), args.get("cache-dir")) {
        (Some(_), Some(_)) => return Err(invalid("use either --graph or --cache-dir")),
        (Some(path), None) => Some(path.into()),
        (None, Some(dir)) => Some(PathBuf::from(dir).join(cache_file(args))),
        (None, None) => None,
    };
    // An explicit command prefix replaces the adapter default. Passthrough
    // flags alone must preserve Maestro's `test` and k6's `run`.
    let mut command_arguments: Vec<OsString> =
        args.all("command-arg").iter().map(Into::into).collect();
    if command_arguments.is_empty() && !args.arguments.is_empty() {
        command_arguments.extend(subcommand.map(OsString::from));
    }
    command_arguments.extend(args.arguments.iter().map(OsString::from));
    let mut options = RunOptions {
        root: io.cwd.join(args.get("root").unwrap_or(".")),
        command: args.get("command").map(Into::into),
        command_arguments: (!command_arguments.is_empty()).then_some(command_arguments),
        environment: io.env.clone(),
        environment_fingerprint: args
            .get("environment-fingerprint")
            .unwrap_or_default()
            .into(),
        fingerprint: args.get("fingerprint").map(str::to_owned),
        changes: args.get("change").map(|_| args.all("change").to_vec()),
        graph_path,
        force_full: args.enabled("force", false),
        ignore_changes: args.all("ignore-change").to_vec(),
        on_unknown_change: on_unknown_change(args)?,
        ..RunOptions::default()
    };
    if let Some(project) = args.get("project") {
        options.project = project.into();
    }
    Ok(options)
}

pub(crate) fn max_concurrency(args: &Invocation) -> Result<usize, TiaError> {
    args.get("max-concurrency")
        .unwrap_or("1")
        .parse::<usize>()
        .ok()
        .filter(|value| *value > 0)
        .ok_or_else(|| invalid("--max-concurrency must be a positive integer"))
}

// Maestro and k6 each discover a single directory per run. Keep independent
// state for repeated roots, even if the caller later reorders them.
pub(crate) fn roots(
    args: &Invocation,
    mut common: RunOptions,
    flag: &str,
    default: PathBuf,
) -> Result<Vec<(PathBuf, RunOptions)>, TiaError> {
    let mut roots = Vec::new();
    for value in args.all(flag) {
        let path = PathBuf::from(value);
        if !roots.contains(&path) {
            roots.push(path);
        }
    }
    if roots.len() <= 1 {
        return Ok(vec![(roots.pop().unwrap_or(default), common)]);
    }
    if args.get("graph").is_some() {
        return Err(invalid(format!(
            "use --cache-dir instead of --graph for multiple --{flag} values"
        )));
    }
    let cache = args
        .get("cache-dir")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from(".tia").join(args.name()));
    let mut paths = Vec::new();
    for root in roots {
        let digest = hash_bytes(root.as_os_str().as_encoded_bytes());
        let key = format!("{}-{digest}", args.name());
        // Outside .tia, each session also sees its siblings' state updates.
        if common.changes.is_none() && args.get("cache-dir").is_some() {
            common.ignore_changes.push(format!("**/{key}/state.json"));
        }
        paths.push((root, cache.join(key).join(cache_file(args))));
    }
    Ok(paths
        .into_iter()
        .map(|(root, path)| {
            let mut options = common.clone();
            options.graph_path = Some(path);
            (root, options)
        })
        .collect())
}

fn write_plan(
    args: &Invocation,
    io: &mut CliIo<'_>,
    suites: &str,
    plan: &TiaImpactPlan,
) -> Result<(), TiaError> {
    #[derive(Serialize)]
    struct PlanLine<'a> {
        plan: &'a TiaImpactPlan,
    }
    if args.enabled("json", false) {
        serde_json::to_writer(&mut *io.stdout, &PlanLine { plan }).map_err(io_error)?;
    } else {
        let mode = match plan.mode {
            TiaImpactPlanMode::Full => "full",
            TiaImpactPlanMode::Selective => "selective",
            TiaImpactPlanMode::Skip => "skip",
        };
        write!(
            io.stdout,
            "tiacore-{}: {mode}: {}",
            args.name(),
            plan.reason
        )
        .map_err(io_error)?;
        if !plan.selected.is_empty() {
            write!(io.stdout, " ({} {suites})", plan.selected.len()).map_err(io_error)?;
        }
    }
    writeln!(io.stdout).map_err(io_error)?;
    io.stdout.flush().map_err(io_error)
}

pub(crate) fn execute<T>(
    args: &Invocation,
    io: &mut CliIo<'_>,
    suites: &str,
    options: &[T],
    plan: fn(&T) -> Result<TiaImpactPlan, TiaError>,
    run: fn(&T) -> Result<(TiaImpactPlan, i32), TiaError>,
) -> Result<i32, TiaError> {
    let adapter_error = |error| io_error(format!("tiacore-{}: {error}", args.name()));
    let mut status = 0;
    for options in options {
        // These adapters inherit the terminal and plan internally during run.
        let preview = plan(options).map_err(adapter_error)?;
        write_plan(args, io, suites, &preview)?;
        let (executed, code) = run(options).map_err(adapter_error)?;
        if executed != preview {
            writeln!(
                io.stderr,
                "tiacore-{}: plan changed before execution, actual plan follows",
                args.name()
            )
            .map_err(io_error)?;
            write_plan(args, io, suites, &executed)?;
        }
        if status == 0 {
            status = code;
        }
    }
    Ok(status)
}
