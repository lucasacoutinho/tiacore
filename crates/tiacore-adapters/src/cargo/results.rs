use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
    process::{Command, Stdio},
};

use crate::output::{forward, Stream};
use tiacore_wire::verification::TiaSuiteOutcome::{self, Failed, Passed, Unknown};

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
struct PendingResults {
    running: Vec<Option<String>>,
    summaries: Vec<TiaSuiteOutcome>,
    failed: HashSet<String>,
}

#[derive(Default)]
pub(super) struct Outcomes {
    passed: HashSet<String>,
    failed: HashSet<String>,
}

impl PendingResults {
    fn record(&mut self, stream: Stream, bytes: &[u8], targets: &Targets) {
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
        if stream == Stream::Stdout {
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

    fn finish(self) -> Outcomes {
        let mut outcomes = Outcomes {
            failed: self.failed,
            ..Outcomes::default()
        };
        // Cargo writes headers and summaries to different pipes. Only pair
        // them after both have drained and the counts agree.
        if self.running.len() == self.summaries.len() {
            for (id, outcome) in self.running.into_iter().zip(self.summaries) {
                if let Some(id) = id {
                    match outcome {
                        Passed => outcomes.passed.insert(id),
                        Failed => outcomes.failed.insert(id),
                        Unknown => false,
                    };
                }
            }
        }
        outcomes
    }
}

impl Outcomes {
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

pub(super) fn execute(
    mut command: Command,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    targets: &Targets,
) -> io::Result<(i32, Outcomes)> {
    command.stdin(Stdio::null());
    let mut pending = PendingResults::default();
    let status = forward(command, stdout, stderr, |stream, line| {
        pending.record(stream, line, targets)
    })?;
    Ok((status, pending.finish()))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::Lines;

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
        let mut results = PendingResults::default();
        for summary in ["ok", "ok", "FAILED"] {
            results.record(
                Stream::Stdout,
                format!("test result: {summary}. 1 passed").as_bytes(),
                &targets,
            );
        }
        for header in [
            "     Running unittests a/src/lib.rs (target/debug/deps/a-123)",
            "     Running unittests b\\src\\lib.rs (target\\debug\\deps\\b-456.exe)",
            "   Doc-tests b",
        ] {
            results.record(Stream::Stderr, header.as_bytes(), &targets);
        }
        let results = results.finish();
        assert_eq!(results.get("a", false, false), Passed);
        assert_eq!(results.get("b", false, false), Failed);
        assert_eq!(results.get("c", false, false), Unknown);
        assert_eq!(results.get("a", true, true), Unknown);
    }

    #[test]
    fn handles_compilation_build_script_and_rerun_diagnostics_across_chunks() {
        let targets = targets();
        let mut results = PendingResults::default();
        let mut lines = Lines::default();
        let mut record = |line: &[u8]| results.record(Stream::Stderr, line, &targets);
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
        let results = results.finish();
        for id in ["a", "b", "c"] {
            assert_eq!(results.get(id, false, false), Failed);
        }
    }

    #[test]
    fn ambiguous_targets_and_unmatched_headers_are_not_assigned_passes() {
        let mut targets = targets();
        targets.target("a", "same", "a/tests/same.rs");
        targets.target("b", "same", "b/tests/same.rs");
        let mut results = PendingResults::default();
        results.record(Stream::Stderr, b"Doc-tests same", &targets);
        results.record(Stream::Stdout, b"test result: ok. 0 passed", &targets);
        assert!(results.finish().passed.is_empty());
        let mut results = PendingResults::default();
        results.record(Stream::Stderr, b"Doc-tests a", &targets);
        results.record(Stream::Stderr, b"Doc-tests b", &targets);
        results.record(Stream::Stdout, b"test result: ok. 1 passed", &targets);
        assert!(results.finish().passed.is_empty());
    }
}
