//! JSON.stringify preserves insertion order except for array-index properties.

use std::io::{self, Write};

use serde::{Serialize, Serializer};
use serde_json::{ser::Formatter, Map, Value};
use tiacore_core::canonical::cmp_utf16;

pub(crate) fn sort_keys(object: &mut Map<String, Value>) {
    let mut entries: Vec<_> = std::mem::take(object).into_iter().collect();
    entries.sort_unstable_by(|(left, _), (right, _)| cmp_utf16(left, right));
    object.extend(entries);
}

pub(crate) fn same_object_order(left: &Map<String, Value>, right: &Map<String, Value>) -> bool {
    left.len() == right.len()
        && left
            .iter()
            .zip(right)
            .all(|((key, a), (other, b))| key == other && same_value(a, b))
}

fn same_value(left: &Value, right: &Value) -> bool {
    match (left, right) {
        (Value::Object(left), Value::Object(right)) => same_object_order(left, right),
        (Value::Array(left), Value::Array(right)) => {
            left.len() == right.len() && left.iter().zip(right).all(|(a, b)| same_value(a, b))
        }
        _ => left == right,
    }
}

pub(crate) fn array_index(key: &str) -> Option<u32> {
    if key.len() > 1 && key.starts_with('0') || !key.bytes().all(|byte| byte.is_ascii_digit()) {
        return None;
    }
    key.parse().ok().filter(|&index| index < u32::MAX)
}

pub(crate) fn serialize_properties<'a, V: Serialize, S: Serializer>(
    entries: impl Iterator<Item = (&'a str, V)> + Clone,
    serializer: S,
) -> Result<S::Ok, S::Error> {
    let index = |key| array_index(key).unwrap_or(u32::MAX);
    if entries.clone().map(|(key, _)| index(key)).is_sorted() {
        return serializer.collect_map(entries);
    }
    let mut sorted: Vec<_> = entries
        .enumerate()
        .map(|(position, (key, value))| ((index(key), position), (key, value)))
        .collect();
    sorted.sort_unstable_by_key(|(order, _)| *order);
    serializer.collect_map(sorted.into_iter().map(|(_, entry)| entry))
}

pub(crate) struct JsValue<'a>(pub &'a Value);

impl Serialize for JsValue<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        match self.0 {
            Value::Object(fields) => serialize_properties(
                fields
                    .iter()
                    .map(|(key, value)| (key.as_str(), Self(value))),
                serializer,
            ),
            Value::Array(items) => serializer.collect_seq(items.iter().map(Self)),
            value => value.serialize(serializer),
        }
    }
}

pub(crate) struct JsNumbers;

impl Formatter for JsNumbers {
    fn write_f64<W: Write + ?Sized>(&mut self, writer: &mut W, value: f64) -> io::Result<()> {
        writer.write_all(ryu_js::Buffer::new().format_finite(value).as_bytes())
    }

    fn write_i64<W: Write + ?Sized>(&mut self, writer: &mut W, value: i64) -> io::Result<()> {
        if value.unsigned_abs() <= (1 << 53) {
            return serde_json::ser::CompactFormatter.write_i64(writer, value);
        }
        self.write_f64(writer, value as f64)
    }

    fn write_u64<W: Write + ?Sized>(&mut self, writer: &mut W, value: u64) -> io::Result<()> {
        if value <= (1 << 53) {
            return serde_json::ser::CompactFormatter.write_u64(writer, value);
        }
        self.write_f64(writer, value as f64)
    }
}

pub(crate) fn stringify(value: &Value, pretty: bool) -> Vec<u8> {
    let mut output = Json {
        bytes: Vec::new(),
        indent: if pretty { 2 } else { 0 },
    };
    output.value(value, 0);
    output.bytes
}

struct Json {
    bytes: Vec<u8>,
    indent: usize,
}

impl Json {
    fn newline(&mut self, depth: usize) {
        if self.indent != 0 {
            self.bytes.push(b'\n');
            self.bytes
                .resize(self.bytes.len() + depth * self.indent, b' ');
        }
    }

    fn separator(&mut self, first: &mut bool, depth: usize) {
        if !std::mem::replace(first, false) {
            self.bytes.push(b',');
        }
        self.newline(depth);
    }

    fn string(&mut self, value: &str) {
        serde_json::to_writer(&mut self.bytes, value).expect("writing escaped JSON to memory");
    }

    fn property(&mut self, key: &str, value: &Value, first: &mut bool, depth: usize) {
        self.separator(first, depth);
        self.string(key);
        self.bytes.push(b':');
        if self.indent != 0 {
            self.bytes.push(b' ');
        }
        self.value(value, depth);
    }

    fn value(&mut self, value: &Value, depth: usize) {
        let mut first = true;
        match value {
            Value::Object(object) => {
                self.bytes.push(b'{');
                let mut indexes: Vec<_> = object
                    .iter()
                    .filter_map(|(key, value)| Some((array_index(key)?, key, value)))
                    .collect();
                indexes.sort_unstable_by_key(|entry| entry.0);
                for (_, key, value) in indexes {
                    self.property(key, value, &mut first, depth + 1);
                }
                for (key, value) in object {
                    if array_index(key).is_none() {
                        self.property(key, value, &mut first, depth + 1);
                    }
                }
                if !first {
                    self.newline(depth);
                }
                self.bytes.push(b'}');
            }
            Value::Array(items) => {
                self.bytes.push(b'[');
                for item in items {
                    self.separator(&mut first, depth + 1);
                    self.value(item, depth + 1);
                }
                if !first {
                    self.newline(depth);
                }
                self.bytes.push(b']');
            }
            Value::Number(number) => {
                let number = number.as_f64().expect("JSON numbers are finite");
                self.bytes
                    .extend_from_slice(ryu_js::Buffer::new().format_finite(number).as_bytes());
            }
            Value::String(text) => self.string(text),
            Value::Bool(true) => self.bytes.extend_from_slice(b"true"),
            Value::Bool(false) => self.bytes.extend_from_slice(b"false"),
            Value::Null => self.bytes.extend_from_slice(b"null"),
        }
    }
}
