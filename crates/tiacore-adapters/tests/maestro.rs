use std::{fs, path::Path};

use tiacore_adapters::{
    maestro::{create_graph, discover, plan, run, Options},
    RunOptions,
};
use tiacore_assurance::verify::{verify, TiaVerificationOptions};
use tiacore_engine::plan::protocol::UnknownChange;
use tiacore_wire::protocol::{EdgeKind, TiaImpactPlanMode as Mode};

const STATE: &str = ".tia/maestro/state.json";
const LOGIN: &str = "maestro:app:e2e/login.yaml";
const SETTINGS: &str = "maestro:app:e2e/settings.yaml";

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
            command_arguments: Some(vec!["fake-maestro.sh".into()]),
            ..RunOptions::default()
        },
        ..Options::default()
    }
}

fn project() -> (tempfile::TempDir, Options) {
    let root = tempfile::tempdir().unwrap();
    for file in [
        "fake-maestro.sh",
        "e2e/ignored.yaml",
        "e2e/login.yaml",
        "e2e/settings.yaml",
    ] {
        let path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("tests/fixtures/maestro-project")
            .join(file);
        write(root.path(), file, &fs::read_to_string(path).unwrap());
    }
    let options = options(root.path());
    (root, options)
}

#[test]
fn cold_then_selective_tracks_both_flow_directions_and_locks_the_device() {
    let (root, mut options) = project();
    options.max_concurrency = 8;
    let first = run(&options).unwrap();
    assert!(first.success);
    assert_eq!(first.plan.mode, Mode::Full);
    assert_eq!(first.executions.len(), 3);
    assert_eq!(first.plan.resource_locks, ["maestro-device"]);
    assert_eq!(plan(&options).unwrap().mode, Mode::Skip);
    write(root.path(), "e2e/login.yaml",
        "appId: ${APP_ID}\nname: Sign in\ntags: [identity, health]\n---\n- launchApp\n- tapOn: Login\n");
    let selected = run(&options).unwrap();
    assert_eq!(selected.plan.mode, Mode::Selective);
    assert_eq!(selected.plan.selected, [LOGIN, SETTINGS]);
    let log = fs::read_to_string(root.path().join(".tia/maestro.log")).unwrap();
    assert_eq!(log.lines().count(), 5);
    assert!(log.lines().nth(3).unwrap().ends_with("login.yaml"));
    assert!(log.lines().nth(4).unwrap().ends_with("settings.yaml"));
    options.common.changes = Some(vec!["e2e/settings.yaml".into()]);
    options.common.graph = Some(create_graph(&options).unwrap());
    assert_eq!(plan(&options).unwrap().selected, [LOGIN, SETTINGS]);
}

#[test]
fn all_documents_and_nested_commands_reach_scripts_media_and_filtered_helpers() {
    let (root, mut options) = project();
    options.include_tags = vec!["health".into()];
    options.exclude_tags = vec!["helper".into()];
    for (file, text) in [
        ("e2e/main.yaml", "tags: [health]\nonFlowStart:\n  - runScript: scripts/start.js\n---\n- repeat:\n    times: 2\n    commands:\n      - runFlow: {file: helpers/first.yml}\n---\n- addMedia: [images/cat.png]\n- runFlow: unknown.yaml\n"),
        ("e2e/helpers/first.yml", "tags: [health, helper]\n---\n- runFlow: second.yaml\n- runScript: {file: ../../shared/seed.js}\n"),
        ("e2e/helpers/second.yaml", "- runFlow: ../login.yaml\n- addMedia:\n    files: [../images/dog.png]\n"),
        ("e2e/scripts/start.js", "output.ready = true"),
        ("shared/seed.js", "output.seed = 1"),
        ("e2e/images/cat.png", "cat"),
        ("e2e/images/dog.png", "dog"),
    ] { write(root.path(), file, text); }
    let suites = discover(&options).unwrap();
    assert_eq!(suites.len(), 3);
    assert_eq!(suites[1].depends_on, [LOGIN]);
    assert_eq!(suites[0].app_id.as_deref(), Some("${APP_ID}"));
    let graph = create_graph(&options).unwrap();
    let main = "maestro:app:e2e/main.yaml";
    let fixtures: Vec<_> = graph
        .observations
        .iter()
        .filter(|o| o.suite_id == main && o.kind == EdgeKind::Fixture)
        .map(|o| o.source.as_str())
        .collect();
    assert_eq!(
        fixtures,
        [
            "e2e/login.yaml",
            "e2e/helpers/first.yml",
            "e2e/helpers/second.yaml",
            "e2e/images/cat.png",
            "e2e/images/dog.png",
            "e2e/scripts/start.js",
            "shared/seed.js"
        ]
    );
    assert!(run(&options).unwrap().success);
    for file in &fixtures[1..] {
        let path = root.path().join(file);
        let text = fs::read_to_string(&path).unwrap();
        fs::write(path, format!("{text}\n")).unwrap();
        let result = run(&options).unwrap();
        assert_eq!(result.plan.selected, [LOGIN, main], "{file}");
        assert_eq!(result.executions.len(), 2);
    }
}

#[test]
fn unknown_variable_assets_do_not_make_partial_script_evidence_look_complete() {
    let (root, mut options) = project();
    write(
        root.path(),
        "e2e/a.yaml",
        "- runScript: scripts/local.js\n- runScript: ../../outside.js",
    );
    write(root.path(), "e2e/b.yaml", "- runScript: ${DIR}/seed.js\n");
    write(
        root.path(),
        "e2e/helper.yaml",
        "tags: [helper]\n---\n- runFlow: ../../unreachable.yaml",
    );
    options.exclude_tags.push("helper".into());
    let graph = create_graph(&options).unwrap();
    assert!(!graph.observations.iter().any(|o| o.source.ends_with(".js")));
    options.common.graph = Some(graph);
    options.common.changes = Some(vec!["e2e/scripts/local.js".into()]);
    assert_eq!(plan(&options).unwrap().mode, Mode::Full);
}

#[test]
fn custom_root_config_and_metadata_fallbacks() {
    let (root, mut options) = project();
    options.flows = ".maestro".into();
    for (file, text) in [
        ("config.yaml", "not: [a, flow]"),
        ("config.yml", "flows: []"),
        ("nested/config.yaml", "- launchApp"),
        (".hidden.yaml", "- launchApp"),
        (
            "blank.yaml",
            "name: '   '\ntags: [z, true, 4, a]\nappId: 5\n---\n- launchApp",
        ),
        ("empty.yml", ""),
        ("single.yaml", "- runFlow: nested/config.yaml"),
    ] {
        write(root.path(), &format!(".maestro/{file}"), text);
    }
    let suites = discover(&options).unwrap();
    assert_eq!(suites.len(), 4);
    assert_eq!(suites[0].tags, ["a", "z"]);
    assert_eq!(suites[0].name, ".maestro/blank.yaml");
    assert_eq!(suites[0].app_id, None);
    assert_eq!(suites[3].depends_on, [suites[2].id.clone()]);
    options.common.on_unknown_change = UnknownChange::Ignore;
    assert_eq!(run(&options).unwrap().plan.mode, Mode::Full);
    for file in ["config.yaml", "config.yml"] {
        write(root.path(), &format!(".maestro/{file}"), "flows: ['*']");
        let result = run(&options).unwrap();
        assert_eq!(result.plan.mode, Mode::Full);
        assert!(result.plan.reason.contains("workspace configuration"));
    }
}

#[test]
fn invalid_late_document_and_out_of_project_flow_abort_before_execution() {
    let (root, options) = project();
    write(
        root.path(),
        "e2e/bad.yaml",
        "appId: app\n---\n- launchApp\n---\ninvalid: [\n",
    );
    assert!(run(&options).unwrap_err().to_string().contains("bad.yaml"));
    write(root.path(), "e2e/bad.yaml", "- runFlow: ../../outside.yaml");
    assert!(run(&options)
        .unwrap_err()
        .to_string()
        .contains("project-relative"));
    assert!(!root.path().join(".tia/maestro.log").exists());
    assert!(!root.path().join(STATE).exists());
}

#[test]
fn tag_filter_and_metadata_edit_change_the_catalog() {
    let (root, mut options) = project();
    options.include_tags = vec!["health".into()];
    options.exclude_tags = vec!["identity".into()];
    let suites = discover(&options).unwrap();
    assert_eq!(suites.len(), 1);
    assert!(suites[0].depends_on.is_empty());
    let first = create_graph(&options).unwrap();
    assert!(first
        .observations
        .iter()
        .any(|o| o.source == "e2e/login.yaml"));
    write(
        root.path(),
        "e2e/settings.yaml",
        "appId: ${APP_ID}\nname: Renamed\ntags: [settings, health]\n---\n- runFlow: login.yaml\n",
    );
    let second = create_graph(&options).unwrap();
    assert_ne!(first.fingerprint, second.fingerprint);
    assert_eq!(
        second.fingerprint,
        create_graph(&options).unwrap().fingerprint
    );
}

#[test]
fn cycles_and_self_references_terminate_and_do_not_add_duplicate_edges() {
    let (root, options) = project();
    write(
        root.path(),
        "e2e/a.yaml",
        "- runFlow: b.yaml\n- runFlow: a.yaml",
    );
    write(root.path(), "e2e/b.yaml", "- runFlow: a.yaml");
    let graph = create_graph(&options).unwrap();
    let sources = graph
        .observations
        .iter()
        .filter(|o| o.suite_id.ends_with("/a.yaml"))
        .map(|o| o.source.as_str())
        .collect::<Vec<_>>();
    assert_eq!(sources, ["e2e/a.yaml", "e2e/b.yaml"]);
    assert!(run(&options).unwrap_err().to_string().contains("cycle"));
    assert!(!root.path().join(STATE).exists());
}

#[test]
fn failed_flow_does_not_advance_the_previous_state() {
    let (root, mut options) = project();
    assert!(run(&options).unwrap().success);
    let before = fs::read(root.path().join(STATE)).unwrap();
    write(
        root.path(),
        "e2e/ignored.yaml",
        "name: renamed\n---\n- launchApp",
    );
    options
        .common
        .environment
        .insert("FAIL_FILE".into(), "ignored.yaml".into());
    let failed = run(&options).unwrap();
    assert!(!failed.success);
    assert_eq!(failed.status, 7);
    assert_eq!(failed.executions.len(), 3);
    assert_eq!(fs::read(root.path().join(STATE)).unwrap(), before);
    assert_eq!(plan(&options).unwrap().mode, Mode::Full);
}

#[test]
fn differential_verification() {
    // The verifier launches this exact test twice, each time in the fixture's root.
    if std::env::var_os("TIACORE_TEST_MAESTRO_PHASE").is_some() {
        assert!(run(&options(Path::new("."))).unwrap().success);
        return;
    }
    let (root, options) = project();
    assert_eq!(run(&options).unwrap().plan.mode, Mode::Full);
    let state = root.path().join(STATE);
    let before = fs::read(&state).unwrap();
    write(root.path(), "e2e/ignored.yaml", "appId: ${APP_ID}\nname: Ignored experimental flow\ntags: [experimental]\n---\n- launchApp\n- tapOn: Confirm\n");
    let receipt = verify(&TiaVerificationOptions {
        command: std::env::current_exe().unwrap().to_str().unwrap().into(),
        arguments: Some(vec!["--exact".into(), "differential_verification".into()]),
        cwd: Some(root.path().to_str().unwrap().into()),
        environment: Some([("TIACORE_TEST_MAESTRO_PHASE".into(), Some("1".into()))].into()),
        artifacts_directory: None,
        keep_artifacts: None,
        output: None,
    })
    .unwrap();
    assert!(receipt.verified && receipt.success, "{receipt:#?}");
    assert_eq!(receipt.performance.selective_executed_tests, 1);
    assert_eq!(receipt.performance.full_executed_tests, 3);
    assert_eq!(fs::read(state).unwrap(), before);
}
