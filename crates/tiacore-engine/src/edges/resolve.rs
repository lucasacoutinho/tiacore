use super::{FrameworkEdgeAdapter, FrameworkEdgeContext};
use crate::{
    host_path::{project_file, resolve_path},
    sorted_unique,
};

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct FrameworkEdgeResult {
    pub complete: bool,
    pub files: Vec<String>,
}

pub fn resolve_framework_edges(
    adapters: &[Box<dyn FrameworkEdgeAdapter>],
    context: &FrameworkEdgeContext<'_>,
) -> FrameworkEdgeResult {
    let mut files = Vec::new();
    for adapter in adapters {
        let Ok(resolved) = adapter.resolve(context) else {
            return FrameworkEdgeResult {
                complete: false,
                files: Vec::new(),
            };
        };
        files.extend(
            resolved
                .iter()
                .filter_map(|file| project_file(context.root, &resolve_path(context.root, file))),
        );
    }
    FrameworkEdgeResult {
        complete: true,
        files: sorted_unique(files),
    }
}
