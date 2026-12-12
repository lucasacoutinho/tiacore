use std::collections::HashSet;

use chrono::DateTime;
use serde::Deserialize;
use serde_json::Value;
use tiacore_core::canonical::cmp_utf16;
use tiacore_wire::{
    conformance::{
        TiaAdapterCapabilityLevel as Level, TiaAdapterCertification,
        TiaAdapterCertificationReceipt, TiaAdapterSelectionGranularity as Granularity,
        TIA_ADAPTER_CONFORMANCE_VERSION,
    },
    protocol::{TIA_PROTOCOL_LIMITS, TIA_PROTOCOL_VERSION},
    TiaError,
};

use crate::{invalid, trim_text};

use super::{
    receipt::judge_receipt,
    spec::{load_scenario_catalog, ScenarioCatalog},
};

fn malformed(message: impl std::fmt::Display) -> TiaError {
    invalid(format!("TIA adapter certification receipt {message}"))
}

fn text(value: &str, field: &str) -> Result<(), TiaError> {
    if trim_text(value).is_empty()
        || value.encode_utf16().count() > TIA_PROTOCOL_LIMITS.string_length
    {
        return Err(malformed(format!(
            "{field} must be nonempty and at most {} code units",
            TIA_PROTOCOL_LIMITS.string_length
        )));
    }
    Ok(())
}

fn nonnegative(value: f64, field: &str) -> Result<(), TiaError> {
    if !value.is_finite() || value < 0.0 {
        return Err(malformed(format!("{field} must be finite and nonnegative")));
    }
    Ok(())
}

pub(super) fn validate_receipt(
    receipt: &TiaAdapterCertificationReceipt,
    catalog: &ScenarioCatalog,
) -> Result<(), TiaError> {
    for (field, value) in [
        ("adapter", receipt.adapter.as_str()),
        ("architecture", &receipt.environment.architecture),
        ("operatingSystem", &receipt.environment.operating_system),
        ("generatedAt", &receipt.generated_at),
        ("runner.name", &receipt.runner.name),
        ("runner.version", &receipt.runner.version),
        ("sourceRevision", &receipt.source_revision),
    ] {
        text(value, field)?;
    }
    if receipt.contract_version != TIA_ADAPTER_CONFORMANCE_VERSION
        || receipt.protocol_version != TIA_PROTOCOL_VERSION
    {
        return Err(malformed("has an unsupported version"));
    }
    if DateTime::parse_from_rfc3339(&receipt.generated_at).is_err()
        && chrono::NaiveDate::parse_from_str(&receipt.generated_at, "%Y-%m-%d").is_err()
        && chrono::NaiveDateTime::parse_from_str(&receipt.generated_at, "%Y-%m-%dT%H:%M:%S%.f")
            .is_err()
    {
        return Err(malformed("generatedAt must be an ISO timestamp"));
    }
    match (receipt.capability_level, receipt.selection_granularity) {
        (Level::RuntimeTia, granularity) if granularity != Granularity::TestCase => {
            return Err(malformed(
                "runtime TIA certification requires test-case selection",
            ))
        }
        (Level::ObservedFileTia, granularity) if granularity != Granularity::TestFile => {
            return Err(malformed(
                "observed-file TIA certification requires test-file selection",
            ))
        }
        _ => {}
    }
    let mut features = HashSet::new();
    if !receipt
        .features
        .iter()
        .all(|feature| features.insert(feature))
    {
        return Err(malformed("features contains duplicate values"));
    }
    if receipt.scenarios.len() > catalog.scenarios().len() {
        return Err(malformed("has too many scenarios"));
    }
    let mut seen = HashSet::new();
    for scenario in &receipt.scenarios {
        text(&scenario.id, "scenario.id")?;
        if !catalog
            .scenarios()
            .iter()
            .any(|known| known.id == scenario.id)
        {
            return Err(malformed(format!(
                "is not a conformance scenario: {}",
                scenario.id
            )));
        }
        if !seen.insert(&scenario.id) {
            return Err(malformed("scenarios contains duplicate values"));
        }
        text(&scenario.evidence.fixture, "evidence.fixture")?;
        nonnegative(scenario.evidence.assertions, "evidence.assertions")?;
        if let Some(value) = &scenario.evidence.command {
            text(value, "evidence.command")?;
        }
        if let Some(value) = scenario.evidence.duration_ms {
            nonnegative(value, "evidence.durationMs")?;
        }
    }
    Ok(())
}

pub fn parse_adapter_certification_receipt_with_catalog(
    value: &Value,
    catalog: &ScenarioCatalog,
) -> Result<TiaAdapterCertificationReceipt, TiaError> {
    if !value.is_object()
        || !value["environment"].is_object()
        || !value["runner"].is_object()
        || !value["scenarios"].as_array().is_some_and(|items| {
            items.iter().all(|item| {
                let evidence = &item["evidence"];
                item.is_object()
                    && evidence.is_object()
                    && !["command", "durationMs"]
                        .into_iter()
                        .any(|key| evidence.get(key).is_some_and(Value::is_null))
            })
        })
    {
        return Err(malformed("has invalid objects or scenario evidence"));
    }
    let mut receipt = TiaAdapterCertificationReceipt::deserialize(value).map_err(malformed)?;
    validate_receipt(&receipt, catalog)?;
    receipt.features.sort_by_key(|feature| *feature as u8);
    receipt
        .scenarios
        .sort_by(|left, right| cmp_utf16(&left.id, &right.id));
    Ok(receipt)
}

pub fn parse_adapter_certification_receipt(
    value: &Value,
) -> Result<TiaAdapterCertificationReceipt, TiaError> {
    parse_adapter_certification_receipt_with_catalog(value, &load_scenario_catalog(None)?)
}

pub fn certify_adapter_receipt_with_catalog(
    value: &Value,
    catalog: &ScenarioCatalog,
) -> Result<TiaAdapterCertification, TiaError> {
    judge_receipt(
        parse_adapter_certification_receipt_with_catalog(value, catalog)?,
        catalog,
    )
}

pub fn certify_adapter_receipt(value: &Value) -> Result<TiaAdapterCertification, TiaError> {
    certify_adapter_receipt_with_catalog(value, &load_scenario_catalog(None)?)
}
