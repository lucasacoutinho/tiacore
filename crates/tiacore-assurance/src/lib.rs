#![forbid(unsafe_code)]

pub mod certify;
pub mod verify;
pub mod workspace;

mod process;

use std::{
    fmt::Display,
    fs::{self, File},
    io::{Read, Write},
    path::Path,
    time::{Duration, SystemTime},
};

use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;
use tiacore_core::canonical::sort_utf16;
use tiacore_wire::TiaError;

fn invalid(message: impl Into<String>) -> TiaError {
    TiaError::Invalid(message.into())
}

fn io_error(error: impl Display) -> TiaError {
    TiaError::Io {
        message: error.to_string(),
    }
}

fn timestamp() -> String {
    DateTime::<Utc>::from(SystemTime::now()).to_rfc3339_opts(SecondsFormat::Millis, true)
}

fn milliseconds(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1000.0
}

fn sorted_unique(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut values: Vec<_> = values.into_iter().collect();
    sort_utf16(&mut values);
    values.dedup();
    values
}

fn trim_text(value: &str) -> &str {
    value.trim_matches(|ch: char| ch == '\u{feff}' || (ch.is_whitespace() && ch != '\u{0085}'))
}

fn read_bounded(path: &Path, limit: u64) -> Result<Vec<u8>, TiaError> {
    let io = |error: std::io::Error| io_error(format!("{}: {error}", path.display()));
    #[cfg(unix)]
    let file = {
        use rustix::fs::{open, Mode, OFlags};
        open(
            path,
            OFlags::RDONLY | OFlags::CLOEXEC | OFlags::NONBLOCK,
            Mode::empty(),
        )
        .map(File::from)
        .map_err(std::io::Error::from)
    };
    #[cfg(not(unix))]
    let file = File::open(path);
    let file = file.map_err(io)?;
    let metadata = file.metadata().map_err(io)?;
    if !metadata.is_file() {
        return Err(invalid(format!("{} is not a regular file", path.display())));
    }
    let too_large = || invalid(format!("{} exceeds {limit} bytes", path.display()));
    if metadata.len() > limit {
        return Err(too_large());
    }
    let mut bytes = Vec::new();
    file.take(limit + 1).read_to_end(&mut bytes).map_err(io)?;
    if bytes.len() as u64 > limit {
        return Err(too_large());
    }
    Ok(bytes)
}

fn format_json(value: &impl Serialize) -> Result<String, TiaError> {
    let mut text = serde_json::to_string_pretty(value).map_err(io_error)?;
    text.push('\n');
    Ok(text)
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<(), TiaError> {
    let parent = path
        .parent()
        .filter(|parent| !parent.as_os_str().is_empty())
        .unwrap_or_else(|| Path::new("."));
    fs::create_dir_all(parent).map_err(io_error)?;
    let mut file = tempfile::NamedTempFile::new_in(parent).map_err(io_error)?;
    file.write_all(format_json(value)?.as_bytes())
        .map_err(io_error)?;
    file.persist(path).map_err(io_error)?;
    Ok(())
}
