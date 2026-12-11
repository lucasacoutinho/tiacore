use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    io::{self, IsTerminal, Read, Write},
    path::PathBuf,
};

use napi::Result;
use napi_derive::napi;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use tiacore_cli::CliIo;

use crate::{blocking, decode, encode, io_error};

#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct CliOptions {
    capture: bool,
    inherit_stdio: Option<bool>,
    stdin: Option<String>,
    cwd: Option<PathBuf>,
    env: Option<BTreeMap<String, Option<String>>>,
}

impl CliOptions {
    fn capture_output(&self) -> bool {
        self.capture
            || self.inherit_stdio.map_or_else(
                || self.stdin.is_some() || self.cwd.is_some() || self.env.is_some(),
                |inherit| !inherit,
            )
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct CliResult {
    exit_code: i32,
    #[serde(skip_serializing_if = "Option::is_none")]
    silent_failure: Option<bool>,
    stdout: String,
    stderr: String,
}

/// Runs CLI arguments without the executable name. Explicit capture takes
/// precedence over inheritance. Environment overrides are local to this call.
#[napi]
pub fn run_cli(argv: Vec<String>, options: Option<Value>) -> Result<Value> {
    let options: CliOptions = options
        .map(|value| decode(value, "CLI options"))
        .transpose()?
        .unwrap_or_default();
    let capture = options.capture_output();
    let cwd =
        std::path::absolute(options.cwd.unwrap_or_else(|| PathBuf::from("."))).map_err(io_error)?;
    let mut env: BTreeMap<OsString, OsString> = std::env::vars_os().collect();
    for (key, value) in options.env.into_iter().flatten() {
        match value {
            Some(value) => env.insert(key.into(), value.into()),
            None => env.remove(OsStr::new(&key)),
        };
    }

    let mut input = options.stdin.as_deref().unwrap_or_default().as_bytes();
    let inherit_input = !capture && options.stdin.is_none();
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut process_stdin = io::stdin();
    let mut process_stdout = io::stdout();
    let mut process_stderr = io::stderr();
    let terminal = !capture && process_stdout.is_terminal();
    let stdin: &mut dyn Read = if inherit_input {
        &mut process_stdin
    } else {
        &mut input
    };
    let (out, err): (&mut dyn Write, &mut dyn Write) = if capture {
        (&mut stdout, &mut stderr)
    } else {
        (&mut process_stdout, &mut process_stderr)
    };
    let mut io = CliIo::new(stdin, out, err, cwd);
    io.env = env;
    io.stdout_is_terminal = terminal;
    io.standalone = inherit_input;
    let exit_code = tiacore_cli::run_cli(argv, &mut io);
    let silent_failure = io.silent_failure.then_some(true);
    io.stdout.flush().map_err(io_error)?;
    io.stderr.flush().map_err(io_error)?;
    encode(CliResult {
        exit_code,
        silent_failure,
        stdout: String::from_utf8_lossy(&stdout).into_owned(),
        stderr: String::from_utf8_lossy(&stderr).into_owned(),
    })
}

#[napi]
pub async fn run_cli_async(argv: Vec<String>, options: Option<Value>) -> Result<Value> {
    blocking(move || run_cli(argv, options)).await
}
