use std::{fs, io, path::Path, sync::LazyLock};

use regex::Regex;
use serde_json::json;

use super::{FrameworkEdgeAdapter, FrameworkEdgeContext};
use crate::{
    host_path::{relative_path, resolve_path},
    sorted_unique,
};

const EXTENSIONS: &[&str] = &[
    ".ejs",
    ".eta",
    ".hbs",
    ".handlebars",
    ".html",
    ".liquid",
    ".njk",
    ".nunjucks",
    ".pug",
];
const ROOTS: &[&str] = &["views", "templates", "src/views", "src/templates"];
static CALL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"\b(?:render|renderFile|compileFile|template)\s*\(\s*["'`]([^"'`]+)["'`]"#)
        .unwrap()
});

#[derive(Clone, Debug, Default)]
pub struct ViewOptions {
    pub extensions: Option<Vec<String>>,
    pub roots: Option<Vec<String>>,
}

pub struct ViewEdges {
    extensions: Vec<String>,
    roots: Vec<String>,
    fingerprint: String,
    literal: Option<Regex>,
}

impl ViewEdges {
    pub fn new(options: ViewOptions) -> Self {
        let defaults = |values: &[&str]| values.iter().map(|value| (*value).to_owned()).collect();
        let extensions: Vec<_> = options
            .extensions
            .unwrap_or_else(|| defaults(EXTENSIONS))
            .into_iter()
            .map(|extension| {
                if extension.starts_with('.') {
                    extension
                } else {
                    format!(".{extension}")
                }
            })
            .collect();
        let roots = options.roots.unwrap_or_else(|| defaults(ROOTS));
        let alternatives = extensions
            .iter()
            .map(|extension| regex::escape(extension))
            .collect::<Vec<_>>()
            .join("|");
        let literal = Regex::new(&format!(r#"["'`]([^"'`\n]+(?:{alternatives}))["'`]"#)).ok();
        let fingerprint =
            json!({ "extensions": extensions, "roots": roots, "version": 1 }).to_string();
        Self {
            extensions,
            roots,
            fingerprint,
            literal,
        }
    }
}

impl FrameworkEdgeAdapter for ViewEdges {
    fn name(&self) -> &str {
        "views"
    }
    fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    fn resolve(&self, context: &FrameworkEdgeContext<'_>) -> io::Result<Vec<String>> {
        let mut found = Vec::new();
        for dependency in context.files {
            let absolute = resolve_path(context.root, dependency);
            let Ok(source) = fs::read(&absolute) else {
                continue;
            };
            let source = String::from_utf8_lossy(&source);
            let directory = Path::new(&absolute)
                .parent()
                .and_then(Path::to_str)
                .unwrap_or(context.root);
            let names = self
                .literal
                .iter()
                .flat_map(|regex| regex.captures_iter(&source))
                .chain(CALL.captures_iter(&source));
            for capture in names {
                let name = &capture[1];
                let suffixes: Vec<_> = if Path::new(name).extension().is_some() {
                    vec![""]
                } else {
                    self.extensions.iter().map(String::as_str).collect()
                };
                for suffix in suffixes {
                    let name = format!("{name}{suffix}");
                    for base in std::iter::once(directory.to_owned()).chain(
                        self.roots
                            .iter()
                            .map(|root| resolve_path(context.root, root)),
                    ) {
                        let candidate = resolve_path(&base, &name);
                        if Path::new(&candidate).exists()
                            && let Some(file) = relative_path(context.root, &candidate)
                        {
                            found.push(file);
                        }
                    }
                }
            }
        }
        Ok(sorted_unique(found))
    }
}
