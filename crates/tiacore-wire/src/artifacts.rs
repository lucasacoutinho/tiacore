use std::collections::HashSet;

use chrono::{DateTime, Timelike};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    canonical::canonical_json_string,
    decode::{self, Object, SafeInteger},
    runtime_graph::BaselineSource,
};

pub const TIA_ARTIFACT_ATTESTATION_VERSION: u8 = 1;
pub const TIA_ARTIFACT_MANIFEST_VERSION: u8 = 1;
pub const MAX_ARTIFACT_ARCHIVE_BYTES: u64 = 25 * 1024 * 1024;
pub const MAX_ARTIFACT_GRAPH_BYTES: u64 = 20 * 1024 * 1024;
pub const MAX_MANIFEST_BYTES: u64 = 1024 * 1024;
pub const MAX_ARTIFACT_LIST: usize = 100;
pub const MAX_ARTIFACT_TEXT: usize = 8_192;

pub fn is_valid_key_id(value: &str) -> bool {
    (1..=512).contains(&value.len())
        && value.bytes().all(|byte| {
            byte.is_ascii_alphanumeric() || matches!(byte, b'.' | b'_' | b':' | b'@' | b'/' | b'-')
        })
}

pub fn is_artifact_identifier(value: &Value) -> bool {
    match value {
        Value::String(value) => text(value),
        Value::Number(_) => SafeInteger::deserialize(value).is_ok(),
        _ => false,
    }
}

#[derive(Clone, Debug, Deserialize, Eq, Hash, PartialEq, Serialize)]
#[serde(untagged)]
pub enum TiaArtifactId {
    Int(#[serde(deserialize_with = "decode::safe_integer")] i64),
    Str(String),
}

impl TiaArtifactId {
    fn is_valid(&self) -> bool {
        match self {
            Self::Int(_) => true,
            Self::Str(value) => text(value),
        }
    }
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(deny_unknown_fields)]
pub struct TiaArtifactBaseline {
    pub sha: String,
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub source: Option<BaselineSource>,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaArtifactLineage {
    #[serde(deserialize_with = "decode::object")]
    pub baseline: TiaArtifactBaseline,
    pub parents: Vec<TiaArtifactId>,
    pub produced_at: String,
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub producer: Option<String>,
    pub run_id: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaArtifactClaimV1 {
    pub expires_at: String,
    pub fingerprint: String,
    pub graph_sha256: String,
    pub issued_at: String,
    #[serde(deserialize_with = "decode::object")]
    pub lineage: TiaArtifactLineage,
    pub promoted: bool,
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub runner: Option<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, Eq, PartialEq, Serialize)]
pub enum AttestationAlgorithm {
    Ed25519,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaArtifactAttestationV1 {
    pub algorithm: AttestationAlgorithm,
    #[serde(deserialize_with = "decode::object")]
    pub claim: TiaArtifactClaimV1,
    pub key_id: String,
    pub signature: String,
    #[serde(deserialize_with = "decode::version::<TIA_ARTIFACT_ATTESTATION_VERSION, _>")]
    pub version: u8,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct UnsignedAttestationV1 {
    pub algorithm: AttestationAlgorithm,
    #[serde(deserialize_with = "decode::object")]
    pub claim: TiaArtifactClaimV1,
    pub key_id: String,
    #[serde(deserialize_with = "decode::version::<TIA_ARTIFACT_ATTESTATION_VERSION, _>")]
    pub version: u8,
}

impl From<TiaArtifactAttestationV1> for UnsignedAttestationV1 {
    fn from(attestation: TiaArtifactAttestationV1) -> Self {
        Self {
            algorithm: attestation.algorithm,
            claim: attestation.claim,
            key_id: attestation.key_id,
            version: attestation.version,
        }
    }
}

/// A manifest entry as read by a consumer. Only `id` and `url` are required.
#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct ManifestEntryV1 {
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub fingerprint: Option<String>,
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub group: Option<TiaArtifactId>,
    pub id: TiaArtifactId,
    #[serde(
        default,
        deserialize_with = "decode::optional_object",
        skip_serializing_if = "Option::is_none"
    )]
    pub lineage: Option<TiaArtifactLineage>,
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub promoted: Option<bool>,
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub runner: Option<String>,
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub sha256: Option<String>,
    #[serde(
        default,
        deserialize_with = "archive_size",
        skip_serializing_if = "Option::is_none"
    )]
    pub size: Option<u64>,
    pub url: String,
}

#[derive(Clone, Debug, Deserialize, Eq, PartialEq, Serialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct TiaArtifactManifestV1 {
    #[serde(deserialize_with = "decode::objects")]
    pub artifacts: Vec<ManifestEntryV1>,
    #[serde(
        default,
        deserialize_with = "decode::present",
        skip_serializing_if = "Option::is_none"
    )]
    pub generated_at: Option<String>,
    #[serde(deserialize_with = "decode::version::<TIA_ARTIFACT_MANIFEST_VERSION, _>")]
    pub version: u8,
}

fn archive_size<'de, D: serde::Deserializer<'de>>(
    deserializer: D,
) -> Result<Option<u64>, D::Error> {
    let value = u64::try_from(decode::safe_integer(deserializer)?)
        .ok()
        .filter(|size| *size <= MAX_ARTIFACT_ARCHIVE_BYTES)
        .ok_or_else(|| serde::de::Error::custom("artifact size is outside the archive limit"))?;
    Ok(Some(value))
}

fn text(value: &str) -> bool {
    !value.is_empty() && value.encode_utf16().count() <= MAX_ARTIFACT_TEXT
}

fn timestamp(value: &str) -> bool {
    DateTime::parse_from_rfc3339(value).is_ok_and(|date| date.nanosecond() < 1_000_000_000)
}

fn digest(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

fn signature(value: &str) -> bool {
    value.len() == 86
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-'))
}

fn valid_lineage(lineage: &TiaArtifactLineage) -> bool {
    lineage.parents.len() <= MAX_ARTIFACT_LIST
        && text(&lineage.baseline.sha)
        && text(&lineage.run_id)
        && lineage.producer.as_deref().is_none_or(text)
        && timestamp(&lineage.produced_at)
        && {
            let mut parents = HashSet::with_capacity(lineage.parents.len());
            lineage
                .parents
                .iter()
                .all(|parent| parent.is_valid() && parents.insert(parent))
        }
}

pub fn parse_artifact_attestation(value: &Value) -> Option<TiaArtifactAttestationV1> {
    let Object(attestation) = Object::<TiaArtifactAttestationV1>::deserialize(value).ok()?;
    let claim = &attestation.claim;
    (is_valid_key_id(&attestation.key_id)
        && signature(&attestation.signature)
        && timestamp(&claim.expires_at)
        && text(&claim.fingerprint)
        && digest(&claim.graph_sha256)
        && timestamp(&claim.issued_at)
        && claim.runner.as_deref().is_none_or(text)
        && valid_lineage(&claim.lineage))
    .then_some(attestation)
}

fn valid_entry(entry: &ManifestEntryV1) -> bool {
    entry.id.is_valid()
        && text(&entry.url)
        && entry.fingerprint.as_deref().is_none_or(text)
        && entry.group.as_ref().is_none_or(TiaArtifactId::is_valid)
        && entry.lineage.as_ref().is_none_or(valid_lineage)
        && entry.runner.as_deref().is_none_or(text)
        && entry.sha256.as_deref().is_none_or(digest)
}

pub fn parse_artifact_manifest(value: &Value) -> Option<TiaArtifactManifestV1> {
    let Object(manifest) = Object::<TiaArtifactManifestV1>::deserialize(value).ok()?;
    (manifest.artifacts.len() <= MAX_ARTIFACT_LIST
        && manifest.generated_at.as_deref().is_none_or(timestamp)
        && manifest.artifacts.iter().all(valid_entry))
    .then_some(manifest)
}

/// The compact canonical JSON covered by an attestation's signature.
pub fn attestation_payload(unsigned: &UnsignedAttestationV1) -> String {
    canonical_json_string(
        &serde_json::to_value(unsigned).expect("an unsigned attestation is JSON data"),
    )
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    const ISSUED_AT: &str = "2026-07-31T20:00:00.000Z";
    const EXPIRES_AT: &str = "2026-08-07T20:00:00.000Z";

    fn lineage() -> Value {
        json!({
            "baseline": {"sha": "source-revision", "source": "git"},
            "parents": ["\u{e000}", "😀", 7, "7"],
            "producedAt": ISSUED_AT,
            "runId": "pipeline-42"
        })
    }

    fn attestation() -> Value {
        json!({
            "algorithm": "Ed25519",
            "claim": {
                "expiresAt": EXPIRES_AT,
                "fingerprint": "structural-fingerprint",
                "graphSha256": "a".repeat(64),
                "issuedAt": ISSUED_AT,
                "lineage": lineage(),
                "promoted": true,
                "runner": "node"
            },
            "keyId": "root/release@2026:_-.",
            "signature": "_-".repeat(43),
            "version": 1
        })
    }

    fn manifest() -> Value {
        json!({
            "artifacts": [{
                "id": 1,
                "url": "graph.zip",
                "fingerprint": "f",
                "group": "group",
                "lineage": lineage(),
                "promoted": true,
                "runner": "node",
                "sha256": "a".repeat(64),
                "size": MAX_ARTIFACT_ARCHIVE_BYTES,
            }],
            "generatedAt": ISSUED_AT,
            "version": 1
        })
    }

    #[test]
    fn parses_attestation_with_typed_ids_and_stable_wire_names() {
        let value = attestation();
        let parsed = parse_artifact_attestation(&value).unwrap();
        assert_eq!(parsed.algorithm, AttestationAlgorithm::Ed25519);
        assert_eq!(parsed.claim.lineage.parents[2], TiaArtifactId::Int(7));
        assert_eq!(
            parsed.claim.lineage.parents[3],
            TiaArtifactId::Str("7".into())
        );
        assert_eq!(serde_json::to_value(parsed).unwrap(), value);

        let mut value = value;
        value["claim"]["lineage"]["parents"] = json!((0..MAX_ARTIFACT_LIST).collect::<Vec<_>>());
        value["claim"]["fingerprint"] = json!("😀".repeat(MAX_ARTIFACT_TEXT / 2));
        value["claim"]["issuedAt"] = json!("2026-08-01T00:30:00+04:30");
        assert!(parse_artifact_attestation(&value).is_some());
    }

    #[test]
    fn attestation_rejects_bad_claims_baselines_and_signatures() {
        for (pointer, replacement) in [
            ("/version", json!(2)),
            ("/algorithm", json!("RSA")),
            ("/signature", json!("x".repeat(85))),
            ("/signature", json!(format!("{}=", "x".repeat(85)))),
            ("/keyId", json!("invalid key")),
            ("/claim", json!([])),
            (
                "/claim/fingerprint",
                json!("😀".repeat(MAX_ARTIFACT_TEXT / 2 + 1)),
            ),
            ("/claim/graphSha256", json!("F".repeat(64))),
            ("/claim/graphSha256", json!("1".repeat(63))),
            ("/claim/issuedAt", json!("2026-13-01T00:00:00Z")),
            ("/claim/expiresAt", json!("not-a-date")),
            ("/claim/promoted", json!(1)),
            ("/claim/runner", Value::Null),
            ("/claim/runner", json!("")),
            ("/claim/lineage/producedAt", json!("2026-07-01T25:00:00Z")),
            ("/claim/lineage/baseline/source", json!("hg")),
            ("/claim/lineage/baseline/sha", json!("")),
            ("/claim/lineage/parents", json!([7, 7.0])),
            ("/claim/lineage/parents", json!(["duplicate", "duplicate"])),
            ("/claim/lineage/parents", json!([1.5])),
            ("/claim/lineage/parents", json!([9_007_199_254_740_992_i64])),
            (
                "/claim/lineage/parents",
                json!((0..=MAX_ARTIFACT_LIST).collect::<Vec<_>>()),
            ),
            ("/claim/lineage/runId", json!("")),
        ] {
            let mut value = attestation();
            *value.pointer_mut(pointer).unwrap() = replacement;
            assert!(parse_artifact_attestation(&value).is_none(), "{pointer}");
        }
        for pointer in ["", "/claim", "/claim/lineage", "/claim/lineage/baseline"] {
            let mut value = attestation();
            value.pointer_mut(pointer).unwrap()["extra"] = json!(true);
            assert!(parse_artifact_attestation(&value).is_none(), "{pointer}");
        }
    }

    #[test]
    fn manifest_accepts_lean_and_full_entries_and_matches_bounds() {
        let value = manifest();
        let parsed = parse_artifact_manifest(&value).unwrap();
        assert_eq!(parsed.artifacts[0].size, Some(MAX_ARTIFACT_ARCHIVE_BYTES));
        assert_eq!(serde_json::to_value(parsed).unwrap(), value);
        let minimal = json!({"artifacts": [{"id": "a", "url": "graph.zip"}], "version": 1});
        let parsed = parse_artifact_manifest(&minimal).unwrap();
        assert!(parsed.generated_at.is_none());
        assert_eq!(serde_json::to_value(parsed).unwrap(), minimal);
        assert!(parse_artifact_manifest(&json!({"artifacts": [], "version": 1})).is_some());

        let entries: Vec<_> = (0..MAX_ARTIFACT_LIST)
            .map(|id| json!({"id": id, "url": "graph.zip", "size": 0.0}))
            .collect();
        let parsed = parse_artifact_manifest(&json!({"artifacts": entries, "version": 1})).unwrap();
        assert_eq!(parsed.artifacts.len(), MAX_ARTIFACT_LIST);
        assert_eq!(parsed.artifacts[0].size, Some(0));
    }

    #[test]
    fn manifest_rejects_bad_metadata_extra_keys_and_bad_sizes() {
        for (pointer, replacement) in [
            ("/version", json!(2)),
            ("/generatedAt", json!("yesterday")),
            ("/generatedAt", Value::Null),
            ("/artifacts", json!({"id": 1, "url": "graph.zip"})),
            (
                "/artifacts",
                json!(vec![
                    json!({"id": 1, "url": "graph.zip"});
                    MAX_ARTIFACT_LIST + 1
                ]),
            ),
            ("/artifacts/0/id", json!("")),
            ("/artifacts/0/id", json!(-9_007_199_254_740_992_i64)),
            ("/artifacts/0/group", json!(false)),
            ("/artifacts/0/fingerprint", json!("")),
            ("/artifacts/0/lineage", Value::Null),
            ("/artifacts/0/lineage/parents", json!([1, 1])),
            ("/artifacts/0/promoted", json!("true")),
            (
                "/artifacts/0/runner",
                json!("😀".repeat(MAX_ARTIFACT_TEXT / 2 + 1)),
            ),
            ("/artifacts/0/sha256", json!("F".repeat(64))),
            ("/artifacts/0/size", Value::Null),
            ("/artifacts/0/size", json!(-1)),
            ("/artifacts/0/size", json!(0.5)),
            ("/artifacts/0/size", json!(MAX_ARTIFACT_ARCHIVE_BYTES + 1)),
            ("/artifacts/0/url", json!("")),
        ] {
            let mut value = manifest();
            *value.pointer_mut(pointer).unwrap() = replacement;
            assert!(parse_artifact_manifest(&value).is_none(), "{pointer}");
        }
        for pointer in ["", "/artifacts/0", "/artifacts/0/lineage/baseline"] {
            let mut value = manifest();
            value.pointer_mut(pointer).unwrap()["extra"] = Value::Null;
            assert!(parse_artifact_manifest(&value).is_none(), "{pointer}");
        }
        for field in ["id", "url"] {
            let mut value = manifest();
            value["artifacts"][0]
                .as_object_mut()
                .unwrap()
                .shift_remove(field);
            assert!(parse_artifact_manifest(&value).is_none(), "{field}");
        }
    }

    #[test]
    fn signing_payload_is_compact_canonical_json_without_signature() {
        let unsigned = parse_artifact_attestation(&attestation()).unwrap().into();
        let expected = concat!(
            r#"{"algorithm":"Ed25519","claim":{"expiresAt":"2026-08-07T20:00:00.000Z","#,
            r#""fingerprint":"structural-fingerprint","#,
            r#""graphSha256":"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa","#,
            r#""issuedAt":"2026-07-31T20:00:00.000Z","lineage":{"baseline":{"sha":"source-revision","source":"git"},"#,
            r#""parents":["","😀",7,"7"],"producedAt":"2026-07-31T20:00:00.000Z","runId":"pipeline-42"},"#,
            r#""promoted":true,"runner":"node"},"keyId":"root/release@2026:_-.","version":1}"#,
        );
        assert_eq!(
            attestation_payload(&unsigned).as_bytes(),
            expected.as_bytes()
        );
    }

    #[test]
    fn identifier_helpers_match_wire_character_and_number_limits() {
        assert!(is_valid_key_id("a0._:@/-"));
        assert!(is_valid_key_id(&"x".repeat(512)));
        for value in ["", "x+y", "a\n", "é", &"x".repeat(513)] {
            assert!(!is_valid_key_id(value), "{value}");
        }
        for value in [
            json!(0.0),
            json!(-9_007_199_254_740_991_i64),
            json!(" "),
            json!("😀".repeat(4096)),
        ] {
            assert!(is_artifact_identifier(&value));
        }
        for value in [
            Value::Null,
            json!(false),
            json!(2.5),
            json!(9_007_199_254_740_992_i64),
            json!(""),
            json!("😀".repeat(4097)),
        ] {
            assert!(!is_artifact_identifier(&value));
        }
    }
}
