use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{merge::CoverageMap, FileCoverage};
use crate::{
    glob::{GlobMatcher, GlobOptions},
    host_path::relative_path,
};

const METRICS: [&str; 4] = ["lines", "functions", "statements", "branches"];

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(rename_all = "camelCase", default)]
pub struct CoverageThresholds {
    #[serde(flatten)]
    pub global: ThresholdValues,
    pub per_file: bool,
    #[serde(flatten)]
    pub patterns: serde_json::Map<String, Value>,
}

#[derive(Debug, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ThresholdValues {
    #[serde(rename = "100")]
    pub all: bool,
    pub lines: Option<f64>,
    pub functions: Option<f64>,
    pub statements: Option<f64>,
    pub branches: Option<f64>,
}

impl ThresholdValues {
    fn limits(&self) -> [Option<f64>; 4] {
        if self.all {
            return [Some(100.0); 4];
        }
        [self.lines, self.functions, self.statements, self.branches]
            .map(|limit| limit.filter(|value| value.is_finite()))
    }
}

#[derive(Clone, Debug, Eq, PartialEq, Serialize)]
pub struct CoverageThresholdFailure {
    pub message: String,
}

#[derive(Clone, Copy, Default)]
struct Total {
    total: usize,
    covered: usize,
}

impl Total {
    fn count(values: impl IntoIterator<Item = i64>, covered: impl Fn(i64) -> bool) -> Self {
        let mut total = Self::default();
        for value in values {
            total.total += 1;
            total.covered += usize::from(covered(value));
        }
        total
    }

    fn percentage(self) -> f64 {
        if self.total == 0 {
            return 100.0;
        }
        ((self.covered as f64 * 100_000.0 / self.total as f64) / 10.0).floor() / 100.0
    }
}

fn summarize(file: &FileCoverage) -> [Total; 4] {
    let data = &file.data;
    let mut lines = BTreeMap::<i64, i64>::new();
    for (statement, &count) in &data.s {
        if let Some(line) = data
            .statement_map
            .get(statement)
            .and_then(|item| item.pointer("/start/line"))
            .and_then(Value::as_i64)
        {
            lines
                .entry(line)
                .and_modify(|previous| *previous = (*previous).max(count))
                .or_insert(count);
        }
    }
    [
        Total::count(lines.into_values(), |count| count != 0),
        Total::count(data.f.values().copied(), |count| count != 0),
        Total::count(data.s.values().copied(), |count| count != 0),
        Total::count(data.b.values().flatten().copied(), |count| count > 0),
    ]
}

fn evaluate(
    failures: &mut Vec<CoverageThresholdFailure>,
    name: &str,
    file_suffix: &str,
    limits: [Option<f64>; 4],
    totals: [Total; 4],
) {
    for ((metric, threshold), total) in METRICS.into_iter().zip(limits).zip(totals) {
        let Some(threshold) = threshold else {
            continue;
        };
        let percentage = total.percentage();
        let uncovered = total.total - total.covered;
        let maximum = -threshold;
        let message = if threshold >= 0.0 && percentage < threshold {
            format!("ERROR: Coverage for {metric} ({percentage}%) does not meet {name} threshold ({threshold}%){file_suffix}")
        } else if threshold < 0.0 && uncovered as f64 > maximum {
            format!("ERROR: Uncovered {metric} ({uncovered}) exceed {name} threshold ({maximum}){file_suffix}")
        } else {
            continue;
        };
        failures.push(CoverageThresholdFailure { message });
    }
}

fn evaluate_set(
    failures: &mut Vec<CoverageThresholdFailure>,
    files: &[(&str, [Total; 4])],
    name: &str,
    limits: [Option<f64>; 4],
    per_file: bool,
) {
    if per_file {
        for &(file, totals) in files {
            evaluate(failures, name, &format!(" for {file}"), limits, totals);
        }
    } else if !files.is_empty() {
        let mut totals = [Total::default(); 4];
        for (_, file_totals) in files {
            for (total, file) in totals.iter_mut().zip(file_totals) {
                total.covered += file.covered;
                total.total += file.total;
            }
        }
        evaluate(failures, name, "", limits, totals);
    }
}

pub fn coverage_threshold_failures(
    coverage: &CoverageMap,
    root: &str,
    thresholds: Option<&CoverageThresholds>,
) -> Vec<CoverageThresholdFailure> {
    let Some(thresholds) = thresholds else {
        return Vec::new();
    };
    let mut files: Vec<_> = coverage
        .values()
        .map(|file| {
            (
                relative_path(root, &file.path).unwrap_or_else(|| file.path.clone()),
                summarize(file),
            )
        })
        .collect();
    files.sort_by(|a, b| tiacore_core::canonical::cmp_utf16(&a.0, &b.0));
    let files: Vec<_> = files
        .iter()
        .map(|(file, total)| (file.as_str(), *total))
        .collect();
    let mut failures = Vec::new();
    evaluate_set(
        &mut failures,
        &files,
        "global",
        thresholds.global.limits(),
        thresholds.per_file,
    );
    for (pattern, configured) in &thresholds.patterns {
        if matches!(pattern.as_str(), "autoUpdate" | "100" | "perFile")
            || METRICS.contains(&pattern.as_str())
            || !configured.is_object()
        {
            continue;
        }
        let limits = if configured.get("100") == Some(&Value::Bool(true)) {
            [Some(100.0); 4]
        } else {
            METRICS.map(|metric| configured.get(metric).and_then(Value::as_f64))
        };
        if limits.iter().all(Option::is_none) {
            continue;
        }
        let matcher = GlobMatcher::with_options(
            &[pattern],
            GlobOptions {
                dot: false,
                contains: false,
            },
        );
        let matching: Vec<_> = files
            .iter()
            .copied()
            .filter(|(file, _)| matcher.is_match(file))
            .collect();
        let name = format!("\"{pattern}\"");
        if matching.is_empty() {
            failures.push(CoverageThresholdFailure {
                message: format!(
                    "ERROR: Coverage threshold {name} matches no files, so it cannot be met"
                ),
            });
        } else {
            evaluate_set(&mut failures, &matching, &name, limits, thresholds.per_file);
        }
    }
    failures
}
