use tiacore_assurance::verify::{verify_with, TiaVerificationOptions};
use tiacore_wire::TiaError;

use crate::{
    dispatch::Invocation,
    io::{io_error, path_text},
    process::{status_code, Terminal},
    CliIo,
};

pub(crate) fn run(args: &Invocation, io: &mut CliIo<'_>) -> Result<(), TiaError> {
    let (executable, arguments) = args.arguments.split_first().unwrap();
    let cwd = io.path(args.get("cwd").unwrap_or("."));
    let output = args
        .get("output")
        .map(|path| crate::io::resolve(&cwd, path));
    let artifacts_directory = args.get("artifacts").map(str::to_owned);
    let terminal = Terminal::new(io)?;
    let receipt = verify_with(
        &TiaVerificationOptions {
            arguments: Some(arguments.to_vec()),
            keep_artifacts: Some(artifacts_directory.is_some()),
            artifacts_directory,
            command: executable.clone(),
            cwd: Some(path_text(&cwd)?.into()),
            environment: None,
            output: output
                .as_deref()
                .map(path_text)
                .transpose()?
                .map(str::to_owned),
        },
        |request| {
            let mut command = io.command(request.command, request.cwd);
            command.args(request.arguments);
            for (key, value) in &request.environment {
                match value {
                    Some(value) => {
                        command.env(key, value);
                    }
                    None => {
                        command.env_remove(key);
                    }
                }
            }
            let result = terminal.execute(command)?;
            io.stdout.write_all(&result.stdout).map_err(io_error)?;
            io.stderr.write_all(&result.stderr).map_err(io_error)?;
            Ok(status_code(result.status))
        },
    )?;
    if output.is_none() {
        io.emit_json(&receipt, None)?;
    }
    if receipt.success {
        Ok(())
    } else {
        io.failed_receipt(
            "TIA verification did not succeed",
            output.as_deref().map(path_text).transpose()?,
        )
    }
}
