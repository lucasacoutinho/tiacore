//! Project-path globs, with OR semantics for a list of patterns.

use std::borrow::Cow;

use fancy_regex::{Regex, RegexBuilder};

#[derive(Clone, Copy, Debug)]
pub struct GlobOptions {
    pub dot: bool,
    pub contains: bool,
}

impl Default for GlobOptions {
    fn default() -> Self {
        Self {
            dot: true,
            contains: false,
        }
    }
}

#[derive(Debug)]
struct Pattern {
    original: String,
    text: String,
    negative: bool,
    matches: Option<Regex>,
    contains: bool,
}

#[derive(Debug)]
pub struct GlobMatcher(Vec<Pattern>);

impl GlobMatcher {
    pub fn new(patterns: &[impl AsRef<str>]) -> Self {
        Self::with_options(patterns, GlobOptions::default())
    }

    pub fn with_options(patterns: &[impl AsRef<str>], options: GlobOptions) -> Self {
        Self(
            patterns
                .iter()
                .map(|pattern| Pattern::new(pattern.as_ref(), options))
                .collect(),
        )
    }

    pub fn is_match(&self, path: &str) -> bool {
        if path.is_empty() {
            return false;
        }
        let units = code_units(path);
        self.0.iter().any(|pattern| pattern.is_match(path, &units))
    }
}

// Picomatch's JavaScript regexes do not use the Unicode flag. Preserve the
// two wildcard positions of supplementary characters without storing surrogates.
fn code_units(text: &str) -> Cow<'_, str> {
    if text.chars().any(|character| character.len_utf16() == 2) {
        Cow::Owned(
            text.encode_utf16()
                .map(|unit| {
                    let value = u32::from(unit);
                    char::from_u32(value).unwrap_or_else(|| {
                        char::from_u32(0xf_0000 + value - 0xd800).expect("encoded surrogate")
                    })
                })
                .collect(),
        )
    } else {
        Cow::Borrowed(text)
    }
}

impl Pattern {
    fn new(original: &str, options: GlobOptions) -> Self {
        let mut pattern = original;
        let mut negative = false;
        while let Some(rest) = pattern
            .strip_prefix('!')
            .filter(|rest| !rest.starts_with('('))
        {
            negative = !negative;
            pattern = rest;
        }
        let text = pattern.strip_prefix("./").unwrap_or(pattern);
        let matches = text
            .contains(['*', '?', '[', '{', '\\'])
            .then(|| compile(text, options, negative))
            .flatten();
        Self {
            original: original.into(),
            text: text.into(),
            negative,
            matches,
            contains: options.contains,
        }
    }

    fn is_match(&self, path: &str, units: &str) -> bool {
        if self.original == path {
            return true;
        }
        let matched = if self.text == path {
            true
        } else if let Some(regex) = &self.matches {
            let Ok(matched) = regex.is_match(units) else {
                return false;
            };
            matched
        } else {
            self.contains
                && if self.negative {
                    path.starts_with(&self.text)
                } else {
                    path.contains(&self.text)
                }
        };
        matched != self.negative
    }
}

fn compile(pattern: &str, options: GlobOptions, negative: bool) -> Option<Regex> {
    if pattern.len() > 65_536 {
        return None;
    }
    let text = code_units(pattern);
    let fast_suffix = text.strip_prefix("**/").unwrap_or(&text);
    let extension = fast_suffix.strip_prefix("*.").is_some_and(|suffix| {
        !suffix.is_empty()
            && suffix
                .chars()
                .all(|character| character == '.' || character.is_ascii_alphanumeric())
    });
    let simple = !text.contains(['/', '\\', '[', '{', '('])
        && !text.starts_with('*')
        && !matches!(text.as_ref(), ".*");
    let trailing_slash =
        text.ends_with(']') || text.ends_with('*') && !simple || extension && !negative;
    let mut regex = String::new();
    if !options.contains || negative {
        regex.push_str(r"\A");
    }
    let fast_globstar = !negative && (extension || matches!(fast_suffix, "*" | "*.*" | ".*"));
    let compiler = Compiler::new(options.dot, !negative, fast_globstar);
    compiler.write(&text, &mut regex, true, 0)?;
    if trailing_slash && !text.ends_with("**") {
        regex.push_str("/?");
    }
    if !options.contains {
        regex.push_str(r"\z");
    }
    RegexBuilder::new(&regex).build().ok()
}

struct Compiler {
    dot: bool,
    fast_start: bool,
    fast_globstar: bool,
    guard: &'static str,
    directories: String,
    globstar: String,
}

impl Compiler {
    fn new(dot: bool, fast_start: bool, fast_globstar: bool) -> Self {
        let guard = if dot {
            r"(?!\.{1,2}(?:/|\z))"
        } else {
            r"(?!\.)"
        };
        let segment = format!(r"{guard}[^/\r\n\u2028\u2029]*");
        let directories = format!("(?:{segment}/)*");
        let globstar = format!("{directories}{segment}");
        Self {
            dot,
            fast_start,
            fast_globstar,
            guard,
            directories,
            globstar,
        }
    }

    fn write(
        &self,
        mut text: &str,
        regex: &mut String,
        mut segment_start: bool,
        depth: usize,
    ) -> Option<()> {
        if depth > 64 {
            return None;
        }
        let mut at_start = depth == 0;
        let mut star_dot = false;
        while let Some(first) = text.chars().next() {
            let rest = &text[first.len_utf8()..];
            match first {
                '/' => {
                    let mut suffix = rest;
                    while let Some(remainder) = suffix.strip_prefix("**/") {
                        suffix = remainder;
                    }
                    if suffix == "**" {
                        regex.push_str(&format!(r"(?:/{}|\z)", self.globstar));
                        return Some(());
                    }
                    regex.push('/');
                    if suffix.len() != rest.len() {
                        regex.push_str(&self.directories);
                    }
                    text = suffix;
                    segment_start = true;
                    at_start = false;
                    star_dot = false;
                    continue;
                }
                '*' => {
                    let suffix = rest.trim_start_matches('*');
                    if segment_start && suffix.len() != rest.len() {
                        if suffix.is_empty() {
                            regex.push_str(&self.globstar);
                            return Some(());
                        }
                        if let Some(after) = suffix.strip_prefix('/') {
                            if at_start && !self.fast_globstar {
                                regex.push_str(&format!(r"(?:\A|{}/)", self.globstar));
                            } else {
                                regex.push_str(&self.directories);
                            }
                            text = after;
                            at_start = false;
                            continue;
                        }
                    }
                    if segment_start {
                        if at_start && self.dot && self.fast_start {
                            regex.push_str(r"(?!\A\.{1,2}(?:/|\z))");
                        } else {
                            regex.push_str(self.guard);
                        }
                        if rest == suffix && !suffix.starts_with(".*") {
                            regex.push_str(r"(?=[^\r\n\u2028\u2029])");
                        }
                    }
                    regex.push_str("[^/]*");
                    star_dot = segment_start && suffix.starts_with(".*");
                    text = suffix;
                    segment_start = false;
                    at_start = false;
                    continue;
                }
                '?' if !self.dot && segment_start => regex.push_str("[^./]"),
                '?' => regex.push_str("[^/]"),
                '.' => {
                    regex.push_str(r"\.");
                    if (segment_start || star_dot)
                        && rest.starts_with('*')
                        && !rest.starts_with("**")
                    {
                        if segment_start && !at_start && !self.fast_globstar {
                            regex.push_str(r"(?!\.?(?:/|\z))");
                        }
                        regex.push_str(r"(?=[^\r\n\u2028\u2029])");
                    }
                }
                '\\' if !rest.is_empty() => {
                    let escaped = rest.chars().next()?;
                    regex.push_str(&regex::escape(&escaped.to_string()));
                    text = &rest[escaped.len_utf8()..];
                    segment_start = false;
                    at_start = false;
                    continue;
                }
                '{' => {
                    if let Some((parts, tail)) = brace_parts(rest) {
                        if parts.len() > 1 {
                            regex.push_str("(?:");
                            for (index, part) in parts.into_iter().enumerate() {
                                if index > 0 {
                                    regex.push('|');
                                }
                                self.write(part, regex, false, depth + 1)?;
                            }
                            regex.push(')');
                            text = tail;
                            segment_start = false;
                            at_start = false;
                            continue;
                        }
                        if let Some(range) = brace_range(parts[0]) {
                            regex.push_str(&range);
                            text = tail;
                            segment_start = false;
                            at_start = false;
                            continue;
                        }
                    }
                    regex.push_str(r"\{");
                }
                '[' => {
                    if let Some((class, tail)) = character_class(rest) {
                        regex.push_str(&class);
                        text = tail;
                        segment_start = false;
                        at_start = false;
                        continue;
                    }
                    regex.push_str(r"\[");
                }
                _ => regex.push_str(&regex::escape(&first.to_string())),
            }
            text = rest;
            segment_start = false;
            at_start = false;
            star_dot = false;
        }
        Some(())
    }
}

fn brace_parts(text: &str) -> Option<(Vec<&str>, &str)> {
    let mut parts = Vec::new();
    let mut start = 0;
    let mut depth = 0;
    let mut escaped = false;
    let mut class = false;
    for (index, character) in text.char_indices() {
        if escaped {
            escaped = false;
            continue;
        }
        match character {
            '\\' => escaped = true,
            ']' if class => class = false,
            _ if class => {}
            '[' => class = true,
            '{' => depth += 1,
            '}' if depth == 0 => {
                parts.push(&text[start..index]);
                return Some((parts, &text[index + 1..]));
            }
            '}' => depth -= 1,
            ',' if depth == 0 => {
                parts.push(&text[start..index]);
                start = index + 1;
            }
            _ => {}
        }
    }
    None
}

fn brace_range(text: &str) -> Option<String> {
    let (from, to) = text.split_once("..")?;
    let endpoint = |end: &str| {
        let mut chars = end.chars();
        let ch = chars.next()?;
        (chars.next().is_none() && ch.is_ascii_alphanumeric()).then_some(ch)
    };
    let (a, b) = (endpoint(from)?, endpoint(to)?);
    Some(format!("[{}-{}]", a.min(b), a.max(b)))
}

fn character_class(text: &str) -> Option<(String, &str)> {
    let mut escaped = false;
    let end = text.char_indices().find_map(|(index, character)| {
        if escaped {
            escaped = false;
            return None;
        }
        escaped = character == '\\';
        (index > 0 && character == ']').then_some(index)
    })?;
    let body = &text[..end];
    let class = if let Some(inverted) = body.strip_prefix('^') {
        format!("[^{inverted}/]")
    } else if body.contains(['-', '\\', '[', ']']) {
        format!("[{body}]")
    } else {
        format!(r"(?:\[{body}\]|[{body}])", body = regex::escape(body))
    };
    Some((class, &text[end + 1..]))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn handles_globstars_braces_negation_and_utf16_wildcards() {
        for (pattern, path, expected) in [
            ("x/**/y", "x/y", true),
            ("x/**/y", "x/./y", false),
            ("x/**/y", "x/.dot/y", true),
            ("x/**", "x", true),
            ("**/y", "/y", true),
            ("**/*", "../y", false),
            ("**/..", "..", true),
            ("{root,{other,more}}/**", "more/file", true),
            ("{a..d}.ts", "c.ts", true),
            ("a{,b}", "a", true),
            ("a?", "aé", true),
            ("a?", "a😀", false),
            ("a??", "a😀", true),
            ("./*.js", "./a.js", false),
            ("foo*", "foo/", false),
            ("**/foo*", "a/foo/", true),
            ("[ab]", "[ab]/", true),
            ("!*.js", ".hidden.js", false),
            ("!!*.js", "file.js", true),
        ] {
            assert_eq!(
                GlobMatcher::new(&[pattern]).is_match(path),
                expected,
                "{pattern} vs. {path}"
            );
        }
    }

    #[test]
    fn dot_rules_apply_to_each_segment_and_lists_match_independently() {
        let options = GlobOptions {
            dot: false,
            contains: false,
        };
        let matcher = GlobMatcher::with_options(&[".github/**", "src/*", "script/?.js"], options);
        for path in [".github/workflows/ci.yml", "src/a", "script/a.js"] {
            assert!(matcher.is_match(path), "{path}");
        }
        for path in [".github/.backup/ci.yml", "src/.gitkeep", "script/..js"] {
            assert!(!matcher.is_match(path), "{path}");
        }
        assert!(GlobMatcher::new(&["!foo", "foo"]).is_match("foo"));
        assert!(GlobMatcher::new(&["!foo", "foo"]).is_match("bar"));
        assert!(!GlobMatcher::new(&["!foo", "foo"]).is_match(""));
        let contains = GlobMatcher::with_options(
            &["src/*.ts"],
            GlobOptions {
                dot: true,
                contains: true,
            },
        );
        assert!(contains.is_match("../other/src/a.ts.tmp"));
    }
}
