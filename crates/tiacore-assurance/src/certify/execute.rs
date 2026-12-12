use std::{
    collections::BTreeMap,
    ffi::OsString,
    path::Path,
    sync::LazyLock,
    time::{Duration, Instant},
};

use regex::Regex;
use serde_json::Value;
use tiacore_wire::{
    conformance::{
        TiaAdapterCertificationReceipt, TiaExecutableCertificationOptions, TiaExecutableScenario,
    },
    protocol::{parse_impact_graph, TiaImpactGraph, TiaImpactPlan},
    TiaError,
};

use crate::{
    invalid, io_error, milliseconds,
    process::{self, Capture},
    trim_text, write_json,
};

use super::{
    parse::validate_receipt,
    receipt::{receipt_of, scenario_result},
    spec::{load_scenario_catalog, ScenarioCatalog, ScenarioInput},
};

const MAX_OUTPUT_BYTES: usize = 1024 * 1024;
const MAX_TIMEOUT_MS: f64 = 600_000.0;
const LAST_LINE_LENGTH: usize = 160;
pub const TIA_CERTIFICATION_SCENARIO_ENV: &str = "TIA_CERTIFICATION_SCENARIO";
pub const TIA_CERTIFICATION_SCENARIO_PATH_ENV: &str = "TIA_CERTIFICATION_SCENARIO_PATH";
pub const TIA_CERTIFICATION_FIXTURE_ENV: &str = "TIA_CERTIFICATION_FIXTURE";
static CONTROL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\x1b\[[\d;?]*[a-z]|[\x00-\x1f\x7f]").expect("control-character regex")
});

#[derive(Debug)]
pub struct CertificationRun {
    pub diagnoses: BTreeMap<String, String>,
    pub receipt: TiaAdapterCertificationReceipt,
}

fn timeout(scenario: &TiaExecutableScenario) -> Result<Duration, TiaError> {
    let ms = scenario.timeout_ms.unwrap_or(60_000.0);
    if ms.fract() != 0.0 || !(1.0..=MAX_TIMEOUT_MS).contains(&ms) {
        return Err(invalid(format!(
            "invalid timeout for certification scenario {}",
            scenario.id
        )));
    }
    Ok(Duration::from_millis(ms as u64))
}

fn diagnosis(outcome: &Capture, timeout: Duration) -> String {
    let reason = if outcome.timed_out {
        format!("timed out after {} ms", timeout.as_millis())
    } else if outcome.overflowed {
        format!("wrote more than {MAX_OUTPUT_BYTES} bytes of output")
    } else if let Some(code) = outcome.status.and_then(|status| status.code()) {
        format!("exited with code {code}")
    } else {
        "ended without an exit code".into()
    };
    for bytes in [&outcome.stderr, &outcome.stdout] {
        let output = String::from_utf8_lossy(bytes);
        for line in output.lines().rev() {
            let sanitized = CONTROL.replace_all(
                line,
                |capture: &regex::Captures<'_>| {
                    if capture[0].len() > 1 {
                        ""
                    } else {
                        " "
                    }
                },
            );
            let clean = trim_text(&sanitized);
            if !clean.is_empty() {
                let mut line = clean.to_owned();
                if line.encode_utf16().count() > LAST_LINE_LENGTH {
                    line = String::from_utf16_lossy(
                        &line
                            .encode_utf16()
                            .take(LAST_LINE_LENGTH - 3)
                            .collect::<Vec<_>>(),
                    );
                    line.push_str("...");
                }
                return format!("{reason}: {line}");
            }
        }
    }
    reason
}

struct Prepared<'a> {
    scenario: &'a TiaExecutableScenario,
    timeout: Duration,
    input: ScenarioInput,
    expected_graph: Option<TiaImpactGraph>,
    expected_plan: TiaImpactPlan,
}

impl Prepared<'_> {
    fn validate_output(&self, output: &[u8]) -> Result<(), TiaError> {
        let response: Value = serde_json::from_slice(output).map_err(|error| {
            invalid(format!("adapter did not emit JSON graph and plan: {error}"))
        })?;
        let graph = parse_impact_graph(&response["graph"])?;
        if self
            .expected_graph
            .as_ref()
            .is_some_and(|expected| graph != *expected)
        {
            return Err(invalid(
                "emitted impact graph differs from the scenario graph",
            ));
        }
        let plan_value = &response["plan"];
        if !plan_value.is_object() {
            return Err(invalid("adapter did not emit a plan object"));
        }
        let plan: TiaImpactPlan = serde_json::from_value(plan_value.clone())
            .map_err(|error| invalid(format!("invalid emitted impact plan: {error}")))?;
        if plan != self.expected_plan {
            return Err(invalid(format!(
                "emitted impact plan differs from the engine plan (expected {:?}, selected {:?})",
                self.expected_plan.mode, self.expected_plan.selected
            )));
        }
        Ok(())
    }
}

fn prepare<'a>(
    options: &'a TiaExecutableCertificationOptions,
    catalog: &ScenarioCatalog,
) -> Result<Vec<Prepared<'a>>, TiaError> {
    for scenario in &options.scenarios {
        if trim_text(&scenario.command).is_empty() {
            return Err(invalid(format!(
                "certification scenario {} command cannot be empty",
                scenario.id
            )));
        }
        if scenario.assertions.is_some_and(|count| {
            count.fract() != 0.0 || !(0.0..=9_007_199_254_740_991.0).contains(&count)
        }) {
            return Err(invalid(format!(
                "invalid assertion count for certification scenario {}",
                scenario.id
            )));
        }
    }
    validate_receipt(
        &receipt_of(
            options,
            options
                .scenarios
                .iter()
                .map(|scenario| scenario_result(scenario, 0.0, false))
                .collect(),
        ),
        catalog,
    )?;
    options
        .scenarios
        .iter()
        .map(|scenario| {
            let timeout = timeout(scenario)?;
            let mut input = catalog
                .scenarios()
                .iter()
                .find(|definition| definition.id == scenario.id)
                .expect("receipt validation checked every scenario id")
                .planner_input();
            let expected_graph = input
                .expected_graph
                .take()
                .as_ref()
                .map(parse_impact_graph)
                .transpose()?;
            let expected_plan = input.plan()?;
            Ok(Prepared {
                scenario,
                timeout,
                input,
                expected_graph,
                expected_plan,
            })
        })
        .collect()
}

pub fn run_certification(
    options: &TiaExecutableCertificationOptions,
) -> Result<CertificationRun, TiaError> {
    run_certification_with_catalog(options, &load_scenario_catalog(None)?)
}

/// Certifies the fixture process outcome for the JavaScript 1.x and 2.x API.
pub fn certify_process_outcomes(
    options: &TiaExecutableCertificationOptions,
) -> Result<TiaAdapterCertificationReceipt, TiaError> {
    let timeouts = options
        .scenarios
        .iter()
        .map(timeout)
        .collect::<Result<Vec<_>, _>>()?;
    let root = std::path::absolute(options.root.as_deref().unwrap_or(".")).map_err(io_error)?;
    let mut results = Vec::with_capacity(timeouts.len());
    for (scenario, timeout) in options.scenarios.iter().zip(timeouts) {
        let command = process::command(
            &scenario.command,
            scenario.arguments.as_deref().unwrap_or_default(),
            &root.join(scenario.cwd.as_deref().unwrap_or(".")),
            scenario
                .environment
                .iter()
                .flatten()
                .map(|(key, value)| (key, Some(value))),
        );
        let started = Instant::now();
        let outcome = process::capture(command, timeout, MAX_OUTPUT_BYTES)
            .map_err(|error| process::spawn_error(&scenario.command, error))?;
        results.push(scenario_result(
            scenario,
            milliseconds(started.elapsed()),
            outcome.passed(),
        ));
    }
    Ok(receipt_of(options, results))
}

pub fn run_certification_with_catalog(
    options: &TiaExecutableCertificationOptions,
    catalog: &ScenarioCatalog,
) -> Result<CertificationRun, TiaError> {
    let prepared = prepare(options, catalog)?;
    let root = std::path::absolute(options.root.as_deref().unwrap_or(".")).map_err(io_error)?;
    let directory = tempfile::tempdir().map_err(io_error)?;
    let mut scenarios = Vec::with_capacity(prepared.len());
    let mut diagnoses = BTreeMap::new();
    for (index, prepared) in prepared.into_iter().enumerate() {
        let scenario = prepared.scenario;
        let input_path = directory.path().join(format!("{index}.json"));
        write_json(&input_path, &prepared.input)?;
        let cwd = root.join(scenario.cwd.as_deref().unwrap_or("."));
        let mut environment: BTreeMap<String, OsString> = scenario
            .environment
            .iter()
            .flatten()
            .map(|(key, value)| (key.clone(), OsString::from(value)))
            .collect();
        environment.extend([
            (
                TIA_CERTIFICATION_SCENARIO_ENV.into(),
                scenario.id.as_str().into(),
            ),
            (
                TIA_CERTIFICATION_SCENARIO_PATH_ENV.into(),
                input_path.into_os_string(),
            ),
            (
                TIA_CERTIFICATION_FIXTURE_ENV.into(),
                scenario.fixture.as_str().into(),
            ),
        ]);
        let command = process::command(
            &scenario.command,
            scenario.arguments.as_deref().unwrap_or_default(),
            &cwd,
            environment.iter().map(|(key, value)| (key, Some(value))),
        );
        let started = Instant::now();
        let outcome = process::capture(command, prepared.timeout, MAX_OUTPUT_BYTES)
            .map_err(|error| process::spawn_error(&scenario.command, error))?;
        let duration = milliseconds(started.elapsed());
        let failure = if outcome.passed() {
            prepared
                .validate_output(&outcome.stdout)
                .err()
                .map(|error| error.to_string())
        } else {
            Some(diagnosis(&outcome, prepared.timeout))
        };
        scenarios.push(scenario_result(scenario, duration, failure.is_none()));
        if let Some(failure) = failure {
            diagnoses.insert(scenario.id.clone(), failure);
        }
    }
    Ok(CertificationRun {
        diagnoses,
        receipt: receipt_of(options, scenarios),
    })
}

pub fn check_certification(options: &TiaExecutableCertificationOptions) -> Result<(), TiaError> {
    prepare(options, &load_scenario_catalog(None)?).map(|_| ())
}

pub fn write_certification_receipt(
    path: &Path,
    receipt: &TiaAdapterCertificationReceipt,
) -> Result<(), TiaError> {
    write_json(path, receipt)
}
