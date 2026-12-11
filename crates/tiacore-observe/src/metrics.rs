use std::collections::BTreeMap;
use std::fmt::Write;
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::{json, Value};
use tiacore_wire::TiaError;

pub type Labels = BTreeMap<String, String>;

const RUNS: &str = "tia_runs_total";
const DURATION: &str = "tia_run_duration_ms";
const HEAP: &str = "tia_heap_used_bytes";
const RUN_BUCKETS: [f64; 15] = [
    1.0, 2.0, 4.0, 8.0, 16.0, 32.0, 64.0, 128.0, 256.0, 512.0, 1024.0, 2048.0, 4096.0, 8192.0,
    16384.0,
];

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum RunOutcome {
    Defect,
    Failure,
    Interrupted,
    Success,
}

impl RunOutcome {
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Defect => "defect",
            Self::Failure => "failure",
            Self::Interrupted => "interrupted",
            Self::Success => "success",
        }
    }
}

/// A cloneable registry whose updates and snapshots are consistent across threads.
#[derive(Clone, Default)]
pub struct MetricsRegistry {
    families: Arc<Mutex<BTreeMap<String, Family>>>,
}

struct Family {
    help: String,
    kind: Kind,
    series: BTreeMap<Labels, Sample>,
}

enum Kind {
    Counter,
    Gauge,
    Histogram(Vec<f64>),
}

impl Kind {
    fn names(&self) -> (&'static str, &'static str) {
        match self {
            Self::Counter => ("counter", "Counter"),
            Self::Gauge => ("gauge", "Gauge"),
            Self::Histogram(_) => ("histogram", "Histogram"),
        }
    }

    fn empty_sample(&self) -> Sample {
        match self {
            Self::Counter => Sample::Counter(0),
            Self::Gauge => Sample::Gauge(0.0),
            Self::Histogram(bounds) => Sample::Histogram(Distribution {
                buckets: vec![0; bounds.len()],
                count: 0,
                sum: 0.0,
                min: f64::INFINITY,
                max: f64::NEG_INFINITY,
            }),
        }
    }
}

enum Sample {
    Counter(u64),
    Gauge(f64),
    Histogram(Distribution),
}

struct Distribution {
    buckets: Vec<u64>,
    count: u64,
    sum: f64,
    min: f64,
    max: f64,
}

impl Distribution {
    fn observe(&mut self, bounds: &[f64], value: f64) {
        let index = bounds.partition_point(|&bound| bound < value);
        if let Some(bucket) = self.buckets.get_mut(index) {
            *bucket += 1;
        }
        self.count += 1;
        self.sum += value;
        self.min = self.min.min(value);
        self.max = self.max.max(value);
    }

    fn cumulative<'a>(&'a self, bounds: &'a [f64]) -> impl Iterator<Item = (f64, u64)> + 'a {
        bounds
            .iter()
            .copied()
            .zip(&self.buckets)
            .scan(0, |count, (bound, size)| {
                *count += size;
                Some((bound, *count))
            })
    }
}

enum Update<'a> {
    Increment(u64),
    Set(f64),
    Observe { bounds: &'a [f64], value: f64 },
}

impl Update<'_> {
    fn matches(&self, kind: &Kind) -> bool {
        match (self, kind) {
            (Self::Increment(_), Kind::Counter) | (Self::Set(_), Kind::Gauge) => true,
            (Self::Observe { bounds, .. }, Kind::Histogram(family_bounds)) => {
                *bounds == family_bounds
            }
            _ => false,
        }
    }

    fn kind(&self) -> Kind {
        match self {
            Self::Increment(_) => Kind::Counter,
            Self::Set(_) => Kind::Gauge,
            Self::Observe { bounds, .. } => Kind::Histogram(bounds.to_vec()),
        }
    }

    fn apply(self, sample: &mut Sample) {
        match (self, sample) {
            (Self::Increment(amount), Sample::Counter(count)) => {
                *count = count.saturating_add(amount)
            }
            (Self::Set(value), Sample::Gauge(gauge)) => *gauge = value,
            (Self::Observe { bounds, value }, Sample::Histogram(histogram)) => {
                histogram.observe(bounds, value)
            }
            _ => unreachable!("metric sample and family share a kind"),
        }
    }
}

impl MetricsRegistry {
    /// Records one host run. Supply the heap sample from the embedding runtime when available.
    pub fn record_run(
        &self,
        outcome: RunOutcome,
        duration: Duration,
        heap_used_bytes: Option<u64>,
    ) {
        let mut families = self.families.lock().unwrap();
        let labels = Labels::from([("outcome".into(), outcome.as_str().into())]);
        Self::update(
            &mut families,
            RUNS.into(),
            "Host runs by outcome",
            labels,
            Update::Increment(1),
        )
        .expect("host metric definition is fixed");
        Self::update(
            &mut families,
            DURATION.into(),
            "Wall time of one host run in milliseconds",
            Labels::new(),
            Update::Observe {
                bounds: &RUN_BUCKETS,
                value: duration.as_secs_f64() * 1_000.0,
            },
        )
        .expect("host metric definition is fixed");
        if let Some(bytes) = heap_used_bytes {
            Self::update(
                &mut families,
                HEAP.into(),
                "V8 heap in use when the last host run ended",
                Labels::new(),
                Update::Set(bytes as f64),
            )
            .expect("host metric definition is fixed");
        }
    }

    pub fn increment_counter(
        &self,
        name: &str,
        help: &str,
        labels: Labels,
        amount: u64,
    ) -> Result<(), TiaError> {
        self.update_custom(name, help, labels, Update::Increment(amount))
    }

    pub fn set_gauge(
        &self,
        name: &str,
        help: &str,
        labels: Labels,
        value: f64,
    ) -> Result<(), TiaError> {
        self.update_custom(name, help, labels, Update::Set(value))
    }

    pub fn observe_histogram(
        &self,
        name: &str,
        help: &str,
        labels: Labels,
        bounds: &[f64],
        value: f64,
    ) -> Result<(), TiaError> {
        if !value.is_finite()
            || bounds.iter().any(|bound| !bound.is_finite())
            || bounds.windows(2).any(|pair| pair[0] >= pair[1])
        {
            return Err(TiaError::Invalid(
                "histograms require finite observations and increasing finite bounds".into(),
            ));
        }
        self.update_custom(name, help, labels, Update::Observe { bounds, value })
    }

    fn update_custom(
        &self,
        name: &str,
        help: &str,
        labels: Labels,
        update: Update<'_>,
    ) -> Result<(), TiaError> {
        let name = sanitize(name, true);
        if name.is_empty() || [RUNS, DURATION, HEAP].contains(&name.as_str()) {
            return Err(TiaError::Invalid(format!(
                "invalid or reserved metric name: {name}"
            )));
        }
        let mut normalized = Labels::new();
        for (key, value) in labels {
            if matches!(key.as_str(), "unit" | "time_unit") {
                continue;
            }
            let key = sanitize(&key, false);
            if key.is_empty()
                || (matches!(update, Update::Observe { .. }) && key == "le")
                || normalized.insert(key, value).is_some()
            {
                return Err(TiaError::Invalid(
                    "invalid or duplicate metric label".into(),
                ));
            }
        }
        Self::update(
            &mut self.families.lock().unwrap(),
            name,
            help,
            normalized,
            update,
        )
    }

    fn update(
        families: &mut BTreeMap<String, Family>,
        name: String,
        help: &str,
        labels: Labels,
        update: Update<'_>,
    ) -> Result<(), TiaError> {
        let family = families.entry(name).or_insert_with(|| Family {
            help: help.into(),
            kind: update.kind(),
            series: BTreeMap::new(),
        });
        if !update.matches(&family.kind) || family.help != help {
            return Err(TiaError::Invalid("conflicting metric definition".into()));
        }
        let sample = family
            .series
            .entry(labels)
            .or_insert_with(|| family.kind.empty_sample());
        update.apply(sample);
        Ok(())
    }

    pub fn render_prometheus(&self) -> String {
        let mut output = String::new();
        for (name, family) in self.families.lock().unwrap().iter() {
            if !family.help.is_empty() {
                let help = family.help.replace('\\', "\\\\").replace('\n', "\\n");
                let _ = writeln!(output, "# HELP {name} {help}");
            }
            let _ = writeln!(output, "# TYPE {name} {}", family.kind.names().0);
            for (labels, sample) in &family.series {
                let base_labels = format_labels(labels, None);
                match sample {
                    Sample::Counter(value) => {
                        let _ = writeln!(output, "{name}{base_labels} {value}");
                    }
                    Sample::Gauge(value) => {
                        let _ =
                            writeln!(output, "{name}{base_labels} {}", prometheus_value(*value));
                    }
                    Sample::Histogram(histogram) => {
                        if let Kind::Histogram(bounds) = &family.kind {
                            for (bound, count) in histogram.cumulative(bounds) {
                                let labels = format_labels(labels, Some(&bound.to_string()));
                                let _ = writeln!(output, "{name}_bucket{labels} {count}");
                            }
                        }
                        let infinity = format_labels(labels, Some("+Inf"));
                        let _ = writeln!(output, "{name}_bucket{infinity} {}", histogram.count);
                        let _ = writeln!(
                            output,
                            "{name}_sum{base_labels} {}",
                            prometheus_value(histogram.sum)
                        );
                        let _ = writeln!(output, "{name}_count{base_labels} {}", histogram.count);
                    }
                }
            }
        }
        output
    }

    pub(crate) fn devtools_snapshot(&self) -> Value {
        let mut metrics = Vec::new();
        for (name, family) in self.families.lock().unwrap().iter() {
            for (labels, sample) in &family.series {
                let state = match sample {
                    Sample::Counter(count) => {
                        json!({ "count": count.to_string(), "incremental": true })
                    }
                    Sample::Gauge(value) => json!({ "value": wire_number(*value) }),
                    Sample::Histogram(histogram) => {
                        let mut buckets = Vec::new();
                        if let Kind::Histogram(bounds) = &family.kind {
                            buckets.extend(
                                histogram
                                    .cumulative(bounds)
                                    .map(|(bound, count)| json!([bound, count])),
                            );
                        }
                        buckets.push(json!(["Infinity", histogram.count]));
                        json!({ "buckets": buckets, "count": histogram.count, "sum": wire_number(histogram.sum),
                            "min": wire_number(histogram.min), "max": wire_number(histogram.max) })
                    }
                };
                metrics.push(json!({
                    "id": name, "type": family.kind.names().1, "description": family.help,
                    "attributes": labels, "state": state,
                }));
            }
        }
        json!({ "_tag": "MetricsSnapshot", "metrics": metrics })
    }
}

fn sanitize(name: &str, metric: bool) -> String {
    let mut output = String::new();
    if name.starts_with(|ch: char| ch.is_ascii_digit() || (metric && ch == ':')) {
        output.push('_');
    }
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() || (metric && ch == ':') {
            output.push(ch);
        } else if !output.ends_with('_') {
            output.push('_');
        }
    }
    if metric && output.ends_with('_') {
        output.pop();
    }
    output
}

fn format_labels(labels: &Labels, upper_bound: Option<&str>) -> String {
    let mut values: Vec<_> = labels
        .iter()
        .map(|(key, value)| {
            let escaped = value
                .replace('\\', "\\\\")
                .replace('"', "\\\"")
                .replace('\n', "\\n");
            format!("{key}=\"{escaped}\"")
        })
        .collect();
    if let Some(bound) = upper_bound {
        values.push(format!("le=\"{bound}\""));
    }
    if values.is_empty() {
        String::new()
    } else {
        format!("{{{}}}", values.join(","))
    }
}

fn prometheus_value(value: f64) -> String {
    match value {
        f64::INFINITY => "+Inf".into(),
        f64::NEG_INFINITY => "-Inf".into(),
        _ if value == 0.0 => "0".into(),
        _ => value.to_string(),
    }
}

fn wire_number(value: f64) -> Value {
    if value.is_finite() {
        json!(value)
    } else if value.is_nan() {
        json!("NaN")
    } else if value.is_sign_positive() {
        json!("Infinity")
    } else {
        json!("-Infinity")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fixed_families_render_cumulative_buckets_and_one_series_per_outcome() {
        let metrics = MetricsRegistry::default();
        metrics.record_run(RunOutcome::Success, Duration::from_micros(1250), Some(64));
        metrics.record_run(RunOutcome::Success, Duration::from_millis(2), Some(128));
        metrics.record_run(RunOutcome::Interrupted, Duration::from_millis(20_000), None);
        let text = metrics.render_prometheus();
        assert_eq!(
            text,
            concat!(
                "# HELP tia_heap_used_bytes V8 heap in use when the last host run ended\n",
                "# TYPE tia_heap_used_bytes gauge\n",
                "tia_heap_used_bytes 128\n",
                "# HELP tia_run_duration_ms Wall time of one host run in milliseconds\n",
                "# TYPE tia_run_duration_ms histogram\n",
                "tia_run_duration_ms_bucket{le=\"1\"} 0\n",
                "tia_run_duration_ms_bucket{le=\"2\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"4\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"8\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"16\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"32\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"64\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"128\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"256\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"512\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"1024\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"2048\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"4096\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"8192\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"16384\"} 2\n",
                "tia_run_duration_ms_bucket{le=\"+Inf\"} 3\n",
                "tia_run_duration_ms_sum 20003.25\n",
                "tia_run_duration_ms_count 3\n",
                "# HELP tia_runs_total Host runs by outcome\n",
                "# TYPE tia_runs_total counter\n",
                "tia_runs_total{outcome=\"interrupted\"} 1\n",
                "tia_runs_total{outcome=\"success\"} 2\n",
            )
        );
    }

    #[test]
    fn concurrent_updates_share_a_series_and_labels_are_escaped() {
        let metrics = MetricsRegistry::default();
        std::thread::scope(|scope| {
            for _ in 0..4 {
                scope.spawn(|| {
                    for _ in 0..100 {
                        metrics
                            .increment_counter("tia.test", "a\nb", Labels::new(), 1)
                            .unwrap();
                    }
                });
            }
        });
        metrics
            .set_gauge(
                "gauge",
                "",
                Labels::from([("label".into(), "a\"\n\\".into())]),
                f64::INFINITY,
            )
            .unwrap();
        assert!(metrics
            .set_gauge("tia.test", "", Labels::new(), 1.0)
            .is_err());
        assert!(metrics
            .observe_histogram("h", "", Labels::new(), &[2.0, 1.0], 0.0)
            .is_err());
        assert_eq!(metrics.render_prometheus(),
            "# TYPE gauge gauge\ngauge{label=\"a\\\"\\n\\\\\"} +Inf\n# HELP tia_test a\\nb\n# TYPE tia_test counter\ntia_test 400\n");
    }
}
