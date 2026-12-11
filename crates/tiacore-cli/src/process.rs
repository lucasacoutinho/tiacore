use std::{
    fs::File,
    io::{self, Seek},
    process::{Command, ExitStatus, Output, Stdio},
    time::Duration,
};

use tiacore_wire::TiaError;

use crate::{io::io_error, CliIo};

pub(crate) fn spawn_error(executable: &str, error: io::Error) -> TiaError {
    match error.kind() {
        io::ErrorKind::NotFound => io_error(format!("spawn {executable} ENOENT")),
        io::ErrorKind::PermissionDenied => io_error(format!("spawn {executable} EACCES")),
        _ => io_error(format!("spawn {executable}: {error}")),
    }
}

pub(crate) fn status_code(status: ExitStatus) -> i32 {
    status.code().unwrap_or(128)
}

/// A standalone child uses the terminal. An embedded child gets the caller's
/// input and returns its output to the invoking host.
pub(crate) struct Terminal {
    input: Option<File>,
}

impl Terminal {
    pub(crate) fn new(io: &mut CliIo<'_>) -> Result<Self, TiaError> {
        let input = if io.standalone {
            None
        } else {
            let mut file = tempfile::tempfile().map_err(io_error)?;
            io::copy(io.stdin, &mut file).map_err(io_error)?;
            file.rewind().map_err(io_error)?;
            Some(file)
        };
        Ok(Self { input })
    }

    pub(crate) fn execute(&self, mut command: Command) -> Result<Output, TiaError> {
        let result = if let Some(input) = &self.input {
            command.stdin(input.try_clone().map_err(io_error)?).output()
        } else {
            command
                .stdin(Stdio::inherit())
                .status()
                .map(|status| Output {
                    status,
                    stdout: Vec::new(),
                    stderr: Vec::new(),
                })
        };
        result.map_err(|error| spawn_error(&command.get_program().to_string_lossy(), error))
    }
}

pub(crate) struct Capture {
    pub output: Vec<u8>,
    pub status: Option<ExitStatus>,
    pub timed_out: bool,
    pub overflowed: bool,
}

#[cfg(unix)]
pub(crate) fn capture(
    mut command: Command,
    timeout: Duration,
    limit: usize,
) -> io::Result<Capture> {
    use rustix::fs::{fcntl_getfl, fcntl_setfl, OFlags};
    use std::{io::Read, os::unix::process::CommandExt, time::Instant};

    let (mut read, write) = io::pipe()?;
    fcntl_setfl(&read, fcntl_getfl(&read)? | OFlags::NONBLOCK)?;
    let mut child = ChildGroup::new(
        command
            .process_group(0)
            .stdin(Stdio::null())
            .stdout(write.try_clone()?)
            .stderr(write)
            .spawn()?,
    );
    drop(command);

    let start = Instant::now();
    let mut result = Capture {
        output: Vec::new(),
        status: None,
        timed_out: false,
        overflowed: false,
    };
    let mut buffer = [0; 8192];
    loop {
        let previous = result.output.len();
        let drained = match read.read(&mut buffer) {
            Ok(0) => true,
            Ok(count) => {
                let remaining = limit - result.output.len();
                result
                    .output
                    .extend_from_slice(&buffer[..count.min(remaining)]);
                result.overflowed = count > remaining;
                if result.overflowed {
                    return Ok(result);
                }
                false
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                false
            }
            Err(error) => return Err(error),
        };
        if result.status.is_none() {
            result.status = child.finished(drained)?;
        }
        if drained && result.status.is_some() {
            return Ok(result);
        }
        result.timed_out = start.elapsed() >= timeout;
        if result.timed_out {
            return Ok(result);
        }
        if previous == result.output.len() {
            std::thread::sleep(Duration::from_millis(2));
        }
    }
}

#[cfg(unix)]
struct ChildGroup {
    child: std::process::Child,
    reaped: bool,
}

#[cfg(unix)]
impl ChildGroup {
    fn new(child: std::process::Child) -> Self {
        Self {
            child,
            reaped: false,
        }
    }

    fn finished(&mut self, drained: bool) -> io::Result<Option<ExitStatus>> {
        #[cfg(target_os = "linux")]
        let status = {
            use rustix::process::{waitid, Pid, WaitId, WaitIdOptions};
            let _ = drained;
            let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
            if waitid(WaitId::Pid(Pid::from_child(&self.child)), options)?.is_none() {
                return Ok(None);
            }
            stop_process_group(&self.child);
            Some(self.child.wait()?)
        };
        #[cfg(not(target_os = "linux"))]
        let status = if drained {
            self.child.try_wait()?
        } else {
            None
        };
        self.reaped = status.is_some();
        Ok(status)
    }
}

#[cfg(unix)]
impl Drop for ChildGroup {
    fn drop(&mut self) {
        if !self.reaped {
            stop_process_group(&self.child);
            let _ = self.child.wait();
        }
    }
}

#[cfg(unix)]
pub(crate) fn stop_process_group(child: &std::process::Child) {
    use rustix::process::{kill_process_group, Pid, Signal};
    let _ = kill_process_group(Pid::from_child(child), Signal::KILL);
}

#[cfg(not(unix))]
pub(crate) fn capture(
    mut command: Command,
    timeout: Duration,
    limit: usize,
) -> io::Result<Capture> {
    use std::{io::Read, time::Instant};

    let mut file = tempfile::tempfile()?;
    let mut child = command
        .stdin(Stdio::null())
        .stdout(file.try_clone()?)
        .stderr(file.try_clone()?)
        .spawn()?;
    let started = Instant::now();
    let mut result = Capture {
        output: Vec::new(),
        status: None,
        timed_out: false,
        overflowed: false,
    };
    let polled = (|| -> io::Result<()> {
        loop {
            result.overflowed = file.metadata()?.len() > limit as u64;
            result.timed_out = started.elapsed() >= timeout;
            if result.overflowed || result.timed_out {
                return Ok(());
            }
            result.status = child.try_wait()?;
            if result.status.is_some() {
                return Ok(());
            }
            std::thread::sleep(Duration::from_millis(2));
        }
    })();
    if result.status.is_none() {
        let _ = child.kill();
        let _ = child.wait();
    }
    polled?;
    file.rewind()?;
    file.take(limit as u64 + 1)
        .read_to_end(&mut result.output)?;
    result.overflowed |= result.output.len() > limit;
    result.output.truncate(limit);
    Ok(result)
}
