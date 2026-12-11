use std::{
    collections::{HashMap, HashSet},
    io::{self, Read, Write},
    process::{Command, Stdio},
    sync::mpsc::{self, SyncSender},
    thread,
};

use serde::Deserialize;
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

#[derive(Deserialize)]
#[serde(rename_all = "PascalCase")]
struct Event<'a> {
    action: &'a str,
    package: &'a str,
    #[serde(default)]
    test: &'a str,
}

fn read_result(line: &[u8]) -> Option<(&str, TiaSuiteOutcome)> {
    if line.starts_with(b"{") {
        let event: Event<'_> = serde_json::from_slice(line).ok()?;
        if !event.test.is_empty() {
            return None;
        }
        let outcome = match event.action {
            "pass" | "skip" => Passed,
            "fail" => Failed,
            _ => return None,
        };
        return Some((event.package, outcome));
    }
    let line = std::str::from_utf8(line).ok()?;
    for (prefix, outcome) in [("ok  \t", Passed), ("?   \t", Passed), ("FAIL\t", Failed)] {
        if let Some(rest) = line.strip_prefix(prefix) {
            let package = rest.split('\t').next()?;
            let package = package
                .strip_suffix(" [build failed]")
                .or_else(|| package.strip_suffix(" [setup failed]"))
                .unwrap_or(package);
            return Some((package, outcome));
        }
    }
    None
}

#[derive(Default)]
pub(super) struct Outcomes(HashMap<String, TiaSuiteOutcome>);

impl Outcomes {
    fn record(&mut self, line: &[u8], known: &HashSet<&str>) {
        if let Some((package, outcome)) = read_result(line)
            && known.contains(package)
        {
            self.0
                .entry(package.to_owned())
                .and_modify(|prior| {
                    if *prior != outcome {
                        *prior = Unknown;
                    }
                })
                .or_insert(outcome);
        }
    }

    pub fn get(&self, package: &str) -> TiaSuiteOutcome {
        self.0.get(package).copied().unwrap_or(Unknown)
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
    known: &HashSet<&str>,
    inherit_stdin: bool,
) -> io::Result<(i32, Outcomes)> {
    let mut child = command
        .stdin(if inherit_stdin {
            Stdio::inherit()
        } else {
            Stdio::null()
        })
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
                lines[stream].feed(&chunk, |line| outcomes.record(line, known));
            }
            for line in &mut lines {
                line.finish(|line| outcomes.record(line, known));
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
    Ok((status?.code().unwrap_or(128), outcomes))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_text_and_package_json_but_ignores_test_events_and_other_output() {
        for (line, expected) in [
            ("ok  \tm/a\t(cached)", Some(("m/a", Passed))),
            ("?   \tm/b\t[no test files]", Some(("m/b", Passed))),
            ("FAIL\tm/c [build failed]", Some(("m/c", Failed))),
            ("FAIL\tm/d [setup failed]", Some(("m/d", Failed))),
            (
                r#"{ "Action": "pass", "Package": "m/a" }"#,
                Some(("m/a", Passed)),
            ),
            (
                r#"{"Action":"skip","Package":"m/b"}"#,
                Some(("m/b", Passed)),
            ),
            (
                r#"{"Action":"fail","Package":"m/c"}"#,
                Some(("m/c", Failed)),
            ),
            (r#"{"Action":"fail","Package":"m/a","Test":"TestA"}"#, None),
            ("  FAIL\tm/a", None),
            ("FAIL", None),
        ] {
            assert_eq!(read_result(line.as_bytes()), expected, "{line}");
        }
    }

    #[test]
    fn caps_lines_and_handles_chunks_crlf_and_unterminated_outcomes() {
        let known = HashSet::from(["m/a", "m/b", "m/c"]);
        let mut lines = Lines::default();
        let mut results = Outcomes::default();
        let mut record = |line: &[u8]| results.record(line, &known);
        lines.feed(b"ok  \tm/a\r\nFAIL\tm/c", &mut record);
        lines.feed(&vec![b'x'; MAX_LINE], &mut record);
        lines.feed(b"\nok  \tm/c\r\nFAIL\tm/other\nFA", &mut record);
        lines.feed(b"IL\tm/a\n?   \tm/b", &mut record);
        lines.finish(record);
        assert_eq!(results.get("m/a"), Unknown);
        assert_eq!(results.get("m/b"), Passed);
        assert_eq!(results.get("m/c"), Passed);
        assert_eq!(results.0.len(), 3);
    }
}
