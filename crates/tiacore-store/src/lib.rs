//! Runtime graph updates and stores for tiacore.

pub mod commit;
pub mod coverage;
pub mod file_store;
pub mod lock;
pub mod memory_store;
pub mod merge;
pub mod partitions;
pub mod reconcile;
pub mod segments;
pub mod state_files;
pub mod update;

mod json;
mod parallel;
mod segment_read;
mod segment_write;

pub use file_store::FileGraphStore;
pub use memory_store::MemoryGraphStore;

use std::path::Path;

use tiacore_wire::TiaError;

fn io_error(error: impl std::fmt::Display) -> TiaError {
    TiaError::Io {
        message: error.to_string(),
    }
}

fn path_error(path: &Path, error: std::io::Error) -> TiaError {
    io_error(format!("{}: {error}", path.display()))
}
