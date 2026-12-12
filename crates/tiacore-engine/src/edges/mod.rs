pub mod database;
pub mod files;
pub mod resolve;
pub mod subprocess;
pub mod views;

use std::io;

use serde::Serialize;

pub use database::{DatabaseEdges, DatabaseOptions};
pub use resolve::{resolve_framework_edges, FrameworkEdgeResult};
pub use subprocess::{SubprocessEdges, SubprocessMapping};
pub use views::{ViewEdges, ViewOptions};

pub struct FrameworkEdgeContext<'a> {
    pub files: &'a [String],
    pub root: &'a str,
    pub test_file: &'a str,
}

pub trait FrameworkEdgeAdapter {
    fn name(&self) -> &str;
    fn fingerprint(&self) -> &str {
        ""
    }
    fn resolve(&self, context: &FrameworkEdgeContext<'_>) -> io::Result<Vec<String>>;
}

#[derive(Default)]
pub struct FrameworkOptions {
    pub views: Option<ViewOptions>,
    pub database: Option<DatabaseOptions>,
    pub subprocess: Option<Vec<SubprocessMapping>>,
    pub adapters: Vec<Box<dyn FrameworkEdgeAdapter>>,
}

pub fn framework_adapters(options: FrameworkOptions) -> Vec<Box<dyn FrameworkEdgeAdapter>> {
    let mut adapters: Vec<Box<dyn FrameworkEdgeAdapter>> = Vec::new();
    if let Some(views) = options.views {
        adapters.push(Box::new(ViewEdges::new(views)));
    }
    if let Some(database) = options.database {
        adapters.push(Box::new(DatabaseEdges::new(database)));
    }
    if let Some(mappings) = options.subprocess {
        adapters.push(Box::new(SubprocessEdges::new(mappings)));
    }
    adapters.extend(options.adapters);
    adapters
}

pub fn framework_fingerprint(adapters: &[Box<dyn FrameworkEdgeAdapter>]) -> String {
    #[derive(Serialize)]
    struct Identity<'a> {
        fingerprint: &'a str,
        name: &'a str,
    }
    let identities: Vec<_> = adapters
        .iter()
        .map(|adapter| Identity {
            fingerprint: adapter.fingerprint(),
            name: adapter.name(),
        })
        .collect();
    serde_json::to_string(&identities).expect("serializing framework fingerprints")
}
