#![allow(dead_code)]

use std::{
    fs,
    io::Cursor,
    path::Path,
    process::{Command, Output},
};

use serde_json::Value;
use tempfile::TempDir;
use tiacore_cli::{run_cli, CliIo};

pub struct Captured {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl Captured {
    pub fn json(&self) -> Value {
        serde_json::from_str(&self.stdout).unwrap_or_else(|error| {
            panic!(
                "{error}, stdout: {:?}, stderr: {:?}",
                self.stdout, self.stderr
            )
        })
    }

    pub fn ok(&self) {
        assert_eq!(self.code, 0, "{}", self.stderr);
        assert!(self.stderr.is_empty(), "{}", self.stderr);
    }
}

pub fn invoke(root: &Path, args: &[&str]) -> Captured {
    invoke_with(root, args, |io| io.env = std::env::vars_os().collect())
}

pub fn invoke_with(root: &Path, args: &[&str], configure: impl FnOnce(&mut CliIo<'_>)) -> Captured {
    let (mut stdout, mut stderr) = (Vec::new(), Vec::new());
    let mut input = Cursor::new(Vec::new());
    let code = {
        let mut io = CliIo::new(&mut input, &mut stdout, &mut stderr, root);
        configure(&mut io);
        let code = run_cli(args, &mut io);
        assert_eq!(io.exit_code, code);
        code
    };
    Captured {
        code,
        stdout: String::from_utf8(stdout).unwrap(),
        stderr: String::from_utf8(stderr).unwrap(),
    }
}

pub fn path() -> &'static str {
    env!("CARGO_BIN_EXE_tiacore")
}

pub fn command(root: &Path) -> Command {
    let mut cmd = Command::new(path());
    cmd.current_dir(root);
    for (key, _) in
        std::env::vars_os().filter(|(key, _)| key.to_string_lossy().starts_with("TIACORE_"))
    {
        cmd.env_remove(key);
    }
    cmd
}

pub fn binary(root: &Path, args: &[&str]) -> Captured {
    let Output {
        status,
        stdout,
        stderr,
    } = command(root).args(args).output().unwrap();
    Captured {
        code: status.code().unwrap(),
        stdout: String::from_utf8(stdout).unwrap(),
        stderr: String::from_utf8(stderr).unwrap(),
    }
}

pub fn root() -> TempDir {
    tempfile::tempdir().unwrap()
}

pub fn write(root: &Path, path: &str, value: &Value) {
    fs::write(root.join(path), value.to_string()).unwrap();
}

pub fn read(root: &Path, path: &str) -> Value {
    serde_json::from_slice(&fs::read(root.join(path)).unwrap()).unwrap()
}
