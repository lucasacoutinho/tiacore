use std::{
    collections::{HashMap, HashSet},
    io::{self, Write},
    process::{Command, Stdio},
};

use serde::Deserialize;
use tiacore_wire::verification::TiaSuiteOutcome::{self, Failed, Passed, Unknown};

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

pub(super) fn execute(
    mut command: Command,
    stdout: &mut dyn Write,
    stderr: &mut dyn Write,
    known: &HashSet<&str>,
    inherit_stdin: bool,
) -> io::Result<(i32, Outcomes)> {
    command.stdin(if inherit_stdin {
        Stdio::inherit()
    } else {
        Stdio::null()
    });
    let mut outcomes = Outcomes::default();
    let status = crate::output::forward(command, stdout, stderr, |_, line| {
        outcomes.record(line, known)
    })?;
    Ok((status, outcomes))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::{Lines, MAX_LINE};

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
