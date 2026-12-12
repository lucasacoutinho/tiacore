use std::collections::BTreeMap;

use serde::{Serialize, Serializer};
use serde_json::{Map, Value};
use tiacore_wire::runtime_graph::{
    CachedTestResult, CoverageHits, CoverageRecord, CoverageTemplate, TestEdgeRecord,
};

use crate::{
    coverage::same_template,
    json::{serialize_properties, JsValue},
};

pub(crate) trait SegmentRecord: PartialEq {
    fn stored(&self) -> impl Serialize + '_;

    fn same(&self, other: &Self) -> bool {
        self == other
    }
}

macro_rules! plain_records {
    ($($record:ty),+ $(,)?) => {$(
        impl SegmentRecord for $record {
            fn stored(&self) -> impl Serialize + '_ {
                self
            }
        }
    )+};
}

plain_records!(Vec<String>, String, CachedTestResult, TestEdgeRecord);

struct CounterMap<'a, T>(&'a BTreeMap<String, T>);

impl<T: Serialize> Serialize for CounterMap<'_, T> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_properties(
            self.0.iter().map(|(key, value)| (key.as_str(), value)),
            serializer,
        )
    }
}

#[derive(Serialize)]
struct Hits<'a> {
    b: CounterMap<'a, Vec<i64>>,
    f: CounterMap<'a, i64>,
    map: &'a str,
    s: CounterMap<'a, i64>,
}

impl<'a> From<&'a CoverageHits> for Hits<'a> {
    fn from(hits: &'a CoverageHits) -> Self {
        Self {
            b: CounterMap(&hits.b),
            f: CounterMap(&hits.f),
            map: &hits.map,
            s: CounterMap(&hits.s),
        }
    }
}

struct Coverage<'a>(&'a CoverageRecord);

impl Serialize for Coverage<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_properties(
            self.0
                .iter()
                .map(|(key, hits)| (key.as_str(), Hits::from(hits))),
            serializer,
        )
    }
}

impl SegmentRecord for CoverageRecord {
    fn stored(&self) -> impl Serialize + '_ {
        Coverage(self)
    }
}

struct Locations<'a>(&'a Map<String, Value>);

impl Serialize for Locations<'_> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serialize_properties(
            self.0
                .iter()
                .map(|(key, value)| (key.as_str(), JsValue(value))),
            serializer,
        )
    }
}

impl SegmentRecord for CoverageTemplate {
    fn stored(&self) -> impl Serialize + '_ {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Template<'a> {
            b: CounterMap<'a, Vec<i64>>,
            branch_map: Locations<'a>,
            f: CounterMap<'a, i64>,
            fn_map: Locations<'a>,
            s: CounterMap<'a, i64>,
            statement_map: Locations<'a>,
        }

        Template {
            b: CounterMap(&self.b),
            branch_map: Locations(&self.branch_map),
            f: CounterMap(&self.f),
            fn_map: Locations(&self.fn_map),
            s: CounterMap(&self.s),
            statement_map: Locations(&self.statement_map),
        }
    }

    fn same(&self, other: &Self) -> bool {
        same_template(self, other)
    }
}
