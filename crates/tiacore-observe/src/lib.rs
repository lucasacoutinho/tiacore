//! Host-side observability for tiacore runtimes and local developer tools.

pub mod crash;
pub mod devtools_server;
pub mod metrics;
pub mod observe;
pub mod otlp;
pub mod span_book;
pub mod span_render;

pub use observe::{ObservabilityConfig, Observer, Span};

pub const VERSION: &str = env!("CARGO_PKG_VERSION");

fn unix_nanos(time: std::time::SystemTime) -> u64 {
    time.duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            u64::try_from(elapsed.as_nanos()).unwrap_or(u64::MAX)
        })
}
