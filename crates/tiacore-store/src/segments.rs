//! The v4 manifest and content-addressed bucket format.

use std::collections::HashSet;

use serde::{Serialize, Serializer};
use serde_json::{json, Map, Value};
use sha2::{Digest, Sha256};
use tiacore_core::canonical::cmp_utf16;
use tiacore_wire::canonical::sha256_hex;
use tiacore_wire::runtime_graph::{parse_runtime_graph, TiaRuntimeGraph, RECORD_FAMILIES};
use tiacore_wire::TiaError;

use crate::{
    coverage::referenced_coverage_maps,
    io_error,
    json::{array_index, sort_keys, stringify, JsNumbers},
    parallel,
    segment_write::SegmentRecord,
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
    if !matches_reference(source, reference) {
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

pub(crate) fn matches_reference(source: &[u8], reference: &SegmentReference) -> bool {
    source.len() == reference.bytes
        && source.len() <= MAX_SEGMENT_BYTES
        && sha256_hex(source) == reference.sha256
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

struct Entries<'a, T>(&'a [Entry<'a, T>]);

impl<T: SegmentRecord> Serialize for Entries<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_map(self.0.iter().map(|(key, value)| (*key, value.stored())))
    }
}

fn serialize_segment<T: SegmentRecord>(
    domain: &'static str,
    bucket: usize,
    mut entries: Vec<Entry<'_, T>>,
) -> Result<SerializedSegment, TiaError> {
    #[derive(Serialize)]
    struct Segment<T> {
        bucket: usize,
        domain: &'static str,
        records: T,
        version: u8,
    }

    entries.sort_unstable_by(|(left, _), (right, _)| {
        let index = |key| array_index(key).unwrap_or(u32::MAX);
        index(left)
            .cmp(&index(right))
            .then_with(|| cmp_utf16(left, right))
    });
    let mut body = Vec::new();
    Segment {
        bucket,
        domain,
        records: Entries(&entries),
        version: TIA_RUNTIME_STORE_VERSION,
    }
    .serialize(&mut serde_json::Serializer::with_formatter(
        &mut body, JsNumbers,
    ))
    .map_err(io_error)?;
    body.push(b'\n');
    if body.len() > MAX_SEGMENT_BYTES {
        return Err(io_error(format!(
            "TIA runtime {domain} segment {bucket} exceeds the storage limit"
        )));
    }
    let reference = SegmentReference {
        bucket,
        bytes: body.len(),
        entries: entries.len(),
        sha256: sha256_hex(&body),
    };
    Ok(SerializedSegment {
        body,
        domain,
        reference,
    })
}

enum BucketContents {
    Reused(SegmentReference),
    Serialized(SerializedSegment),
}

type KeepObject<'a> = dyn Fn(&SegmentReference) -> bool + 'a;
type PrepareBucket<'a> =
    Box<dyn FnOnce(&KeepObject<'_>) -> Result<BucketContents, TiaError> + Send + 'a>;

struct BucketWrite<'a> {
    domain_index: usize,
    prepare: PrepareBucket<'a>,
}

impl BucketWrite<'_> {
    fn run(
        self,
        keep: &KeepObject<'_>,
        store: impl FnOnce(SerializedSegment) -> Result<(), TiaError>,
    ) -> Result<(usize, SegmentReference), TiaError> {
        let reference = match (self.prepare)(keep)? {
            BucketContents::Reused(reference) => reference,
            BucketContents::Serialized(segment) => {
                let reference = segment.reference.clone();
                store(segment)?;
                reference
            }
        };
        Ok((self.domain_index, reference))
    }
}

fn plan_domain<'a, T: SegmentRecord + Sync + 'a>(
    writes: &mut Vec<BucketWrite<'a>>,
    domain_index: usize,
    records: impl Iterator<Item = Entry<'a, T>>,
    previous: impl Iterator<Item = Entry<'a, T>>,
    known: Option<&'a [SegmentReference]>,
) {
    let domain = SEGMENT_DOMAINS[domain_index];
    for (bucket, (entries, previous)) in buckets(records)
        .into_iter()
        .zip(buckets(previous))
        .enumerate()
    {
        if entries.is_empty() {
            continue;
        }
        let reference = known.and_then(|refs| {
            refs.iter()
                .find(|r| r.bucket == bucket && r.entries == entries.len())
        });
        writes.push(BucketWrite {
            domain_index,
            prepare: Box::new(move |keep| {
                if let Some(reference) = reference
                    && entries.len() == previous.len()
                    && entries
                        .iter()
                        .zip(previous)
                        .all(|((key, value), (old_key, old))| *key == old_key && value.same(old))
                    && keep(reference)
                {
                    return Ok(BucketContents::Reused(reference.clone()));
                }
                serialize_segment(domain, bucket, entries).map(BucketContents::Serialized)
            }),
        });
    }
}

fn plan_segments<'a>(
    graph: &'a TiaRuntimeGraph,
    known: Option<StoredSegments<'a>>,
) -> Vec<BucketWrite<'a>> {
    let mut writes = Vec::new();
    let base = known.as_ref().map(|held| held.graph);
    let stored = |domain| {
        known
            .as_ref()
            .and_then(|held| held.manifest.references(domain))
    };
    macro_rules! write_domain {
        ($index:literal, $table:ident) => {
            plan_domain(
                &mut writes,
                $index,
                graph.$table.iter(),
                base.into_iter().flat_map(|g| &g.$table),
                stored(SEGMENT_DOMAINS[$index]),
            );
        };
    }

    let coverage = referenced_coverage_maps(graph);
    let previous_coverage = base.map(referenced_coverage_maps).unwrap_or_default();
    write_domain!(0, collection_coverage);
    write_domain!(1, collection_files);
    plan_domain(
        &mut writes,
        2,
        graph
            .coverage_maps
            .iter()
            .filter(|(key, _)| coverage.contains(key.as_str())),
        base.into_iter()
            .flat_map(|g| &g.coverage_maps)
            .filter(|(key, _)| previous_coverage.contains(key.as_str())),
        stored("coverageMaps"),
    );
    write_domain!(3, edges);
    write_domain!(4, results);
    write_domain!(5, test_coverage);
    write_domain!(6, test_edges);
    plan_domain(
        &mut writes,
        7,
        graph.baseline.working_tree.iter(),
        base.into_iter().flat_map(|g| &g.baseline.working_tree),
        stored("workingTree"),
    );
    writes
}

fn write_manifest(
    graph: &TiaRuntimeGraph,
    written: Vec<(usize, SegmentReference)>,
) -> RuntimeStateManifest {
    let mut references: [Vec<_>; SEGMENT_DOMAINS.len()] = Default::default();
    for (domain, reference) in written {
        references[domain].push(reference);
    }
    for domain in &mut references {
        domain.sort_unstable_by_key(|reference| reference.bucket);
    }
    let segments = Value::Object(
        SEGMENT_DOMAINS
            .into_iter()
            .zip(&references)
            .map(|(domain, refs)| (domain.into(), json!(refs)))
            .collect(),
    );
    let metadata = metadata(graph);
    RuntimeStateManifest {
        generation: generation_of(&metadata, &segments),
        metadata,
        segments,
        references,
    }
}

pub(crate) fn write_segments(
    graph: &TiaRuntimeGraph,
    known: Option<StoredSegments<'_>>,
    keep: impl Fn(&SegmentReference) -> bool + Sync,
    store: impl Fn(SerializedSegment) -> Result<(), TiaError> + Sync,
) -> Result<RuntimeStateManifest, TiaError> {
    let jobs = plan_segments(graph, known);
    let run = |job: BucketWrite<'_>| job.run(&keep, &store);
    let written = if jobs.len() >= TIA_RUNTIME_STORE_BUCKETS {
        parallel::try_map(jobs, run)?
    } else {
        jobs.into_iter().map(run).collect::<Result<Vec<_>, _>>()?
    };
    Ok(write_manifest(graph, written))
}

/// Emits one bucket at a time and returns its manifest after the last bucket.
pub fn serialize_graph(
    graph: &TiaRuntimeGraph,
    mut emit: impl FnMut(SerializedSegment) -> Result<(), TiaError>,
) -> Result<RuntimeStateManifest, TiaError> {
    let written = plan_segments(graph, None)
        .into_iter()
        .map(|job| job.run(&|_| false, &mut emit))
        .collect::<Result<Vec<_>, _>>()?;
    Ok(write_manifest(graph, written))
}

pub fn graph_generation(graph: &TiaRuntimeGraph) -> Result<String, TiaError> {
    Ok(write_segments(graph, None, |_| false, |_| Ok(()))?.generation)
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
    use std::sync::Mutex;
    use tiacore_wire::runtime_graph::{CoverageHits, CoverageTemplate};

    #[test]
    fn typed_writer_uses_javascript_number_and_property_order() {
        let entries = [
            ("10".to_owned(), vec!["first".to_owned()]),
            ("2".to_owned(), vec!["second".to_owned()]),
            ("\u{e000}".to_owned(), vec!["last".to_owned()]),
            ("😀".to_owned(), vec!["before last".to_owned()]),
        ];
        let object = serialize_segment(
            "edges",
            0,
            entries.iter().map(|(key, value)| (key, value)).collect(),
        )
        .unwrap();
        assert_eq!(
            String::from_utf8(object.body).unwrap(),
            "{\"bucket\":0,\"domain\":\"edges\",\"records\":{\"2\":[\"second\"],\"10\":[\"first\"],\"😀\":[\"before last\"],\"\u{e000}\":[\"last\"]},\"version\":4}\n"
        );

        let template: CoverageTemplate = serde_json::from_value(json!({
            "b": {}, "branchMap": {}, "f": {}, "fnMap": {},
            "s": {"2": 0, "10": 1},
            "statementMap": {"0": {"10": 1.0, "2": -0.0, "extra": 9007199254740993_u64}}
        }))
        .unwrap();
        let name = "m".to_owned();
        let object = serialize_segment("coverageMaps", 0, vec![(&name, &template)]).unwrap();
        let mut expected = stringify(
            &json!({"bucket": 0, "domain": "coverageMaps", "records": {"m": template}, "version": 4}),
            false,
        );
        expected.push(b'\n');
        assert_eq!(object.body, expected);
    }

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
        let serialized = Mutex::new(Vec::new());
        let written = write_segments(
            &next,
            Some(StoredSegments {
                manifest: &manifest,
                graph: &base,
            }),
            |reference| reference == intact,
            |segment| {
                serialized.lock().unwrap().push(segment.domain);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(serialized.into_inner().unwrap(), ["workingTree"]);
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
        let serialized = Mutex::new(Vec::new());
        let written = write_segments(
            &next,
            Some(StoredSegments {
                manifest: &manifest,
                graph: &base,
            }),
            |_| true,
            |segment| {
                serialized.lock().unwrap().push(segment.domain);
                Ok(())
            },
        )
        .unwrap();
        assert_eq!(serialized.into_inner().unwrap(), ["coverageMaps"]);
        assert_ne!(
            written.references("coverageMaps"),
            manifest.references("coverageMaps")
        );
        assert_eq!(written.generation(), graph_generation(&next).unwrap());
    }
}
