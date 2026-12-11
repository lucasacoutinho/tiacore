mod common;

use std::{fs, path::Path};

use common::{binary, root, Captured};
use serde_json::{json, Value};

fn write(root: &Path, name: &str, content: &str) {
    let file = root.join(name);
    fs::create_dir_all(file.parent().unwrap()).unwrap();
    fs::write(file, content).unwrap();
}

fn plan_line(result: &Captured) -> (Value, &str) {
    let (line, output) = result.stdout.split_once('\n').unwrap_or_else(|| {
        panic!(
            "missing plan in {:?}, stderr: {}",
            result.stdout, result.stderr
        )
    });
    (serde_json::from_str(line).unwrap(), output)
}

#[test]
fn cargo_streams_the_plan_and_real_workspace_tests_and_propagates_failure() {
    let dir = root();
    let workspace = dir.path().join("workspace");
    write(
        &workspace,
        "Cargo.toml",
        "[workspace]\nmembers = [\"one\", \"two\"]\nresolver = \"2\"\n",
    );
    for name in ["one", "two"] {
        write(
            &workspace,
            &format!("{name}/Cargo.toml"),
            &format!("[package]\nname = \"{name}\"\nversion = \"0.1.0\"\nedition = \"2021\"\n"),
        );
        write(
            &workspace,
            &format!("{name}/src/lib.rs"),
            &format!("#[test] fn example() {{ println!(\"testing {name}\"); }}\n"),
        );
    }
    let args = [
        "cargo",
        "--root",
        "workspace",
        "--cargo",
        env!("CARGO"),
        "--cache-dir=impact",
        "--project=demo",
        "--env-allow=PATH",
        "--env-allow=RUSTC",
        "--env-fingerprint-suffix=ci",
        "--ignore-change=docs/**",
        "--ignore-change=*.md",
        "--on-unknown-change=ignore",
    ];
    let test = ["--", "--offline", "--", "--nocapture"];
    let run = |flags: &[&str]| binary(dir.path(), &[&args[..], flags, &test].concat());
    let first = run(&["--json"]);
    assert_eq!(first.code, 0, "{}", first.stderr);
    let (line, output) = plan_line(&first);
    assert_eq!(line["plan"]["mode"], "full");
    assert_eq!(
        line["plan"]["selected"],
        json!(["cargo-package:one", "cargo-package:two"])
    );
    assert_eq!(line["packages"], json!(["one", "two"]));
    assert!(
        output.contains("testing one") && output.contains("testing two"),
        "{output}"
    );
    assert!(workspace.join("impact/state.json").is_file());
    let skip = run(&[]);
    assert_eq!(skip.code, 0, "{}", skip.stderr);
    assert!(
        skip.stdout.starts_with("tiacore-cargo: skip:"),
        "{}",
        skip.stdout
    );

    write(
        &workspace,
        "two/src/lib.rs",
        "#[test] fn broken() { panic!(\"failed\"); }\n",
    );
    let failure = run(&["--packages", "one", "-packages=two", "--force", "--json"]);
    assert_eq!(failure.code, 101, "{}", failure.stderr);
    assert_eq!(plan_line(&failure).0["packages"], json!(["one", "two"]));
}

#[test]
fn runner_options_reject_invalid_policy_and_conflicting_paths_before_execution() {
    let dir = root();
    for name in ["cargo", "go", "gradle", "k6", "maestro"] {
        let result = binary(dir.path(), &[name, "--on-unknown-change", "skip"]);
        assert_eq!(result.code, 1);
        assert!(result.stdout.is_empty());
        assert!(result
            .stderr
            .contains("--on-unknown-change must be full or ignore"));
    }
    for (args, message) in [
        (
            &["gradle", "--graph", "graph.json", "--cache-dir", "cache"][..],
            "--graph or --cache-dir",
        ),
        (&["k6", "--max-concurrency", "0"][..], "positive integer"),
        (
            &["maestro", "--max-concurrency", "-1"][..],
            "positive integer",
        ),
        (
            &[
                "k6",
                "--profile-root",
                "a",
                "--profile-root",
                "b",
                "--graph",
                "graph.json",
            ][..],
            "multiple --profile-root",
        ),
    ] {
        let result = binary(dir.path(), args);
        assert_eq!(result.code, 1, "{args:?}");
        assert!(result.stdout.is_empty());
        assert!(result.stderr.contains(message), "{}", result.stderr);
    }
}

#[cfg(unix)]
mod external {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    fn script(root: &Path, body: &str) {
        write(root, "runner", &format!("#!/bin/sh\nset -eu\n{body}\n"));
        fs::set_permissions(root.join("runner"), fs::Permissions::from_mode(0o755)).unwrap();
    }

    #[test]
    fn gradle_passes_arguments_and_class_filters_and_reads_custom_reports() {
        let dir = root();
        let app = dir.path().join("app");
        write(
            &app,
            "unit/HelloTest.java",
            "package example;\nclass HelloTest {}",
        );
        write(&app, "other/ByeTest.kt", "package example\nclass ByeTest");
        write(&app, "main/Hello.java", "package example;\nclass Hello {}");
        write(&app, "shared/Bye.kt", "package example\nclass Bye");
        script(
            &app,
            r#"
printf '%s\n' "$@"
mkdir -p reports/test
echo '<testsuite><testcase classname="example.HelloTest" name="works"/></testsuite>' > reports/test/TEST-Hello.xml
echo '<testsuite><testcase classname="example.ByeTest" name="works"/></testsuite>' > reports/TEST-Bye.xml
"#,
        );
        let args = [
            "gradle",
            "--root",
            "app",
            "--project=demo",
            "--graph=recorded.json",
            "--command=sh",
            "--command-arg=runner",
            "--command-arg=--offline",
            "--task=checkDebug",
            "--test-root=unit",
            "--test-root=other",
            "--source-root=main",
            "--source-root=shared",
            "--reports-dir=unused",
            "--reports-dir=reports/",
            "--change=main/Hello.java",
            "--change=shared/Bye.kt",
            "--fingerprint=demo-build",
            "--environment-fingerprint=jdk21",
            "--json",
            "--",
            "--no-daemon",
            "-Pmessage=hello world",
        ];
        let result = binary(dir.path(), &args);
        result.ok();
        let (line, output) = plan_line(&result);
        assert_eq!(
            line["plan"]["selected"],
            json!([
                "gradle-junit:demo:other/ByeTest.kt",
                "gradle-junit:demo:unit/HelloTest.java",
            ])
        );
        assert_eq!(
            line["plan"]["changedFiles"],
            json!(["main/Hello.java", "shared/Bye.kt"])
        );
        assert_eq!(output, "--offline\n--no-daemon\n-Pmessage=hello world\ncheckDebug\n--tests\nexample.ByeTest\n--tests\nexample.HelloTest\n");
        let graph = common::read(&app, "recorded.json");
        assert_eq!(graph["fingerprint"], "demo-build");
        assert_eq!(graph["environmentFingerprint"], "jdk21");
        let sources = graph["knownSources"].as_array().unwrap();
        assert!(sources.contains(&json!("main/Hello.java")));
        assert!(sources.contains(&json!("shared/Bye.kt")));
    }

    #[test]
    fn gradle_requires_reports_by_default_and_allows_an_opt_out() {
        let dir = root();
        write(dir.path(), "src/test/java/Example.java", "class Example {}");
        script(dir.path(), "echo \"$*\"");
        let args = ["gradle", "--command", "./runner"];
        let missing = binary(dir.path(), &args);
        assert_eq!(missing.code, 1);
        assert!(missing.stdout.starts_with("tiacore-gradle: full:"));
        assert!(missing.stdout.ends_with("test --tests Example\n"));
        let optional = binary(dir.path(), &[&args[..], &["--no-require-reports"]].concat());
        optional.ok();
        assert!(!dir.path().join(".tia/gradle/state.json").exists());
    }

    #[test]
    fn maestro_filters_flows_and_reuses_automatic_state() {
        let dir = root();
        let app = dir.path().join("app");
        write(
            &app,
            "flows/login.yaml",
            "tags: [smoke]\n---\n- launchApp\n",
        );
        write(
            &app,
            "flows/slow.yaml",
            "tags: [smoke, slow]\n---\n- launchApp\n",
        );
        write(
            &app,
            "flows/other.yaml",
            "tags: [other]\n---\n- launchApp\n",
        );
        script(&app, "printf '%s\\n' \"$@\"");
        let args = [
            "maestro",
            "--root",
            "app",
            "--project=mobile",
            "--command=./runner",
            "--cache-dir=cache",
            "--flow-root=flows",
            "--include-tag=quick",
            "--include-tag=smoke",
            "--exclude-tag=manual",
            "--exclude-tag=slow",
            "--max-concurrency=2",
            "--ignore-change=docs/**",
            "--ignore-change=*.md",
            "--json",
            "--",
            "--device",
            "test device",
        ];
        let first = binary(dir.path(), &args);
        first.ok();
        let (line, output) = plan_line(&first);
        assert_eq!(
            line["plan"]["selected"],
            json!(["maestro:mobile:flows/login.yaml"])
        );
        assert_eq!(
            output,
            format!(
                "test\n--device\ntest device\n{}\n",
                app.canonicalize()
                    .unwrap()
                    .join("flows/login.yaml")
                    .display()
            )
        );
        assert!(app.join("cache/state.json").exists());
        write(&app, "docs/readme.txt", "new");
        write(&app, "README.md", "new");
        let second = binary(dir.path(), &args);
        second.ok();
        assert_eq!(second.json()["plan"]["mode"], "skip");
    }

    #[test]
    fn k6_limits_profiles_and_replays_explicit_changes() {
        let dir = root();
        for file in ["load/nightly.js", "load/smoke.js", "load/stress.ts"] {
            write(dir.path(), file, "export default function() {}");
        }
        script(dir.path(), "printf '%s\\n' \"$@\"");
        let args = [
            "k6",
            "--profile-root=load",
            "--allowed-profile=smoke",
            "--allowed-profile=stress",
            "--command=./runner",
            "--cache-dir=saved",
            "--change=load/stress.ts",
            "--change=unrelated",
            "--on-unknown-change=ignore",
            "--json",
            "--",
            "--quiet",
            "--tag",
            "team=test team",
        ];
        let first = binary(dir.path(), &args);
        first.ok();
        assert_eq!(
            plan_line(&first).0["plan"]["selected"],
            json!(["k6:default:load/smoke.js", "k6:default:load/stress.ts"])
        );
        assert!(dir.path().join("saved/graph.json").is_file());
        let second = binary(dir.path(), &args);
        second.ok();
        let (line, output) = plan_line(&second);
        assert_eq!(line["plan"]["mode"], "selective");
        assert_eq!(
            line["plan"]["selected"],
            json!(["k6:default:load/stress.ts"])
        );
        assert_eq!(
            output,
            format!(
                "run\n--quiet\n--tag\nteam=test team\n{}\n",
                dir.path()
                    .canonicalize()
                    .unwrap()
                    .join("load/stress.ts")
                    .display()
            )
        );
    }

    #[test]
    fn failed_runners_keep_their_exit_codes_and_stream_after_the_json_plan() {
        let dir = root();
        write(dir.path(), "src/test/java/Example.java", "class Example {}");
        write(
            dir.path(),
            "e2e/login.yml",
            "appId: demo\n---\n- launchApp\n",
        );
        write(
            dir.path(),
            "k6/profiles/load.js",
            "export default function() {}",
        );
        script(dir.path(), "echo started\necho failed >&2\nexit 23");
        for name in ["gradle", "maestro", "k6"] {
            let result = binary(
                dir.path(),
                &[name, "--command", "./runner", "--json", "--force"],
            );
            assert_eq!(result.code, 23, "{name}: {}", result.stderr);
            let (line, output) = plan_line(&result);
            assert_eq!(line["plan"]["mode"], "full");
            assert_eq!(line["plan"]["reason"], "policy requires a full run");
            assert_eq!(output, "started\n");
            assert_eq!(result.stderr, "failed\n");
            assert!(!dir.path().join(format!(".tia/{name}/state.json")).exists());
        }
    }

    #[test]
    fn multiple_roots_keep_independent_state_and_scope_profile_names() {
        let dir = root();
        for folder in ["a", "b"] {
            write(
                dir.path(),
                &format!("{folder}/login.yaml"),
                "appId: demo\n---\n- launchApp\n",
            );
            write(
                dir.path(),
                &format!("{folder}/{folder}.js"),
                "export default function() {}",
            );
        }
        write(dir.path(), "a/other.js", "export default function() {}");
        script(dir.path(), "exit 0");
        for (name, flag, filter) in [
            (
                "k6",
                "--profile-root",
                &[
                    "--allowed-profile=a",
                    "--allowed-profile=b",
                    "--cache-dir=cache",
                ][..],
            ),
            ("maestro", "--flow-root", &[][..]),
        ] {
            for (left, right, mode) in [("a", "b", "full"), ("b", "a", "skip")] {
                let args = [
                    name,
                    flag,
                    left,
                    flag,
                    right,
                    "--command",
                    "./runner",
                    "--json",
                ];
                let result = binary(dir.path(), &[&args[..], filter].concat());
                result.ok();
                let plans: Vec<Value> = result
                    .stdout
                    .lines()
                    .map(|line| serde_json::from_str(line).unwrap())
                    .collect();
                assert_eq!(plans.len(), 2);
                for line in plans {
                    assert_eq!(line["plan"]["mode"], mode, "{line}");
                    let selected = line["plan"]["selected"].as_array().unwrap();
                    assert_eq!(selected.len(), usize::from(mode == "full"));
                }
            }
        }
    }

    #[test]
    fn k6_validates_all_requested_profiles_before_launching_any_root() {
        let dir = root();
        for file in ["a/small.js", "a/shared.js", "b/shared.js"] {
            write(dir.path(), file, "export default function() {}");
        }
        script(dir.path(), "touch ran");
        for (profile, error) in [("shared", "duplicate"), ("missing", "unknown")] {
            let result = binary(
                dir.path(),
                &[
                    "k6",
                    "--profile-root=a",
                    "--profile-root=b",
                    "--command=./runner",
                    "--allowed-profile=small",
                    "--allowed-profile",
                    profile,
                ],
            );
            assert_eq!(result.code, 1);
            assert!(result.stderr.contains(error), "{}", result.stderr);
            assert!(result.stdout.is_empty());
            assert!(!dir.path().join("ran").exists());
        }
    }
}
