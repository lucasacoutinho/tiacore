use std::{
    fs::{self, File},
    io::{self, Read},
    path::Path,
    process::Command,
    sync::LazyLock,
};

use regex::Regex;
use serde::Serialize;
use sha2::{Digest, Sha256};
use tiacore_wire::{canonical::sha256_hex, TiaError};

use crate::{io_error, plan::protocol::UnknownChange, sorted_unique};

pub const DELETED_HASH: &str = "<deleted>";
pub const UNAVAILABLE_HASH: &str = "<unavailable>";
pub const MAX_HASHED_BYTES: u64 = 1 << 31;

static STRUCTURAL_FILE_PATTERN: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"^(?:package\.json|package-lock\.json|pnpm-lock\.yaml|yarn\.lock|bun\.lockb?|(?:tsconfig|jsconfig)(?:\.[^.]+)?\.json|(?:vite|vitest)(?:\.[^.]+)?\.config\.[cm]?[jt]s)$").unwrap()
});

pub fn is_structural_file(file: &str) -> bool {
    let mut parts = file.rsplit('/');
    parts
        .next()
        .is_some_and(|name| STRUCTURAL_FILE_PATTERN.is_match(name))
        && parts.all(|part| part == "..")
}

pub fn hash_bytes(data: impl AsRef<[u8]>) -> String {
    sha256_hex(data.as_ref())
}

pub fn hash_file(path: impl AsRef<Path>) -> String {
    fn read(path: &Path) -> io::Result<Option<String>> {
        let meta = fs::metadata(path)?;
        if !meta.is_file() || meta.len() >= MAX_HASHED_BYTES {
            return Ok(None);
        }
        let mut file = File::open(path)?.take(MAX_HASHED_BYTES);
        let mut digest = Sha256::new();
        let mut buffer = [0u8; 64 * 1024];
        let mut bytes = 0;
        loop {
            let count = match file.read(&mut buffer) {
                Ok(0) => break,
                Ok(count) => count,
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) => return Err(error),
            };
            bytes += count as u64;
            digest.update(&buffer[..count]);
        }
        Ok((bytes < MAX_HASHED_BYTES).then(|| {
            use std::fmt::Write as _;
            let mut hex = String::with_capacity(64);
            for byte in digest.finalize() {
                write!(hex, "{byte:02x}").expect("writing a digest to a string");
            }
            hex
        }))
    }
    match read(path.as_ref()) {
        Ok(Some(digest)) => digest,
        Err(error) if error.kind() == io::ErrorKind::NotFound => DELETED_HASH.into(),
        _ => UNAVAILABLE_HASH.into(),
    }
}

#[derive(Clone, Debug, Default)]
pub struct FingerprintOptions {
    pub exclude: Vec<String>,
    pub framework_fingerprint: String,
    pub ignore_changes: Vec<String>,
    pub include: Vec<String>,
    pub on_unknown_change: UnknownChange,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FingerprintEnvironment {
    pub arch: String,
    pub platform: String,
    pub node_version: String,
    pub bun_version: Option<String>,
    pub plugin_version: String,
}

impl FingerprintEnvironment {
    pub fn host(node_version: impl Into<String>, bun_version: Option<String>) -> Self {
        let arch = match std::env::consts::ARCH {
            "x86_64" => "x64",
            "x86" => "ia32",
            "aarch64" => "arm64",
            "powerpc64" => "ppc64",
            other => other,
        };
        let platform = match std::env::consts::OS {
            "macos" => "darwin",
            "windows" => "win32",
            other => other,
        };
        Self {
            arch: arch.into(),
            platform: platform.into(),
            node_version: node_version.into(),
            bun_version,
            plugin_version: env!("CARGO_PKG_VERSION").into(),
        }
    }

    pub fn detect_node() -> Self {
        let version = Command::new("node")
            .arg("--version")
            .output()
            .ok()
            .filter(|output| output.status.success())
            .and_then(|output| String::from_utf8(output.stdout).ok())
            .map(|version| version.trim().trim_start_matches('v').to_owned())
            .unwrap_or_default();
        Self::host(version, None)
    }
}

pub fn fingerprint_runtime(bun_version: Option<&str>) -> String {
    match bun_version
        .and_then(|version| version.split('.').next())
        .filter(|major| !major.is_empty())
    {
        Some(major) => format!("bun-{major}"),
        None => "node".into(),
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct FingerprintPayload<'a> {
    arch: &'a str,
    exclude: &'a [String],
    frameworks: &'a str,
    ignore_changes: &'a [String],
    include: &'a [String],
    node: &'a str,
    on_unknown_change: UnknownChange,
    platform: &'a str,
    plugin: &'a str,
    runtime: String,
    structural: Vec<(String, String)>,
}

pub fn project_fingerprint(
    root: impl AsRef<Path>,
    options: &FingerprintOptions,
    extra_files: &[String],
    environment: &FingerprintEnvironment,
) -> Result<String, TiaError> {
    let root = root.as_ref();
    let mut names = Vec::new();
    for entry in fs::read_dir(root).map_err(io_error)? {
        let entry = entry.map_err(io_error)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if STRUCTURAL_FILE_PATTERN.is_match(name)
            && entry.file_type().is_ok_and(|kind| kind.is_file())
        {
            names.push(name.to_owned());
        }
    }
    names.extend(extra_files.iter().filter(|file| !file.is_empty()).cloned());
    let structural = sorted_unique(names)
        .into_iter()
        .map(|name| {
            // node:path.join appends even if an extra file begins with a separator.
            let digest = hash_file(root.join(name.trim_start_matches(std::path::MAIN_SEPARATOR)));
            (name, digest)
        })
        .collect();
    let json = serde_json::to_vec(&FingerprintPayload {
        arch: &environment.arch,
        exclude: &options.exclude,
        frameworks: &options.framework_fingerprint,
        ignore_changes: &options.ignore_changes,
        include: &options.include,
        node: environment
            .node_version
            .split('.')
            .next()
            .unwrap_or_default(),
        on_unknown_change: options.on_unknown_change,
        platform: &environment.platform,
        plugin: &environment.plugin_version,
        runtime: fingerprint_runtime(environment.bun_version.as_deref()),
        structural,
    })
    .map_err(io_error)?;
    Ok(hash_bytes(json))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct RunnerPayload<'a> {
    core: &'a str,
    files: &'a [String],
    fingerprint: &'a str,
    runner: &'a str,
    #[serde(skip_serializing_if = "Option::is_none")]
    test_files: Option<&'a [String]>,
}

pub fn runner_fingerprint(
    core: &str,
    files: &[String],
    fingerprint: &str,
    runner: &str,
    test_files: Option<&[String]>,
) -> String {
    let mut files = files.to_vec();
    tiacore_core::canonical::sort_utf16(&mut files);
    let test_files = test_files.map(|paths| {
        let mut paths = paths.to_vec();
        tiacore_core::canonical::sort_utf16(&mut paths);
        paths
    });
    hash_bytes(
        serde_json::to_vec(&RunnerPayload {
            core,
            files: &files,
            fingerprint,
            runner,
            test_files: test_files.as_deref(),
        })
        .expect("serializing runner fingerprint inputs"),
    )
}
