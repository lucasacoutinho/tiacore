use std::{
    ffi::OsString,
    io::{self, ErrorKind},
    path::Path,
    process::{Command, ExitStatus},
};

use tiacore_wire::TiaError;

use crate::io_error;

pub(crate) fn command<'a, V: AsRef<std::ffi::OsStr> + 'a>(
    executable: &str,
    arguments: &[String],
    cwd: &Path,
    environment: impl IntoIterator<Item = (&'a String, Option<V>)>,
) -> Command {
    let mut process = Command::new(executable);
    process.args(arguments).current_dir(cwd);
    for (key, value) in environment {
        if let Some(value) = value {
            process.env(key, value);
        } else {
            process.env_remove(key);
        }
    }
    process
}

pub(crate) fn terminal(
    executable: &str,
    arguments: &[String],
    cwd: &Path,
    environment: &std::collections::BTreeMap<String, Option<OsString>>,
) -> Result<i32, TiaError> {
    if executable.contains('\0') {
        return Err(io_error("The command must be a string without null bytes"));
    }
    if arguments.iter().any(|value| value.contains('\0')) {
        return Err(io_error("The arguments must be strings without null bytes"));
    }
    if environment.iter().any(|(key, value)| {
        key.contains('\0')
            || value
                .as_ref()
                .is_some_and(|value| value.as_os_str().as_encoded_bytes().contains(&0))
    }) {
        return Err(io_error(
            "The environment must contain strings without null bytes",
        ));
    }
    command(
        executable,
        arguments,
        cwd,
        environment.iter().map(|(k, v)| (k, v.as_ref())),
    )
    .status()
    .map(|status| status.code().unwrap_or(128))
    .map_err(|error| spawn_error(executable, error))
}

pub(crate) fn spawn_error(executable: &str, error: io::Error) -> TiaError {
    match error.kind() {
        ErrorKind::NotFound => io_error(format!("spawn {executable} ENOENT")),
        ErrorKind::PermissionDenied => io_error(format!("spawn {executable} EACCES")),
        _ => io_error(format!("spawn {executable}: {error}")),
    }
}

#[derive(Default)]
pub(crate) struct Capture {
    pub status: Option<ExitStatus>,
    pub stdout: Vec<u8>,
    pub stderr: Vec<u8>,
    pub timed_out: bool,
    pub overflowed: bool,
}

impl Capture {
    pub fn passed(&self) -> bool {
        self.status.is_some_and(|status| status.success()) && !self.timed_out && !self.overflowed
    }
}

#[cfg(unix)]
mod capture {
    use std::{
        io::{self, Read},
        os::{fd::AsFd, unix::process::CommandExt},
        process::{Child, Command, ExitStatus, Stdio},
        thread,
        time::{Duration, Instant},
    };

    use rustix::{
        fs::{fcntl_getfl, fcntl_setfl, OFlags},
        process::{kill_process_group, Pid, Signal},
    };

    use super::Capture;

    struct ActiveChild {
        child: Child,
        reaped: bool,
    }

    impl ActiveChild {
        fn stop_group(&self) {
            let _ = kill_process_group(Pid::from_child(&self.child), Signal::KILL);
        }

        #[cfg(target_os = "linux")]
        fn finished_status(&mut self, _drained: bool) -> io::Result<Option<ExitStatus>> {
            use rustix::process::{waitid, WaitId, WaitIdOptions};

            let pid = Pid::from_child(&self.child);
            let options = WaitIdOptions::EXITED | WaitIdOptions::NOHANG | WaitIdOptions::NOWAIT;
            if waitid(WaitId::Pid(pid), options)?.is_none() {
                return Ok(None);
            }
            // Keep the leader's PID reserved until the group has been stopped.
            self.stop_group();
            self.child.wait().map(Some)
        }

        #[cfg(not(target_os = "linux"))]
        fn finished_status(&mut self, drained: bool) -> io::Result<Option<ExitStatus>> {
            if drained {
                self.child.try_wait()
            } else {
                Ok(None)
            }
        }
    }

    impl Drop for ActiveChild {
        fn drop(&mut self) {
            if !self.reaped {
                self.stop_group();
                let _ = self.child.wait();
            }
        }
    }

    fn nonblocking(pipe: &impl AsFd) -> io::Result<()> {
        fcntl_setfl(pipe, fcntl_getfl(pipe)? | OFlags::NONBLOCK)?;
        Ok(())
    }

    fn read_chunk(
        pipe: &mut Option<impl Read>,
        output: &mut Vec<u8>,
        remaining: &mut usize,
    ) -> io::Result<bool> {
        let Some(reader) = pipe else { return Ok(false) };
        let mut buffer = [0; 8192];
        match reader.read(&mut buffer) {
            Ok(0) => {
                *pipe = None;
                Ok(false)
            }
            Ok(count) => {
                let kept = count.min(*remaining);
                output.extend_from_slice(&buffer[..kept]);
                *remaining -= kept;
                Ok(count > kept)
            }
            Err(error)
                if matches!(
                    error.kind(),
                    io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted
                ) =>
            {
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }

    pub(crate) fn capture(
        mut command: Command,
        timeout: Duration,
        limit: usize,
    ) -> io::Result<Capture> {
        let started = Instant::now();
        let mut child = ActiveChild {
            child: command
                .process_group(0)
                .stdin(Stdio::null())
                .stdout(Stdio::piped())
                .stderr(Stdio::piped())
                .spawn()?,
            reaped: false,
        };
        let mut stdout = child.child.stdout.take();
        let mut stderr = child.child.stderr.take();
        nonblocking(stdout.as_ref().expect("piped stdout"))?;
        nonblocking(stderr.as_ref().expect("piped stderr"))?;
        let mut outcome = Capture::default();
        let mut remaining = limit;
        loop {
            let before = remaining;
            outcome.overflowed = read_chunk(&mut stdout, &mut outcome.stdout, &mut remaining)?
                || read_chunk(&mut stderr, &mut outcome.stderr, &mut remaining)?;
            if outcome.overflowed {
                return Ok(outcome);
            }
            let drained = stdout.is_none() && stderr.is_none();
            if !child.reaped
                && let Some(status) = child.finished_status(drained)?
            {
                outcome.status = Some(status);
                child.reaped = true;
            }
            if child.reaped && drained {
                return Ok(outcome);
            }
            outcome.timed_out = started.elapsed() >= timeout;
            if outcome.timed_out {
                return Ok(outcome);
            }
            if before == remaining {
                thread::sleep(Duration::from_millis(2));
            }
        }
    }
}

#[cfg(not(unix))]
mod capture {
    use std::{
        io::{self, Read, Seek},
        process::{Command, Stdio},
        thread,
        time::{Duration, Instant},
    };

    use super::Capture;

    pub(crate) fn capture(
        mut command: Command,
        timeout: Duration,
        limit: usize,
    ) -> io::Result<Capture> {
        let mut stdout = tempfile::tempfile()?;
        let mut stderr = tempfile::tempfile()?;
        let mut child = command
            .stdin(Stdio::null())
            .stdout(stdout.try_clone()?)
            .stderr(stderr.try_clone()?)
            .spawn()?;
        let started = Instant::now();
        let mut result = Capture::default();
        let polling = (|| {
            loop {
                result.overflowed = stdout
                    .metadata()?
                    .len()
                    .saturating_add(stderr.metadata()?.len())
                    > limit as u64;
                result.timed_out = started.elapsed() >= timeout;
                if result.overflowed || result.timed_out {
                    break;
                }
                result.status = child.try_wait()?;
                if result.status.is_some() {
                    break;
                }
                thread::sleep(Duration::from_millis(2));
            }
            Ok::<_, io::Error>(())
        })();
        if result.status.is_none() {
            let _ = child.kill();
            child.wait()?;
        }
        polling?;
        stdout.rewind()?;
        stderr.rewind()?;
        stdout
            .take(limit as u64 + 1)
            .read_to_end(&mut result.stdout)?;
        let remaining = (limit as u64 + 1).saturating_sub(result.stdout.len() as u64);
        stderr.take(remaining).read_to_end(&mut result.stderr)?;
        result.overflowed |= result.stdout.len() + result.stderr.len() > limit;
        Ok(result)
    }
}

pub(crate) use capture::capture;

#[cfg(all(test, unix))]
mod tests {
    use std::{process::Command, time::Duration};

    use super::capture;

    #[test]
    fn combined_capture_limit_accepts_the_boundary() {
        for (code, passed) in [
            ("printf 123; printf 456 >&2", true),
            ("printf 123; printf 4567 >&2", false),
        ] {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", code]);
            let result = capture(command, Duration::from_secs(3), 6).unwrap();
            assert_eq!(result.stdout.len() + result.stderr.len(), 6);
            assert_eq!(result.passed(), passed);
            assert_eq!(result.overflowed, !passed);
        }
    }

    #[cfg(target_os = "linux")]
    #[test]
    fn leader_exit_closes_pipes_inherited_by_descendants() {
        let mut command = Command::new("/bin/sh");
        command.args(["-c", "sleep 4 & printf complete"]);
        let result = capture(command, Duration::from_secs(2), 64).unwrap();
        assert!(result.passed());
        assert_eq!(result.stdout, b"complete");
    }
}
