use std::{
    sync::LazyLock,
    time::{Duration, Instant},
};

use chrono::{DateTime, SecondsFormat, Utc};
use regex::Regex;
use serde_json::{json, Value};
use tiacore_assurance::certify::{
    certify_adapter_receipt, parse_adapter_certification_receipt,
    TiaExecutableCertificationOptions, TiaExecutableScenario,
};
use tiacore_wire::{
    conformance::{
        TiaAdapterCertificationReceipt, TiaAdapterEnvironment, TiaAdapterScenarioEvidence,
        TiaAdapterScenarioResult, TIA_ADAPTER_CONFORMANCE_VERSION,
    },
    protocol::TIA_PROTOCOL_VERSION,
    TiaError,
};

use crate::{
    dispatch::{Action, Invocation},
    io::{invalid, platform, resolve},
    process::{capture, spawn_error, Capture},
    CliIo,
};

const OUTPUT_LIMIT: usize = 1024 * 1024;
static CONTROL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?i)\x1b\[[\d;?]*[a-z]|[\x00-\x1f\x7f]").expect("control-character regex")
});

pub(crate) fn run(args: &Invocation, io: &mut CliIo<'_>) -> Result<(), TiaError> {
    let output = args.get("output");
    if args.action() == Action::Adapter {
        let receipt = io.read_json(args.get("receipt").unwrap())?;
        return io.emit_json(&certify_adapter_receipt(&receipt)?, output);
    }

    // CLI specs have always certified the scenario process's exit status.
    // The native assurance execution API additionally requires graph/plan evidence.
    let spec = decode(io.read_json(args.get("spec").unwrap())?)?;
    let timeouts = spec
        .scenarios
        .iter()
        .map(timeout)
        .collect::<Result<Vec<_>, _>>()?;
    let mut receipt = receipt(&spec);
    validate_receipt(&json!(receipt))?;
    let root = io.path(spec.root.as_deref().unwrap_or("."));
    let mut diagnoses = Vec::new();
    for ((scenario, result), timeout) in spec
        .scenarios
        .iter()
        .zip(&mut receipt.scenarios)
        .zip(timeouts)
    {
        let mut command = io.command(
            &scenario.command,
            &resolve(&root, scenario.cwd.as_deref().unwrap_or(".")),
        );
        command.args(scenario.arguments.as_deref().unwrap_or_default());
        if let Some(env) = &scenario.environment {
            command.envs(env);
        }
        let start = Instant::now();
        let outcome = capture(command, timeout, OUTPUT_LIMIT)
            .map_err(|error| spawn_error(&scenario.command, error))?;
        result.evidence.duration_ms =
            Some((start.elapsed().as_secs_f64() * 100_000.0).round() / 100.0);
        result.passed = outcome.status.is_some_and(|status| status.success())
            && !outcome.timed_out
            && !outcome.overflowed;
        if !result.passed {
            diagnoses.push(format!("{} {}", scenario.id, diagnosis(&outcome, timeout)));
        }
    }
    receipt.generated_at = timestamp();
    io.emit_json(&receipt, output)?;
    if let Err(error) = certify_adapter_receipt(&json!(receipt)) {
        let message = if diagnoses.is_empty() {
            error.to_string()
        } else {
            format!("{error} ({})", diagnoses.join("; "))
        };
        return io.failed_receipt(&message, output);
    }
    Ok(())
}

fn decode(value: Value) -> Result<TiaExecutableCertificationOptions, TiaError> {
    if let Some(scenarios) = value["scenarios"].as_array() {
        for (index, scenario) in scenarios.iter().enumerate() {
            if scenario.get("assertions").is_some_and(|value| {
                !value.as_f64().is_some_and(|count| {
                    (0.0..=9_007_199_254_740_991.0).contains(&count) && count.fract() == 0.0
                })
            }) {
                return Err(invalid(format!("TIA certification specification scenarios[{index}].assertions Expected a nonnegative integer")));
            }
        }
    }
    serde_path_to_error::deserialize(value).map_err(|error| {
        invalid(format!(
            "TIA certification specification {} {}",
            error.path(),
            error.inner()
        ))
    })
}

fn timeout(scenario: &TiaExecutableScenario) -> Result<Duration, TiaError> {
    let ms = scenario.timeout_ms.unwrap_or(60_000.0);
    if !(1.0..=600_000.0).contains(&ms) || ms.fract() != 0.0 {
        return Err(invalid(format!(
            "invalid timeout for certification scenario {}",
            scenario.id
        )));
    }
    Ok(Duration::from_millis(ms as u64))
}

fn timestamp() -> String {
    DateTime::<Utc>::from(std::time::SystemTime::now()).to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn receipt(spec: &TiaExecutableCertificationOptions) -> TiaAdapterCertificationReceipt {
    let (os, architecture) = platform();
    let scenarios = spec
        .scenarios
        .iter()
        .map(|scenario| TiaAdapterScenarioResult {
            id: scenario.id.clone(),
            passed: false,
            evidence: TiaAdapterScenarioEvidence {
                assertions: scenario.assertions.unwrap_or(1.0),
                command: Some(
                    std::iter::once(scenario.command.as_str())
                        .chain(scenario.arguments.iter().flatten().map(String::as_str))
                        .collect::<Vec<_>>()
                        .join(" "),
                ),
                duration_ms: Some(0.0),
                fixture: scenario.fixture.clone(),
            },
        })
        .collect();
    TiaAdapterCertificationReceipt {
        adapter: spec.adapter.clone(),
        capability_level: spec.capability_level,
        contract_version: TIA_ADAPTER_CONFORMANCE_VERSION,
        environment: TiaAdapterEnvironment {
            architecture: architecture.into(),
            operating_system: os.into(),
        },
        features: spec.features.clone().unwrap_or_default(),
        generated_at: timestamp(),
        protocol_version: TIA_PROTOCOL_VERSION,
        runner: spec.runner.clone(),
        scenarios,
        selection_granularity: spec.selection_granularity,
        source_revision: spec.source_revision.clone(),
    }
}

fn validate_receipt(value: &Value) -> Result<(), TiaError> {
    parse_adapter_certification_receipt(value).map(|_| ()).map_err(|error| {
        if let Some(id) = error.to_string().strip_prefix("TIA adapter certification receipt is not a conformance scenario: ")
            && let Some(scenarios) = value["scenarios"].as_array()
            && let Some(index) = scenarios.iter().position(|scenario| scenario["id"] == id)
        {
            return invalid(format!("TIA adapter certification receipt scenarios[{index}].id is not a conformance scenario: {id}"));
        }
        error
    })
}

fn diagnosis(outcome: &Capture, timeout: Duration) -> String {
    let reason = if outcome.timed_out {
        format!("timed out after {} ms", timeout.as_millis())
    } else if outcome.overflowed {
        format!("wrote more than {OUTPUT_LIMIT} bytes of output")
    } else if let Some(code) = outcome.status.and_then(|status| status.code()) {
        format!("exited with code {code}")
    } else {
        "ended without an exit code".into()
    };
    for line in String::from_utf8_lossy(&outcome.output).lines().rev() {
        let clean = CONTROL.replace_all(
            line,
            |capture: &regex::Captures<'_>| {
                if capture[0].len() > 1 {
                    ""
                } else {
                    " "
                }
            },
        );
        let clean = clean.trim();
        if !clean.is_empty() {
            let last = if clean.encode_utf16().count() > 160 {
                format!(
                    "{}...",
                    String::from_utf16_lossy(&clean.encode_utf16().take(157).collect::<Vec<_>>())
                )
            } else {
                clean.into()
            };
            return format!("{reason}: {last}");
        }
    }
    reason
}
