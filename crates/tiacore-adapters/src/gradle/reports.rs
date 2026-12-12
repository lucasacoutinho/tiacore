use std::{collections::HashMap, fs, path::Path, time::SystemTime};

use quick_xml::{events::Event, Reader};
use tiacore_engine::glob::GlobMatcher;
use tiacore_wire::{verification::TiaSuiteOutcome, TiaError};

use crate::{files_under, io_error, path_text};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum CaseStatus {
    Passed,
    Skipped,
    Failed,
}

#[derive(Clone, Debug, PartialEq)]
pub struct JUnitCase {
    pub class_name: String,
    pub name: String,
    pub duration_seconds: Option<f64>,
    pub status: CaseStatus,
}

fn invalid(error: impl std::fmt::Display) -> TiaError {
    TiaError::Invalid(format!("invalid JUnit XML: {error}"))
}

pub fn parse_junit_report(xml: &str) -> Result<Vec<JUnitCase>, TiaError> {
    Ok(parse(xml)?.cases)
}

#[derive(Default)]
pub(super) struct Report {
    pub cases: Vec<JUnitCase>,
    pub failed: bool,
}

fn parse(xml: &str) -> Result<Report, TiaError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().expand_empty_elements = true;
    let mut report = Report::default();
    let mut depth = 0;
    let mut suite_depth = 0;
    let mut current: Option<JUnitCase> = None;
    let mut root_seen = false;
    loop {
        match reader.read_event().map_err(invalid)? {
            Event::Start(element) => {
                let name = element.name();
                if depth == 0 {
                    if root_seen {
                        return Err(invalid("multiple root elements"));
                    }
                    root_seen = true;
                }
                if depth == suite_depth {
                    match name.as_ref() {
                        b"testsuite" | b"testsuites"
                            if depth == 0 || name.as_ref() == b"testsuite" =>
                        {
                            suite_depth += 1;
                            // A suite-level failure may have no corresponding testcase.
                            for attr in element.attributes() {
                                let attr = attr.map_err(invalid)?;
                                if matches!(attr.key.as_ref(), b"errors" | b"failures") {
                                    let value = attr
                                        .decode_and_unescape_value(reader.decoder())
                                        .map_err(invalid)?;
                                    report.failed |=
                                        value.trim().parse::<u64>().map_err(invalid)? > 0;
                                }
                            }
                        }
                        b"testcase" if depth > 0 => {
                            let mut case = JUnitCase {
                                class_name: String::new(),
                                name: String::new(),
                                duration_seconds: None,
                                status: CaseStatus::Passed,
                            };
                            for attr in element.attributes() {
                                let attr = attr.map_err(invalid)?;
                                let value = attr
                                    .decode_and_unescape_value(reader.decoder())
                                    .map_err(invalid)?;
                                match attr.key.as_ref() {
                                    b"classname" => case.class_name = value.into_owned(),
                                    b"name" => case.name = value.into_owned(),
                                    b"time" => case.duration_seconds = value.parse().ok(),
                                    _ => {}
                                }
                            }
                            current = Some(case);
                        }
                        _ => {}
                    }
                } else if depth == suite_depth + 1
                    && let Some(case) = &mut current
                {
                    match name.as_ref() {
                        b"failure" | b"error" => case.status = CaseStatus::Failed,
                        b"skipped" if case.status != CaseStatus::Failed => {
                            case.status = CaseStatus::Skipped
                        }
                        _ => {}
                    }
                }
                depth += 1;
            }
            Event::End(_) => {
                depth -= 1;
                if depth < suite_depth {
                    suite_depth -= 1;
                } else if depth == suite_depth
                    && let Some(case) = current.take()
                {
                    report.failed |= case.status == CaseStatus::Failed;
                    report.cases.push(case);
                }
            }
            Event::Eof if depth != 0 => return Err(invalid("unclosed element")),
            Event::Eof => return Ok(report),
            _ => {}
        }
    }
}

pub fn read_junit_reports(
    root: &Path,
    patterns: &[String],
    not_before: Option<SystemTime>,
) -> Result<Vec<JUnitCase>, TiaError> {
    Ok(read(root, patterns, not_before)?.cases)
}

pub(super) fn read(
    root: &Path,
    patterns: &[String],
    not_before: Option<SystemTime>,
) -> Result<Report, TiaError> {
    let matcher = GlobMatcher::new(patterns);
    let mut result = Report::default();
    for file in files_under(path_text(root)?, true, &["node_modules"])? {
        if !matcher.is_match(&file) {
            continue;
        }
        let path = root.join(&file);
        if let Some(start) = not_before
            && fs::metadata(&path)
                .and_then(|m| m.modified())
                .map_err(io_error)?
                < start
        {
            continue;
        }
        let xml = fs::read_to_string(&path).map_err(io_error)?;
        let report = parse(&xml)?;
        result.failed |= report.failed;
        result.cases.extend(report.cases);
    }
    Ok(result)
}

pub(super) fn outcomes(cases: &[JUnitCase]) -> HashMap<&str, TiaSuiteOutcome> {
    let mut results = HashMap::new();
    for case in cases {
        // JUnit 5 emits Outer$Inner for @Nested. Attribute failures to every enclosing class.
        let mut name = case.class_name.as_str();
        while !name.is_empty() {
            let outcome = results.entry(name).or_insert(TiaSuiteOutcome::Passed);
            if case.status == CaseStatus::Failed {
                *outcome = TiaSuiteOutcome::Failed;
            }
            let Some((outer, _)) = name.rsplit_once('$') else {
                break;
            };
            name = outer;
        }
    }
    results
}
