use std::{borrow::Cow, collections::BTreeMap, fmt, marker::PhantomData};

use serde::{
    de::{self, value, DeserializeSeed, MapAccess, Visitor},
    forward_to_deserialize_any, Deserialize, Deserializer,
};
use serde_json::{Map, Value};
use tiacore_wire::runtime_graph::{
    parse_runtime_graph, CachedTestResult, CoverageHits, CoverageRecord, CoverageTemplate,
    TestEdgeRecord, TiaRuntimeGraph,
};

use crate::segments::{
    bucket_for, matches_reference, RuntimeStateManifest, SegmentReference, SEGMENT_DOMAINS,
    TIA_RUNTIME_STORE_VERSION,
};

type Table<T> = BTreeMap<String, T>;

pub(crate) enum Bucket {
    CollectionCoverage(Table<CoverageRecord>),
    CollectionFiles(Table<Vec<String>>),
    CoverageMaps(Table<CoverageTemplate>),
    Edges(Table<Vec<String>>),
    Results(Table<CachedTestResult>),
    TestCoverage(Table<CoverageRecord>),
    TestEdges(Table<TestEdgeRecord>),
    WorkingTree(Table<String>),
}

impl Bucket {
    pub(crate) fn read(source: &[u8], domain: &str, reference: &SegmentReference) -> Option<Self> {
        if !matches_reference(source, reference) {
            return None;
        }
        match domain {
            "collectionCoverage" => Some(Self::CollectionCoverage(read_coverage(
                source, domain, reference,
            )?)),
            "collectionFiles" => Some(Self::CollectionFiles(decode(source, domain, reference)?)),
            "coverageMaps" => Some(Self::CoverageMaps(read_objects(source, domain, reference)?)),
            "edges" => Some(Self::Edges(decode(source, domain, reference)?)),
            "results" => Some(Self::Results(read_objects(source, domain, reference)?)),
            "testCoverage" => Some(Self::TestCoverage(read_coverage(
                source, domain, reference,
            )?)),
            "testEdges" => Some(Self::TestEdges(read_objects(source, domain, reference)?)),
            "workingTree" => Some(Self::WorkingTree(decode(source, domain, reference)?)),
            _ => None,
        }
    }

    fn attach(self, graph: &mut TiaRuntimeGraph) {
        match self {
            Self::CollectionCoverage(records) => graph.collection_coverage.extend(records),
            Self::CollectionFiles(records) => graph.collection_files.extend(records),
            Self::CoverageMaps(records) => graph.coverage_maps.extend(records),
            Self::Edges(records) => graph.edges.extend(records),
            Self::Results(records) => graph.results.extend(records),
            Self::TestCoverage(records) => graph.test_coverage.extend(records),
            Self::TestEdges(records) => graph.test_edges.extend(records),
            Self::WorkingTree(records) => graph.baseline.working_tree.extend(records),
        }
    }
}

pub(crate) fn read_header(manifest: &RuntimeStateManifest) -> Option<TiaRuntimeGraph> {
    let mut header = manifest.metadata().clone();
    for domain in SEGMENT_DOMAINS {
        let table = Value::Object(Map::new());
        if domain == "workingTree" {
            header
                .get_mut("baseline")?
                .as_object_mut()?
                .insert(domain.into(), table);
        } else {
            header.insert(domain.into(), table);
        }
    }
    parse_runtime_graph(&Value::Object(header))
}

pub(crate) fn assemble(
    mut graph: TiaRuntimeGraph,
    buckets: Vec<Bucket>,
) -> Option<TiaRuntimeGraph> {
    // The manifest has one reference per bucket and each key hashes to its own bucket.
    for bucket in buckets {
        bucket.attach(&mut graph);
    }
    let maps_resolve = [&graph.collection_coverage, &graph.test_coverage]
        .into_iter()
        .flat_map(BTreeMap::values)
        .flat_map(BTreeMap::values)
        .all(|hits| graph.coverage_maps.contains_key(&hits.map));
    maps_resolve.then_some(graph)
}

#[derive(Deserialize)]
struct Segment<'a, T> {
    bucket: f64,
    #[serde(borrow)]
    domain: Cow<'a, str>,
    records: Table<T>,
    version: f64,
}

fn decode<'a, T: Deserialize<'a>>(
    source: &'a [u8],
    domain: &str,
    reference: &SegmentReference,
) -> Option<Table<T>> {
    let Object(segment) = match serde_json::from_slice::<Object<Segment<'_, T>>>(source) {
        Ok(segment) => segment,
        // Older buckets were read through JSON objects, where a repeated field
        // takes its last value. Normalize those files before typed validation.
        Err(error) if error.is_data() => {
            Object::deserialize(serde_json::from_slice::<Value>(source).ok()?).ok()?
        }
        Err(_) => return None,
    };
    (segment.version == f64::from(TIA_RUNTIME_STORE_VERSION)
        && segment.domain == domain
        && segment.bucket == reference.bucket as f64
        && reference.entries != 0
        && segment.records.len() == reference.entries
        && segment
            .records
            .keys()
            .all(|key| bucket_for(key) == reference.bucket))
    .then_some(segment.records)
}

fn read_objects<'a, T: Deserialize<'a>>(
    source: &'a [u8],
    domain: &str,
    reference: &SegmentReference,
) -> Option<Table<T>> {
    Some(unwrap_objects(decode(source, domain, reference)?))
}

fn read_coverage(
    source: &[u8],
    domain: &str,
    reference: &SegmentReference,
) -> Option<Table<CoverageRecord>> {
    let records = decode::<Table<Object<CoverageHits>>>(source, domain, reference)?;
    Some(
        records
            .into_iter()
            .map(|(key, hits)| (key, unwrap_objects(hits)))
            .collect(),
    )
}

fn unwrap_objects<T>(records: Table<Object<T>>) -> Table<T> {
    records
        .into_iter()
        .map(|(key, Object(value))| (key, value))
        .collect()
}

// Wire structs require objects. Unknown fields still have to be valid JSON,
// including when Serde would normally fast-skip their contents.
struct Object<T>(T);

impl<'de, T: Deserialize<'de>> Deserialize<'de> for Object<T> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        struct ObjectVisitor<T>(PhantomData<T>);
        impl<'de, T: Deserialize<'de>> Visitor<'de> for ObjectVisitor<T> {
            type Value = Object<T>;
            fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str("a JSON object")
            }
            fn visit_map<M: MapAccess<'de>>(self, map: M) -> Result<Self::Value, M::Error> {
                T::deserialize(ObjectFields(map)).map(Object)
            }
        }
        deserializer.deserialize_map(ObjectVisitor(PhantomData))
    }
}

struct ObjectFields<M>(M);

impl<'de, M: MapAccess<'de>> Deserializer<'de> for ObjectFields<M> {
    type Error = M::Error;
    fn deserialize_any<V: Visitor<'de>>(self, visitor: V) -> Result<V::Value, Self::Error> {
        visitor.visit_map(self.0)
    }
    fn deserialize_struct<V: Visitor<'de>>(
        self,
        _name: &'static str,
        fields: &'static [&'static str],
        visitor: V,
    ) -> Result<V::Value, Self::Error> {
        visitor.visit_map(KnownFields(self.0, fields))
    }
    forward_to_deserialize_any! {
        bool i8 i16 i32 i64 i128 u8 u16 u32 u64 u128 f32 f64 char str string
        bytes byte_buf option unit unit_struct newtype_struct seq tuple tuple_struct
        map enum identifier ignored_any
    }
}

struct KnownFields<M>(M, &'static [&'static str]);

impl<'de, M: MapAccess<'de>> MapAccess<'de> for KnownFields<M> {
    type Error = M::Error;
    fn next_key_seed<K: DeserializeSeed<'de>>(
        &mut self,
        seed: K,
    ) -> Result<Option<K::Value>, Self::Error> {
        while let Some(field) = self.0.next_key_seed(FieldName(self.1))? {
            if let Some(field) = field {
                return seed
                    .deserialize(value::StrDeserializer::new(field))
                    .map(Some);
            }
            self.0.next_value::<Value>()?;
        }
        Ok(None)
    }
    fn next_value_seed<V: DeserializeSeed<'de>>(
        &mut self,
        seed: V,
    ) -> Result<V::Value, Self::Error> {
        self.0.next_value_seed(seed)
    }
}

struct FieldName(&'static [&'static str]);

impl<'de> DeserializeSeed<'de> for FieldName {
    type Value = Option<&'static str>;
    fn deserialize<D: Deserializer<'de>>(self, deserializer: D) -> Result<Self::Value, D::Error> {
        deserializer.deserialize_identifier(self)
    }
}

impl<'de> Visitor<'de> for FieldName {
    type Value = Option<&'static str>;
    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("a field name")
    }
    fn visit_str<E: de::Error>(self, field: &str) -> Result<Self::Value, E> {
        Ok(self.0.iter().copied().find(|known| *known == field))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tiacore_wire::canonical::sha256_hex;

    fn results_bucket(record: &str) -> (String, SegmentReference) {
        let bucket = bucket_for("__proto__");
        let body = format!(
            r#"{{"bucket":{bucket}.0,"domain":"res\u0075lts","records":{{"__proto__":{record}}},"version":4.0}}"#,
        );
        let reference = SegmentReference {
            bucket,
            bytes: body.len(),
            entries: 1,
            sha256: sha256_hex(body.as_bytes()),
        };
        (body, reference)
    }

    #[test]
    fn typed_results_check_object_shape_and_preserve_literal_keys() {
        let (body, reference) = results_bucket(
            r#"{"file":"a.ts","fullName":"A","id":"A","state":"passed","extra":{"detail":true}}"#,
        );
        let Some(Bucket::Results(records)) = Bucket::read(body.as_bytes(), "results", &reference)
        else {
            panic!("valid typed result should load");
        };
        assert_eq!(records["__proto__"].full_name, "A");

        let (body, reference) = results_bucket(
            r#"{"file":"a.ts","fullName":1,"fullName":"A","id":"A","state":"passed"}"#,
        );
        let Some(Bucket::Results(records)) = Bucket::read(body.as_bytes(), "results", &reference)
        else {
            panic!("previously accepted duplicate fields should still load");
        };
        assert_eq!(records["__proto__"].full_name, "A");

        for invalid in [
            r#"[1,"a.ts","A","A","passed"]"#,
            r#"{"file":"a.ts","fullName":"A","id":"A","state":"passed","duration":null}"#,
            r#"{"file":"a.ts","fullName":"A","id":"A","state":"passed","extra":"\uD800"}"#,
            r#"{"file":"a.ts","fullName":"A","id":"A","state":"passed","extra":{"value":1e400}}"#,
        ] {
            let (body, reference) = results_bucket(invalid);
            assert!(Bucket::read(body.as_bytes(), "results", &reference).is_none());
        }
    }
}
