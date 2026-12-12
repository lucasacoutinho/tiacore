mod common;

use std::{
    fs,
    io::{self, Write},
    path::Path,
};

use common::{invoke_with, read, root};
use serde_json::{json, Value};
use tiacore_cli::{run_cli, CliIo, VERSION};

fn check<'a>(value: &'a Value, id: &str) -> &'a Value {
    value["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|check| check["id"] == id)
        .unwrap()
}

fn host(io: &mut CliIo<'_>) {
    io.env = std::env::vars_os().collect();
    io.node_version = Some("v26.3.0".into());
}

fn peer(cwd: &Path, name: &str, version: &str) {
    let package = cwd.join("node_modules").join(name);
    fs::create_dir_all(&package).unwrap();
    fs::write(
        package.join("package.json"),
        json!({"name": name, "version":version}).to_string(),
    )
    .unwrap();
}

#[test]
fn checks_runtime_peers_git_and_writable_locations_without_writing() {
    let root = root();
    let result = invoke_with(root.path(), &["doctor", "--json"], host);
    result.ok();
    let report = result.json();
    assert_eq!(report["ok"], true);
    assert_eq!(report["tiacore"], VERSION);
    assert!(report.get("perf").is_none());
    assert_eq!(
        check(&report, "node")["detail"],
        "v26.3.0 satisfies ^22.12.0 || >=24.0.0"
    );
    assert_eq!(check(&report, "git")["status"], "ok");
    assert_eq!(check(&report, "peer:vitest")["status"], "info");
    assert_eq!(
        check(&report, "typescript")["detail"],
        "not installed; tiacore does not need it"
    );
    assert_eq!(check(&report, "cache")["status"], "ok");
    assert_eq!(check(&report, "crash")["status"], "ok");
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);

    let project = root.path().join("packages/app");
    fs::create_dir_all(&project).unwrap();
    peer(root.path(), "vitest", "3.9.0");
    peer(root.path(), "typescript", "5.0.0");
    let result = invoke_with(&project, &["doctor", "--json"], |io| {
        host(io);
        io.bun_version = Some("1.4.4".into());
    });
    assert_eq!(result.code, 1);
    assert!(result.stderr.is_empty());
    let report = result.json();
    assert_eq!(report["checks"][1]["id"], "bun");
    assert_eq!(check(&report, "node")["title"], "Node.js compatibility");
    assert_eq!(check(&report, "peer:vitest")["status"], "fail");
    assert_eq!(check(&report, "typescript")["detail"], "5.0.0 found");
}

#[test]
fn measures_cold_and_warm_runs_and_exports_the_same_trace() {
    let root = root();
    let temporary = root.path().join("tmp");
    fs::create_dir(&temporary).unwrap();
    let result = invoke_with(root.path(), &["doctor", "--perf", "--json"], |io| {
        host(io);
        for (key, value) in [
            ("TMPDIR", "tmp"),
            ("TIACORE_TRACE_OUT", "obs/trace.json"),
            ("TIACORE_METRICS_OUT", "obs/metrics.txt"),
        ] {
            io.env.insert(key.into(), value.into());
        }
    });
    result.ok();
    let report = result.json();
    let perf = &report["perf"];
    assert_eq!(perf["project"]["testFiles"], 40, "{report}");
    let phases = perf["phases"].as_array().unwrap();
    assert_eq!(phases.len(), 4);
    assert!(phases
        .iter()
        .all(|phase| phase["milliseconds"].as_f64().unwrap() > 0.0));
    assert!(phases
        .windows(2)
        .all(|pair| pair[0]["milliseconds"].as_f64().unwrap()
            >= pair[1]["milliseconds"].as_f64().unwrap()));
    let trace = read(root.path(), "obs/trace.json");
    let spans = trace["spans"].as_array().unwrap();
    let command = spans
        .iter()
        .find(|span| span["name"] == "tia.cli.doctor")
        .unwrap();
    let summaries = perf["spans"].as_array().unwrap();
    for name in [
        "tia.prepare",
        "tia.commit",
        "tia.baseline.snapshot",
        "tia.store.commit",
    ] {
        assert!(summaries.iter().any(|span| span["name"] == name));
        let span = spans.iter().find(|span| span["name"] == name).unwrap();
        assert_eq!(span["traceId"], command["traceId"]);
    }
    let metrics = fs::read_to_string(root.path().join("obs/metrics.txt")).unwrap();
    assert!(metrics.contains("tia_runs_total{outcome=\"success\"} 1"));
    assert_eq!(fs::read_dir(temporary).unwrap().count(), 0);
    assert!(!root.path().join(".tia").exists());
    let text = invoke_with(root.path(), &["doctor", "--perf"], host);
    text.ok();
    assert!(text.stdout.contains("Slowest phases"));
    assert!(text.stdout.contains("Time inside the engine, by span"));
    assert!(text.stdout.ends_with("No problems found.\n"));
}

#[cfg(unix)]
#[test]
fn reports_a_read_only_cache_without_touching_it() {
    use std::os::unix::fs::PermissionsExt;

    if rustix::process::getuid().is_root() {
        return;
    }
    let root = root();
    let locked = root.path().join("locked");
    fs::create_dir(&locked).unwrap();
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o500)).unwrap();
    let result = invoke_with(
        root.path(),
        &[
            "doctor",
            "--cache-dir",
            "locked/.tia",
            "--output",
            "doctor.json",
        ],
        host,
    );
    fs::set_permissions(&locked, fs::Permissions::from_mode(0o700)).unwrap();
    assert_eq!(result.code, 1);
    assert_eq!(
        result.stderr,
        "tiacore doctor found problems; see doctor.json\n"
    );
    assert!(result.stdout.is_empty());
    let report = read(root.path(), "doctor.json");
    assert_eq!(check(&report, "cache")["status"], "fail");
    assert!(!locked.join(".tia").exists());
}

#[cfg(unix)]
#[test]
fn warns_for_vitest_under_a_symlink_with_older_vite() {
    let root = root();
    let real = root.path().join("real");
    let link = root.path().join("link");
    peer(&real, "vite", "7.1.0");
    peer(&real, "vitest", "4.1.0");
    std::os::unix::fs::symlink(&real, &link).unwrap();
    let result = invoke_with(&link, &["doctor", "--json"], host);
    result.ok();
    let report = result.json();
    assert_eq!(check(&report, "vitest-symlink-root")["status"], "warn");
    assert!(check(&report, "vitest-symlink-root")["detail"]
        .as_str()
        .unwrap()
        .contains("Vite 6 and 7 drop source dependencies"));
    peer(&real, "vite", "8.3.8");
    let result = invoke_with(&link, &["doctor", "--json"], host);
    result.ok();
    assert!(result.json()["checks"]
        .as_array()
        .unwrap()
        .iter()
        .all(|check| check["id"] != "vitest-symlink-root"));
}

#[test]
fn writes_crashes_for_defects_and_skips_expected_errors() {
    struct Panics;
    impl Write for Panics {
        fn write(&mut self, _bytes: &[u8]) -> io::Result<usize> {
            panic!("output host exploded");
        }
        fn flush(&mut self) -> io::Result<()> {
            Ok(())
        }
    }
    let root = root();
    let failed = invoke_with(root.path(), &["doctor", "--graph", "missing.json"], |io| {
        io.env.insert("TIACORE_CRASH_DIR".into(), "reports".into());
    });
    assert_eq!(failed.code, 1);
    assert!(!root.path().join("reports").exists());
    let mut stdout = Panics;
    let mut stderr = Vec::new();
    let mut stdin = io::empty();
    let mut cli = CliIo::new(&mut stdin, &mut stdout, &mut stderr, root.path());
    cli.env.insert("TIACORE_CRASH_DIR".into(), "reports".into());
    assert_eq!(run_cli(["doctor", "--json"], &mut cli), 1);
    let report = fs::read_dir(root.path().join("reports"))
        .unwrap()
        .next()
        .unwrap()
        .unwrap()
        .path();
    let body: Value = serde_json::from_slice(&fs::read(&report).unwrap()).unwrap();
    assert_eq!(body["argv"], json!(["doctor", "--json"]));
    assert!(body["cause"]
        .as_str()
        .unwrap()
        .contains("output host exploded"));
    assert!(String::from_utf8(stderr)
        .unwrap()
        .contains(&format!("TIA crash report written to {}", report.display())));
}
