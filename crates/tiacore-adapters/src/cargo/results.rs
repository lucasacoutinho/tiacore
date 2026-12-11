use std::{
    collections::{HashMap, HashSet},
    io::{self, Read, Write},
    process::{Command, Stdio},
    sync::mpsc::{self, SyncSender},
    thread,
};

use tiacore_wire::verification::TiaSuiteOutcome::{self, Failed, Passed, Unknown};

const MAX_LINE: usize = 64 << 10;
const CHUNK: usize = 8192;

#[derive(Default)]
struct Lines {
    line: Vec<u8>,
    overflow: bool,
}

impl Lines {
    fn feed(&mut self, chunk: &[u8], mut read: impl FnMut(&[u8])) {
        let mut pieces = chunk.split(|&byte| byte == b'\n').peekable();
        while let Some(part) = pieces.next() {
            if !self.overflow && self.line.len() + part.len() <= MAX_LINE {
                self.line.extend_from_slice(part);
            } else {
                self.overflow = true;
            }
            if pieces.peek().is_some() {
                self.finish(&mut read);
            }
        }
    }

    fn finish(&mut self, mut read: impl FnMut(&[u8])) {
        if !self.overflow {
            read(self.line.strip_suffix(b"\r").unwrap_or(&self.line));
        }
        self.line.clear();
        self.overflow = false;
    }
}

#[derive(Default)]
struct Aliases(HashMap<String, Option<String>>);

impl Aliases {
    fn insert(&mut self, alias: &str, id: &str) {
        self.0
            .entry(alias.into())
            .and_modify(|prior| {
                if prior.as_deref() != Some(id) {
                    *prior = None;
                }
            })
            .or_insert_with(|| Some(id.into()));
    }

    fn get(&self, alias: &str) -> Option<&str> {
        self.0.get(alias)?.as_deref()
    }
}

#[derive(Default)]
pub(super) struct Targets {
    packages: Aliases,
    targets: Aliases,
}

impl Targets {
    pub fn package(&mut self, id: &str, name: &str, version: &str) {
        self.packages.insert(name, id);
        self.packages.insert(&format!("{name}@{version}"), id);
    }

    pub fn package_id(&self, name: &str) -> Option<&str> {
        self.packages.get(name)
    }

    pub fn target(&mut self, id: &str, name: &str, source: &str) {
        self.targets.insert(name, id);
        self.targets.insert(source, id);
    }

    fn running(&self, detail: &str) -> Option<&str> {
        let detail = detail.strip_prefix("unittests ").unwrap_or(detail);
        let (source, executable) = detail.rsplit_once(" (")?;
        // With -p, Cargo may show package-relative paths such as src/lib.rs
        // even when a different workspace member owns that path at the root.
        executable
            .rsplit(['/', '\\'])
            .next()
            .and_then(|name| name.rsplit_once('-'))
            .and_then(|(binary, _)| self.targets.get(binary))
            .or_else(|| self.targets.get(&source.replace('\\', "/")))
    }

    fn failure(&self, error: &str) -> Option<&str> {
        for prefix in [
            "could not compile `",
            "failed to run custom build command for `",
        ] {
            if let Some(package) = error.strip_prefix(prefix) {
                let mut parts = package.split('`').next()?.split_whitespace();
                let name = parts.next()?;
                if let Some(version) = parts.next().and_then(|v| v.strip_prefix('v')) {
                    return self.package_id(&format!("{name}@{version}"));
                }
                return self.package_id(name);
            }
        }
        let (_, command) = error.split_once("to rerun pass `-p ")?;
        self.package_id(command.split([' ', '`']).next()?)
    }
}

#[derive(Default)]
pub(super) struct Outcomes {
    running: Vec<Option<String>>,
    summaries: Vec<TiaSuiteOutcome>,
    passed: HashSet<String>,
    failed: HashSet<String>,
}

impl Outcomes {
    fn record(&mut self, stream: usize, bytes: &[u8], targets: &Targets) {
        let Ok(line) = std::str::from_utf8(bytes) else {
            return;
        };
        let plain;
        let line = if line.contains("\x1b[") {
            plain = line
                .split("\x1b[")
                .enumerate()
                .map(|(index, part)| {
                    if index == 0 {
                        part
                    } else {
                        part.split_once('m').map_or(part, |(_, tail)| tail)
                    }
                })
                .collect::<String>();
            plain.as_str()
        } else {
            line
        };
        if stream == 0 {
            if line.starts_with("test result: ok.") {
                self.summaries.push(Passed);
            } else if line.starts_with("test result: FAILED.") {
                self.summaries.push(Failed);
            }
            return;
        }
        let line = line.trim_start();
        if let Some(detail) = line.strip_prefix("Running ") {
            self.running
                .push(targets.running(detail).map(str::to_owned));
        } else if let Some(name) = line.strip_prefix("Doc-tests ") {
            self.running
                .push(targets.targets.get(name).map(str::to_owned));
        } else if let Some(error) = line.strip_prefix("error: ")
            && let Some(id) = targets.failure(error)
        {
            self.failed.insert(id.into());
        }
    }

    fn finish(&mut self) {
        // Cargo prints target headers on stderr and libtest summaries on stdout.
        // Each pipe is ordered, but a reader can drain either one first.
        if self.running.len() != self.summaries.len() {
            return;
        }
        for (id, outcome) in self.running.drain(..).zip(self.summaries.drain(..)) {
            if let Some(id) = id {
                match outcome {
                    Passed => self.passed.insert(id),
                    Failed => self.failed.insert(id),
                    Unknown => false,
                };
            }
        }
    }

    pub fn get(&self, id: &str, success: bool, partial: bool) -> TiaSuiteOutcome {
        if !success && self.failed.contains(id) {
            Failed
        } else if !partial && (success || self.passed.contains(id)) {
            Passed
        } else {
            Unknown
        }
    }
}

type OutputChunk = (usize, io::Result<Vec<u8>>);

fn read_stream(mut pipe: impl Read, stream: usize, sender: SyncSender<OutputChunk>) {
    let mut buffer = [0; CHUNK];
    loop {
        let chunk = match pipe.read(&mut buffer) {
            Ok(0) => return,
            Ok(len) => Ok(buffer[..len].to_vec()),
            Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
            Err(error) => {
                let _ = sender.send((stream, Err(error)));
                return;
            }
        };
        if sender.send((stream, chunk)).is_err() {
            return;
        }
    }
}

fn write_chunk(destination: &mut dyn Write, chunk: &[u8]) -> io::Result<()> {
    destination.write_all(chunk)?;
    destination.flush()
}

pub(super) fn execute(
    mut command: Command,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    targets: &Targets,
) -> io::Result<(i32, Outcomes)> {
    let mut child = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let out = child.stdout.take().expect("stdout is piped");
    let err = child.stderr.take().expect("stderr is piped");
    let mut outcomes = Outcomes::default();

    let forwarded = thread::scope(|scope| {
        let (sender, receiver) = mpsc::sync_channel(8);
        let out_sender = sender.clone();
        scope.spawn(move || read_stream(out, 0, out_sender));
        scope.spawn(move || read_stream(err, 1, sender));
        let mut lines = [Lines::default(), Lines::default()];
        let forward = (|| -> io::Result<()> {
            for (stream, chunk) in &receiver {
                let chunk = chunk?;
                if stream == 0 {
                    write_chunk(stdout, &chunk)?;
                } else {
                    write_chunk(stderr, &chunk)?;
                }
                lines[stream].feed(&chunk, |line| outcomes.record(stream, line, targets));
            }
            for (stream, line) in lines.iter_mut().enumerate() {
                line.finish(|line| outcomes.record(stream, line, targets));
            }
            Ok(())
        })();
        if forward.is_err() {
            let _ = child.kill();
            drop(receiver);
        }
        forward
    });
    let status = child.wait();
    forwarded?;
    outcomes.finish();
    Ok((status?.code().unwrap_or(128), outcomes))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn targets() -> Targets {
        let mut targets = Targets::default();
        for name in ["a", "b", "c"] {
            targets.package(name, name, "0.1.0");
            targets.target(name, name, &format!("{name}/src/lib.rs"));
        }
        targets
    }

    #[test]
    fn matches_package_relative_paths_and_disambiguates_versions() {
        let mut targets = targets();
        targets.target("a", "a", "src/lib.rs");
        assert_eq!(
            targets.running("unittests src/lib.rs (target/debug/deps/b-0123)"),
            Some("b")
        );
        targets.package("a2", "a", "0.2.0");
        assert_eq!(targets.package_id("a"), None);
        assert_eq!(targets.package_id("a@0.2.0"), Some("a2"));
    }

    #[test]
    fn pairs_streams_in_order_with_failure_taking_precedence_across_targets() {
        let targets = targets();
        let mut results = Outcomes::default();
        for summary in ["ok", "ok", "FAILED"] {
            results.record(
                0,
                format!("test result: {summary}. 1 passed").as_bytes(),
                &targets,
            );
        }
        for header in [
            "     Running unittests a/src/lib.rs (target/debug/deps/a-123)",
            "     Running unittests b\\src\\lib.rs (target\\debug\\deps\\b-456.exe)",
            "   Doc-tests b",
        ] {
            results.record(1, header.as_bytes(), &targets);
        }
        results.finish();
        assert_eq!(results.get("a", false, false), Passed);
        assert_eq!(results.get("b", false, false), Failed);
        assert_eq!(results.get("c", false, false), Unknown);
        assert_eq!(results.get("a", true, true), Unknown);
    }

    #[test]
    fn handles_compilation_build_script_and_rerun_diagnostics_across_chunks() {
        let targets = targets();
        let mut results = Outcomes::default();
        let mut lines = Lines::default();
        let mut record = |line: &[u8]| results.record(1, line, &targets);
        lines.feed(
            b"\x1b[31merror:\x1b[0m could not compile `a` (lib test)\r\n",
            &mut record,
        );
        lines.feed(
            b"error: failed to run custom build command for `b v0.1.0 (path)`\n",
            &mut record,
        );
        lines.feed(b"error: test failed, to rerun pass `-p ", &mut record);
        lines.feed(b"c --lib`", &mut record);
        lines.finish(record);
        for id in ["a", "b", "c"] {
            assert_eq!(results.get(id, false, false), Failed);
        }
    }

    #[test]
    fn ambiguous_targets_and_unmatched_headers_are_not_assigned_passes() {
        let mut targets = targets();
        targets.target("a", "same", "a/tests/same.rs");
        targets.target("b", "same", "b/tests/same.rs");
        let mut results = Outcomes::default();
        results.record(1, b"Doc-tests same", &targets);
        results.record(0, b"test result: ok. 0 passed", &targets);
        results.finish();
        assert!(results.passed.is_empty());
        results.record(1, b"Doc-tests a", &targets);
        results.record(1, b"Doc-tests b", &targets);
        results.record(0, b"test result: ok. 1 passed", &targets);
        results.finish();
        assert!(results.passed.is_empty());
    }
}
