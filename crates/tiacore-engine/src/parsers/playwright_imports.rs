use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::LazyLock,
};

use regex::Regex;
use serde_json::Value;

use super::js_lexer::{from_clause, lex, string_value, Token, UnterminatedRegex};

use crate::{
    baseline::fingerprint::{hash_bytes, hash_file},
    host_path::{project_file, resolve_path},
    sorted_unique,
};

const EXTENSIONS: &[(&str, &[&str])] = &[
    (".js", &[".jsx", ".ts", ".tsx"]),
    (".jsx", &[".tsx"]),
    (".cjs", &[".cts"]),
    (".mjs", &[".mts"]),
    (
        "",
        &[
            ".js", ".ts", ".jsx", ".tsx", ".cjs", ".mjs", ".cts", ".mts", ".json",
        ],
    ),
];
static FALLBACK: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r#"(?s)(?:import|export)\s+(?:.*?\s+from\s+)?["']([^"']+)["']|(?:import|require)\s*\(\s*["']([^"']+)["']\s*\)"#).unwrap()
});
static REQUIRE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"\brequire\s*\(\s*["']([^"']+)["']\s*\)"#).unwrap());

fn dynamic_specifier(tokens: &[Token<'_>]) -> Option<String> {
    match tokens {
        [Token::Symbol(b'('), argument, Token::Symbol(b')' | b','), ..] => match argument {
            Token::String(value) => string_value(value),
            Token::Template(parts, _) => {
                let parts = parts.iter().map(|value| string_value(value));
                Some(parts.collect::<Option<Vec<_>>>()?.join("*"))
            }
            _ => None,
        },
        _ => None,
    }
}

fn collect_specifiers(tokens: &[Token<'_>], found: &mut Vec<String>) {
    for (index, token) in tokens.iter().enumerate() {
        let rest = &tokens[index + 1..];
        if let Token::Template(_, expressions) = token {
            collect_specifiers(expressions, found);
        }
        let previous = index.checked_sub(1).and_then(|index| tokens.get(index));
        if matches!(previous, Some(Token::Symbol(b'.'))) {
            continue;
        }
        let specifier = match (token, rest) {
            (Token::Word("import"), [Token::String(value), ..]) => string_value(value),
            (
                Token::Word("import"),
                [Token::Symbol(b'.'), Token::Word("source" | "defer"), call @ ..],
            ) => dynamic_specifier(call),
            (Token::Word("import"), [Token::Symbol(b'('), ..]) => dynamic_specifier(rest),
            (Token::Word("import"), [Token::Symbol(b'.'), ..]) => None,
            (
                Token::Word("import"),
                [Token::Word(_), Token::Symbol(b'='), Token::Word("require"), Token::Symbol(b'('), Token::String(value), Token::Symbol(b')'), ..]
                | [Token::Word("type"), Token::Word(_), Token::Symbol(b'='), Token::Word("require"), Token::Symbol(b'('), Token::String(value), Token::Symbol(b')'), ..],
            ) if !matches!(previous, Some(Token::Word("export"))) => string_value(value),
            (Token::Word("import"), _)
            | (Token::Word("export"), [Token::Symbol(b'*' | b'{') | Token::Word("type"), ..]) => {
                from_clause(rest).and_then(string_value)
            }
            _ => None,
        };
        found.extend(specifier);
    }
}

pub fn module_specifiers(source: &str) -> Vec<String> {
    let Some(tokens) = lex(source, UnterminatedRegex::TreatAsSlash) else {
        return FALLBACK
            .captures_iter(source)
            .filter_map(|captures| {
                Some(
                    captures
                        .get(1)
                        .or_else(|| captures.get(2))?
                        .as_str()
                        .to_owned(),
                )
            })
            .collect();
    };
    let mut found = Vec::new();
    collect_specifiers(&tokens, &mut found);
    found.extend(
        REQUIRE
            .captures_iter(source)
            .map(|captures| captures[1].to_owned()),
    );
    found
}

fn with_extension(path: &str) -> Option<String> {
    if Path::new(path).is_file() {
        return Some(path.to_owned());
    }
    let (stem, extensions) = EXTENSIONS
        .iter()
        .find_map(|(suffix, extensions)| Some((path.strip_suffix(suffix)?, extensions)))?;
    extensions
        .iter()
        .map(|extension| format!("{stem}{extension}"))
        .find(|file| Path::new(file).is_file())
}

fn package_main(directory: &str) -> Option<String> {
    let manifest: Value =
        serde_json::from_slice(&fs::read(Path::new(directory).join("package.json")).ok()?).ok()?;
    let main = manifest
        .get("main")?
        .as_str()
        .filter(|main| !main.is_empty())?;
    with_extension(&resolve_path(directory, main))
}

pub fn resolve_import(importer: &str, specifier: &str) -> Option<String> {
    let directory = Path::new(importer).parent().and_then(Path::to_str)?;
    let candidate = resolve_path(directory, specifier);
    with_extension(&candidate).or_else(|| {
        Path::new(&candidate)
            .is_dir()
            .then(|| {
                package_main(&candidate)
                    .or_else(|| with_extension(&resolve_path(&candidate, "index")))
            })
            .flatten()
    })
}

pub type ImportMemo = HashMap<String, Vec<String>>;

pub fn imported_project_files(entry: &str, root: &str, memo: &mut ImportMemo) -> Vec<String> {
    let mut pending = vec![resolve_path("", entry)];
    let mut visited = HashSet::new();
    let mut files = Vec::new();
    while let Some(file) = pending.pop() {
        if !visited.insert(file.clone()) {
            continue;
        }
        let Some(relative) = project_file(root, &file) else {
            continue;
        };
        files.push(relative);
        let imports = memo.entry(file.clone()).or_insert_with(|| {
            let Ok(bytes) = fs::read(&file) else {
                return Vec::new();
            };
            module_specifiers(&String::from_utf8_lossy(&bytes))
                .iter()
                .filter(|specifier| specifier.starts_with('.'))
                .filter_map(|specifier| resolve_import(&file, specifier))
                .collect()
        });
        pending.extend(imports.iter().cloned());
    }
    sorted_unique(files)
}

pub fn imported_files_fingerprint(entry: &str, root: &str) -> String {
    let files: Vec<_> = imported_project_files(entry, root, &mut ImportMemo::new())
        .into_iter()
        .map(|file| {
            let digest = hash_file(resolve_path(root, &file));
            (file, digest)
        })
        .collect();
    hash_bytes(serde_json::to_vec(&files).expect("serializing import closure"))
}
