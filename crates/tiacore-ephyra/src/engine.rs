use std::{
    collections::{BTreeMap, BTreeSet, HashSet},
    sync::LazyLock,
};

use ephyra::{gens, Gen};
use serde_json::json;
use tiacore_engine::{
    coverage::{
        merge::merge_coverage_records,
        templates::compact_file_coverage,
        thresholds::{coverage_threshold_failures, CoverageThresholds, ThresholdValues},
    },
    glob::GlobMatcher,
    parsers::{
        bun_report::{parse_bun_junit, parse_bun_lcov},
        playwright_imports::module_specifiers,
        source_maps::{decode_vlq, CoverageRange, SourceMapResolver},
    },
    plan::protocol::{
        create_impact_plan, normalize_protocol_path, ExecutionPolicy, ImpactPlanInput,
    },
    scheduling::SuiteScheduler,
};
use tiacore_wire::{
    protocol::{
        EdgeConfidence, EdgeKind, TiaDependencyObservation, TiaImpactGraph, TiaImpactPlan,
        TiaImpactPlanMode, TiaInvalidator, TiaSuiteDescriptor, TIA_PROTOCOL_VERSION,
    },
    runtime_graph::{CachedTestState, CoverageTemplate},
};

const ROOT: &str = "/repo";
static SHALLOW: LazyLock<GlobMatcher> = LazyLock::new(|| GlobMatcher::new(&["*.ts"]));
static NESTED: LazyLock<GlobMatcher> = LazyLock::new(|| GlobMatcher::new(&["src/**/entry.ts"]));
static NORMALIZED_PATTERNS: LazyLock<[(GlobMatcher, GlobMatcher); 3]> = LazyLock::new(|| {
    ["src/**/entry.ts", "src/*/entry.ts", "test/**"].map(|pattern| {
        (
            GlobMatcher::new(&[pattern]),
            GlobMatcher::new(&[format!("./{pattern}")]),
        )
    })
});

#[ephyra::generator]
fn path_components() -> impl Gen<Value = Vec<String>> {
    let alphabet = "aceioXYZ019-_.é中𐀀\u{e000}".chars().collect();
    let component = gens::string_len(gens::pick_from(alphabet), 0..=12);
    gens::vec(component).len(0..=16)
}

#[ephyra::test(config = crate::coverage_for("tiacore_engine"))]
fn glob_matches_literals_and_respects_segment_boundaries(
    #[ephyra(gen = path_components())] components: Vec<String>,
) {
    // Prefix each component to avoid the special "." and ".." path segments.
    let directories: Vec<_> = components.iter().map(|part| format!("d{part}")).collect();
    let path = directories
        .iter()
        .map(String::as_str)
        .chain(["entry.ts"])
        .collect::<Vec<_>>()
        .join("/");
    assert!(GlobMatcher::new(&[&path]).is_match(&path));

    assert!(SHALLOW.is_match("entry.ts"));
    assert_eq!(SHALLOW.is_match(&path), directories.is_empty());
    assert!(NESTED.is_match(&format!("src/{path}")));
    assert!(!NESTED.is_match(&format!("other/{path}")));
}

#[ephyra::test(config = crate::coverage_for("tiacore_engine"))]
fn normalized_path_spellings_give_the_same_glob_results(
    #[ephyra(gen = path_components())] components: Vec<String>,
) {
    let components: Vec<_> = components.iter().map(|part| format!("d{part}")).collect();
    let canonical = ["src"]
        .into_iter()
        .chain(components.iter().map(String::as_str))
        .chain(["entry.ts"])
        .collect::<Vec<_>>()
        .join("/");
    let alternate = format!("./src\\unused/../{}//./entry.ts", components.join("\\"));
    let normalized = normalize_protocol_path(&alternate).unwrap();
    assert_eq!(normalized, canonical);
    assert_eq!(normalize_protocol_path(&normalized).unwrap(), canonical);
    for ((plain, prefixed), matches) in
        NORMALIZED_PATTERNS
            .iter()
            .zip([true, components.len() == 1, false])
    {
        assert_eq!(plain.is_match(&canonical), matches);
        assert_eq!(prefixed.is_match(&normalized), matches);
    }
}

#[ephyra::generator]
fn suite_rows() -> impl Gen<Value = Vec<(u16, u8)>> {
    gens::vec((gens::int(..), gens::int(0..=7))).len(5..=13)
}

fn catalog(rows: &[(u16, u8)]) -> Vec<TiaSuiteDescriptor> {
    let id = |index: usize| {
        let prefix = ["suite", "\u{e000}", "\u{10000}"][index % 3];
        format!("{prefix}-{index}")
    };
    rows.iter()
        .enumerate()
        .map(|(index, &(dependencies, locks))| {
            let depends_on = (0..index)
                .filter(|&previous| {
                    dependencies & (1 << previous) != 0
                        || (matches!(index, 1 | 2) && previous + 1 == index)
                })
                .map(id)
                .collect::<Vec<_>>();
            TiaSuiteDescriptor {
                adapter: "custom".into(),
                depends_on: Some(depends_on),
                file: format!("test/suite-{index}.test.ts"),
                id: id(index),
                project: "project".into(),
                resource_locks: Some(
                    ["database", "browser", "server"]
                        .into_iter()
                        .enumerate()
                        .filter(|&(bit, _)| locks & (1 << bit) != 0)
                        .map(|(_, lock)| lock.into())
                        .collect(),
                ),
                tags: None,
            }
        })
        .collect()
}

fn protocol_graph(catalog: &[TiaSuiteDescriptor]) -> TiaImpactGraph {
    TiaImpactGraph {
        complete: true,
        environment_fingerprint: "environment".into(),
        fingerprint: "project".into(),
        invalidators: None,
        known_sources: Some(vec!["README.md".into()]),
        observations: catalog
            .iter()
            .enumerate()
            .flat_map(|(index, suite)| {
                [format!("src/unit-{index}.ts"), "src/shared.ts".into()].map(|source| {
                    TiaDependencyObservation {
                        confidence: EdgeConfidence::Observed,
                        kind: EdgeKind::Import,
                        source,
                        suite_id: suite.id.clone(),
                    }
                })
            })
            .collect(),
        protocol_version: TIA_PROTOCOL_VERSION,
        suites: catalog.to_vec(),
    }
}

fn assert_sorted_partition(plan: &TiaImpactPlan, catalog: &[TiaSuiteDescriptor]) {
    for ids in [&plan.selected, &plan.cached] {
        assert!(ids
            .windows(2)
            .all(|pair| pair[0].encode_utf16().lt(pair[1].encode_utf16())));
    }
    let all_ids: BTreeSet<_> = catalog.iter().map(|suite| &suite.id).collect();
    assert_eq!(
        plan.selected
            .iter()
            .chain(&plan.cached)
            .collect::<BTreeSet<_>>(),
        all_ids
    );
    assert_eq!(plan.selected.len() + plan.cached.len(), all_ids.len());
}

#[ephyra::test(config = crate::coverage_for("tiacore_engine"))]
fn protocol_selection_is_sound_closed_and_monotone(
    #[ephyra(gen = suite_rows())] rows: Vec<(u16, u8)>,
    changes: u16,
    extra: u8,
) {
    let mut catalog = catalog(&rows);
    let mut graph = protocol_graph(&catalog);
    let json_graph = serde_json::to_value(&graph).unwrap();
    let suite_file = catalog[usize::from(extra) % catalog.len()].file.clone();
    catalog.reverse();
    let plan = |graph: &serde_json::Value, changes: &[String]| {
        create_impact_plan(ImpactPlanInput {
            catalog: &catalog,
            changes,
            current_environment_fingerprint: "environment",
            current_fingerprint: "project",
            graph: Some(graph),
            policy: &ExecutionPolicy::default(),
        })
        .unwrap()
    };
    let mut paths: Vec<_> = (0..rows.len())
        .filter(|&index| changes & (1 << index) != 0)
        .map(|index| format!("src/unit-{index}.ts"))
        .collect();
    paths.push("README.md".into());
    if changes >> 13 == 1 {
        paths.push("src/shared.ts".into());
    }
    let before = plan(&json_graph, &paths);
    paths.push(suite_file);
    let after = plan(&json_graph, &paths);
    assert!(before.selected.iter().all(|id| after.selected.contains(id)));
    assert_sorted_partition(&before, &catalog);
    assert_sorted_partition(&after, &catalog);

    let mut expected: BTreeSet<_> = graph
        .observations
        .iter()
        .filter(|edge| paths.contains(&edge.source))
        .map(|edge| &edge.suite_id)
        .chain(
            catalog
                .iter()
                .filter(|suite| paths.contains(&suite.file))
                .map(|suite| &suite.id),
        )
        .collect();
    loop {
        let expanded: BTreeSet<_> = expected
            .iter()
            .copied()
            .chain(
                catalog
                    .iter()
                    .filter(|suite| expected.contains(&suite.id))
                    .flat_map(|suite| suite.depends_on.iter().flatten()),
            )
            .collect();
        if expanded == expected {
            break;
        }
        expected = expanded;
    }
    assert_eq!(after.mode, TiaImpactPlanMode::Selective, "{}", after.reason);
    assert_eq!(after.selected.iter().collect::<BTreeSet<_>>(), expected);

    graph.invalidators = Some(vec![TiaInvalidator {
        pattern: "config/**/*.json".into(),
        reason: "config changed".into(),
    }]);
    let with_invalidator = serde_json::to_value(&graph).unwrap();
    for (graph, extra_path, reason) in [
        (
            &with_invalidator,
            "config/nested/build.json",
            "config changed: config/nested/build.json",
        ),
        (
            &json_graph,
            "src/unknown.ts",
            "changed file is unknown to the impact graph: src/unknown.ts",
        ),
    ] {
        let mut extended = paths.clone();
        extended.extend([extra_path.into(), extra_path.into()]);
        let full = plan(graph, &extended);
        assert_eq!(full.mode, TiaImpactPlanMode::Full);
        assert_eq!(full.reason, reason);
        assert!(full.cached.is_empty());
        assert_sorted_partition(&full, &catalog);
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_engine"))]
fn scheduling_waves_respect_dependencies_and_locks(
    #[ephyra(gen = suite_rows())] rows: Vec<(u16, u8)>,
    #[ephyra(gen = gens::int(1..=8))] concurrency: usize,
    reverse: bool,
) {
    let mut suites = catalog(&rows);
    if reverse {
        suites.reverse();
    }
    let mut scheduler = SuiteScheduler::new(&suites, concurrency).unwrap();
    let mut completed = HashSet::new();
    while !scheduler.is_finished() {
        let wave = scheduler.start_ready();
        assert!(!wave.is_empty() && wave.len() <= concurrency);
        let mut locks = HashSet::new();
        for (_, suite) in &wave {
            for dependency in suite.depends_on.iter().flatten() {
                assert!(
                    completed.contains(dependency),
                    "{} started before {dependency}",
                    suite.id
                );
            }
            for lock in suite.resource_locks.iter().flatten() {
                assert!(locks.insert(lock), "wave reuses lock {lock}");
            }
        }
        for (index, suite) in wave {
            assert!(completed.insert(&suite.id), "{} started twice", suite.id);
            scheduler.finish(index).unwrap();
        }
    }
    assert_eq!(completed, suites.iter().map(|suite| &suite.id).collect());
}

#[ephyra::generator]
fn coverage_rows() -> impl Gen<Value = Vec<(u8, u8)>> {
    gens::vec((gens::int(0..=5), gens::int(0..=5))).len(1..=32)
}

fn coverage_data(counts: impl IntoIterator<Item = u8>, offset: usize) -> CoverageTemplate {
    let mut file = CoverageTemplate {
        b: BTreeMap::new(),
        branch_map: Default::default(),
        f: BTreeMap::new(),
        fn_map: Default::default(),
        s: BTreeMap::new(),
        statement_map: Default::default(),
    };
    for (index, count) in counts.into_iter().enumerate() {
        let line = index + 1;
        let id = (index + offset).to_string();
        let loc = json!({"start":{"line":line,"column":0},"end":{"line":line,"column":5}});
        let count = i64::from(count);
        file.s.insert(id.clone(), count);
        file.f.insert(id.clone(), 3 * count);
        file.b.insert(id.clone(), vec![count, 2 * count]);
        file.statement_map.insert(id.clone(), loc.clone());
        file.fn_map.insert(id.clone(), json!({"loc":loc}));
        file.branch_map.insert(id, json!({"locations":[loc,loc]}));
    }
    file
}

#[ephyra::test(config = crate::coverage_for("tiacore_engine"))]
fn coverage_merge_increases_counters_even_when_instrumentation_ids_differ(
    #[ephyra(gen = coverage_rows())] rows: Vec<(u8, u8)>,
) {
    let file = "src/entry.ts";
    let (left, left_hits) = compact_file_coverage(&coverage_data(rows.iter().map(|row| row.0), 0));
    let (right, right_hits) =
        compact_file_coverage(&coverage_data(rows.iter().map(|row| row.1), 50));
    let templates = [
        (left_hits.map.clone(), left),
        (right_hits.map.clone(), right),
    ]
    .into();
    let first = [(file.into(), left_hits)].into();
    let second = [(file.into(), right_hits)].into();
    let partial = merge_coverage_records(ROOT, &templates, [&first]);
    let merged = merge_coverage_records(ROOT, &templates, [&first, &second, &first]);
    let previous = &partial["/repo/src/entry.ts"].data;
    let combined = &merged["/repo/src/entry.ts"].data;
    for (map, counters, before, scale) in [
        (&combined.statement_map, &combined.s, &previous.s, 1),
        (&combined.fn_map, &combined.f, &previous.f, 3),
    ] {
        assert_eq!(counters.len(), rows.len());
        for (id, &count) in counters {
            let loc = map[id].get("loc").unwrap_or(&map[id]);
            let index = loc["start"]["line"].as_u64().unwrap() as usize - 1;
            let (left, right) = rows[index];
            assert!(count >= before[&index.to_string()] && count >= 0);
            assert_eq!(count, scale * (2 * i64::from(left) + i64::from(right)));
        }
    }
    assert_eq!(combined.b.len(), rows.len());
    for (id, counts) in &combined.b {
        let index = combined.branch_map[id]["locations"][0]["start"]["line"]
            .as_u64()
            .unwrap() as usize
            - 1;
        let (left, right) = rows[index];
        assert_eq!(counts.len(), 2);
        for (arm, (&count, &before)) in counts
            .iter()
            .zip(&previous.b[&index.to_string()])
            .enumerate()
        {
            assert!(count >= before && count >= 0);
            assert_eq!(
                count,
                (arm as i64 + 1) * (2 * i64::from(left) + i64::from(right))
            );
        }
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_engine"))]
fn coverage_thresholds_pass_at_equality_and_fail_above_it(
    #[ephyra(gen = coverage_rows())] rows: Vec<(u8, u8)>,
    per_file: bool,
) {
    let counts: Vec<_> = rows.iter().map(|row| row.0).collect();
    let (template, hits) = compact_file_coverage(&coverage_data(counts.iter().copied(), 0));
    let coverage = merge_coverage_records(
        ROOT,
        &[(hits.map.clone(), template)].into(),
        [&[("src/entry.ts".into(), hits)].into()],
    );
    let covered = counts.iter().filter(|&&count| count > 0).count();
    let failures = |limit: f64, branches: f64| {
        coverage_threshold_failures(
            &coverage,
            ROOT,
            Some(&CoverageThresholds {
                global: ThresholdValues {
                    lines: Some(limit),
                    functions: Some(limit),
                    statements: Some(limit),
                    branches: Some(branches),
                    ..ThresholdValues::default()
                },
                per_file,
                ..CoverageThresholds::default()
            }),
        )
        .len()
    };
    let floor_percent = (10_000 * covered / counts.len()) as f64 / 100.0;
    assert_eq!(failures(floor_percent, floor_percent), 0);
    assert_eq!(failures(floor_percent + 0.01, floor_percent + 0.01), 4);
    let missed = (counts.len() - covered) as f64;
    assert_eq!(failures(-missed, -2.0 * missed), 0);
    if missed > 0.0 {
        assert_eq!(failures(0.5 - missed, 1.0 - 2.0 * missed), 4);
    }
}

#[ephyra::generator]
fn utf8_text() -> impl Gen<Value = String> {
    gens::string_len(gens::char(), ..)
}

#[ephyra::test(config = crate::coverage_for("tiacore_engine"))]
fn report_import_and_source_map_parsers_accept_untrusted_utf8_without_panicking(
    #[ephyra(gen = utf8_text())] input: String,
) {
    let _ = parse_bun_junit(ROOT, &input);
    let _ = parse_bun_junit(
        ROOT,
        &format!(r#"<testcase file="test/entry.ts" name="{input}"/>"#),
    );
    let _ = parse_bun_lcov(ROOT, &input);
    let _ = parse_bun_lcov(ROOT, &format!("SF:{input}\nDA:1,1\nend_of_record\n"));
    let _ = module_specifiers(&input);
    let _ = module_specifiers(&format!("import('{input}')"));
    let _ = decode_vlq(&input);

    let url = "https://example.test/entry.js".parse().unwrap();
    let mut resolver = SourceMapResolver::new(|_, _| Some(input.clone()));
    let _ = resolver.covered_source_map_files(
        &url,
        Some(&input),
        &[CoverageRange {
            start_offset: 0,
            end_offset: 1,
            count: 1,
        }],
        ROOT,
    );
    let script = "//# sourceMappingURL=entry.js.map";
    let _ = resolver.covered_source_map_files(&url, Some(script), &[], ROOT);
    let _ = tiacore_engine::parsers::source_maps::decode_mappings(&json!({
        "sources": ["src/entry.ts"], "mappings": input,
    }));
}

#[ephyra::test(config = crate::coverage_for("tiacore_engine"))]
fn junit_roundtrips_case_names_locations_durations_and_outcomes(
    #[ephyra(gen = path_components())] components: Vec<String>,
    #[ephyra(gen = gens::int(1u16..))] line: u16,
    seconds: u16,
) {
    let label = components.join(" ");
    let name = format!(r#"{label} & "<case>'"#);
    let escaped = format!("{label} &amp; &quot;&lt;case&gt;&apos;");
    let file = "test/entry.test.ts";
    let cases = [
        ("", CachedTestState::Passed),
        ("<failure/>", CachedTestState::Failed),
        ("<skipped/>", CachedTestState::Skipped),
    ];
    let mut xml = r#"<testsuites><testsuite><testsuite name="group">"#.to_owned();
    for (index, (body, _)) in cases.iter().enumerate() {
        xml.push_str(&format!(
            r#"<testcase file="{file}" line="{line}" time="{seconds}" name="{escaped} {index}">{body}</testcase>"#
        ));
    }
    xml.push_str("</testsuite></testsuite></testsuites>");
    let parsed = parse_bun_junit(ROOT, &xml).unwrap();
    assert_eq!(parsed.len(), cases.len());
    for (index, (case, (_, state))) in parsed.iter().zip(cases).enumerate() {
        let full_name = format!("group {name} {index}");
        assert_eq!(case.describes, ["group"]);
        assert_eq!(case.file, file);
        assert_eq!(case.line, f64::from(line));
        assert_eq!(case.duration, Some(f64::from(seconds) * 1000.0));
        assert_eq!(case.state, state);
        assert_eq!(case.full_name, full_name);
        assert_eq!(case.id, format!("{file}:{line}:{full_name}"));
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_engine"))]
fn lcov_roundtrips_the_distinct_covered_project_paths(
    #[ephyra(gen = coverage_rows())] rows: Vec<(u8, u8)>,
    crlf: bool,
) {
    let newline = if crlf { "\r\n" } else { "\n" };
    let mut report = String::new();
    let mut expected = BTreeSet::new();
    for (index, (first, second)) in rows.into_iter().enumerate() {
        let path = format!("src/end_of_record-{index}.ts");
        if first > 0 || second > 0 {
            expected.insert(path.clone());
        }
        for (path, hits) in [(format!("{ROOT}/{path}"), first), (path, second)] {
            report.push_str(&format!(
                "SF:{path}{newline}DA:1,{hits}{newline}end_of_record{newline}"
            ));
        }
    }
    assert_eq!(
        parse_bun_lcov(ROOT, &report),
        expected.into_iter().collect::<Vec<_>>()
    );
}

#[ephyra::test(config = crate::coverage_for("tiacore_engine"))]
fn playwright_roundtrips_static_dynamic_and_reexport_specifiers(
    #[ephyra(gen = utf8_text())] label: String,
) {
    let expected = ["static", "dynamic", "export"].map(|kind| format!("./{kind}/{label}.ts"));
    let [first, second, third] = expected
        .each_ref()
        .map(|path| serde_json::to_string(path).unwrap());
    let source = format!("import {first}; import({second}); export * from {third};");
    assert_eq!(module_specifiers(&source), expected);
}
