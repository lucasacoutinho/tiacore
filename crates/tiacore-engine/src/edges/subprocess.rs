use std::io;

use serde::{Deserialize, Serialize};
use tiacore_core::canonical::sort_utf16;

use super::{files::matching_files, FrameworkEdgeAdapter, FrameworkEdgeContext};
use crate::glob::{GlobMatcher, GlobOptions};

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct SubprocessMapping {
    pub files: Vec<String>,
    pub tests: Vec<String>,
}

pub struct SubprocessEdges {
    mappings: Vec<(GlobMatcher, Vec<String>)>,
    fingerprint: String,
}

impl SubprocessEdges {
    pub fn new(mut mappings: Vec<SubprocessMapping>) -> Self {
        for mapping in &mut mappings {
            sort_utf16(&mut mapping.files);
            sort_utf16(&mut mapping.tests);
        }
        let fingerprint =
            serde_json::to_string(&mappings).expect("serializing subprocess mappings");
        let mappings = mappings
            .into_iter()
            .map(|mapping| {
                (
                    GlobMatcher::with_options(
                        &mapping.tests,
                        GlobOptions {
                            dot: false,
                            contains: false,
                        },
                    ),
                    mapping.files,
                )
            })
            .collect();
        Self {
            mappings,
            fingerprint,
        }
    }
}

impl FrameworkEdgeAdapter for SubprocessEdges {
    fn name(&self) -> &str {
        "subprocess"
    }
    fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    fn resolve(&self, context: &FrameworkEdgeContext<'_>) -> io::Result<Vec<String>> {
        let mut files = Vec::new();
        for (tests, patterns) in &self.mappings {
            if tests.is_match(context.test_file) {
                files.extend(matching_files(context.root, patterns)?);
            }
        }
        Ok(files)
    }
}
