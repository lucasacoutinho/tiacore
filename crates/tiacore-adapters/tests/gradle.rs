use std::{fs, path::Path, process::Command};

use tiacore_adapters::{
    gradle::{
        create_graph, discover, parse_junit_report, plan, read_junit_reports, run, CaseStatus,
        Options,
    },
    RunOptions,
};
use tiacore_assurance::verify::{verify, TiaVerificationOptions};
use tiacore_engine::plan::protocol::UnknownChange;
use tiacore_wire::{
    protocol::{EdgeKind, TiaImpactPlanMode as Mode},
    verification::{TiaProtocolVerificationSnapshot, TiaSuiteOutcome},
};

const STATE: &str = ".tia/gradle/state.json";
const CALC: &str = "gradle-junit:app:src/test/java/com/example/CalculatorTest.java";
const SUPPORT: &str = "src/main/java/com/example/MathSupport.java";

fn write(root: &Path, file: &str, text: &str) {
    let path = root.join(file);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

fn options(root: &Path) -> Options {
    Options {
        common: RunOptions {
            root: root.into(),
            project: "app".into(),
            command: Some("sh".into()),
            command_arguments: Some(vec!["fake-gradle.sh".into()]),
            ..RunOptions::default()
        },
        ..Options::default()
    }
}

fn project() -> (tempfile::TempDir, Options) {
    let root = tempfile::tempdir().unwrap();
    for file in [
        "fake-gradle.sh",
        "src/main/java/com/example/Calculator.java",
        "src/main/java/com/example/MathSupport.java",
        "src/main/kotlin/com/example/Greeter.kt",
        "src/test/java/com/example/CalculatorTest.java",
        "src/test/kotlin/com/example/GreeterTest.kt",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/gradle-project")
            .join(file);
        write(root.path(), file, &fs::read_to_string(path).unwrap());
    }
    let options = options(root.path());
    (root, options)
}

fn mode(options: &mut Options, value: &str) {
    options
        .common
        .environment
        .insert("REPORT_MODE".into(), value.into());
}

#[test]
fn filesystem_baseline_selects_the_transitive_java_consumer_and_skip_needs_no_wrapper() {
    let (root, mut options) = project();
    let first = run(&options).unwrap();
    assert!(first.success);
    assert_eq!(first.plan.mode, Mode::Full);
    assert_eq!(first.cases.len(), 2);
    assert_eq!(first.cases[0].duration_seconds, Some(0.01));
    assert_eq!(
        fs::read_to_string(root.path().join(".tia/gradle.log")).unwrap(),
        "test --tests com.example.CalculatorTest --tests com.example.GreeterTest\n"
    );
    write(
        root.path(),
        SUPPORT,
        "package com.example;\nclass MathSupport {}",
    );
    let next = run(&options).unwrap();
    assert_eq!(next.plan.mode, Mode::Selective);
    assert_eq!(next.plan.selected, [CALC]);
    assert_eq!(next.cases.len(), 1);
    let state = fs::read(root.path().join(STATE)).unwrap();
    options.common.command = None;
    assert_eq!(run(&options).unwrap().plan.mode, Mode::Skip);
    assert_eq!(fs::read(root.path().join(STATE)).unwrap(), state);
    options.common.force_full = true;
    assert!(run(&options).is_err());
}

#[test]
fn git_baseline_includes_uncommitted_and_committed_edits() {
    let (root, options) = project();
    let git = |args: &[&str]| {
        assert!(Command::new("git")
            .args([
                "-c",
                "user.name=Test",
                "-c",
                "user.email=test@example.org",
                "-c",
                "commit.gpgSign=false"
            ])
            .args(args)
            .current_dir(root.path())
            .status()
            .unwrap()
            .success())
    };
    git(&["init", "-q"]);
    git(&["add", "."]);
    git(&["commit", "-qm", "fixture"]);
    assert!(run(&options).unwrap().success);
    write(
        root.path(),
        SUPPORT,
        "package com.example;\nclass MathSupport {}",
    );
    assert_eq!(plan(&options).unwrap().selected, [CALC]);
    git(&["commit", "-qam", "edit"]);
    assert_eq!(run(&options).unwrap().plan.selected, [CALC]);
    assert_eq!(plan(&options).unwrap().mode, Mode::Skip);
}

#[test]
fn explicit_changes_policies_configuration_and_custom_command() {
    let (root, mut options) = project();
    options.common.changes = Some(vec![]);
    options.task = "app:check".into();
    options
        .common
        .command_arguments
        .as_mut()
        .unwrap()
        .push("--quiet".into());
    options.common.on_unknown_change = UnknownChange::Ignore;
    assert!(run(&options).unwrap().success);
    assert!(fs::read_to_string(root.path().join(".tia/gradle.log"))
        .unwrap()
        .starts_with("--quiet app:check --tests "));
    assert!(root.path().join(".tia/gradle/graph.json").exists());
    for file in [
        "build.gradle",
        "app/build.gradle.kts",
        "settings.gradle",
        "settings.gradle.kts",
        "gradle.properties",
        "gradle/libs.versions.toml",
        "app/gradle/deps.versions.toml",
        "buildSrc/src/main/kotlin/Deps.kt",
        "app/buildSrc/logic.kt",
    ] {
        options.common.changes = Some(vec![file.into()]);
        let result = plan(&options).unwrap();
        assert_eq!(result.mode, Mode::Full, "{file}");
        assert!(result.reason.ends_with(file));
    }
    options.common.changes = Some(vec!["docs/file.md".into(), SUPPORT.into()]);
    assert_eq!(plan(&options).unwrap().selected, [CALC]);
    options.common.ignore_changes = vec!["**/MathSupport.java".into()];
    assert_eq!(plan(&options).unwrap().mode, Mode::Skip);
    options
        .common
        .environment
        .insert("TIA_FRESH".into(), " Yes ".into());
    assert_eq!(plan(&options).unwrap().mode, Mode::Full);
}

#[test]
fn test_fixtures_and_test_helpers_link_through_cycles_without_self_imports() {
    let (root, options) = project();
    let fixture = "src/testFixtures/java/fx/Builders.java";
    let helper = "src/test/java/helpers/Support.java";
    let test = "mod (copy)/src/test/java/Use.java";
    write(
        root.path(),
        fixture,
        "package fx;\npublic class Builders {}",
    );
    write(
        root.path(),
        helper,
        "package helpers;\nimport app.Use;\nimport fx.Builders;\nclass Support {}",
    );
    write(
        root.path(),
        test,
        "package app;\nimport helpers.Support;\nclass Use {}",
    );
    write(
        root.path(),
        "buildSrc/src/main/kotlin/Deps.kt",
        "object Deps",
    );
    let graph = create_graph(&options, &discover(&options).unwrap()).unwrap();
    let known = graph.known_sources.as_ref().unwrap();
    assert!(known.contains(&fixture.into()));
    assert!(!known.iter().any(|file| file.starts_with("buildSrc/")));
    assert!(!graph
        .observations
        .iter()
        .any(|o| o.kind == EdgeKind::Import && o.suite_id.ends_with(&o.source)));
    assert!(run(&options).unwrap().success);
    write(
        root.path(),
        fixture,
        "package fx;\npublic class Builders { int i; }",
    );
    let result = run(&options).unwrap();
    assert_eq!(result.plan.selected.len(), 2);
    assert_eq!(
        result
            .cases
            .iter()
            .map(|c| c.class_name.as_str())
            .collect::<Vec<_>>(),
        ["app.Use", "helpers.Support"]
    );
}

#[test]
fn package_wildcard_static_record_and_kotlin_declarations() {
    let (root, mut options) = project();
    options.tests = vec!["checks".into()];
    options.sources = vec!["code/**/*.{java,kt}".into()];
    for (file, text) in [
        ("code/Models.java", "package geo;\npublic record Point(int x) {}\nenum Direction { N }"),
        ("code/Unused.java", "package geo;\nclass Unused {}"),
        ("code/Tool.java", "package lib;\nclass Tool {}"),
        ("code/Cart.java", "package app;\nclass Cart { Cost cost; }"),
        ("code/Cost.java", "package app;\nclass Cost {}"),
        ("code/Money.kt", "package money\ndata class Amount(val i: Int)\nclass Other"),
        ("code/Math.kt", "package money\noperator fun Amount.plus(other: Amount) = this"),
        ("code/Private.kt", "package money\nprivate operator fun Amount.minus(other: Amount) = this"),
        ("code/Strings.kt", "@file:JvmName(\"Text\")\npackage text\nfun String.shout() = this"),
        ("code/Values.kt", "package app\nval zero = 0"),
        ("checks/Test.java", "package app;\nimport geo.*;\nimport static lib.Tool.*;\nclass MyTest { Point p; Cart c; }"),
        ("checks/Test.kt", "package app\nimport money.*\nimport text.shout\nclass MyKTest { val sum = Amount(zero) + Amount(1) }"),
        ("checks/Facades.java", "import text.Text.shout;\nimport app.ValuesKt;\nclass Facades {}"),
    ] { write(root.path(), file, text); }
    let suites = discover(&options).unwrap();
    assert_eq!(suites.len(), 3);
    let graph = create_graph(&options, &suites).unwrap();
    let imports = |name: &str| {
        graph
            .observations
            .iter()
            .filter(|o| o.kind == EdgeKind::Import && o.suite_id.ends_with(name))
            .map(|o| o.source.as_str())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        imports("Test.java"),
        [
            "code/Cart.java",
            "code/Cost.java",
            "code/Models.java",
            "code/Tool.java"
        ]
    );
    assert_eq!(
        imports("Test.kt"),
        [
            "code/Math.kt",
            "code/Money.kt",
            "code/Strings.kt",
            "code/Values.kt"
        ]
    );
    assert_eq!(
        imports("Facades.java"),
        ["code/Strings.kt", "code/Values.kt"]
    );
}

#[test]
fn android_and_replacement_globs_skip_build_outputs_and_preserve_missing_suite_paths() {
    let (root, mut options) = project();
    write(
        root.path(),
        "src/androidTest/java/mobile/A.java",
        "package mobile;\nfinal class Device {}",
    );
    write(
        root.path(),
        "src/test/kotlin/Fallback.kt",
        "@Test class Hidden",
    );
    write(root.path(), "build/src/test/java/Bad.java", "class Bad {}");
    write(
        root.path(),
        "node_modules/src/test/java/Bad.java",
        "class Bad {}",
    );
    assert_eq!(
        discover(&options)
            .unwrap()
            .iter()
            .map(|s| s.class_name.as_str())
            .collect::<Vec<_>>(),
        [
            "mobile.Device",
            "com.example.CalculatorTest",
            "Fallback",
            "com.example.GreeterTest"
        ]
    );
    options.tests = vec!["src/androidTest/**/*.java".into()];
    let suites = discover(&options).unwrap();
    assert_eq!(suites.len(), 1);
    fs::remove_file(root.path().join(&suites[0].file)).unwrap();
    let graph = create_graph(&options, &suites).unwrap();
    assert_eq!(graph.observations.len(), 1);
    assert_eq!(graph.observations[0].source, suites[0].file);
}

#[test]
fn nested_junit_errors_skips_entities_and_malformed_xml() {
    let cases = parse_junit_report(
        r#"<testsuites><testsuite><testsuite>
        <testcase classname="a.A" name="one &amp; two" time="1.25"/>
        <testcase><skipped/></testcase><testcase><failure/><skipped/></testcase>
        <testcase><error message="boom"/></testcase></testsuite></testsuite></testsuites>"#,
    )
    .unwrap();
    assert_eq!(cases[0].name, "one & two");
    assert_eq!(cases[0].duration_seconds, Some(1.25));
    assert_eq!(
        cases.iter().map(|c| c.status).collect::<Vec<_>>(),
        [
            CaseStatus::Passed,
            CaseStatus::Skipped,
            CaseStatus::Failed,
            CaseStatus::Failed
        ]
    );
    assert!(parse_junit_report("").unwrap().is_empty());
    assert!(parse_junit_report("<other><testcase/></other>")
        .unwrap()
        .is_empty());
    for xml in [
        "<testsuite><testcase",
        "<testsuite>",
        "<testsuite><testcase></testsuite>",
    ] {
        assert!(parse_junit_report(xml).is_err(), "{xml}");
    }
}

#[test]
fn reads_reports_in_path_order() {
    let (root, options) = project();
    for name in ["z", "a"] {
        write(
            root.path(),
            &format!("{name}/build/test-results/x/report.xml"),
            &format!("<testsuite><testcase name='{name}'/></testsuite>"),
        );
    }
    let cases = read_junit_reports(root.path(), &options.reports, None).unwrap();
    assert_eq!(
        cases.iter().map(|c| c.name.as_str()).collect::<Vec<_>>(),
        ["a", "z"]
    );
}

#[test]
fn stale_missing_partial_failed_and_wrong_class_reports_never_promote() {
    let (root, mut options) = project();
    mode(&mut options, "missing");
    assert!(!run(&options).unwrap().success);
    assert!(!root.path().join(STATE).exists());
    mode(&mut options, "normal");
    assert!(run(&options).unwrap().success);
    let prior = fs::read(root.path().join(STATE)).unwrap();
    write(
        root.path(),
        SUPPORT,
        "package com.example;\nclass MathSupport {}",
    );
    options.common.force_full = true;
    for failure in [
        "stale",
        "missing",
        "partial",
        "failed",
        "error",
        "suite-failure",
        "prefix",
        "exit",
    ] {
        mode(&mut options, failure);
        let result = run(&options).unwrap();
        assert_eq!(
            result.status,
            if failure == "exit" { 7 } else { 1 },
            "{failure}"
        );
        assert!(!result.success);
        assert_eq!(fs::read(root.path().join(STATE)).unwrap(), prior);
    }
    assert_eq!(
        fs::read_dir(root.path().join(".tia/gradle"))
            .unwrap()
            .count(),
        1
    );
    options.require_reports = false;
    mode(&mut options, "failed");
    assert!(!run(&options).unwrap().success);
    fs::remove_dir_all(root.path().join("build")).unwrap();
    mode(&mut options, "missing");
    assert!(run(&options).unwrap().success);
    assert_eq!(fs::read(root.path().join(STATE)).unwrap(), prior);
}

#[test]
fn nested_cases_satisfy_outer_class_and_report_failed_outcomes_to_verification() {
    let (root, mut options) = project();
    mode(&mut options, "nested");
    assert!(run(&options).unwrap().success);
    let evidence = root.path().join("evidence");
    options
        .common
        .environment
        .insert("TIA_VERIFICATION_DIRECTORY".into(), evidence.clone().into());
    options
        .common
        .environment
        .insert("TIA_VERIFICATION_PHASE".into(), "full".into());
    options.common.force_full = true;
    mode(&mut options, "nested-failure");
    assert!(!run(&options).unwrap().success);
    let path = fs::read_dir(evidence.join("full"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let snapshot: TiaProtocolVerificationSnapshot =
        serde_json::from_slice(&fs::read(path).unwrap()).unwrap();
    assert_eq!(snapshot.suite_outcomes[CALC], TiaSuiteOutcome::Failed);
    assert!(!snapshot.success);
}

#[test]
fn nested_build_and_custom_report_outputs_do_not_invalidate_the_next_baseline() {
    for (path, pattern) in [
        (
            "app/build/test-results/test/run.xml",
            "**/build/test-results/**/*.xml",
        ),
        ("reports/junit.xml", "reports/*.xml"),
    ] {
        let (root, mut options) = project();
        options.reports = vec![pattern.into()];
        options
            .common
            .environment
            .insert("REPORT_FILE".into(), path.into());
        assert!(run(&options).unwrap().success);
        assert!(root.path().join(STATE).exists(), "{path}");
        write(root.path(), "app/build/generated/classes.bin", "output");
        write(root.path(), ".gradle/lock", "lock");
        assert_eq!(plan(&options).unwrap().mode, Mode::Skip);
        write(
            root.path(),
            SUPPORT,
            "package com.example;\nclass MathSupport {}",
        );
        assert_eq!(run(&options).unwrap().plan.selected, [CALC]);
    }
}

#[test]
fn a_mid_run_project_edit_cannot_advance_the_baseline() {
    let (root, mut options) = project();
    mode(&mut options, "mutate");
    assert!(run(&options).unwrap().success);
    assert!(!root.path().join(STATE).exists());
}

#[test]
fn differential_verification() {
    // The verifier launches this exact test twice, each time in the fixture's root.
    if std::env::var_os("TIACORE_TEST_GRADLE_PHASE").is_some() {
        assert!(run(&options(Path::new("."))).unwrap().success);
        return;
    }
    let (root, options) = project();
    assert_eq!(run(&options).unwrap().plan.mode, Mode::Full);
    let state = root.path().join(STATE);
    let before = fs::read(&state).unwrap();
    write(
        root.path(),
        "src/main/java/com/example/MathSupport.java",
        "package com.example;\nclass MathSupport { int i; }",
    );
    let receipt = verify(&TiaVerificationOptions {
        command: std::env::current_exe().unwrap().to_str().unwrap().into(),
        arguments: Some(vec!["--exact".into(), "differential_verification".into()]),
        cwd: Some(root.path().to_str().unwrap().into()),
        environment: Some([("TIACORE_TEST_GRADLE_PHASE".into(), Some("1".into()))].into()),
        artifacts_directory: None,
        keep_artifacts: None,
        output: None,
    })
    .unwrap();
    assert!(receipt.verified && receipt.success, "{receipt:#?}");
    assert_eq!(receipt.performance.selective_executed_tests, 1);
    assert_eq!(receipt.performance.full_executed_tests, 2);
    assert_eq!(fs::read(state).unwrap(), before);
}
