use std::{fs, path::Path};

use serde::Serialize;
use serde_json::Value;
use tiacore_observe::{crash::redact_url, ObservabilityConfig};

use crate::{io::platform, semver_range::satisfies, CliIo, VERSION};

const NODE_ENGINES: &str = "^22.12.0 || >=24.0.0";
const PEER_RANGES: &[(&str, &str)] = &[
    ("@playwright/test", ">=1.46.0 <2.0.0"),
    ("vite", ">=6.0.0 <9.0.0"),
    ("vitest", ">=4.1.0 <6.0.0"),
];
const VITEST_ON_BUN: &str = "The Vitest plugin under Bun (bunx --bun vitest run) is best-effort: it records and replays, and @effect/vitest fiber attribution needs Node.js.";

#[derive(Clone, Copy, PartialEq, Serialize)]
#[serde(rename_all = "lowercase")]
pub(crate) enum Status {
    Fail,
    Info,
    Ok,
    Warn,
}

#[derive(Serialize)]
pub(crate) struct Check {
    pub detail: String,
    pub id: String,
    pub status: Status,
    pub title: String,
}

impl Check {
    pub(crate) fn new(
        id: impl Into<String>,
        title: &str,
        status: Status,
        detail: impl Into<String>,
    ) -> Self {
        Self {
            detail: detail.into(),
            id: id.into(),
            status,
            title: title.into(),
        }
    }
}

use Status::*;

pub(crate) fn self_check(
    io: &CliIo<'_>,
    cache: &Path,
    observe: &ObservabilityConfig,
) -> Vec<Check> {
    let (os, arch) = platform();
    let mut checks = vec![Check::new(
        "tiacore",
        "tiacore",
        Ok,
        format!("{VERSION} on {os}/{arch}"),
    )];
    let version = io
        .node_version
        .clone()
        .or_else(|| process_text(io, "node", &["--version"]));
    if let Some(version) = version {
        checks.extend(runtime_checks(&version, io.bun_version.as_deref()));
    } else {
        checks.push(Check::new(
            "node",
            "Node.js",
            Warn,
            "Node.js was not found on PATH",
        ));
    }
    checks.extend(git_checks(io));
    let mut vite = None;
    let mut vitest = None;
    for (name, range) in PEER_RANGES {
        let version = installed_version(&io.cwd, name);
        let (status, detail) = match &version {
            Some(version) => range_result(version, range),
            None => (
                Info,
                format!(
                    "not installed; needed only for the {name} integration (supported {range})"
                ),
            ),
        };
        checks.push(Check::new(format!("peer:{name}"), name, status, detail));
        match *name {
            "vite" => vite = version,
            "vitest" => vitest = version,
            _ => {}
        }
    }
    if let Some(check) = symlinked_vitest(&io.cwd, vite.as_deref(), vitest.as_deref()) {
        checks.push(check);
    }
    let (status, detail) = installed_version(&io.cwd, "typescript").map_or(
        (Info, "not installed; tiacore does not need it".into()),
        |version| (Ok, format!("{version} found")),
    );
    checks.push(Check::new("typescript", "typescript", status, detail));
    checks.push(writable("cache", "Cache directory", cache));
    checks.push(writable(
        "crash",
        "Crash report directory",
        &observe.crash_directory,
    ));
    checks.push(observability(observe, io.env("TIACORE_OTLP_HEADERS")));
    checks
}

fn range_result(version: &str, range: &str) -> (Status, String) {
    match satisfies(version, range) {
        Some(true) => (Ok, format!("{version} satisfies {range}")),
        Some(false) => (Fail, format!("{version} does not satisfy {range}")),
        None => (Warn, format!("cannot compare {version}")),
    }
}

fn runtime_checks(node: &str, bun: Option<&str>) -> Vec<Check> {
    let mut checks = Vec::new();
    let title = if let Some(bun) = bun.filter(|value| !value.is_empty()) {
        checks.push(Check::new(
            "bun",
            "Bun",
            Ok,
            format!("{bun} (Node.js compatibility {node}). {VITEST_ON_BUN}"),
        ));
        "Node.js compatibility"
    } else {
        "Node.js"
    };
    let (status, mut detail) = range_result(node, NODE_ENGINES);
    if status == Fail {
        detail.push_str("; install a supported Node.js");
    }
    checks.push(Check::new("node", title, status, detail));
    checks
}

fn process_text(io: &CliIo<'_>, executable: &str, args: &[&str]) -> Option<String> {
    let result = io.command(executable, &io.cwd).args(args).output().ok()?;
    result
        .status
        .success()
        .then(|| String::from_utf8_lossy(&result.stdout).trim().into())
}

fn git_checks(io: &CliIo<'_>) -> Vec<Check> {
    let Some(version) = process_text(io, "git", &["--version"]) else {
        return vec![Check::new(
            "git",
            "git",
            Warn,
            "git was not found on PATH; tiacore falls back to file snapshots, which are slower",
        )];
    };
    let (status, detail) = if process_text(io, "git", &["rev-parse", "--is-inside-work-tree"])
        .as_deref()
        == Some("true")
    {
        (Ok, format!("{} is in a work tree", io.cwd.display()))
    } else {
        (
            Info,
            format!("{} is not in a git work tree", io.cwd.display()),
        )
    };
    vec![
        Check::new("git", "git", Ok, version),
        Check::new("repository", "Git repository", status, detail),
    ]
}

fn installed_version(cwd: &Path, name: &str) -> Option<String> {
    for directory in cwd.ancestors() {
        let path = directory
            .join("node_modules")
            .join(name)
            .join("package.json");
        if let std::result::Result::Ok(bytes) = fs::read(path) {
            let value: Value = serde_json::from_slice(&bytes).ok()?;
            return value["version"].as_str().map(str::to_owned);
        }
    }
    None
}

fn symlinked_vitest(cwd: &Path, vite: Option<&str>, vitest: Option<&str>) -> Option<Check> {
    let vitest = vitest?;
    let (version, range, name) = vite.map_or((vitest, "<5.0.0", "Vitest"), |version| {
        (version, "<8.0.0", "Vite")
    });
    if satisfies(version, range) != Some(true) {
        return None;
    }
    let real = fs::canonicalize(cwd).ok()?;
    (real != cwd).then(|| Check::new("vitest-symlink-root", "Vitest symlinked root", Warn, format!(
        "{} resolves to {} under {name} {version}; Vite 6 and 7 drop source dependencies under a symlinked root. Run from {} or upgrade to Vite 8 / Vitest 5.",
        cwd.display(), real.display(), real.display(),
    )))
}

fn writable(id: &str, title: &str, path: &Path) -> Check {
    let directory = path
        .ancestors()
        .find(|entry| entry.exists())
        .unwrap_or(path);
    if !can_write(directory) {
        Check::new(
            id,
            title,
            Fail,
            format!("{} is not writable", directory.display()),
        )
    } else if directory == path {
        Check::new(
            id,
            title,
            Ok,
            format!("{} is writable", directory.display()),
        )
    } else {
        Check::new(
            id,
            title,
            Ok,
            format!(
                "{} does not exist yet; {} is writable",
                path.display(),
                directory.display()
            ),
        )
    }
}

#[cfg(unix)]
fn can_write(path: &Path) -> bool {
    rustix::fs::access(path, rustix::fs::Access::WRITE_OK).is_ok()
}

#[cfg(not(unix))]
fn can_write(path: &Path) -> bool {
    fs::metadata(path).is_ok_and(|metadata| !metadata.permissions().readonly())
}

fn observability(config: &ObservabilityConfig, headers: Option<&str>) -> Check {
    let mut active = Vec::new();
    for (name, value) in [
        ("devtools", config.devtools.as_deref()),
        (
            "metricsFile",
            config.metrics_file.as_deref().and_then(Path::to_str),
        ),
        ("otlp", config.otlp_url.as_deref()),
        (
            "traceFile",
            config.trace_file.as_deref().and_then(Path::to_str),
        ),
    ] {
        if let Some(value) = value {
            active.push(format!("{name}={}", redact_url(value)));
        }
    }
    if !config.otlp_headers.is_empty() {
        let mut names = Vec::new();
        for pair in headers.unwrap_or_default().split(',') {
            if let Some((name, _)) = pair.split_once('=') {
                let name = name.trim();
                if config.otlp_headers.contains_key(name) && !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        active.push(format!("otlpHeaders={}", names.join(" ")));
    }
    let detail = if active.is_empty() {
        "off; see docs/observability.md to turn it on".into()
    } else {
        active.join(", ")
    };
    Check::new("observability", "Observability", Info, detail)
}

#[cfg(test)]
mod tests {
    use super::runtime_checks;
    use serde_json::json;

    #[test]
    fn runtime_checks_cover_node_versions_and_bun_ordering() {
        for (version, expected) in [
            ("v22.12.0", "ok"),
            ("v22.11.0", "fail"),
            ("v20.0.0", "fail"),
        ] {
            let rows = serde_json::to_value(runtime_checks(version, None)).unwrap();
            assert_eq!(rows[0]["status"], expected);
            assert_eq!(rows[0]["title"], "Node.js");
        }
        let rows = serde_json::to_value(runtime_checks("v20.0.0", Some("1.4.4"))).unwrap();
        assert_eq!(rows[0]["id"], "bun");
        assert!(rows[0]["detail"]
            .as_str()
            .unwrap()
            .contains("1.4.4 (Node.js compatibility v20.0.0)"));
        assert_eq!(rows[1]["id"], "node");
        assert_eq!(rows[1]["title"], "Node.js compatibility");
        assert_eq!(rows[1]["status"], "fail");
        assert_eq!(
            serde_json::to_value(runtime_checks("v22.12.0", Some(""))).unwrap(),
            serde_json::to_value(runtime_checks("v22.12.0", None)).unwrap()
        );
        assert_ne!(rows, json!([]));
    }
}
