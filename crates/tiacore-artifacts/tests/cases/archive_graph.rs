use std::io::{Cursor, Read};

use serde_json::{json, Value};
use tiacore_artifacts::{
    archive::{
        read_archive_attestation, read_artifact_archive, write_artifact_archive,
        MAX_ARCHIVE_ENTRIES, MAX_COMPRESSION_RATIO, MAX_NESTED_ARCHIVES, RATIO_FLOOR_BYTES,
    },
    portable_graph::{parse_artifact_graph, parse_artifact_graph_bytes, portable_graph_bytes},
    trust::create_artifact_attestation,
};
use tiacore_wire::canonical::sha256_hex;
use zip::{CompressionMethod, DateTime, ZipArchive};

use crate::common::{claim, graph, signing};

#[test]
fn portable_coverage_compacts_with_node_map_ids_and_round_trips() {
    let mut portable = serde_json::to_value(graph("fp")).unwrap();
    portable["schema"] = json!(3);
    portable.as_object_mut().unwrap().remove("collectionFiles");
    portable.as_object_mut().unwrap().remove("coverageMaps");
    let file = json!({
        "b": {"10": [0], "2": [0, 3]}, "branchMap": {"2": {"z": 3, "a": 4}},
        "f": {"0": -1}, "fnMap": {}, "path": "ignored",
        "s": {"10": 2, "2": 0}, "statementMap": {}
    });
    portable["testCoverage"] = json!({"a": {"src/a.ts": file}});
    portable["collectionCoverage"] = json!({"a.test": {"src/a.ts": file}});
    let runtime = parse_artifact_graph(&portable).unwrap();
    let id = "d4281953c6b782fd4168c0d75b2ab75ea78b40daa189f5a7661ce5981143529b";
    assert_eq!(runtime.coverage_maps.len(), 1);
    assert!(runtime.coverage_maps.contains_key(id));
    assert!(runtime.collection_files.is_empty());
    let hits = &runtime.test_coverage["a"]["src/a.ts"];
    assert_eq!(hits.map, id);
    assert_eq!(hits.b["2"], [0, 3]);
    assert!(hits.f.is_empty());
    assert_eq!(hits.s["10"], 2);
    let bytes = portable_graph_bytes(&runtime, 10_000).unwrap();
    let string = std::str::from_utf8(&bytes).unwrap();
    assert!(string.ends_with("}\n"));
    assert!(string.contains(r#""b":{"2":[0,3],"10":[0]}"#));
    let encoded: Value = serde_json::from_slice(&bytes).unwrap();
    assert_eq!(encoded["testCoverage"]["a"]["src/a.ts"]["path"], "src/a.ts");
    assert_eq!(encoded["schema"], 3);
    assert!(encoded.get("coverageMaps").is_none());
    assert_eq!(parse_artifact_graph_bytes(&bytes), Some(runtime.clone()));
    assert_eq!(
        parse_artifact_graph(&Value::String(string.into())),
        Some(runtime.clone())
    );
    assert_eq!(
        parse_artifact_graph(&serde_json::to_value(&runtime).unwrap()),
        Some(runtime)
    );
}

#[test]
fn portable_graph_rejects_invalid_shapes_and_bounds_output() {
    let mut portable = serde_json::to_value(graph("fp")).unwrap();
    portable["schema"] = json!(4);
    assert!(parse_artifact_graph(&portable).is_none());
    assert!(parse_artifact_graph_bytes(b"{").is_none());
    portable["schema"] = json!(3);
    portable["testCoverage"] = json!({"__proto__": {}});
    assert!(parse_artifact_graph(&portable).is_none());
    portable["testCoverage"] = json!({"a": {"a.ts": {"s": {"0": "invalid"}}}});
    assert!(parse_artifact_graph(&portable).is_none());
    let mut graph = graph("fp");
    let bytes = portable_graph_bytes(&graph, 4096).unwrap();
    assert_eq!(
        portable_graph_bytes(&graph, bytes.len() as u64).unwrap(),
        bytes
    );
    assert_eq!(
        portable_graph_bytes(&graph, bytes.len() as u64 - 1)
            .unwrap_err()
            .to_string(),
        "TIA graph exceeds the artifact graph limit"
    );
    graph
        .test_coverage
        .entry("test".into())
        .or_default()
        .insert(
            "src/a.ts".into(),
            tiacore_wire::runtime_graph::CoverageHits {
                b: Default::default(),
                f: Default::default(),
                map: "missing".into(),
                s: Default::default(),
            },
        );
    assert_eq!(
        portable_graph_bytes(&graph, 4096).unwrap_err().to_string(),
        "TIA graph names a missing coverage map: src/a.ts"
    );
}

fn archive(fingerprint: &str) -> Vec<u8> {
    write_artifact_archive(&[(
        "graph.json",
        portable_graph_bytes(&graph(fingerprint), 4096).unwrap(),
    )])
    .unwrap()
}

#[test]
fn archive_has_fixed_dos_epoch_and_preserves_entry_order() {
    let entries = [
        ("attestation.json", &b"{}\n"[..]),
        ("graph.json", &b"{\"schema\":3}\n"[..]),
    ];
    let bytes = write_artifact_archive(&entries).unwrap();
    assert_eq!(write_artifact_archive(&entries).unwrap(), bytes);
    let mut zip = ZipArchive::new(Cursor::new(bytes)).unwrap();
    for (index, (name, expected)) in entries.into_iter().enumerate() {
        let mut entry = zip.by_index(index).unwrap();
        assert_eq!(entry.name(), name);
        assert_eq!(entry.compression(), CompressionMethod::Deflated);
        let date = entry.last_modified().unwrap();
        assert_eq!(date.to_string(), DateTime::default().to_string());
        let mut body = Vec::new();
        entry.read_to_end(&mut body).unwrap();
        assert_eq!(body, expected);
    }
}

#[test]
fn archive_selects_runner_paths_and_hashes_raw_graph_bytes() {
    let mut graph = portable_graph_bytes(&graph("fp"), 4096).unwrap();
    graph.extend_from_slice(b" \n");
    let root = create_artifact_attestation(claim(), &signing()).unwrap();
    let mut namespaced = root.clone();
    namespaced.key_id = "runner".into();
    let bytes = write_artifact_archive(&[
        ("attestation.json", serde_json::to_vec(&root).unwrap()),
        (
            "node/attestation.json",
            serde_json::to_vec(&namespaced).unwrap(),
        ),
        (".tia/node/graph.json", b"not JSON".to_vec()),
        ("node/graph.json", graph.clone()),
    ])
    .unwrap();
    let value = read_artifact_archive(&bytes, Some("node")).unwrap();
    assert_eq!(value.attestation, Some(namespaced));
    assert_eq!(value.graph_sha256, sha256_hex(&graph));
    assert!(read_artifact_archive(&bytes, None).is_none());
    assert!(read_artifact_archive(&bytes, Some("../node")).is_none());
    assert!(read_artifact_archive(&archive("top"), Some("node")).is_none());
    assert_eq!(read_archive_attestation(&bytes), Some(root));
}

#[test]
fn nested_archives_are_utf16_sorted_bounded_and_only_opened_as_fallback() {
    let names = [
        "\u{e000}/tiacore-000000000000000000000001.zip",
        "😀/tiacore-000000000000000000000001.zip",
    ];
    let entries = [
        (names[0], archive("bmp")),
        (names[1], archive("supplementary")),
    ];
    let wrapped = write_artifact_archive(&entries).unwrap();
    assert_eq!(
        read_artifact_archive(&wrapped, None)
            .unwrap()
            .graph
            .fingerprint,
        "supplementary"
    );
    let twice = write_artifact_archive(&[(names[0], wrapped)]).unwrap();
    assert!(read_artifact_archive(&twice, None).is_none());
    let entries = (0..MAX_NESTED_ARCHIVES + 1)
        .map(|i| (format!("tiacore-{i:024x}.zip"), archive("nested")))
        .collect::<Vec<_>>();
    let bytes = write_artifact_archive(&entries[..MAX_NESTED_ARCHIVES]).unwrap();
    assert!(read_artifact_archive(&bytes, None).is_some());
    let bytes = write_artifact_archive(&entries).unwrap();
    assert!(read_artifact_archive(&bytes, None).is_none());
    let mut top = entries;
    top.push((
        "graph.json".into(),
        portable_graph_bytes(&graph("top"), 4096).unwrap(),
    ));
    assert_eq!(
        read_artifact_archive(&write_artifact_archive(&top).unwrap(), None)
            .unwrap()
            .graph
            .fingerprint,
        "top"
    );
}

#[test]
fn archive_rejects_unsafe_names_even_when_they_would_be_ignored() {
    let valid = portable_graph_bytes(&graph("fp"), 4096).unwrap();
    for name in ["../other", "/absolute", "C:drive", "dir\\file"] {
        let bytes =
            write_artifact_archive(&[("graph.json", valid.as_slice()), (name, &b"other"[..])])
                .unwrap();
        assert!(
            read_artifact_archive(&bytes, None).is_none(),
            "admitted {name}"
        );
    }
}

#[test]
fn archive_rejects_excess_entry_count_and_compression_ratio() {
    let mut entries = (0..MAX_ARCHIVE_ENTRIES)
        .map(|i| (format!("ignored-{i}"), Vec::new()))
        .collect::<Vec<_>>();
    let graph = portable_graph_bytes(&graph("fp"), 4096).unwrap();
    entries.push(("graph.json".into(), graph.clone()));
    assert!(read_artifact_archive(&write_artifact_archive(&entries).unwrap(), None).is_none());

    let mut padded = graph;
    padded.resize(RATIO_FLOOR_BYTES as usize, b' ');
    let archive = write_artifact_archive(&[("graph.json", padded.as_slice())]).unwrap();
    assert!(read_artifact_archive(&archive, None).is_some());
    padded.push(b' ');
    let archive = write_artifact_archive(&[("graph.json", padded.as_slice())]).unwrap();
    let mut zip = ZipArchive::new(Cursor::new(&archive)).unwrap();
    let entry = zip.by_index_raw(0).unwrap();
    assert!(entry.size() > entry.compressed_size() * MAX_COMPRESSION_RATIO);
    assert!(read_artifact_archive(&archive, None).is_none());
}
