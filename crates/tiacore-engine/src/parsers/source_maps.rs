use std::{
    cmp::Reverse,
    collections::{BinaryHeap, VecDeque},
    path::Path,
    sync::{Arc, LazyLock},
};

use base64::{engine::general_purpose::STANDARD, Engine};
use percent_encoding::percent_decode_str;
use regex::Regex;
use serde_json::Value;
use tiacore_artifacts::http::{get_bytes, Headers, UreqHttpClient};
use url::Url;

use crate::{
    host_path::{project_file, resolve_path},
    sorted_unique,
};

pub const MAX_SOURCE_MAP_BYTES: usize = 32 * 1024 * 1024;
pub const SOURCE_MAP_CACHE_LIMIT: usize = 256;

static DIRECTIVE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(
        r"(?:\/\/[#@]\s*sourceMappingURL=([^\s]+)|/\*[#@]\s*sourceMappingURL=([^*]+)\*/)\s*$",
    )
    .unwrap()
});
static DATA_URL: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"(?is)^data:application/json(?:;charset=[^;,]+)?(;base64)?,(.*)$").unwrap()
});
static TURBOPACK: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^turbopack:///?\[project\]/").unwrap());
static SCHEME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?i)^[a-z][a-z0-9+.-]*://").unwrap());

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub struct InvalidSourceMap;

impl std::fmt::Display for InvalidSourceMap {
    fn fmt(&self, out: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        out.write_str("invalid source map or VLQ segment")
    }
}

impl std::error::Error for InvalidSourceMap {}

pub fn decode_vlq(segment: &str) -> Result<Vec<i64>, InvalidSourceMap> {
    let mut values = Vec::new();
    let mut shift = 0;
    let mut value = 0u64;
    for byte in segment.bytes() {
        let digit = match byte {
            b'A'..=b'Z' => byte - b'A',
            b'a'..=b'z' => byte - b'a' + 26,
            b'0'..=b'9' => byte - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => return Err(InvalidSourceMap),
        };
        let bits = u64::from(digit & 31);
        if shift >= 64 || bits > u64::MAX >> shift {
            return Err(InvalidSourceMap);
        }
        value |= bits << shift;
        if digit & 32 != 0 {
            shift += 5;
        } else {
            let magnitude = (value >> 1) as i64;
            values.push(if value & 1 == 0 {
                magnitude
            } else {
                -magnitude
            });
            shift = 0;
            value = 0;
        }
    }
    if shift != 0 {
        return Err(InvalidSourceMap);
    }
    Ok(values)
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct Mapping {
    /// Both generated coordinates are zero-based.
    pub generated_line: usize,
    pub generated_column: usize,
    pub source: String,
    pub original_line: usize,
    pub original_column: usize,
    pub name: Option<String>,
}

fn sources(map: &Value) -> Vec<Option<String>> {
    let root = map.get("sourceRoot").and_then(Value::as_str);
    map.get("sources")
        .and_then(Value::as_array)
        .into_iter()
        .flatten()
        .map(|source| {
            let source = source.as_str()?;
            Some(match root {
                Some(root) => format!(
                    "{}/{}",
                    root.trim_end_matches('/'),
                    source.trim_start_matches('/')
                ),
                None => source.into(),
            })
        })
        .collect()
}

fn decode_map(map: &Value) -> Result<Vec<Mapping>, InvalidSourceMap> {
    if let Some(sections) = map.get("sections").and_then(Value::as_array) {
        let section_offset = |section: &Value| -> Result<(usize, usize), InvalidSourceMap> {
            let line = section
                .pointer("/offset/line")
                .and_then(Value::as_u64)
                .ok_or(InvalidSourceMap)?;
            let column = section
                .pointer("/offset/column")
                .and_then(Value::as_u64)
                .ok_or(InvalidSourceMap)?;
            Ok((
                usize::try_from(line).map_err(|_| InvalidSourceMap)?,
                usize::try_from(column).map_err(|_| InvalidSourceMap)?,
            ))
        };
        let mut flattened = Vec::new();
        for (index, section) in sections.iter().enumerate() {
            let (line, column) = section_offset(section)?;
            let stop = sections.get(index + 1).map(section_offset).transpose()?;
            let nested = decode_map(section.get("map").ok_or(InvalidSourceMap)?)?;
            for mut mapping in nested {
                if mapping.generated_line == 0 {
                    mapping.generated_column = mapping
                        .generated_column
                        .checked_add(column)
                        .ok_or(InvalidSourceMap)?;
                }
                mapping.generated_line = mapping
                    .generated_line
                    .checked_add(line)
                    .ok_or(InvalidSourceMap)?;
                if stop.is_none_or(|end| (mapping.generated_line, mapping.generated_column) < end) {
                    flattened.push(mapping);
                }
            }
        }
        return Ok(flattened);
    }

    let sources = sources(map);
    let names = map.get("names").and_then(Value::as_array);
    let mappings = map
        .get("mappings")
        .and_then(Value::as_str)
        .ok_or(InvalidSourceMap)?;
    let mut previous = [0i64; 4];
    let mut decoded = Vec::new();
    for (line, segments) in mappings.split(';').enumerate() {
        let mut column = 0i64;
        for segment in segments.split(',').filter(|segment| !segment.is_empty()) {
            let fields = decode_vlq(segment)?;
            if !matches!(fields.len(), 1 | 4 | 5) {
                return Err(InvalidSourceMap);
            }
            column = column.checked_add(fields[0]).ok_or(InvalidSourceMap)?;
            let generated_column = usize::try_from(column).map_err(|_| InvalidSourceMap)?;
            if fields.len() == 1 {
                continue;
            }
            for (previous, value) in previous.iter_mut().zip(&fields[1..]) {
                *previous = previous
                    .checked_add(*value)
                    .filter(|value| *value >= 0)
                    .ok_or(InvalidSourceMap)?;
            }
            let [source, original_line, original_column, name] =
                previous.map(|value| value as usize);
            let source = sources
                .get(source)
                .and_then(Option::as_ref)
                .ok_or(InvalidSourceMap)?;
            let name = (fields.len() == 5)
                .then(|| names?.get(name)?.as_str().map(str::to_owned))
                .flatten();
            decoded.push(Mapping {
                generated_line: line,
                generated_column,
                source: source.clone(),
                original_line,
                original_column,
                name,
            });
        }
    }
    Ok(decoded)
}

pub fn decode_mappings(map: &Value) -> Result<Vec<Mapping>, InvalidSourceMap> {
    let mut mappings = decode_map(map)?;
    mappings.sort_by_key(|mapping| (mapping.generated_line, mapping.generated_column));
    Ok(mappings)
}

pub fn source_path(root: &str, value: &str, base: Option<&Url>) -> Option<String> {
    let (mut candidate, filesystem_url) = if value.starts_with("file:") {
        (
            Url::parse(value)
                .ok()?
                .to_file_path()
                .ok()?
                .into_os_string()
                .into_string()
                .ok()?,
            true,
        )
    } else if let Some(prefix) = TURBOPACK.find(value) {
        let path = value.get(prefix.end()..)?;
        (
            percent_decode_str(path)
                .decode_utf8()
                .ok()?
                .trim_start_matches('/')
                .to_owned(),
            false,
        )
    } else if SCHEME.is_match(value) {
        let url = Url::parse(value).ok()?;
        if !matches!(url.scheme(), "webpack" | "vite") {
            return None;
        }
        (
            percent_decode_str(url.path())
                .decode_utf8()
                .ok()?
                .into_owned(),
            false,
        )
    } else {
        (value.to_owned(), false)
    };
    if let Some(unwrapped) = candidate.strip_prefix("/@fs/") {
        candidate = format!("/{unwrapped}");
    }
    candidate.truncate(candidate.find(['?', '#']).unwrap_or(candidate.len()));

    let mut paths = Vec::new();
    if filesystem_url || candidate.starts_with('/') {
        paths.push(resolve_path("", &candidate));
    }
    if !filesystem_url {
        paths.push(resolve_path(
            root,
            candidate.trim_start_matches(['/', '\\']),
        ));
        if let Some(base) = base {
            let directory = base
                .path()
                .rsplit_once('/')
                .map(|(directory, _)| directory)
                .unwrap_or("");
            paths.push(resolve_path(
                &resolve_path(root, directory.trim_start_matches('/')),
                &candidate,
            ));
        }
    }
    paths.into_iter().find_map(|absolute| {
        let relative = project_file(root, &absolute)?;
        (!relative.split('/').any(|part| part == "node_modules") && Path::new(&absolute).exists())
            .then_some(relative)
    })
}

fn source_map_urls(script_url: &Url, script: &str) -> Vec<Url> {
    if let Some(captures) = DIRECTIVE.captures(script) {
        let value = captures
            .get(1)
            .or_else(|| captures.get(2))
            .expect("directive value")
            .as_str()
            .trim();
        return script_url.join(value).into_iter().collect();
    }
    let path = script_url.path();
    let lower = path.to_ascii_lowercase();
    let guess = |path: String| {
        let mut url = script_url.clone();
        url.set_path(&path);
        url
    };
    if lower.ends_with(".bundle") {
        return vec![guess(format!("{}.map", &path[..path.len() - 7]))];
    }
    if let Some(suffix) = [".mjs", ".js"]
        .into_iter()
        .find(|suffix| lower.ends_with(suffix))
    {
        return vec![
            guess(format!("{path}.map")),
            guess(format!("{}.map", &path[..path.len() - suffix.len()])),
        ];
    }
    Vec::new()
}

fn data_url(value: &str) -> Option<String> {
    let captures = DATA_URL.captures(value)?;
    let body = captures.get(2)?.as_str();
    let text = if captures.get(1).is_some() {
        let bytes: Vec<_> = body
            .bytes()
            .filter(|byte| !byte.is_ascii_whitespace())
            .collect();
        let bytes = STANDARD
            .decode(&bytes)
            .or_else(|_| base64::engine::general_purpose::STANDARD_NO_PAD.decode(&bytes))
            .ok()?;
        String::from_utf8_lossy(&bytes).into_owned()
    } else {
        percent_decode_str(body).decode_utf8().ok()?.into_owned()
    };
    (text.len() <= MAX_SOURCE_MAP_BYTES).then_some(text)
}

#[derive(Clone, Copy, Debug)]
pub struct CoverageRange {
    pub count: i64,
    pub start_offset: i64,
    pub end_offset: i64,
}

fn executed_sources(
    map: &Value,
    script: &str,
    ranges: &[CoverageRange],
) -> Result<Vec<String>, InvalidSourceMap> {
    let mut offsets = vec![0usize];
    for (index, code) in script.encode_utf16().enumerate() {
        if code == 10 {
            offsets.push(index + 1);
        }
    }
    let mut ranges: Vec<_> = ranges
        .iter()
        .filter(|range| range.start_offset >= 0 && range.end_offset > range.start_offset)
        .collect();
    ranges.sort_by_key(|range| range.start_offset);
    let mut ranges = ranges.into_iter().peekable();
    let mut active = BinaryHeap::new();
    let mut files = Vec::new();
    for mapping in decode_mappings(map)? {
        let Some(offset) = offsets
            .get(mapping.generated_line)
            .and_then(|line| line.checked_add(mapping.generated_column))
        else {
            continue;
        };
        let Ok(offset) = i64::try_from(offset) else {
            continue;
        };
        while ranges
            .peek()
            .is_some_and(|range| range.start_offset <= offset)
        {
            let range = ranges.next().expect("range peeked");
            active.push(Reverse((
                range.end_offset - range.start_offset,
                range.count,
                range.end_offset,
            )));
        }
        while active
            .peek()
            .is_some_and(|Reverse((_, _, end))| *end <= offset)
        {
            active.pop();
        }
        if active
            .peek()
            .is_some_and(|Reverse((_, count, _))| *count > 0)
        {
            files.push(mapping.source);
        }
    }
    Ok(files)
}

fn mapped_sources(map: &Value, files: &mut Vec<String>) {
    files.extend(sources(map).into_iter().flatten());
    if let Some(sections) = map.get("sections").and_then(Value::as_array) {
        for section in sections {
            if let Some(map) = section.get("map") {
                mapped_sources(map, files);
            }
        }
    }
}

struct Memo<K, V>(VecDeque<(K, V)>);

impl<K: PartialEq, V: Clone> Memo<K, V> {
    fn get(&mut self, key: &K) -> Option<V> {
        let index = self.0.iter().position(|(entry, _)| entry == key)?;
        let entry = self.0.remove(index)?;
        let value = entry.1.clone();
        self.0.push_back(entry);
        Some(value)
    }

    fn put(&mut self, key: K, value: V) {
        if self.0.len() >= SOURCE_MAP_CACHE_LIMIT {
            self.0.pop_front();
        }
        self.0.push_back((key, value));
    }
}

type TextMemo = Memo<Url, Option<Arc<str>>>;
type AttributionMemo = Memo<(String, Url), Vec<String>>;
type HttpLoader = fn(&Url, usize) -> Option<String>;

/// The loader receives the byte limit so a host can stop reading an oversized
/// response before buffering it. Inline maps are decoded without a load.
pub struct SourceMapResolver<L = HttpLoader> {
    loader: L,
    text: TextMemo,
    attribution: AttributionMemo,
}

impl Default for SourceMapResolver {
    fn default() -> Self {
        static HTTP: LazyLock<UreqHttpClient> = LazyLock::new(UreqHttpClient::default);
        Self::new(|url, maximum| {
            let bytes = get_bytes(&*HTTP, url.as_str(), &Headers::new(), maximum as u64)
                .ok()
                .flatten()?;
            Some(String::from_utf8_lossy(&bytes).into_owned())
        })
    }
}

impl<L: FnMut(&Url, usize) -> Option<String>> SourceMapResolver<L> {
    pub fn new(loader: L) -> Self {
        Self {
            loader,
            text: Memo(VecDeque::new()),
            attribution: Memo(VecDeque::new()),
        }
    }

    pub fn clear(&mut self) {
        self.text.0.clear();
        self.attribution.0.clear();
    }

    pub fn cache_size(&self) -> usize {
        self.text.0.len() + self.attribution.0.len()
    }

    fn text(&mut self, url: &Url) -> Option<Arc<str>> {
        if let Some(cached) = self.text.get(url) {
            return cached;
        }
        let text = (self.loader)(url, MAX_SOURCE_MAP_BYTES)
            .filter(|text| text.len() <= MAX_SOURCE_MAP_BYTES)
            .map(Arc::from);
        self.text.put(url.clone(), text.clone());
        text
    }

    fn first_map(&mut self, urls: Vec<Url>, script_url: &Url) -> Option<(Value, Url)> {
        for url in urls {
            let data = url.scheme() == "data";
            let map = if data {
                data_url(url.as_str()).and_then(|text| serde_json::from_str(&text).ok())
            } else {
                self.text(&url)
                    .and_then(|text| serde_json::from_str(&text).ok())
            };
            if let Some(map) = map {
                return Some((map, if data { script_url.clone() } else { url }));
            }
        }
        None
    }

    pub fn source_map_files(&mut self, script_url: &Url, root: &str) -> Vec<String> {
        let key = (root.to_owned(), script_url.clone());
        if let Some(cached) = self.attribution.get(&key) {
            return cached;
        }
        let mut files: Vec<_> = source_path(root, script_url.path(), None)
            .into_iter()
            .collect();
        let mut urls = source_map_urls(script_url, "");
        if urls.is_empty() || !script_url.as_str().contains(".bundle") {
            let script = self.text(script_url).unwrap_or_default();
            urls = source_map_urls(script_url, &script);
        }
        if let Some((map, base)) = self.first_map(urls, script_url) {
            let mut sources = Vec::new();
            mapped_sources(&map, &mut sources);
            files.extend(
                sources
                    .iter()
                    .filter_map(|file| source_path(root, file, Some(&base))),
            );
        }
        let files = sorted_unique(files);
        self.attribution.put(key, files.clone());
        files
    }

    pub fn covered_source_map_files(
        &mut self,
        script_url: &Url,
        supplied_script: Option<&str>,
        ranges: &[CoverageRange],
        root: &str,
    ) -> Vec<String> {
        let loaded;
        let script = if let Some(script) = supplied_script {
            script
        } else {
            loaded = self.text(script_url);
            let Some(script) = &loaded else {
                return Vec::new();
            };
            script
        };
        let mut files = Vec::new();
        if ranges.iter().any(|range| range.count > 0) {
            files.extend(source_path(root, script_url.path(), None));
        }
        if let Some((map, base)) = self.first_map(source_map_urls(script_url, script), script_url)
            && let Ok(sources) = executed_sources(&map, script, ranges)
        {
            files.extend(
                sources
                    .iter()
                    .filter_map(|file| source_path(root, file, Some(&base))),
            );
        }
        sorted_unique(files)
    }
}
