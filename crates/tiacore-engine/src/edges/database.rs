use std::{
    collections::{HashMap, HashSet},
    fs, io,
    sync::{LazyLock, Mutex},
};

use regex::Regex;
use serde_json::json;

use super::{files::matching_files, FrameworkEdgeAdapter, FrameworkEdgeContext};
use crate::{host_path::resolve_path, sorted_unique};

const DEFAULT_MIGRATIONS: &[&str] = &[
    "migrations/**/*.{sql,js,cjs,mjs,ts,cts,mts}",
    "prisma/migrations/**/*.{sql,js,cjs,mjs,ts,cts,mts}",
    "drizzle/**/*.{sql,js,cjs,mjs,ts,cts,mts}",
];
const DEFAULT_SCHEMAS: &[&str] = &[
    "prisma/schema.prisma",
    "src/db/schema.{js,jsx,ts,tsx}",
    "src/database/schema.{js,jsx,ts,tsx}",
];
const META_TABLES: &[&str] = &[
    "information_schema",
    "migrations",
    "sqlite_master",
    "sqlite_sequence",
];

static SQL_PATTERNS: LazyLock<[Regex; 4]> = LazyLock::new(|| {
    [
    r#"(?i)\b(?:from|into|join|update|table)\s+(?:if\s+(?:not\s+)?exists\s+)?["'`\[]?([a-z_][a-z_0-9$.-]*)"#,
    r#"\b(?:sqliteTable|pgTable|mysqlTable|table)\s*\(\s*["'`]([^"'`]+)["'`]"#,
    r#"\b(?:from|table)\s*\(\s*["'`]([^"'`]+)["'`]"#,
    r"(?i)\b(?:prisma|tx)\.([a-z_][a-z_0-9]*)\.(?:find|create|update|upsert|delete|count|aggregate|groupBy)",
].map(|pattern| Regex::new(pattern).unwrap())
});

pub fn tables_from_sql(source: &str) -> Vec<String> {
    let mut tables = Vec::new();
    for pattern in &*SQL_PATTERNS {
        for captures in pattern.captures_iter(source) {
            let table = captures[1].to_lowercase();
            if META_TABLES.contains(&table.as_str()) || table.starts_with("pg_") {
                continue;
            }
            if !table.ends_with('s') {
                tables.push(format!("{table}s"));
            }
            tables.push(table);
        }
    }
    sorted_unique(tables)
}

#[derive(Clone, Debug, Default)]
pub struct DatabaseOptions {
    pub migrations: Option<Vec<String>>,
    pub schemas: Option<Vec<String>>,
}

struct Project {
    migrations: Vec<(String, Vec<String>)>,
    schemas: Vec<String>,
}

pub struct DatabaseEdges {
    migrations: Vec<String>,
    schemas: Vec<String>,
    fingerprint: String,
    cache: Mutex<HashMap<String, Project>>,
}

impl DatabaseEdges {
    pub fn new(options: DatabaseOptions) -> Self {
        let defaults = |values: &[&str]| values.iter().map(|value| (*value).to_owned()).collect();
        let migrations = options
            .migrations
            .unwrap_or_else(|| defaults(DEFAULT_MIGRATIONS));
        let schemas = options.schemas.unwrap_or_else(|| defaults(DEFAULT_SCHEMAS));
        let fingerprint =
            json!({ "migrations": migrations, "schemas": schemas, "version": 1 }).to_string();
        Self {
            migrations,
            schemas,
            fingerprint,
            cache: Mutex::default(),
        }
    }

    fn discover(&self, root: &str) -> io::Result<Project> {
        let migrations = matching_files(root, &self.migrations)?
            .into_iter()
            .map(|file| {
                let bytes = fs::read(resolve_path(root, &file))?;
                Ok((file, tables_from_sql(&String::from_utf8_lossy(&bytes))))
            })
            .collect::<io::Result<_>>()?;
        Ok(Project {
            migrations,
            schemas: matching_files(root, &self.schemas)?,
        })
    }
}

impl FrameworkEdgeAdapter for DatabaseEdges {
    fn name(&self) -> &str {
        "database"
    }
    fn fingerprint(&self) -> &str {
        &self.fingerprint
    }

    fn resolve(&self, context: &FrameworkEdgeContext<'_>) -> io::Result<Vec<String>> {
        let mut cache = self.cache.lock().expect("database edge cache lock");
        let project = match cache.entry(context.root.to_owned()) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(self.discover(context.root)?)
            }
        };
        let used: HashSet<_> = context
            .files
            .iter()
            .filter_map(|file| fs::read(resolve_path(context.root, file)).ok())
            .flat_map(|bytes| tables_from_sql(&String::from_utf8_lossy(&bytes)))
            .collect();
        if used.is_empty() {
            return Ok(Vec::new());
        }
        Ok(project
            .schemas
            .iter()
            .cloned()
            .chain(project.migrations.iter().filter_map(|(file, tables)| {
                tables
                    .iter()
                    .any(|table| used.contains(table))
                    .then_some(file.clone())
            }))
            .collect())
    }
}
