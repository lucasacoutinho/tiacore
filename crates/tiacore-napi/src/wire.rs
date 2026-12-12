use napi::{bindgen_prelude::Buffer, Result};
use napi_derive::napi;
use serde_json::{json, Value};
use tiacore_wire::{
    artifacts::{self, UnsignedAttestationV1},
    canonical,
    conformance::TIA_ADAPTER_CONFORMANCE_VERSION,
    protocol::{self, TIA_PROTOCOL_LIMITS, TIA_PROTOCOL_VERSION},
    runtime_graph::{self, GRAPH_SCHEMA_VERSION},
    verification::{TIA_VERIFICATION_RECEIPT_VERSION, TIA_VERIFICATION_SNAPSHOT_VERSION},
};

use crate::{decode, encode, encode_json, encode_optional, invalid, native_error};

#[napi]
pub fn parse_impact_graph(value: Value) -> Result<Value> {
    encode(protocol::parse_impact_graph(&value).map_err(native_error)?)
}

#[napi]
pub fn parse_impact_graph_json(json: String) -> Result<String> {
    let value: Value =
        serde_json::from_str(&json).map_err(|error| invalid(format!("impact graph: {error}")))?;
    encode_json(protocol::parse_impact_graph(&value).map_err(native_error)?)
}

#[napi]
pub fn decode_impact_graph_for_plan(value: Value) -> Result<Value> {
    encode(protocol::decode_impact_graph_for_plan(&value).map_err(native_error)?)
}

#[napi]
pub fn parse_artifact_envelope(value: Value) -> Result<Value> {
    encode(protocol::parse_artifact_envelope(&value).map_err(native_error)?)
}

#[napi]
pub fn canonical_graph(graph: Value) -> Result<Value> {
    let graph = protocol::parse_impact_graph(&graph).map_err(native_error)?;
    encode(canonical::canonical_graph(graph))
}

#[napi]
pub fn canonical_json_string(value: Value) -> String {
    canonical::canonical_json_string(&value)
}

#[napi(js_name = "sha256Hex")]
pub fn sha256_hex(data: Buffer) -> String {
    canonical::sha256_hex(&data)
}

#[napi]
pub fn is_runtime_graph_json(json: String) -> bool {
    serde_json::from_str(&json)
        .ok()
        .is_some_and(|value| runtime_graph::parse_runtime_graph(&value).is_some())
}

#[napi]
pub fn parse_artifact_attestation(value: Value) -> Result<Option<Value>> {
    encode_optional(artifacts::parse_artifact_attestation(&value))
}

#[napi]
pub fn parse_artifact_manifest(value: Value) -> Result<Option<Value>> {
    encode_optional(artifacts::parse_artifact_manifest(&value))
}

#[napi]
pub fn attestation_payload(unsigned: Value) -> Result<String> {
    let unsigned: UnsignedAttestationV1 = decode(unsigned, "unsigned artifact attestation")?;
    Ok(artifacts::attestation_payload(&unsigned))
}

#[napi]
pub fn protocol_constants() -> Value {
    json!({
        "VERSION": env!("CARGO_PKG_VERSION"),
        "GRAPH_SCHEMA_VERSION": GRAPH_SCHEMA_VERSION,
        "TIA_PROTOCOL_VERSION": TIA_PROTOCOL_VERSION,
        "TIA_ARTIFACT_ATTESTATION_VERSION": artifacts::TIA_ARTIFACT_ATTESTATION_VERSION,
        "TIA_ARTIFACT_MANIFEST_VERSION": artifacts::TIA_ARTIFACT_MANIFEST_VERSION,
        "TIA_VERIFICATION_SNAPSHOT_VERSION": TIA_VERIFICATION_SNAPSHOT_VERSION,
        "TIA_VERIFICATION_RECEIPT_VERSION": TIA_VERIFICATION_RECEIPT_VERSION,
        "TIA_ADAPTER_CONFORMANCE_VERSION": TIA_ADAPTER_CONFORMANCE_VERSION,
        "TIA_PROTOCOL_LIMITS": {
            "invalidators": TIA_PROTOCOL_LIMITS.invalidators,
            "knownSources": TIA_PROTOCOL_LIMITS.known_sources,
            "observations": TIA_PROTOCOL_LIMITS.observations,
            "pathLength": TIA_PROTOCOL_LIMITS.path_length,
            "relationsPerSuite": TIA_PROTOCOL_LIMITS.relations_per_suite,
            "stringLength": TIA_PROTOCOL_LIMITS.string_length,
            "suites": TIA_PROTOCOL_LIMITS.suites,
        },
    })
}
