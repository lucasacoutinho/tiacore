use std::{collections::HashMap, sync::LazyLock};

use quick_xml::{
    events::{BytesStart, Event},
    Reader,
};
use regex::Regex;
use serde::Serialize;
use tiacore_wire::{runtime_graph::CachedTestState, TiaError};

use crate::{
    host_path::{project_relative, resolve_path},
    sorted_unique,
};

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct BunCase {
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub describes: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duration: Option<f64>,
    pub file: String,
    pub full_name: String,
    pub id: String,
    pub line: f64,
    pub state: CachedTestState,
}

pub fn bun_test_id(file: &str, line: f64, name: &str) -> String {
    format!("{file}:{}:{name}", ryu_js::Buffer::new().format(line))
}

fn invalid_xml() -> TiaError {
    TiaError::Invalid("The bun JUnit report is not well-formed XML".into())
}

fn attributes(node: &BytesStart<'_>) -> Result<HashMap<String, String>, TiaError> {
    node.attributes()
        .map(|attr| {
            let attr = attr.map_err(|_| invalid_xml())?;
            let key = std::str::from_utf8(attr.key.as_ref()).map_err(|_| invalid_xml())?;
            let value = std::str::from_utf8(&attr.value).map_err(|_| invalid_xml())?;
            let decoded = quick_xml::escape::unescape(value).map_err(|_| invalid_xml())?;
            Ok((key.to_owned(), decoded.into_owned()))
        })
        .collect()
}

fn number(value: &str) -> f64 {
    let value = value.trim();
    if value.is_empty() {
        return 0.0;
    }
    for (prefix, radix) in [("0x", 16), ("0o", 8), ("0b", 2)] {
        if let Some(digits) = value.to_ascii_lowercase().strip_prefix(prefix) {
            return u64::from_str_radix(digits, radix)
                .map(|value| value as f64)
                .unwrap_or(f64::NAN);
        }
    }
    value.parse().unwrap_or(f64::NAN)
}

fn report_case(
    root: &str,
    attrs: &HashMap<String, String>,
    describes: &[String],
) -> Option<BunCase> {
    let name = attrs.get("name")?;
    let file = project_relative(root, &resolve_path(root, attrs.get("file")?))?;
    let line = attrs.get("line").map_or(1.0, |value| number(value));
    let duration = attrs
        .get("time")
        .map_or(0.0, |value| number(value) * 1000.0);
    let full_name = if describes.is_empty() {
        name.clone()
    } else {
        format!("{} {name}", describes.join(" "))
    };
    Some(BunCase {
        describes: describes.to_vec(),
        duration: duration.is_finite().then_some(duration),
        id: bun_test_id(&file, line, &full_name),
        file,
        full_name,
        line,
        state: CachedTestState::Passed,
    })
}

enum Element {
    Suites,
    Suite { describe: bool },
    Case(Option<usize>),
    Other,
}

pub fn parse_bun_junit(root: &str, xml: &str) -> Result<Vec<BunCase>, TiaError> {
    let mut reader = Reader::from_str(xml);
    reader.config_mut().check_comments = true;
    reader.config_mut().expand_empty_elements = true;
    let mut stack = Vec::new();
    let mut suites = 0usize;
    let mut describes = Vec::new();
    let mut cases: Vec<BunCase> = Vec::new();
    loop {
        match reader.read_event().map_err(|_| invalid_xml())? {
            Event::Start(node) => {
                let attrs = attributes(&node)?;
                let collecting = matches!(
                    stack.last(),
                    None | Some(Element::Suite { .. } | Element::Suites)
                );
                let element = match (node.name().as_ref(), collecting) {
                    (b"testsuites", true) => Element::Suites,
                    (b"testsuite", true) => {
                        let describe = suites > 0;
                        suites += 1;
                        if describe {
                            describes.push(attrs.get("name").cloned().unwrap_or_default());
                        }
                        Element::Suite { describe }
                    }
                    (b"testcase", true) => {
                        let index = report_case(root, &attrs, &describes).map(|case| {
                            cases.push(case);
                            cases.len() - 1
                        });
                        Element::Case(index)
                    }
                    (tag, _) => {
                        if let Some(Element::Case(Some(index))) = stack.last() {
                            let state = &mut cases[*index].state;
                            if matches!(tag, b"failure" | b"error") {
                                *state = CachedTestState::Failed;
                            } else if tag == b"skipped" && *state == CachedTestState::Passed {
                                *state = CachedTestState::Skipped;
                            }
                        }
                        Element::Other
                    }
                };
                stack.push(element);
            }
            Event::End(_) => {
                if let Element::Suite { describe } = stack.pop().ok_or_else(invalid_xml)? {
                    suites -= 1;
                    if describe {
                        describes.pop();
                    }
                }
            }
            Event::Eof if stack.is_empty() => return Ok(cases),
            Event::Eof => return Err(invalid_xml()),
            _ => {}
        }
    }
}

static SOURCE: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^SF:([^\r\n]+)\r?$").unwrap());
static COUNTS: LazyLock<Regex> = LazyLock::new(|| Regex::new(r"(?m)^DA:[0-9]+,([0-9]+)").unwrap());
static RECORD_END: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^end_of_record\r?$").unwrap());

pub fn parse_bun_lcov(root: &str, lcov: &str) -> Vec<String> {
    sorted_unique(RECORD_END.split(lcov).filter_map(|record| {
        let source = SOURCE.captures(record)?.get(1)?.as_str();
        let covered = COUNTS
            .captures_iter(record)
            .any(|hit| hit[1].bytes().any(|digit| digit != b'0'));
        if !covered {
            return None;
        }
        project_relative(root, &resolve_path(root, source))
    }))
}
