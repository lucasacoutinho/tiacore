//! Wire data and validation shared by tiacore adapters and the engine.

pub mod artifacts;
pub mod canonical;
pub mod conformance;
pub mod errors;
pub mod ports;
pub mod protocol;
pub mod runtime_graph;
pub mod verification;

mod decode;

pub use errors::TiaError;
