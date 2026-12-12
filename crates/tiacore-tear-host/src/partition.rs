use crate::lifecycle::{generated, Lifecycle};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use tear_host::{expect_eq, g, Choice, Failure};
use tiacore_core::merge::{merge_frags, Fragment, Record};

const SHARDS: usize = 3;

pub struct Partition;

#[derive(Clone, Copy, Debug, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Fault {
    Baseline,
    Fingerprint,
    Group,
    Total,
    Complete,
    InvalidSlot,
    KeyConflict,
}

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Arrive {
        slot: usize,
        generation: usize,
        coverage: bool,
    },
    Duplicate {
        arrival: usize,
    },
    Inject {
        slot: usize,
        fault: Fault,
    },
    Reset,
}

#[derive(Clone, Copy, Serialize)]
pub struct Arrival {
    slot: usize,
    generation: usize,
    coverage: bool,
    fault: Option<Fault>,
}

impl Arrival {
    fn edges(self) -> [Record; 2] {
        let shared = if matches!(self.fault, Some(Fault::KeyConflict)) {
            8
        } else {
            7
        };
        [(self.slot, self.slot * 10), (0, shared)]
    }

    fn fragment(self) -> Fragment {
        Fragment {
            index: if matches!(self.fault, Some(Fault::InvalidSlot)) {
                0
            } else {
                self.slot
            },
            total: SHARDS + usize::from(matches!(self.fault, Some(Fault::Total))),
            group: usize::from(matches!(self.fault, Some(Fault::Group))),
            fingerprint: usize::from(matches!(self.fault, Some(Fault::Fingerprint))),
            baseline: usize::from(matches!(self.fault, Some(Fault::Baseline))),
            complete: matches!(self.fault, Some(Fault::Complete)),
            generation: self.generation,
            coverage_complete: self.coverage,
            edges: self.edges().to_vec(),
        }
    }
}

impl Action {
    fn arrival(&self) -> Option<Arrival> {
        match *self {
            Self::Arrive {
                slot,
                generation,
                coverage,
            } => Some(Arrival {
                slot,
                generation,
                coverage,
                fault: None,
            }),
            Self::Inject { slot, fault } => Some(Arrival {
                slot,
                generation: 0,
                coverage: false,
                fault: Some(fault),
            }),
            Self::Duplicate { .. } | Self::Reset => None,
        }
    }
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
pub struct Merge {
    complete: bool,
    coverage_complete: bool,
    edges: Vec<Record>,
}

fn observed(fragments: &[Fragment]) -> Option<Merge> {
    merge_frags(fragments).map(|mut merged| {
        merged.edges.sort_unstable();
        Merge {
            complete: merged.complete,
            coverage_complete: merged.coverage_complete,
            edges: merged.edges,
        }
    })
}

fn expected(arrivals: &[Arrival]) -> Option<Merge> {
    // The first arrival starts this batch. Only matching shards can fill its slots.
    let admitted: Vec<_> = arrivals
        .iter()
        .filter(|arrival| matches!(arrival.fault, None | Some(Fault::KeyConflict)))
        .collect();
    for slot in 1..=SHARDS {
        let generations: BTreeSet<_> = admitted
            .iter()
            .filter(|arrival| arrival.slot == slot)
            .map(|arrival| arrival.generation)
            .collect();
        if generations.len() != 1 {
            return None;
        }
    }
    let mut values_by_key: BTreeMap<_, BTreeSet<_>> = BTreeMap::new();
    for arrival in &admitted {
        for (key, value) in arrival.edges() {
            values_by_key.entry(key).or_default().insert(value);
        }
    }
    let edges: Option<Vec<_>> = values_by_key
        .into_iter()
        .map(|(key, values)| (values.len() == 1).then(|| (key, *values.first().unwrap())))
        .collect();
    Some(Merge {
        complete: true,
        coverage_complete: admitted.iter().all(|arrival| arrival.coverage),
        edges: edges?,
    })
}

impl Lifecycle for Partition {
    const ID: &str = "partition_merge_lifecycle";
    const DESCRIPTION: &str =
        "Merge complete shard batches despite out-of-order arrivals and reject ambiguous batches";
    type Action = Action;
    type Model = Vec<Arrival>;
    type App = Vec<Fragment>;
    type Observation = Option<Merge>;

    fn choices(model: &Vec<Arrival>) -> Vec<Choice<Action>> {
        let slot = || g::element(1..=SHARDS);
        let mut choices = vec![generated(
            "arrive",
            [
                ("slot", slot()),
                (
                    "generation",
                    g::frequency([(7, g::constant(0)), (1, g::constant(1))]),
                ),
                (
                    "coverage",
                    g::frequency([(3, g::constant(true)), (1, g::constant(false))]),
                ),
            ],
        )
        .weight(7)];
        if !model.is_empty() {
            choices.extend([
                generated("duplicate", [("arrival", g::element(0..model.len()))]).weight(2),
                generated(
                    "inject",
                    [
                        ("slot", slot()),
                        (
                            "fault",
                            g::element([
                                Fault::Baseline,
                                Fault::Fingerprint,
                                Fault::Group,
                                Fault::Total,
                                Fault::Complete,
                                Fault::InvalidSlot,
                                Fault::KeyConflict,
                            ]),
                        ),
                    ],
                )
                .weight(3),
                Choice::exact(Action::Reset),
            ]);
        }
        choices
    }

    fn advance(model: &mut Vec<Arrival>, action: Action) -> Option<Merge> {
        match action {
            Action::Duplicate { arrival } => model.push(model[arrival]),
            Action::Reset => model.clear(),
            _ => model.extend(action.arrival()),
        }
        expected(model)
    }

    fn apply(app: &mut Vec<Fragment>, action: Action) -> Result<Option<Merge>, Failure> {
        match action {
            Action::Duplicate { arrival } => {
                let before = observed(app);
                let fragment = &app[arrival];
                app.push(Fragment {
                    edges: fragment.edges.clone(),
                    ..*fragment
                });
                let after = observed(app);
                expect_eq!("identical-shard-idempotence", after, before);
                return Ok(after);
            }
            Action::Reset => app.clear(),
            _ => app.extend(action.arrival().map(Arrival::fragment)),
        }
        Ok(observed(app))
    }
}
