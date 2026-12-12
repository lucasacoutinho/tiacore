use std::{
    collections::{HashMap, HashSet},
    path::Path,
    sync::LazyLock,
};

use regex::Regex;
use tiacore_wire::protocol::{EdgeConfidence, EdgeKind, TiaDependencyObservation, TiaImpactGraph};

use super::Suite;
use crate::sorted;

static PACKAGE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*package\s+([A-Za-z_][\w.]*)").unwrap());
static FIRST: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(concat!(
        r"(?m)^\s*(?:(?:public|private|protected|internal|abstract|final|open|data|",
        r"sealed|enum|annotation)\s+)*(?:class|interface|object)\s+([A-Za-z_]\w*)"
    ))
    .unwrap()
});
static IMPORT: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"(?m)^\s*import\s+(?:static\s+)?([A-Za-z_][\w.*]*)").unwrap());
static JVM_NAME: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r#"(?m)^@file:JvmName\("([^"]+)"\)"#).unwrap());
const IDENTIFIER: &str = r"[\p{L}_$][\p{L}\p{N}_$]*";
static WORD: LazyLock<Regex> = LazyLock::new(|| Regex::new(IDENTIFIER).unwrap());

fn declaration(modifiers: &str, prefix: &str, suffix: &str) -> Regex {
    // Restrict to top-level declarations. Indented members belong to their enclosing type.
    Regex::new(&format!(
        r"(?m)^(?:@[\w.:]+(?:\([^)\n]*\))?\s+)*((?:(?:{modifiers})\s+)*){prefix}({IDENTIFIER}){suffix}"
    )).unwrap()
}

const KOTLIN: &str = concat!(
    "public|private|internal|inline|suspend|tailrec|operator|infix|",
    "external|const|lateinit|expect|actual"
);
static TYPE: LazyLock<Regex> = LazyLock::new(|| {
    declaration(
        concat!(
            "public|private|protected|internal|abstract|final|open|data|sealed|",
            "non-sealed|static|strictfp|enum|annotation|value|inline|fun|expect|actual"
        ),
        r"(?:class|interface|enum|record|object|@interface|typealias)\s+",
        "",
    )
});
static FUNCTION: LazyLock<Regex> =
    LazyLock::new(|| declaration(KOTLIN, r"fun\s+[^(\n]*?", r"\s*\("));
static PROPERTY: LazyLock<Regex> = LazyLock::new(|| {
    declaration(
        KOTLIN,
        r"(?:val|var)\s+(?:<[^>\n]*>\s*)?(?:[^\s:=({]+\.|[^:=({\n]*>\.)?",
        "",
    )
});

fn stem(file: &str) -> &str {
    Path::new(file).file_stem().unwrap().to_str().unwrap()
}

fn package(text: &str) -> &str {
    PACKAGE
        .captures(text)
        .map_or("", |c| c.get(1).unwrap().as_str())
}

fn first<'a>(file: &'a str, text: &'a str) -> &'a str {
    FIRST
        .captures(text)
        .map_or_else(|| stem(file), |c| c.get(1).unwrap().as_str())
}

fn qualified(package: &str, name: &str) -> String {
    if package.is_empty() {
        name.into()
    } else {
        format!("{package}.{name}")
    }
}

pub(super) fn class_name(file: &str, text: &str) -> String {
    qualified(package(text), first(file, text))
}

#[derive(Default)]
struct Package<'a> {
    names: HashMap<String, Vec<&'a str>>,
    operators: Vec<&'a str>,
}

#[derive(Default)]
struct Index<'a> {
    packages: HashMap<&'a str, Package<'a>>,
    qualified: HashMap<String, Vec<&'a str>>,
}

impl<'a> Index<'a> {
    fn insert(&mut self, file: &'a str, text: &'a str) {
        let namespace = package(text);
        let declarations = self.packages.entry(namespace).or_default();
        let mut names = HashSet::from([first(file, text).to_owned()]);
        let kotlin = file.ends_with(".kt");
        if kotlin {
            names.insert(format!("{}Kt", stem(file)));
            if let Some(name) = JVM_NAME.captures(text) {
                names.insert(name[1].into());
            }
        }
        let patterns: &[_] = if kotlin {
            &[&TYPE, &FUNCTION, &PROPERTY]
        } else {
            &[&TYPE]
        };
        for pattern in patterns {
            for found in pattern.captures_iter(text) {
                let mut modifiers = found[1].split_whitespace();
                if modifiers.clone().any(|m| m == "private") {
                    continue;
                }
                if modifiers.any(|m| m == "operator") {
                    declarations.operators.push(file);
                }
                names.insert(found[2].into());
            }
        }
        for name in names {
            self.qualified
                .entry(qualified(namespace, &name))
                .or_default()
                .push(file);
            declarations.names.entry(name).or_default().push(file);
        }
    }

    fn direct(&self, text: &str) -> HashSet<&'a str> {
        let mut found = HashSet::new();
        let mut scopes = HashSet::from([package(text)]);
        for import in IMPORT.captures_iter(text) {
            let name = import.get(1).unwrap().as_str();
            let mut prefix = name;
            if let Some(target) = name.strip_suffix(".*") {
                scopes.insert(target);
                prefix = target;
            }
            // Static members and nested types resolve to the longest known prefix.
            loop {
                if let Some(files) = self.qualified.get(prefix) {
                    found.extend(files);
                    break;
                }
                let Some((parent, _)) = prefix.rsplit_once('.') else {
                    break;
                };
                prefix = parent;
            }
        }
        for scope in scopes.iter().filter_map(|name| self.packages.get(name)) {
            found.extend(&scope.operators);
            for word in WORD.find_iter(text) {
                if let Some(files) = scope.names.get(word.as_str()) {
                    found.extend(files);
                }
            }
        }
        found
    }
}

pub(super) fn link(graph: &mut TiaImpactGraph, files: &HashMap<String, String>, suites: &[Suite]) {
    let mut index = Index::default();
    for (file, text) in files {
        index.insert(file, text);
    }
    let mut direct = HashMap::new();
    for suite in suites {
        graph.observations.push(TiaDependencyObservation {
            confidence: EdgeConfidence::Exact,
            kind: EdgeKind::Configuration,
            source: suite.file.clone(),
            suite_id: suite.id.clone(),
        });
        let mut seen = HashSet::new();
        let mut pending = vec![suite.file.as_str()];
        while let Some(file) = pending.pop() {
            if seen.insert(file)
                && let Some(text) = files.get(file)
            {
                let edges = direct.entry(file).or_insert_with(|| index.direct(text));
                pending.extend(edges.iter().copied());
            }
        }
        seen.remove(suite.file.as_str());
        for source in sorted(seen.into_iter().map(str::to_owned).collect()) {
            graph.observations.push(TiaDependencyObservation {
                confidence: EdgeConfidence::Inferred,
                kind: EdgeKind::Import,
                source,
                suite_id: suite.id.clone(),
            });
        }
    }
}
