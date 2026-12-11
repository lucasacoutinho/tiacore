#![forbid(unsafe_code)]

use std::{
    io::{self, IsTerminal},
    process::ExitCode,
};

use tiacore_cli::{run_cli, CliIo};

fn main() -> ExitCode {
    let cwd = match std::env::current_dir() {
        Ok(cwd) => cwd,
        Err(error) => {
            eprintln!("tiacore: cannot resolve the current directory: {error}");
            return ExitCode::FAILURE;
        }
    };
    let argv: Vec<_> = std::env::args_os()
        .skip(1)
        .map(|argument| argument.to_string_lossy().into_owned())
        .collect();
    let mut stdin = io::stdin();
    let mut stdout = io::stdout();
    let mut stderr = io::stderr();
    let terminal = stdout.is_terminal();
    let mut io = CliIo::new(&mut stdin, &mut stdout, &mut stderr, cwd);
    io.env = std::env::vars_os().collect();
    io.stdout_is_terminal = terminal;
    io.standalone = true;
    ExitCode::from(run_cli(argv, &mut io) as u8)
}
