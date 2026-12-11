use std::{
    collections::{HashMap, HashSet},
    fs,
    path::Path,
    sync::LazyLock,
};

use regex::Regex;
use serde_json::Value;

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

enum Token<'a> {
    Word(&'a str),
    String(&'a str),
    Symbol(u8),
    Template(Vec<&'a str>, Vec<Token<'a>>),
    Other,
}

fn identifier(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || byte == b'_' || byte == b'$' || byte >= 128
}

fn quoted(bytes: &[u8], mut index: usize, quote: u8) -> Option<usize> {
    while index < bytes.len() {
        match bytes[index] {
            b'\\' if bytes.get(index + 1..index + 3) == Some(b"\r\n") => index += 3,
            b'\\' => index += 2,
            byte if byte == quote => return Some(index),
            b'\r' | b'\n' => return None,
            _ => index += 1,
        }
    }
    None
}

fn regex_end(bytes: &[u8], mut index: usize) -> Option<usize> {
    let mut in_class = false;
    while index < bytes.len() {
        match bytes[index] {
            b'\\' => index += 1,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => return Some(index),
            b'\r' | b'\n' => return None,
            _ => {}
        }
        index += 1;
    }
    None
}

fn lex(source: &str) -> Option<Vec<Token<'_>>> {
    let mut offset = 0;
    let mut tokens = Vec::new();
    lex_code(source, &mut offset, &mut tokens, 0)?;
    Some(tokens)
}

fn lex_template<'a>(source: &'a str, index: &mut usize, depth: usize) -> Option<Token<'a>> {
    if depth > 128 {
        return None;
    }
    let bytes = source.as_bytes();
    let mut part = *index;
    let mut parts = Vec::new();
    let mut expressions = Vec::new();
    while let Some(&byte) = bytes.get(*index) {
        *index += 1;
        match byte {
            b'\\' => *index += 1,
            b'$' if bytes.get(*index) == Some(&b'{') => {
                parts.push(&source[part..*index - 1]);
                *index += 1;
                expressions.push(Token::Symbol(b'{'));
                lex_code(source, index, &mut expressions, depth)?;
                expressions.push(Token::Symbol(b'}'));
                part = *index;
            }
            b'`' => {
                parts.push(&source[part..*index - 1]);
                return Some(Token::Template(parts, expressions));
            }
            _ => {}
        }
    }
    None
}

fn lex_code<'a>(
    source: &'a str,
    offset: &mut usize,
    tokens: &mut Vec<Token<'a>>,
    depth: usize,
) -> Option<()> {
    let bytes = source.as_bytes();
    let mut index = *offset;
    let mut delimiters = Vec::new();
    while index < bytes.len() {
        let start = index;
        let byte = bytes[index];
        index += 1;
        match byte {
            byte if byte.is_ascii_whitespace() => {}
            b'#' if start == 0 && bytes.get(index) == Some(&b'!') => {
                index = source.find('\n').unwrap_or(bytes.len());
            }
            b'/' if bytes.get(index) == Some(&b'/') => {
                index += bytes[index..]
                    .iter()
                    .position(|byte| *byte == b'\n')
                    .unwrap_or(bytes.len() - index);
            }
            b'/' if bytes.get(index) == Some(&b'*') => {
                index += 1;
                index += source[index..].find("*/")? + 2;
            }
            b'/' if matches!(
                tokens.last(),
                None | Some(
                    Token::Symbol(
                        b'=' | b'(' | b'[' | b':' | b',' | b';' | b'!' | b'?' | b'&' | b'|' | b'{'
                    ) | Token::Word("return" | "throw" | "case")
                )
            ) =>
            {
                if let Some(end) = regex_end(bytes, index) {
                    index = end + 1;
                    while bytes.get(index).is_some_and(u8::is_ascii_alphabetic) {
                        index += 1;
                    }
                    tokens.push(Token::Other);
                } else {
                    tokens.push(Token::Symbol(byte));
                }
            }
            b'"' | b'\'' => {
                let end = quoted(bytes, index, byte)?;
                tokens.push(Token::String(&source[index..end]));
                index = end + 1;
            }
            b'`' => tokens.push(lex_template(source, &mut index, depth + 1)?),
            b'{' | b'(' | b'[' => {
                delimiters.push(match byte {
                    b'{' => b'}',
                    b'(' => b')',
                    _ => b']',
                });
                tokens.push(Token::Symbol(byte));
            }
            b'}' if depth > 0 && delimiters.is_empty() => {
                *offset = index;
                return Some(());
            }
            b'}' | b')' | b']' => {
                if delimiters.pop() != Some(byte) {
                    return None;
                }
                tokens.push(Token::Symbol(byte));
            }
            byte if identifier(byte) => {
                while bytes.get(index).is_some_and(|byte| identifier(*byte)) {
                    index += 1;
                }
                tokens.push(Token::Word(&source[start..index]));
            }
            _ => tokens.push(Token::Symbol(byte)),
        }
    }
    (depth == 0 && delimiters.is_empty()).then_some(())
}

fn from_clause<'a>(tokens: &[Token<'a>]) -> Option<&'a str> {
    let mut depth = 0usize;
    for (index, token) in tokens.iter().enumerate() {
        match token {
            Token::Symbol(b'{') => depth += 1,
            Token::Symbol(b'}') if depth > 0 => depth -= 1,
            Token::Word("from") if depth == 0 => {
                if let Some(Token::String(value)) = tokens.get(index + 1) {
                    return Some(value);
                }
            }
            Token::Symbol(b';' | b'(' | b'=') | Token::Word("import" | "export") if depth == 0 => {
                break
            }
            _ => {}
        }
    }
    None
}

fn string_value(text: &str) -> Option<String> {
    if !text.contains('\\') {
        return Some(text.into());
    }
    let mut chars = text.chars().peekable();
    let mut units = Vec::with_capacity(text.len());
    while let Some(mut character) = chars.next() {
        if character == '\\' {
            character = match chars.next()? {
                '\n' | '\u{2028}' | '\u{2029}' => continue,
                '\r' => {
                    chars.next_if_eq(&'\n');
                    continue;
                }
                'b' => '\u{0008}',
                'f' => '\u{000c}',
                'n' => '\n',
                'r' => '\r',
                't' => '\t',
                'v' => '\u{000b}',
                digit @ '0'..='7' => {
                    let mut value = digit.to_digit(8)? as u16;
                    let extra = if value < 4 { 2 } else { 1 };
                    for _ in 0..extra {
                        let Some(digit) = chars.next_if(|next| matches!(next, '0'..='7')) else {
                            break;
                        };
                        value = value * 8 + digit.to_digit(8)? as u16;
                    }
                    units.push(value);
                    continue;
                }
                'u' if chars.next_if_eq(&'{').is_some() => {
                    let mut value = 0u32;
                    let mut seen = false;
                    loop {
                        let next = chars.next()?;
                        if next == '}' {
                            break;
                        }
                        value = value.checked_mul(16)?.checked_add(next.to_digit(16)?)?;
                        seen = true;
                    }
                    if !seen {
                        return None;
                    }
                    char::from_u32(value)?
                }
                escaped @ ('x' | 'u') => {
                    let length = if escaped == 'x' { 2 } else { 4 };
                    let mut unit = 0;
                    for _ in 0..length {
                        unit = unit * 16 + chars.next()?.to_digit(16)? as u16;
                    }
                    units.push(unit);
                    continue;
                }
                escaped => escaped,
            };
        }
        units.extend_from_slice(character.encode_utf16(&mut [0; 2]));
    }
    Some(String::from_utf16_lossy(&units))
}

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
    let Some(tokens) = lex(source) else {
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
