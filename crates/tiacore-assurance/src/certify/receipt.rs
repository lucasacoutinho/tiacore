use std::collections::HashMap;

use tiacore_wire::{
    conformance::{
        TiaAdapterCertification, TiaAdapterCertificationReceipt, TiaAdapterEnvironment,
        TiaAdapterScenarioEvidence, TiaAdapterScenarioResult, TiaExecutableCertificationOptions,
        TiaExecutableScenario, TIA_ADAPTER_CONFORMANCE_VERSION,
    },
    protocol::TIA_PROTOCOL_VERSION,
    TiaError,
};

use crate::{invalid, timestamp};

use super::spec::ScenarioCatalog;

pub(super) fn scenario_result(
    scenario: &TiaExecutableScenario,
    duration_ms: f64,
    passed: bool,
) -> TiaAdapterScenarioResult {
    let command = std::iter::once(scenario.command.as_str())
        .chain(scenario.arguments.iter().flatten().map(String::as_str))
        .collect::<Vec<_>>()
        .join(" ");
    TiaAdapterScenarioResult {
        evidence: TiaAdapterScenarioEvidence {
            assertions: scenario.assertions.unwrap_or(1.0),
            command: Some(command),
            duration_ms: Some((duration_ms * 100.0).round() / 100.0),
            fixture: scenario.fixture.clone(),
        },
        id: scenario.id.clone(),
        passed,
    }
}

pub(super) fn receipt_of(
    options: &TiaExecutableCertificationOptions,
    scenarios: Vec<TiaAdapterScenarioResult>,
) -> TiaAdapterCertificationReceipt {
    use std::env::consts::{ARCH, OS};
    let architecture = match ARCH {
        "x86_64" => "x64",
        "x86" => "ia32",
        "aarch64" => "arm64",
        "powerpc64" => "ppc64",
        other => other,
    };
    let operating_system = match OS {
        "macos" => "darwin",
        "windows" => "win32",
        other => other,
    };
    TiaAdapterCertificationReceipt {
        adapter: options.adapter.clone(),
        capability_level: options.capability_level,
        contract_version: TIA_ADAPTER_CONFORMANCE_VERSION,
        environment: TiaAdapterEnvironment {
            architecture: architecture.into(),
            operating_system: operating_system.into(),
        },
        features: options.features.clone().unwrap_or_default(),
        generated_at: timestamp(),
        protocol_version: TIA_PROTOCOL_VERSION,
        runner: options.runner.clone(),
        scenarios,
        selection_granularity: options.selection_granularity,
        source_revision: options.source_revision.clone(),
    }
}

pub(super) fn judge_receipt(
    receipt: TiaAdapterCertificationReceipt,
    catalog: &ScenarioCatalog,
) -> Result<TiaAdapterCertification, TiaError> {
    let required = catalog.required_ids(receipt.capability_level, &receipt.features);
    let results: HashMap<_, _> = receipt
        .scenarios
        .iter()
        .map(|scenario| (scenario.id.as_str(), scenario))
        .collect();
    let missing: Vec<_> = required
        .iter()
        .map(String::as_str)
        .filter(|id| !results.contains_key(id))
        .collect();
    if !missing.is_empty() {
        return Err(invalid(format!(
            "TIA adapter certification is missing scenarios: {}",
            missing.join(", ")
        )));
    }
    let failed: Vec<_> = required
        .iter()
        .map(String::as_str)
        .filter(|id| !results[id].passed)
        .collect();
    if !failed.is_empty() {
        return Err(invalid(format!(
            "TIA adapter certification failed scenarios: {}",
            failed.join(", ")
        )));
    }
    for id in &required {
        if results[id.as_str()].evidence.assertions < 1.0 {
            return Err(invalid(format!(
                "TIA adapter certification scenario {id} has no assertions"
            )));
        }
    }
    Ok(TiaAdapterCertification {
        adapter: receipt.adapter,
        capability_level: receipt.capability_level,
        features: receipt.features,
        passed_scenarios: required.len(),
        required_scenarios: required,
        runner: format!("{}@{}", receipt.runner.name, receipt.runner.version),
        source_revision: receipt.source_revision,
    })
}
