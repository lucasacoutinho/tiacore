//! The v4 manifest and content-addressed bucket format.

use std::collections::HashSet;

use serde::Serialize;
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tiacore_core::canonical::cmp_utf16;
use tiacore_wire::canonical::sha256_hex;
use tiacore_wire::runtime_graph::{parse_runtime_graph, TiaRuntimeGraph, RECORD_FAMILIES};
use tiacore_wire::TiaError;

use crate::{
    coverage::{referenced_coverage_maps, same_template},
    io_error,
    json::{sort_keys, stringify},
};

pub const TIA_RUNTIME_STORE_VERSION: u8 = 4;
pub const TIA_RUNTIME_STORE_BUCKETS: usize = 64;
pub const MAX_MANIFEST_BYTES: usize = 1024 * 1024;
pub const MAX_SEGMENT_BYTES: usize = 20 * 1024 * 1024;
pub const STORE_FORMAT: &str = "tiacore-runtime-state";

pub const SEGMENT_DOMAINS: [&str; 8] = {
    let [collection, files, maps, edges, results, coverage, tests] = RECORD_FAMILIES;
    [
        collection,
        files,
        maps,
        edges,
        results,
        coverage,
        tests,
        "workingTree",
    ]
};

pub type Records = Map<String, Value>;
pub type SegmentRecords = [Vec<Records>; SEGMENT_DOMAINS.len()];

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct SegmentReference {
    pub bucket: usize,
    pub bytes: usize,
    pub entries: usize,
    pub sha256: String,
}

#[derive(Clone, Debug)]
pub struct RuntimeStateManifest {
    generation: String,
    metadata: Records,
    // Retain the original property order and extra fields for digest verification.
    segments: Value,
    references: [Vec<SegmentReference>; SEGMENT_DOMAINS.len()],
}

impl RuntimeStateManifest {
    pub fn generation(&self) -> &str {
        &self.generation
    }

    pub fn metadata(&self) -> &Records {
        &self.metadata
    }

    pub fn references(&self, domain: &str) -> Option<&[SegmentReference]> {
        let index = SEGMENT_DOMAINS.iter().position(|&item| item == domain)?;
        Some(&self.references[index])
    }

    pub(crate) fn domains(&self) -> impl Iterator<Item = (&'static str, &[SegmentReference])> {
        SEGMENT_DOMAINS
            .into_iter()
            .zip(self.references.iter().map(Vec::as_slice))
    }
}

#[derive(Debug)]
pub struct SerializedSegment {
    pub body: Vec<u8>,
    pub domain: &'static str,
    pub reference: SegmentReference,
}

/// A validated manifest and the graph values its buckets held.
pub struct StoredSegments<'a> {
    pub(crate) manifest: &'a RuntimeStateManifest,
    pub(crate) graph: &'a TiaRuntimeGraph,
}

pub fn bucket_for(key: &str) -> usize {
    usize::from(Sha256::digest(key.as_bytes())[0]) % TIA_RUNTIME_STORE_BUCKETS
}

pub(crate) fn is_sha256(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
}

fn integer(value: &Value, min: usize, max: usize) -> Option<usize> {
    let number = value.as_f64()?;
    (number.fract() == 0.0 && number >= min as f64 && number <= max as f64)
        .then_some(number as usize)
}

fn parse_reference(value: &Value) -> Option<SegmentReference> {
    let fields = value.as_object()?;
    let sha256 = fields.get("sha256")?.as_str()?;
    if !is_sha256(sha256) {
        return None;
    }
    Some(SegmentReference {
        bucket: integer(fields.get("bucket")?, 0, TIA_RUNTIME_STORE_BUCKETS - 1)?,
        bytes: integer(fields.get("bytes")?, 1, MAX_SEGMENT_BYTES)?,
        entries: integer(
            fields.get("entries")?,
            1,
            usize::try_from(9_007_199_254_740_991_u64).unwrap_or(usize::MAX),
        )?,
        sha256: sha256.to_owned(),
    })
}

pub fn generation_of(metadata: &Records, segments: &Value) -> String {
    let value = json!({ "metadata": metadata, "segments": segments });
    sha256_hex(&stringify(&value, false))
}

pub fn parse_manifest(source: impl AsRef<[u8]>) -> Option<RuntimeStateManifest> {
    let source = source.as_ref();
    if source.len() > MAX_MANIFEST_BYTES {
        return None;
    }
    let mut value: Value = serde_json::from_slice(source).ok()?;
    let fields = value.as_object_mut()?;
    if fields.get("format")?.as_str()? != STORE_FORMAT
        || fields.get("version")?.as_f64()? != f64::from(TIA_RUNTIME_STORE_VERSION)
    {
        return None;
    }
    let generation = fields.get("generation")?.as_str()?.to_owned();
    let Value::Object(metadata) = fields.shift_remove("metadata")? else {
        return None;
    };
    let segments = fields.shift_remove("segments")?;
    if !is_sha256(&generation) || !segments.is_object() {
        return None;
    }
    let mut references = std::array::from_fn(|_| Vec::new());
    for (domain, output) in SEGMENT_DOMAINS.into_iter().zip(&mut references) {
        let mut seen = [false; TIA_RUNTIME_STORE_BUCKETS];
        for value in segments.get(domain)?.as_array()? {
            let reference = parse_reference(value)?;
            if std::mem::replace(&mut seen[reference.bucket], true) {
                return None;
            }
            output.push(reference);
        }
    }
    (generation_of(&metadata, &segments) == generation).then_some(RuntimeStateManifest {
        generation,
        metadata,
        segments,
        references,
    })
}

pub fn parse_segment(
    source: impl AsRef<[u8]>,
    domain: &str,
    reference: &SegmentReference,
) -> Option<Records> {
    let source = source.as_ref();
    if source.len() != reference.bytes
        || source.len() > MAX_SEGMENT_BYTES
        || sha256_hex(source) != reference.sha256
    {
        return None;
    }
    let mut value: Value = serde_json::from_slice(source).ok()?;
    let fields = value.as_object_mut()?;
    if fields.get("version")?.as_f64()? != f64::from(TIA_RUNTIME_STORE_VERSION)
        || fields.get("domain")?.as_str()? != domain
        || integer(fields.get("bucket")?, 0, TIA_RUNTIME_STORE_BUCKETS - 1)? != reference.bucket
    {
        return None;
    }
    let Value::Object(records) = fields.shift_remove("records")? else {
        return None;
    };
    (reference.entries != 0
        && records.len() == reference.entries
        && records
            .keys()
            .all(|key| bucket_for(key) == reference.bucket))
    .then_some(records)
}

pub fn assemble_graph(
    manifest: &RuntimeStateManifest,
    records: SegmentRecords,
) -> Option<TiaRuntimeGraph> {
    let mut graph = manifest.metadata.clone();
    for (domain, buckets) in SEGMENT_DOMAINS.into_iter().zip(records) {
        let mut table: Records = buckets.into_iter().flatten().collect();
        sort_keys(&mut table);
        if domain == "workingTree" {
            graph
                .get_mut("baseline")?
                .as_object_mut()?
                .insert(domain.into(), Value::Object(table));
        } else {
            graph.insert(domain.into(), Value::Object(table));
        }
    }
    parse_runtime_graph(&Value::Object(graph))
}

fn metadata(graph: &TiaRuntimeGraph) -> Records {
    let mut baseline = json!({ "sha": graph.baseline.sha });
    if let Some(source) = graph.baseline.source {
        baseline["source"] = json!(source);
    }
    let Value::Object(mut header) = json!({
        "baseline": baseline,
        "complete": graph.complete,
        "coverageComplete": graph.coverage_complete,
        "fingerprint": graph.fingerprint,
        "schema": graph.schema,
        "updatedAt": graph.updated_at,
    }) else {
        unreachable!("the manifest header is an object")
    };
    if let Some(partition) = &graph.partition {
        let Value::Object(mut fields) = json!(partition) else {
            unreachable!("partition serializes as an object")
        };
        sort_keys(&mut fields);
        header.insert("partition".into(), Value::Object(fields));
    }
    sort_keys(&mut header);
    header
}

type Entry<'a, T> = (&'a String, &'a T);
type Buckets<'a, T> = [Vec<Entry<'a, T>>; TIA_RUNTIME_STORE_BUCKETS];

fn buckets<'a, T: 'a>(records: impl Iterator<Item = Entry<'a, T>>) -> Buckets<'a, T> {
    let mut buckets: Buckets<'_, T> = std::array::from_fn(|_| Vec::new());
    for (key, value) in records {
        buckets[bucket_for(key)].push((key, value));
    }
    buckets
}

fn serialize_segment<T: Serialize>(
    domain: &'static str,
    bucket: usize,
    mut entries: Vec<Entry<'_, T>>,
) -> Result<SerializedSegment, TiaError> {
    entries.sort_unstable_by(|(left, _), (right, _)| cmp_utf16(left, right));
    let count = entries.len();
    let records: Records = entries
        .into_iter()
        .map(|(key, value)| Ok((key.clone(), serde_json::to_value(value)?)))
        .collect::<Result<_, serde_json::Error>>()
        .map_err(io_error)?;
    let value = Value::Object(Records::from_iter([
        ("bucket".into(), json!(bucket)),
        ("domain".into(), json!(domain)),
        ("records".into(), Value::Object(records)),
        ("version".into(), json!(TIA_RUNTIME_STORE_VERSION)),
    ]));
    let mut body = stringify(&value, false);
    body.push(b'\n');
    if body.len() > MAX_SEGMENT_BYTES {
        return Err(io_error(format!(
            "TIA runtime {domain} segment {bucket} exceeds the storage limit"
        )));
    }
    let reference = SegmentReference {
        bucket,
        bytes: body.len(),
        entries: count,
        sha256: sha256_hex(&body),
    };
    Ok(SerializedSegment {
        body,
        domain,
        reference,
    })
}

struct BucketWriter<Keep, Store> {
    keep: Keep,
    store: Store,
}

impl<Keep, Store> BucketWriter<Keep, Store>
where
    Keep: FnMut(&SegmentReference) -> bool,
    Store: FnMut(SerializedSegment) -> Result<(), TiaError>,
{
    fn write_domain<'a, T: PartialEq + Serialize + 'a>(
        &mut self,
        domain: &'static str,
        records: impl Iterator<Item = Entry<'a, T>>,
        previous: impl Iterator<Item = Entry<'a, T>>,
        known: Option<&[SegmentReference]>,
    ) -> Result<Vec<SegmentReference>, TiaError> {
        let before = buckets(previous);
        let mut output = Vec::new();
        for (bucket, entries) in buckets(records).into_iter().enumerate() {
            if entries.is_empty() {
                continue;
            }
            if entries == before[bucket]
                && let Some(reference) = known.and_then(|refs| {
                    refs.iter()
                        .find(|r| r.bucket == bucket && r.entries == entries.len())
                })
                && (self.keep)(reference)
            {
                output.push(reference.clone());
                continue;
            }
            let serialized = serialize_segment(domain, bucket, entries)?;
            output.push(serialized.reference.clone());
            (self.store)(serialized)?;
        }
        Ok(output)
    }
}

pub(crate) fn write_segments(
    graph: &TiaRuntimeGraph,
    known: Option<StoredSegments<'_>>,
    keep: impl FnMut(&SegmentReference) -> bool,
    store: impl FnMut(SerializedSegment) -> Result<(), TiaError>,
) -> Result<RuntimeStateManifest, TiaError> {
    let mut writer = BucketWriter { keep, store };
    let base = known.as_ref().map(|held| held.graph);
    let stored = |domain| {
        known
            .as_ref()
            .and_then(|held| held.manifest.references(domain))
    };
    macro_rules! write_domain {
        ($index:literal, $table:ident) => {{
            let domain = SEGMENT_DOMAINS[$index];
            writer.write_domain(
                domain,
                graph.$table.iter(),
                base.into_iter().flat_map(|g| &g.$table),
                stored(domain),
            )?
        }};
    }

    let coverage = referenced_coverage_maps(graph);
    let previous_coverage = base.map(referenced_coverage_maps).unwrap_or_default();
    let references = [
        write_domain!(0, collection_coverage),
        write_domain!(1, collection_files),
        writer.write_domain(
            "coverageMaps",
            graph
                .coverage_maps
                .iter()
                .filter(|(key, _)| coverage.contains(key.as_str())),
            base.into_iter()
                .flat_map(|g| &g.coverage_maps)
                .filter(|(key, template)| {
                    previous_coverage.contains(key.as_str())
                        && graph
                            .coverage_maps
                            .get(*key)
                            .is_some_and(|next| same_template(template, next))
                }),
            stored("coverageMaps"),
        )?,
        write_domain!(3, edges),
        write_domain!(4, results),
        write_domain!(5, test_coverage),
        write_domain!(6, test_edges),
        writer.write_domain(
            "workingTree",
            graph.baseline.working_tree.iter(),
            base.into_iter().flat_map(|g| &g.baseline.working_tree),
            stored("workingTree"),
        )?,
    ];
    let segments = Value::Object(
        SEGMENT_DOMAINS
            .into_iter()
            .zip(&references)
            .map(|(domain, refs)| (domain.into(), json!(refs)))
            .collect(),
    );
    let metadata = metadata(graph);
    Ok(RuntimeStateManifest {
        generation: generation_of(&metadata, &segments),
        metadata,
        segments,
        references,
    })
}

/// Emits one bucket at a time and returns its manifest after the last bucket.
pub fn serialize_graph(
    graph: &TiaRuntimeGraph,
    emit: impl FnMut(SerializedSegment) -> Result<(), TiaError>,
) -> Result<RuntimeStateManifest, TiaError> {
    write_segments(graph, None, |_| false, emit)
}

pub fn graph_generation(graph: &TiaRuntimeGraph) -> Result<String, TiaError> {
    Ok(serialize_graph(graph, |_| Ok(()))?.generation)
}

pub fn manifest_body(manifest: &RuntimeStateManifest) -> Result<Vec<u8>, TiaError> {
    let value = json!({
        "format": STORE_FORMAT,
        "generation": manifest.generation,
        "metadata": manifest.metadata,
        "segments": manifest.segments,
        "version": TIA_RUNTIME_STORE_VERSION,
    });
    let mut body = stringify(&value, true);
    body.push(b'\n');
    if body.len() > MAX_MANIFEST_BYTES {
        return Err(io_error(
            "TIA runtime state manifest exceeds the storage limit",
        ));
    }
    Ok(body)
}

pub fn referenced_objects(manifest: &RuntimeStateManifest) -> HashSet<&str> {
    manifest
        .references
        .iter()
        .flatten()
        .map(|reference| reference.sha256.as_str())
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::coverage::empty_graph;
    use tiacore_wire::runtime_graph::{CoverageHits, CoverageTemplate};

    #[test]
    fn incremental_writer_skips_intact_buckets_and_serializes_missing_ones() {
        let mut base = empty_graph();
        base.edges.insert("a.ts".into(), vec!["x.ts".into()]);
        base.baseline
            .working_tree
            .insert("src/b.ts".into(), "dirty".into());
        let manifest = serialize_graph(&base, |_| Ok(())).unwrap();
        let intact = &manifest.references("edges").unwrap()[0];
        let next = TiaRuntimeGraph {
            updated_at: "next".into(),
            ..base.clone()
        };
        let mut serialized = Vec::new();
        let written = write_segments(
            &next,
            Some(StoredSegments {
                manifest: &manifest,
                graph: &base,
            }),
            |reference| reference == intact,
            |segment| {
                serialized.push(segment.domain);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(serialized, ["workingTree"]);
        assert_eq!(
            written.references("edges").unwrap(),
            std::slice::from_ref(intact)
        );
        assert_eq!(written.generation(), graph_generation(&next).unwrap());
    }

    #[test]
    fn changed_template_property_order_changes_the_object() {
        let mut base = empty_graph();
        let mut template: CoverageTemplate = serde_json::from_value(json!({
            "b": {}, "branchMap": {}, "f": {}, "fnMap": {}, "s": {}, "statementMap": {"0": {"first": 1, "last": 2}}
        })).unwrap();
        base.coverage_maps.insert("m".into(), template.clone());
        base.test_coverage.entry("case".into()).or_default().insert(
            "src.ts".into(),
            CoverageHits {
                b: Default::default(),
                f: Default::default(),
                map: "m".into(),
                s: Default::default(),
            },
        );
        let manifest = serialize_graph(&base, |_| Ok(())).unwrap();
        template.statement_map["0"] = json!({ "last": 2, "first": 1 });
        let mut next = base.clone();
        next.coverage_maps.insert("m".into(), template);
        let mut serialized = Vec::new();
        let written = write_segments(
            &next,
            Some(StoredSegments {
                manifest: &manifest,
                graph: &base,
            }),
            |_| true,
            |segment| {
                serialized.push(segment.domain);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(serialized, ["coverageMaps"]);
        assert_ne!(
            written.references("coverageMaps"),
            manifest.references("coverageMaps")
        );
        assert_eq!(written.generation(), graph_generation(&next).unwrap());
    }
}
