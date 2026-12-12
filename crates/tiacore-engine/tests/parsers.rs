mod common;

use base64::Engine;
use serde_json::json;
use tiacore_engine::parsers::{
    bun_report::{parse_bun_junit, parse_bun_lcov},
    playwright_imports::{
        imported_files_fingerprint, imported_project_files, module_specifiers, ImportMemo,
    },
    source_maps::{decode_mappings, decode_vlq, source_path, CoverageRange, SourceMapResolver},
};
use tiacore_wire::runtime_graph::CachedTestState;
use url::Url;

use common::write;

#[test]
fn bun_junit_preserves_case_order_describes_status_and_entity_decoding() {
    let xml = r#"<testsuites>
      <testsuite name="test/a.test.ts">
        <testcase name="top &amp; &lt;test&gt;" file="test/a.test.ts" line="3" time="0.0125"/>
        <testsuite name="outer &quot;x&quot;">
          <testsuite name="inner">
            <testcase name="line&#10;two &amp;#10;" file="test/a.test.ts" line="7" time="soon"><skipped/><error/></testcase>
            <testcase name="skip" file="test/a.test.ts"><skipped/></testcase>
            <testcase name="outside" file="../outside.ts"/>
          </testsuite>
        </testsuite>
      </testsuite>
    </testsuites>"#;
    let cases = parse_bun_junit("/repo", xml).unwrap();
    assert_eq!(cases.len(), 3);
    assert_eq!(cases[0].id, "test/a.test.ts:3:top & <test>");
    assert_eq!(cases[0].duration, Some(12.5));
    assert_eq!(cases[1].full_name, "outer \"x\" inner line\ntwo &#10;");
    assert_eq!(cases[1].describes, ["outer \"x\"", "inner"]);
    assert_eq!(cases[1].duration, None);
    assert_eq!(cases[1].state, CachedTestState::Failed);
    assert_eq!(cases[2].state, CachedTestState::Skipped);
    assert_eq!(cases[2].line, 1.0);
    assert!(parse_bun_junit("/repo", "<testsuite><testcase name=\"a\" ").is_err());
    assert!(parse_bun_junit("/repo", "<testsuite></testcase>").is_err());
}

#[test]
fn bun_lcov_attributes_only_project_files_with_positive_line_hits() {
    let report = "SF:src/b.ts\nDA:1,0\nDA:2,3\nend_of_record\nSF:/repo/src/a.ts\r\nDA:1,1\r\nend_of_record\nSF:src/unused.ts\nDA:1,0\nend_of_record\nSF:../other.ts\nDA:1,1\nend_of_record\nSF:src/b.ts\nDA:5,50";
    assert_eq!(parse_bun_lcov("/repo", report), ["src/a.ts", "src/b.ts"]);
}

#[test]
fn bun_lcov_uses_only_standalone_end_of_record_lines_as_delimiters() {
    let report = "SF:src/end_of_record.ts\r\nDA:1,1\r\nend_of_record\r\nSF:src/other.ts\nDA:2,0\nend_of_record";
    assert_eq!(parse_bun_lcov("/repo", report), ["src/end_of_record.ts"]);
}

#[test]
fn playwright_imports_follow_the_typescript_loader_and_skip_nonliteral_esm() {
    let root = tempfile::tempdir().unwrap();
    let source = r#"
      import './static.js'
      import type { C } from './type'
      export { value } from './cjs.cjs'
      export * from './package'
      const dynamic = import('./dynamic')
      const template = import(`./computed`)
      import equals = require('./require')
      const cjs = require('./data')
      const fake = "import './quoted'"
      // import './commented'
      const regex = /import ".\/regex"/
      import 'node:fs'
      import '../outside'
    "#;
    assert!(module_specifiers(source).contains(&"./static.js".into()));
    write(root.path(), "spec.ts", source);
    for file in [
        "static.ts",
        "type.ts",
        "cjs.cts",
        "package/index.ts",
        "dynamic.ts",
        "require/index.js",
        "data.json",
        "commented.ts",
        "quoted.ts",
        "computed.ts",
    ] {
        write(root.path(), file, "");
    }
    write(
        root.path(),
        "package/package.json",
        r#"{"main":"src/main.js"}"#,
    );
    write(
        root.path(),
        "package/src/main.tsx",
        "import '../../static.js'",
    );
    let file = root.path().join("spec.ts");
    let root = root.path().to_str().unwrap();
    let closure = imported_project_files(file.to_str().unwrap(), root, &mut ImportMemo::new());
    assert_eq!(
        closure,
        [
            "cjs.cts",
            "computed.ts",
            "data.json",
            "dynamic.ts",
            "package/src/main.tsx",
            "require/index.js",
            "spec.ts",
            "static.ts",
            "type.ts"
        ]
    );
    let before = imported_files_fingerprint(file.to_str().unwrap(), root);
    write(root.as_ref(), "static.ts", "const value = 1");
    assert_ne!(
        before,
        imported_files_fingerprint(file.to_str().unwrap(), root)
    );
    assert_eq!(
        module_specifiers("import './broken'\nconst oops = `unterminated"),
        ["./broken"]
    );
}

#[test]
fn playwright_lexer_decodes_imports_and_visits_nested_template_expressions() {
    let source = r#"
        import '\x2e/static'; export { value } from './b\u002Ejs';
        import source wasm from './wasm'; import.source('./dynamic');
        import(`./dir/${key}.ts`);
        const nested = `outside ${import('./nested')}`;
        import('./' + key); import alias = require('./alias');
    "#;
    assert_eq!(
        module_specifiers(source),
        [
            "./static",
            "./b.js",
            "./wasm",
            "./dynamic",
            "./dir/*.ts",
            "./nested",
            "./alias",
            "./alias",
        ]
    );
}

#[test]
fn vlq_decodes_deltas_indexed_sections_and_utf16_execution_ranges() {
    assert_eq!(decode_vlq("ACDgB").unwrap(), [0, 1, -1, 16]);
    assert!(decode_vlq("g").is_err());
    let first = json!({"version": 3, "sourceRoot": "src", "sources": ["a.ts"], "names": [], "mappings": "AAAA"});
    let second = json!({"version": 3, "sourceRoot": "src", "sources": ["b.ts"], "names": [], "mappings": "AAAA"});
    let indexed = json!({"version": 3, "sections": [
        {"offset":{"line":0,"column":0},"map": first},
        {"offset":{"line":1,"column":1},"map": second}
    ]});
    let mapped = decode_mappings(&indexed).unwrap();
    assert_eq!(
        (
            mapped[1].generated_line,
            mapped[1].generated_column,
            mapped[1].source.as_str()
        ),
        (1, 1, "src/b.ts")
    );
    let root = tempfile::tempdir().unwrap();
    write(root.path(), "src/a.ts", "a");
    write(root.path(), "src/b.ts", "b");
    let root = root.path().to_str().unwrap();
    let data = base64::engine::general_purpose::STANDARD.encode(indexed.to_string());
    let script =
        format!("😀();\rx;\n b();\n//# sourceMappingURL=data:application/json;base64,{data}");
    let b = script.split_once('\n').unwrap().0.encode_utf16().count() as i64 + 2;
    let ranges = [
        CoverageRange {
            count: 1,
            start_offset: 0,
            end_offset: 20,
        },
        CoverageRange {
            count: 2,
            start_offset: b,
            end_offset: b + 3,
        },
        CoverageRange {
            count: 0,
            start_offset: b,
            end_offset: b + 3,
        },
    ];
    let url = Url::parse("https://test.invalid/app.js").unwrap();
    let mut maps = SourceMapResolver::new(|_: &Url, _| None);
    assert_eq!(
        maps.covered_source_map_files(&url, Some(&script), &ranges, root),
        ["src/a.ts"]
    );
}

#[test]
fn mapped_files_try_the_root_and_map_directory_and_reject_dependency_sources() {
    let root = tempfile::tempdir().unwrap();
    for file in [
        "assets/app.js",
        "assets/a.ts",
        "src/z.ts",
        "node_modules/lib/dep.ts",
    ] {
        write(root.path(), file, "");
    }
    let root = root.path().to_str().unwrap();
    for path in [
        "webpack:///src/z.ts?build",
        "vite:///src/z.ts#hash",
        "turbopack:///[project]/src/z.ts",
    ] {
        assert_eq!(source_path(root, path, None).as_deref(), Some("src/z.ts"));
    }
    assert!(source_path(root, "https://test.invalid/src/z.ts", None).is_none());
    assert!(source_path(root, "node_modules/lib/dep.ts", None).is_none());
    let mut calls = Vec::new();
    let url = Url::parse("https://test.invalid/assets/app.js").unwrap();
    {
        let mut maps = SourceMapResolver::new(|url: &Url, _| {
            calls.push(url.path().to_owned());
            match url.path() {
                "/assets/app.js" => Some("a();".into()),
                "/assets/app.js.map" => Some("not JSON".into()),
                "/assets/app.map" => Some(json!({"version":3,"sources":["a.ts","src/z.ts","not-there.ts"],"mappings":"AAAA"}).to_string()),
                _ => None,
            }
        });
        assert_eq!(
            maps.source_map_files(&url, root),
            ["assets/a.ts", "assets/app.js", "src/z.ts"]
        );
        assert_eq!(
            maps.source_map_files(&url, root),
            ["assets/a.ts", "assets/app.js", "src/z.ts"]
        );
    }
    assert_eq!(
        calls,
        ["/assets/app.js", "/assets/app.js.map", "/assets/app.map"]
    );
}
