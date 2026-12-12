use std::{collections::HashSet, sync::Mutex};

use serde_json::json;
use tiacore_assurance::workspace::{load_workspace, TiaWorkspaceOptions, TiaWorkspaceRunner};
use tiacore_wire::TiaError;

use crate::{
    dispatch::Invocation,
    io::{command, invalid, io_error, path_text},
    process::{status_code, Terminal},
    workspace_config::WorkspaceConfig,
    CliIo,
};

const JS_CONFIG: &str = "tiacore.config.mjs";

pub(crate) fn run(args: &Invocation, io: &mut CliIo<'_>) -> Result<(), TiaError> {
    use tiacore_assurance::workspace::config::DEFAULT_WORKSPACE_CONFIG;
    let config = args.get("config").unwrap_or_else(|| {
        if !io.path(JS_CONFIG).exists() && io.path(DEFAULT_WORKSPACE_CONFIG).is_file() {
            DEFAULT_WORKSPACE_CONFIG
        } else {
            JS_CONFIG
        }
    });
    let file = io.path(config);
    let output = args.get("output");
    let (receipt, success) = if file.extension().is_some_and(|ext| ext == "json") {
        let runner = load_workspace(file)?;
        let receipt = run_lanes(&runner, None, &HashSet::new(), io)?;
        (json!(receipt), receipt.success)
    } else {
        let (loader, configured) = WorkspaceConfig::start(&file, config, io)?;
        if let Some(value) = configured.get("options") {
            let mut options: TiaWorkspaceOptions = serde_path_to_error::deserialize(value)
                .map_err(|error| {
                    invalid(format!(
                        "TIA workspace options {} {}",
                        error.path(),
                        error.inner()
                    ))
                })?;
            options.root =
                Some(path_text(&io.path(options.root.as_deref().unwrap_or(".")))?.into());
            let runners: HashSet<String> =
                serde_json::from_value(configured["runners"].clone()).map_err(io_error)?;
            let runner = TiaWorkspaceRunner::new(options)?;
            let result = run_lanes(&runner, Some(&loader), &runners, io);
            loader.finish(io)?;
            let receipt = result?;
            (json!(receipt), receipt.success)
        } else {
            loader.finish(io)?;
            (configured["receipt"].clone(), configured["success"] == true)
        }
    };
    io.emit_json(&receipt, output)?;
    if success {
        Ok(())
    } else {
        io.failed_receipt("TIA workspace run did not succeed", output)
    }
}

fn run_lanes(
    runner: &TiaWorkspaceRunner,
    config: Option<&WorkspaceConfig>,
    runners: &HashSet<String>,
    io: &mut CliIo<'_>,
) -> Result<tiacore_assurance::workspace::TiaWorkspaceResult, TiaError> {
    let terminal = Terminal::new(io)?;
    let env = &io.env;
    let outputs = Mutex::new(Vec::new());
    let result = runner.run_with(|lane, cwd| {
        if runners.contains(&lane.id) {
            return config
                .expect("JavaScript runner comes from config")
                .run_lane(&lane.id);
        }
        let mut process = command(&lane.command, cwd, env);
        process.args(&lane.arguments);
        for (name, value) in &lane.environment {
            match value {
                Some(value) => {
                    process.env(name, value);
                }
                None => {
                    process.env_remove(name);
                }
            }
        }
        let result = terminal.execute(process)?;
        let status = status_code(result.status);
        if !result.stdout.is_empty() || !result.stderr.is_empty() {
            outputs.lock().unwrap().push(result);
        }
        Ok(json!({ "status": status }))
    });
    for output in outputs.into_inner().unwrap() {
        io.stdout.write_all(&output.stdout).map_err(io_error)?;
        io.stderr.write_all(&output.stderr).map_err(io_error)?;
    }
    result
}
