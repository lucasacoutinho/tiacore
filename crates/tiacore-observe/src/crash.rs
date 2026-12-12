use std::collections::BTreeMap;
use std::env;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;
use tempfile::NamedTempFile;
use url::Url;

use crate::otlp::parse_headers;
use crate::VERSION;

pub const MAX_CRASH_REPORTS: usize = 20;
const REDACTED: &str = "<redacted>";

pub struct CrashReportOptions<'a> {
    pub argv: &'a [String],
    pub directory: &'a Path,
    pub now: DateTime<Utc>,
}

#[derive(Serialize)]
struct CrashReport {
    argv: Vec<String>,
    arch: &'static str,
    cause: String,
    platform: &'static str,
    runtime: &'static str,
    tiacore: &'static str,
    time: String,
}

pub fn redact_arguments(argv: &[String]) -> Vec<String> {
    let mut hide_next = false;
    argv.iter()
        .map(|argument| {
            if std::mem::take(&mut hide_next) {
                return REDACTED.into();
            }
            let (flag, value) = argument
                .split_once('=')
                .map_or((argument.as_str(), None), |(flag, value)| {
                    (flag, Some(value))
                });
            if flag.starts_with('-') && secret_name(flag) {
                if value.is_some() {
                    format!("{flag}={REDACTED}")
                } else {
                    hide_next = true;
                    flag.into()
                }
            } else if let Some(value) = value.filter(|_| flag.starts_with('-')) {
                format!("{flag}={}", redact_url(value))
            } else {
                redact_url(argument)
            }
        })
        .collect()
}

fn secret_name(key: &str) -> bool {
    let key = key.to_ascii_lowercase();
    [
        "token",
        "secret",
        "password",
        "passwd",
        "credential",
        "auth",
        "key",
    ]
    .iter()
    .any(|part| key.contains(part))
}

pub fn redact_url(value: &str) -> String {
    if let Ok(url) = Url::parse(value) {
        if url.username().is_empty() && url.password().is_none() {
            return value.into();
        }
        let after_authority = &url[url::Position::BeforeHost..];
        return format!("{}://{REDACTED}@{after_authority}", url.scheme());
    }
    if let Some((scheme, rest)) = value.split_once("://") {
        let end = rest.find(['/', '?', '#']).unwrap_or(rest.len());
        if let Some(at) = rest[..end].rfind('@') {
            return format!("{scheme}://{REDACTED}{}", &rest[at..]);
        }
    }
    value.into()
}

/// Writes a private, complete JSON report and keeps the newest 20 reports.
/// Secret-looking argument values and known secret environment values are scrubbed.
pub fn write_crash_report(cause: &str, options: CrashReportOptions<'_>) -> Option<PathBuf> {
    write_crash_report_with_headers(cause, options, &BTreeMap::new())
}

pub(crate) fn write_crash_report_with_headers(
    cause: &str,
    options: CrashReportOptions<'_>,
    headers: &BTreeMap<String, String>,
) -> Option<PathBuf> {
    let environment = env::vars_os().filter_map(|(key, value)| {
        secret_name(key.to_str()?)
            .then(|| value.into_string().ok())
            .flatten()
            .filter(|value| value.len() >= 8)
    });
    let serialized_headers = env::var("TIACORE_OTLP_HEADERS").ok();
    let env_headers = serialized_headers
        .as_deref()
        .map(parse_headers)
        .unwrap_or_default();
    let secrets = environment
        .chain(serialized_headers)
        .chain(header_secrets(&env_headers))
        .chain(header_secrets(headers));
    write_report(cause, options, secrets).ok()
}

fn header_secrets(headers: &BTreeMap<String, String>) -> impl Iterator<Item = String> + '_ {
    headers
        .iter()
        .filter(|(name, _)| secret_name(name) || name.eq_ignore_ascii_case("cookie"))
        .flat_map(|(_, value)| {
            let token = value.split_once(' ').and_then(|(scheme, token)| {
                (scheme.eq_ignore_ascii_case("bearer") || scheme.eq_ignore_ascii_case("basic"))
                    .then(|| token.trim().to_string())
            });
            std::iter::once(value.clone()).chain(token)
        })
}

fn write_report(
    cause: &str,
    options: CrashReportOptions<'_>,
    secrets: impl IntoIterator<Item = String>,
) -> io::Result<PathBuf> {
    let time = options.now.to_rfc3339_opts(SecondsFormat::Millis, true);
    let mut argv = redact_arguments(options.argv);
    let mut cause = cause
        .split_inclusive(char::is_whitespace)
        .map(|part| {
            let text = part.trim_end();
            redact_url(text) + &part[text.len()..]
        })
        .collect::<String>();

    let mut secrets: Vec<_> = secrets
        .into_iter()
        .filter(|secret| !secret.is_empty())
        .collect();
    secrets.extend(secret_arguments(options.argv));
    secrets
        .sort_unstable_by(|left, right| right.len().cmp(&left.len()).then_with(|| left.cmp(right)));
    secrets.dedup();
    for argument in &mut argv {
        *argument = scrub(argument, &secrets);
    }
    cause = scrub(&cause, &secrets);

    let name = format!("crash-{}-{}", time.replace(':', "-"), std::process::id());
    let report = CrashReport {
        argv,
        arch: env::consts::ARCH,
        cause,
        platform: env::consts::OS,
        runtime: "rust",
        tiacore: VERSION,
        time,
    };
    let mut bytes = serde_json::to_vec_pretty(&report)?;
    bytes.push(b'\n');
    let mut file = temporary_report(options.directory, &bytes)?;
    let mut path = options.directory.join(format!("{name}.json"));
    for suffix in 1_u64.. {
        match file.persist_noclobber(&path) {
            Ok(_) => break,
            Err(error) if error.error.kind() == io::ErrorKind::AlreadyExists => {
                file = error.file;
                path = options.directory.join(format!("{name}_{suffix:020}.json"));
            }
            Err(error) => return Err(error.error),
        }
    }
    prune_reports(options.directory);
    Ok(path)
}

fn secret_arguments(argv: &[String]) -> impl Iterator<Item = String> + '_ {
    argv.iter().enumerate().filter_map(|(index, argument)| {
        let (flag, inline) = argument
            .split_once('=')
            .map_or((argument.as_str(), None), |(flag, value)| {
                (flag, Some(value))
            });
        if flag.starts_with('-') && secret_name(flag) {
            inline
                .or_else(|| argv.get(index + 1).map(String::as_str))
                .filter(|value| !value.is_empty())
                .map(str::to_string)
        } else {
            None
        }
    })
}

fn scrub(text: &str, secrets: &[String]) -> String {
    let mut result = String::new();
    let mut rest = text;
    while let Some((index, secret)) = secrets
        .iter()
        .filter_map(|secret| rest.find(secret).map(|index| (index, secret)))
        .min_by_key(|(index, _)| *index)
    {
        result.push_str(&rest[..index]);
        result.push_str(REDACTED);
        rest = &rest[index + secret.len()..];
    }
    result.push_str(rest);
    result
}

pub(crate) fn write_atomic(path: &Path, contents: &[u8]) -> io::Result<()> {
    let parent = path
        .parent()
        .filter(|path| !path.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    match fs::symlink_metadata(path) {
        Ok(metadata) if !metadata.is_file() => {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "observability output must be a regular file",
            ))
        }
        Ok(_) => {}
        Err(error) if error.kind() == io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    let file = temporary_report(parent, contents)?;
    file.persist(path).map_err(|error| error.error)?;
    Ok(())
}

fn temporary_report(directory: &Path, contents: &[u8]) -> io::Result<NamedTempFile> {
    fs::create_dir_all(directory)?;
    let mut file = NamedTempFile::new_in(directory)?;
    file.write_all(contents)?;
    file.as_file().sync_all()?;
    Ok(file)
}

fn prune_reports(directory: &Path) {
    let Ok(entries) = fs::read_dir(directory) else {
        return;
    };
    let mut reports: Vec<_> = entries
        .flatten()
        .filter(|entry| {
            entry.file_type().is_ok_and(|kind| kind.is_file())
                && entry.file_name().to_str().is_some_and(|name| {
                    name.strip_prefix("crash-")
                        .and_then(|value| value.strip_suffix(".json"))
                        .is_some_and(|middle| !middle.is_empty())
                })
        })
        .map(|entry| entry.path())
        .collect();
    reports.sort_unstable();
    for path in reports
        .iter()
        .take(reports.len().saturating_sub(MAX_CRASH_REPORTS))
    {
        let _ = fs::remove_file(path);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn report_is_atomic_private_and_scrubs_arguments_cause_and_environment() {
        let dir = tempfile::tempdir().unwrap();
        let now = "2026-10-25T01:02:03.000Z".parse().unwrap();
        let argv = [
            "verify",
            "--token",
            "secret-token",
            "--api-key=some-key",
            "--url=https://user:p%40ss@collector/otel",
            "--graph",
            "g.json",
        ]
        .map(String::from);
        let path = write_report(
            "boom: secret-token and some-key, hidden-env https://username:password@host/",
            CrashReportOptions {
                argv: &argv,
                directory: dir.path(),
                now,
            },
            ["hidden-env".into()],
        )
        .unwrap();
        let bytes = fs::read_to_string(&path).unwrap();
        for secret in [
            "secret-token",
            "some-key",
            "hidden-env",
            "p%40ss",
            "username:password",
        ] {
            assert!(!bytes.contains(secret));
        }
        let report: serde_json::Value = serde_json::from_str(&bytes).unwrap();
        assert_eq!(
            report["argv"],
            serde_json::json!([
                "verify",
                "--token",
                REDACTED,
                "--api-key=<redacted>",
                "--url=https://<redacted>@collector/otel",
                "--graph",
                "g.json"
            ])
        );
        assert_eq!(report["time"], "2026-10-25T01:02:03.000Z");
        assert_eq!(report["tiacore"], VERSION);
        assert_eq!(
            report["cause"],
            "boom: <redacted> and <redacted>, <redacted> https://<redacted>@host/"
        );
        assert!(path
            .file_name()
            .unwrap()
            .to_str()
            .unwrap()
            .starts_with("crash-2026-10-25T01-02-03.000Z-"));
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                fs::metadata(path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
    }

    #[test]
    fn redacts_credentials_using_the_url_parser_and_falls_back_for_bad_urls() {
        for (input, output) in [
            ("http://collector:4318", "http://collector:4318"),
            ("http://host/path@segment", "http://host/path@segment"),
            (
                "https://user:p@ss@collector:4318/v1?q=1",
                "https://<redacted>@collector:4318/v1?q=1",
            ),
            ("ws://token@localhost:1", "ws://<redacted>@localhost:1/"),
            (
                "http://user:secret@collector\\v1",
                "http://<redacted>@collector/v1",
            ),
            (
                "http://collector\\@user:secret@elsewhere",
                "http://collector\\@user:secret@elsewhere",
            ),
            ("http://user:secret@[bad", "http://<redacted>@[bad"),
        ] {
            assert_eq!(redact_url(input), output);
        }
    }
}
