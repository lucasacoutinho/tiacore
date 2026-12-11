use crate::lifecycle::{generated, Lifecycle};
use serde::{Deserialize, Serialize};
use tear_host::{expect_eq, g, Choice, Failure};
use tiacore_core::window::{CoverageEvent, CoverageWindowAcc, WindowError};

const START: [u64; 4] = [0, 1, 23, u64::MAX - 16];

pub struct Coverage;

#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Snapshot {
        increments: [u8; START.len()],
        leftover: bool,
    },
    TestBody {
        id: usize,
        increments: [u8; START.len()],
    },
    Decrease {
        counter: usize,
        body: bool,
    },
    WrongLength {
        extend: bool,
        body: bool,
    },
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq, Serialize)]
enum Status {
    Applied,
    CounterCount,
    CounterDecreased,
}

#[derive(Clone, Debug, Deserialize, PartialEq, Serialize)]
pub struct Observation {
    status: Status,
    boundary: Vec<u64>,
    collection: Vec<u64>,
    bodies: Vec<(usize, Vec<u64>)>,
}

impl Default for Observation {
    fn default() -> Self {
        Self {
            status: Status::Applied,
            boundary: START.to_vec(),
            collection: vec![0; START.len()],
            bodies: Vec::new(),
        }
    }
}

pub struct App(CoverageWindowAcc);

impl Default for App {
    fn default() -> Self {
        Self(CoverageWindowAcc::new(START.to_vec()))
    }
}

impl Action {
    fn event(self, boundary: &[u64]) -> CoverageEvent {
        let incremented = |increments: [u8; START.len()]| {
            boundary
                .iter()
                .zip(increments)
                .map(|(&a, b)| a.saturating_add(u64::from(b)))
                .collect()
        };
        let fault_event = |after, body| {
            if body {
                CoverageEvent::Body { id: 0, after }
            } else {
                CoverageEvent::Gap(after)
            }
        };
        match self {
            Self::Snapshot {
                increments,
                leftover: false,
            } => CoverageEvent::Gap(incremented(increments)),
            Self::Snapshot {
                increments,
                leftover: true,
            } => CoverageEvent::Leftover(incremented(increments)),
            Self::TestBody { id, increments } => CoverageEvent::Body {
                id,
                after: incremented(increments),
            },
            Self::Decrease { counter, body } => {
                let mut after = incremented([1; START.len()]);
                after[counter] = boundary[counter] - 1;
                fault_event(after, body)
            }
            Self::WrongLength { extend, body } => {
                let mut after = incremented([1; START.len()]);
                if extend {
                    after.push(0);
                } else {
                    after.pop();
                }
                fault_event(after, body)
            }
        }
    }
}

impl Lifecycle for Coverage {
    const ID: &str = "coverage_window_lifecycle";
    const DESCRIPTION: &str = "Conserve counters across interleaved snapshots and test bodies and roll back rejected events";
    type Action = Action;
    type Model = Observation;
    type App = App;
    type Observation = Observation;

    fn choices(model: &Observation) -> Vec<Choice<Action>> {
        let increments = || g::tuple((0..START.len()).map(|_| g::int(0, 9)));
        let positive = model
            .boundary
            .iter()
            .enumerate()
            .filter_map(|(index, &value)| (value > 0).then_some(index));
        vec![
            generated(
                "snapshot",
                [("increments", increments()), ("leftover", g::boolean())],
            )
            .weight(3),
            generated(
                "test_body",
                [("id", g::int(0, 3)), ("increments", increments())],
            )
            .weight(3),
            generated(
                "decrease",
                [("counter", g::element(positive)), ("body", g::boolean())],
            ),
            generated(
                "wrong_length",
                [("extend", g::boolean()), ("body", g::boolean())],
            ),
        ]
    }

    fn advance(model: &mut Observation, action: Action) -> Observation {
        let (increments, id) = match action {
            Action::Snapshot { increments, .. } => (increments, None),
            Action::TestBody { id, increments } => (increments, Some(id)),
            Action::Decrease { .. } => {
                model.status = Status::CounterDecreased;
                return model.clone();
            }
            Action::WrongLength { .. } => {
                model.status = Status::CounterCount;
                return model.clone();
            }
        };
        let deltas: Vec<_> = model
            .boundary
            .iter_mut()
            .zip(increments)
            .map(|(boundary, increment)| {
                let delta = u64::from(increment).min(u64::MAX - *boundary);
                *boundary += delta;
                delta
            })
            .collect();
        if let Some(id) = id {
            model.bodies.push((id, deltas));
        } else {
            for (collection, delta) in model.collection.iter_mut().zip(deltas) {
                *collection += delta;
            }
        }
        model.status = Status::Applied;
        model.clone()
    }

    fn apply(app: &mut App, action: Action) -> Result<Observation, Failure> {
        let acc = &mut app.0;
        let event = action.event(acc.boundary());
        let status = match acc.apply(event) {
            Ok(()) => Status::Applied,
            Err(WindowError::CounterCount) => Status::CounterCount,
            Err(WindowError::CounterDecreased) => Status::CounterDecreased,
        };
        expect_eq!("boundary-width", acc.boundary().len(), START.len());
        expect_eq!("collection-width", acc.collection().len(), START.len());
        for body in acc.tests() {
            expect_eq!("body-width", body.counters.len(), START.len());
        }
        for (index, start) in START.into_iter().enumerate() {
            let body_sum: u128 = acc
                .tests()
                .iter()
                .map(|body| u128::from(body.counters[index]))
                .sum();
            let accounted = u128::from(start) + u128::from(acc.collection()[index]) + body_sum;
            expect_eq!(
                "counter-conservation",
                accounted,
                u128::from(acc.boundary()[index])
            );
        }
        Ok(Observation {
            status,
            boundary: acc.boundary().to_vec(),
            collection: acc.collection().to_vec(),
            bodies: acc
                .tests()
                .iter()
                .map(|body| (body.id, body.counters.clone()))
                .collect(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use tear_pbt::prelude::*;

    #[test]
    fn scalar_and_window_agree_on_full_width_counter_pairs() {
        property(<(u64, u64)>::arbitrary(), |_, (before, after)| {
            let delta = tiacore_scalar::counter_delta(before, after);
            let mut acc = CoverageWindowAcc::new(vec![before]);
            let result = acc.apply(CoverageEvent::Gap(vec![after]));
            if after < before {
                prop_assert_eq!(result, Err(WindowError::CounterDecreased));
                prop_assert_eq!(acc.boundary(), &[before]);
                prop_assert_eq!(delta, 0);
            } else {
                prop_assert_eq!(result, Ok(()));
                prop_assert_eq!(before + delta, after);
            }
            prop_assert_eq!(acc.collection(), &[delta]);
        })
        .seed(1)
        .runs(100)
        .failure_dir("none")
        .check();
    }
}
