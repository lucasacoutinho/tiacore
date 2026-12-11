use std::io::{self, Write};

use serde::Serialize;
use serde_json::{ser::Formatter, Serializer, Value};
use sha2::{Digest, Sha256};
use tiacore_core::canonical::{cmp_utf16, sort_utf16};

use crate::protocol::{TiaDependencyObservation, TiaImpactGraph, TiaInvalidator};

/// Sorts object keys at every depth by UTF-16 code units, preserving array order.
pub fn canonical_json_value(value: &Value) -> Value {
    match value {
        Value::Object(object) => {
            let mut entries: Vec<_> = object.iter().collect();
            entries.sort_unstable_by(|(left, _), (right, _)| cmp_utf16(left, right));
            Value::Object(
                entries
                    .into_iter()
                    .map(|(key, item)| (key.clone(), canonical_json_value(item)))
                    .collect(),
            )
        }
        Value::Array(items) => Value::Array(items.iter().map(canonical_json_value).collect()),
        _ => value.clone(),
    }
}

/// Writes numbers with the same decimal representation as JSON.stringify.
struct JavaScriptNumbers;

impl Formatter for JavaScriptNumbers {
    fn write_f64<W: Write + ?Sized>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        writer.write_all(ryu_js::Buffer::new().format_finite(value).as_bytes())
    }

    fn write_i64<W: Write + ?Sized>(&mut self, writer: &mut W, value: i64) -> io::Result<()> {
        self.write_f64(writer, value as f64)
    }

    fn write_u64<W: Write + ?Sized>(&mut self, writer: &mut W, value: u64) -> io::Result<()> {
        self.write_f64(writer, value as f64)
    }
}

/// Returns the compact JSON encoding with object keys in UTF-16 order.
pub fn canonical_json_string(value: &Value) -> String {
    let mut bytes = Vec::new();
    let mut serializer = Serializer::with_formatter(&mut bytes, JavaScriptNumbers);
    canonical_json_value(value)
        .serialize(&mut serializer)
        .expect("serializing a JSON value to memory cannot fail");
    String::from_utf8(bytes).expect("JSON serialization produces UTF-8")
}

pub fn observation_key(observation: &TiaDependencyObservation) -> String {
    format!(
        "{}\0{}\0{}\0{}",
        observation.suite_id,
        observation.source,
        observation.kind.as_str(),
        observation.confidence.as_str()
    )
}

pub fn invalidator_key(invalidator: &TiaInvalidator) -> String {
    format!("{}\0{}", invalidator.pattern, invalidator.reason)
}

fn sort_by_wire_key<T>(values: Vec<T>, key: impl Fn(&T) -> String) -> Vec<T> {
    let mut keyed: Vec<_> = values
        .into_iter()
        .map(|value| (key(&value), value))
        .collect();
    keyed.sort_by(|(left, _), (right, _)| cmp_utf16(left, right));
    keyed.into_iter().map(|(_, value)| value).collect()
}

pub(crate) fn sort_invalidators(graph: &mut TiaImpactGraph) {
    graph.invalidators = graph
        .invalidators
        .take()
        .map(|items| sort_by_wire_key(items, invalidator_key));
}

/// Puts every collection of a validated graph in canonical UTF-16 order.
pub fn canonical_graph(mut graph: TiaImpactGraph) -> TiaImpactGraph {
    sort_invalidators(&mut graph);
    if let Some(sources) = &mut graph.known_sources {
        sort_utf16(sources);
    }
    graph.observations = sort_by_wire_key(graph.observations, observation_key);
    graph
        .suites
        .sort_by(|left, right| cmp_utf16(&left.id, &right.id));
    for suite in &mut graph.suites {
        for items in [
            &mut suite.depends_on,
            &mut suite.resource_locks,
            &mut suite.tags,
        ]
        .into_iter()
        .flatten()
        {
            sort_utf16(items);
        }
    }
    graph
}

pub fn sha256_hex(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut output = String::with_capacity(64);
    for byte in Sha256::digest(bytes) {
        output.push(char::from(HEX[usize::from(byte >> 4)]));
        output.push(char::from(HEX[usize::from(byte & 0xf)]));
    }
    output
}

#[cfg(test)]
mod tests {
    use serde_json::json;

    use super::*;

    #[test]
    fn canonical_json_sorts_utf16_keys_recursively_and_preserves_array_order() {
        let value = json!({
            "\u{e000}": "bmp",
            "😀": [{"\u{e000}": 1, "😀": 2}, 1, 0],
            "z": true
        });
        let sorted = canonical_json_value(&value);
        let keys: Vec<_> = sorted
            .as_object()
            .unwrap()
            .keys()
            .map(String::as_str)
            .collect();
        assert_eq!(keys, ["z", "😀", "\u{e000}"]);
        assert_eq!(
            canonical_json_string(&value),
            "{\"z\":true,\"😀\":[{\"😀\":2,\"\u{e000}\":1},1,0],\"\u{e000}\":\"bmp\"}"
        );
    }

    #[test]
    fn canonical_numbers_match_javascript_json() {
        let value: Value = serde_json::from_str(
            "[1.0,-0.0,1e-7,0.000001,1e20,1e21,9007199254740993,0.00000000000000000001]",
        )
        .unwrap();
        assert_eq!(
            canonical_json_string(&value),
            "[1,0,1e-7,0.000001,100000000000000000000,1e+21,9007199254740992,1e-20]"
        );
    }

    #[test]
    fn canonical_graph_orders_each_collection_by_utf16() {
        let bmp = "\u{e000}";
        let supplementary = "😀";
        let value = json!({
            "complete": true,
            "environmentFingerprint": "",
            "fingerprint": "fp",
            "invalidators": [{"pattern": bmp, "reason": "r"}, {"pattern": supplementary, "reason": "r"}],
            "knownSources": [bmp, supplementary],
            "observations": [
                {"confidence": "exact", "kind": "import", "source": bmp, "suiteId": "root"},
                {"confidence": "exact", "kind": "import", "source": supplementary, "suiteId": "root"}
            ],
            "protocolVersion": 1,
            "suites": [
                {"adapter": "a", "file": "bmp", "id": bmp, "project": "p"},
                {"adapter": "a", "file": "supplementary", "id": supplementary, "project": "p"},
                {"adapter": "a", "file": "root", "id": "root", "project": "p",
                 "dependsOn": [bmp, supplementary], "resourceLocks": [bmp, supplementary], "tags": [bmp, supplementary]}
            ]
        });
        let graph = crate::protocol::parse_impact_graph(&value).unwrap();
        let expected = [supplementary, bmp];
        assert_eq!(graph.known_sources.unwrap(), expected);
        assert_eq!(
            graph
                .invalidators
                .unwrap()
                .iter()
                .map(|item| item.pattern.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            graph
                .observations
                .iter()
                .map(|item| item.source.as_str())
                .collect::<Vec<_>>(),
            expected
        );
        assert_eq!(
            graph
                .suites
                .iter()
                .map(|item| item.id.as_str())
                .collect::<Vec<_>>(),
            ["root", supplementary, bmp]
        );
        let root = &graph.suites[0];
        for values in [&root.depends_on, &root.resource_locks, &root.tags] {
            assert_eq!(values.as_deref().unwrap(), expected);
        }
        assert_eq!(
            observation_key(&graph.observations[0]),
            "root\0😀\0import\0exact"
        );
    }

    #[test]
    fn sha256_is_lowercase_hex() {
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
    }
}
