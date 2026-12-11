use std::{
    collections::BTreeMap,
    ffi::{OsStr, OsString},
    fmt::Display,
    fs,
    io::{self, Read, Write},
    path::{Component, Path, PathBuf},
    process::Command,
    sync::{atomic::AtomicBool, Arc},
};

use serde::Serialize;
use serde_json::Value;
use tiacore_wire::TiaError;

/// The host's streams and environment for a single CLI invocation.
/// Arguments to [`crate::run_cli`] omit the executable name.
pub struct CliIo<'a> {
    pub stdin: &'a mut dyn Read,
    pub stdout: &'a mut dyn Write,
    pub stderr: &'a mut dyn Write,
    pub cwd: PathBuf,
    pub env: BTreeMap<OsString, OsString>,
    pub exit_code: i32,
    pub silent_failure: bool,
    /// Runtime versions supplied by an embedding JavaScript host, when available.
    pub node_version: Option<String>,
    pub bun_version: Option<String>,
    pub stdout_is_terminal: bool,
    /// Inherit the terminal for runner subprocesses and handle devtools shutdown signals.
    /// The standalone binary enables this. Embedded hosts can drive shutdown through `stop`.
    pub standalone: bool,
    /// Set this flag to request shutdown of a running devtools server.
    pub stop: Arc<AtomicBool>,
}

impl<'a> CliIo<'a> {
    pub fn new(
        stdin: &'a mut dyn Read,
        stdout: &'a mut dyn Write,
        stderr: &'a mut dyn Write,
        cwd: impl Into<PathBuf>,
    ) -> Self {
        Self {
            stdin,
            stdout,
            stderr,
            cwd: cwd.into(),
            env: BTreeMap::new(),
            exit_code: 0,
            silent_failure: false,
            node_version: None,
            bun_version: None,
            stdout_is_terminal: false,
            standalone: false,
            stop: Arc::default(),
        }
    }

    pub(crate) fn env(&self, key: &str) -> Option<&str> {
        self.env.get(OsStr::new(key))?.to_str()
    }

    pub(crate) fn path(&self, path: impl AsRef<Path>) -> PathBuf {
        resolve(&self.cwd, path)
    }

    pub(crate) fn command(&self, executable: &str, cwd: &Path) -> Command {
        command(executable, cwd, &self.env)
    }

    pub(crate) fn read_json(&self, path: &str) -> Result<Value, TiaError> {
        if path.is_empty() {
            return Err(file_error(
                "open",
                Path::new(path),
                io::ErrorKind::NotFound.into(),
            ));
        }
        let text = fs::read(self.path(path))
            .map_err(|error| file_error("open", Path::new(path), error))?;
        serde_json::from_slice(&text).map_err(|error| {
            if error.is_eof() {
                invalid("Unexpected end of JSON input")
            } else {
                invalid(error.to_string())
            }
        })
    }

    pub(crate) fn emit_json(
        &mut self,
        value: &impl Serialize,
        output: Option<&str>,
    ) -> Result<(), TiaError> {
        let mut text = serde_json::to_vec_pretty(value).map_err(io_error)?;
        text.push(b'\n');
        if let Some(path) = output.filter(|path| *path != "-") {
            let path = self.path(path);
            if let Some(parent) = path.parent() {
                fs::create_dir_all(parent).map_err(|error| file_error("mkdir", parent, error))?;
            }
            fs::write(&path, text).map_err(|error| file_error("write", &path, error))
        } else {
            self.stdout.write_all(&text).map_err(io_error)
        }
    }

    pub(crate) fn failed_receipt(
        &mut self,
        message: &str,
        output: Option<&str>,
    ) -> Result<(), TiaError> {
        if let Some(path) = output.filter(|path| *path != "-") {
            writeln!(self.stderr, "{message}; see {path}").map_err(io_error)?;
        }
        Err(TiaError::Failed {
            message: message.into(),
            silent: true,
        })
    }
}

pub(crate) fn resolve(root: &Path, path: impl AsRef<Path>) -> PathBuf {
    let path = root.join(path);
    let mut resolved = PathBuf::new();
    for part in path.components() {
        match part {
            Component::CurDir => {}
            Component::ParentDir if resolved.file_name().is_some() => {
                resolved.pop();
            }
            Component::ParentDir if resolved.has_root() => {}
            other => resolved.push(other),
        }
    }
    resolved
}

pub(crate) fn command(executable: &str, cwd: &Path, env: &BTreeMap<OsString, OsString>) -> Command {
    let mut process = Command::new(executable);
    process.current_dir(cwd).env_clear().envs(env);
    process
}

pub(crate) fn invalid(message: impl Into<String>) -> TiaError {
    TiaError::Invalid(message.into())
}

pub(crate) fn io_error(error: impl Display) -> TiaError {
    TiaError::Io {
        message: error.to_string(),
    }
}

pub(crate) fn file_error(operation: &str, path: &Path, error: io::Error) -> TiaError {
    let (code, message) = match error.kind() {
        io::ErrorKind::NotFound => ("ENOENT", "no such file or directory"),
        io::ErrorKind::PermissionDenied => ("EACCES", "permission denied"),
        io::ErrorKind::NotADirectory => ("ENOTDIR", "not a directory"),
        io::ErrorKind::IsADirectory => ("EISDIR", "illegal operation on a directory"),
        _ => return io_error(format!("{operation} '{}': {error}", path.display())),
    };
    io_error(format!(
        "{code}: {message}, {operation} '{}'",
        path.display()
    ))
}

pub(crate) fn path_text(path: &Path) -> Result<&str, TiaError> {
    path.to_str()
        .ok_or_else(|| invalid(format!("TIA path must be UTF-8: {}", path.display())))
}

pub(crate) fn platform() -> (&'static str, &'static str) {
    use std::env::consts::{ARCH, OS};
    let os = match OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    let arch = match ARCH {
        "x86_64" => "x64",
        "x86" => "ia32",
        "aarch64" => "arm64",
        "powerpc64" => "ppc64",
        other => other,
    };
    (os, arch)
}
