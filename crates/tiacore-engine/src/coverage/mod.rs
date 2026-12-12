pub mod files;
pub mod merge;
pub mod templates;
pub mod thresholds;

pub use merge::{merge_coverage_records, merged_graph_coverage, FileCoverage};
use tiacore_core::window::CoverageWindowAcc;
pub use tiacore_core::window::{BodyDelta, CoverageEvent, WindowError};

/// Accumulates dense counters in the caller's fixed file/counter order.
/// Collection gaps and leftovers stay separate from named test windows.
pub fn accumulate_coverage_window(
    start: Vec<u64>,
    events: impl IntoIterator<Item = CoverageEvent>,
) -> Result<CoverageWindowAcc, WindowError> {
    let mut window = CoverageWindowAcc::new(start);
    for event in events {
        window.apply(event)?;
    }
    Ok(window)
}
