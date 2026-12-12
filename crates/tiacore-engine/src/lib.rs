#![forbid(unsafe_code)]

pub mod baseline;
pub mod core;
pub mod coverage;
pub mod edges;
pub mod explain;
pub mod glob;
pub mod host_path;
pub mod lifecycle;
pub mod parsers;
pub mod plan;
pub mod replay;
pub mod scheduling;
pub mod verification_snapshot;

pub use core::{PreparedRun, TiaCore, TiaCoreOptions, TiaObservation};

use chrono::{DateTime, SecondsFormat, Utc};
use std::time::SystemTime;
use tiacore_core::canonical::{dedup_sorted_utf16, sort_utf16};
use tiacore_wire::TiaError;

fn sorted_unique(values: impl IntoIterator<Item = String>) -> Vec<String> {
    let mut values: Vec<_> = values.into_iter().collect();
    sort_utf16(&mut values);
    dedup_sorted_utf16(&mut values);
    values
}

fn plural(count: usize, noun: &str) -> String {
    format!("{count} {noun}{}", if count == 1 { "" } else { "s" })
}

fn io_error(error: impl std::fmt::Display) -> TiaError {
    TiaError::Io {
        message: error.to_string(),
    }
}

fn timestamp() -> String {
    DateTime::<Utc>::from(SystemTime::now()).to_rfc3339_opts(SecondsFormat::Millis, true)
}
