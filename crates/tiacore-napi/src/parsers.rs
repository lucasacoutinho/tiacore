use std::collections::BTreeMap;

use napi::Result;
use napi_derive::napi;
use serde::Deserialize;
use serde_json::{json, Value};
use tiacore_artifacts::http::{get_bytes, Headers};
use tiacore_engine::parsers::{
    bun_report, playwright_imports,
    source_maps::{CoverageRange, SourceMapResolver},
};
use url::Url;

use crate::{artifacts::HTTP_CLIENT, blocking, decode, encode, invalid, native_error};

#[napi]
pub fn parse_bun_junit(xml: String, root: Option<String>) -> Result<Value> {
    encode(bun_report::parse_bun_junit(root.as_deref().unwrap_or("."), &xml).map_err(native_error)?)
}

#[napi]
pub fn parse_bun_lcov(lcov: String, root: Option<String>) -> Result<Value> {
    encode(bun_report::parse_bun_lcov(
        root.as_deref().unwrap_or("."),
        &lcov,
    ))
}

#[napi]
pub fn extract_js_imports(source: String) -> Value {
    json!(playwright_imports::module_specifiers(&source))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RangeInput {
    count: i64,
    start_offset: i64,
    end_offset: i64,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct SourceMapInput {
    #[serde(alias = "url")]
    script_url: String,
    root: String,
    script: Option<String>,
    ranges: Option<Vec<RangeInput>>,
    sources: Option<BTreeMap<String, String>>,
}

fn source_map_files(
    resolver: &mut SourceMapResolver<impl FnMut(&Url, usize) -> Option<String>>,
    input: &SourceMapInput,
    url: &Url,
) -> Vec<String> {
    let Some(ranges) = &input.ranges else {
        return resolver.source_map_files(url, &input.root);
    };
    let ranges: Vec<_> = ranges
        .iter()
        .map(|range| CoverageRange {
            count: range.count,
            start_offset: range.start_offset,
            end_offset: range.end_offset,
        })
        .collect();
    resolver.covered_source_map_files(url, input.script.as_deref(), &ranges, &input.root)
}

#[napi]
pub fn resolve_source_map(input: Value) -> Result<Value> {
    let input: SourceMapInput = decode(input, "source map input")?;
    let url =
        Url::parse(&input.script_url).map_err(|error| invalid(format!("script URL: {error}")))?;
    let mut resolver = SourceMapResolver::new(|request: &Url, limit| {
        let supplied = (request == &url)
            .then_some(input.script.as_deref())
            .flatten();
        if let Some(script) = supplied {
            return (script.len() <= limit).then(|| script.to_owned());
        }
        if let Some(sources) = &input.sources {
            let text = sources.get(request.as_str())?;
            return (text.len() <= limit).then(|| text.clone());
        }
        let bytes = get_bytes(
            &*HTTP_CLIENT,
            request.as_str(),
            &Headers::new(),
            limit as u64,
        )
        .ok()
        .flatten()?;
        Some(String::from_utf8_lossy(&bytes).into_owned())
    });
    encode(source_map_files(&mut resolver, &input, &url))
}

#[napi]
pub async fn resolve_source_map_async(input: Value) -> Result<Value> {
    blocking(move || resolve_source_map(input)).await
}

#[napi]
pub struct NativeImportMemo(playwright_imports::ImportMemo);

#[napi]
impl NativeImportMemo {
    #[napi(constructor)]
    pub fn new() -> Self {
        Self(playwright_imports::ImportMemo::new())
    }

    #[napi]
    pub fn project_files(&mut self, entry: String, root: String) -> Vec<String> {
        playwright_imports::imported_project_files(&entry, &root, &mut self.0)
    }
}

impl Default for NativeImportMemo {
    fn default() -> Self {
        Self::new()
    }
}

#[napi]
pub fn imported_files_fingerprint(entry: String, root: String) -> String {
    playwright_imports::imported_files_fingerprint(&entry, &root)
}
