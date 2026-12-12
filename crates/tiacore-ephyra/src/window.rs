use std::ops::ControlFlow;

use ephyra::{any, gens, Gen, GenExt, Source};
use tiacore_core::window::{CoverageEvent, CoverageWindowAcc, WindowError};

#[derive(Clone, Copy, Debug)]
enum EventKind {
    Gap,
    Body(usize),
    Leftover,
}

impl EventKind {
    fn draw(source: &mut Source) -> Self {
        match source.int(0..=2) {
            0 => Self::Gap,
            1 => Self::Body(source.int(0..=source.size())),
            _ => Self::Leftover,
        }
    }

    fn at(self, counters: Vec<u64>) -> CoverageEvent {
        match self {
            Self::Gap => CoverageEvent::Gap(counters),
            Self::Body(id) => CoverageEvent::Body {
                id,
                after: counters,
            },
            Self::Leftover => CoverageEvent::Leftover(counters),
        }
    }
}

#[derive(Clone, Debug)]
struct WindowCase {
    start: Vec<u64>,
    events: Vec<(EventKind, Vec<u64>)>,
}

#[ephyra::generator]
fn monotone_snapshots(window: &WindowCase) -> bool {
    window
        .events
        .iter()
        .map(|(_, after)| after)
        .try_fold(&window.start, |before, after| {
            (before.len() == after.len() && before.iter().zip(after).all(|(a, b)| a <= b))
                .then_some(after)
        })
        .is_some()
}

fn between(source: &mut Source, low: u64, high: u64) -> u64 {
    match source.int(0..=3) {
        0 => low,
        1 => high,
        _ => source.int(low..=high),
    }
}

fn draw_window(source: &mut Source) -> WindowCase {
    let width = source.int(0..=source.size().min(12));
    let count = source.int(0..=source.size().min(24));
    let start = source.draw(&gens::vec(any::<u64>()).len(width..=width));
    let mut events = Vec::with_capacity(count);
    let mut before = start.as_slice();
    for _ in 0..count {
        let after: Vec<_> = before
            .iter()
            .map(|&value| between(source, value, u64::MAX))
            .collect();
        events.push((EventKind::draw(source), after));
        before = &events.last().unwrap().1;
    }
    WindowCase { start, events }
}

#[ephyra::generator(monotone_snapshots, metrics = window_metrics)]
fn coverage_windows() -> impl Gen<Value = WindowCase> {
    draw_window
        .with_shrink(|window, visit| {
            // Deleting an event or an entire counter column preserves monotonicity.
            for index in 0..window.events.len() {
                let mut smaller = window.clone();
                smaller.events.remove(index);
                visit(smaller)?;
            }
            if !window.start.is_empty() {
                let mut smaller = window.clone();
                smaller.start.pop();
                for (_, counters) in &mut smaller.events {
                    counters.pop();
                }
                visit(smaller)?;
            }
            ControlFlow::Continue(())
        })
        .with_mutate(|window, source| {
            let mut next = window.clone();
            let index = source.int(0..=next.events.len());
            let before = if index == 0 {
                &next.start
            } else {
                &next.events[index - 1].1
            };
            let upper = next.events.get(index);
            let snapshot = before
                .iter()
                .enumerate()
                .map(|(i, &lo)| {
                    between(
                        source,
                        lo,
                        upper.map_or(u64::MAX, |(_, counters)| counters[i]),
                    )
                })
                .collect();
            next.events
                .insert(index, (EventKind::draw(source), snapshot));
            next
        })
}

fn window_metrics(window: &WindowCase, _: usize) -> Vec<(&'static str, f64)> {
    // Width, sequence length and the number of snapshots attributed to test bodies.
    vec![
        ("counters", window.start.len() as f64),
        ("events", window.events.len() as f64),
        (
            "body events",
            window
                .events
                .iter()
                .filter(|(kind, _)| matches!(kind, EventKind::Body(_)))
                .count() as f64,
        ),
    ]
}

fn check_conservation(acc: &CoverageWindowAcc, start: &[u64], boundary: &[u64]) {
    assert_eq!(acc.boundary(), boundary);
    assert_eq!(acc.collection().len(), start.len());
    assert!(acc
        .tests()
        .iter()
        .all(|body| body.counters.len() == start.len()));
    for (index, &initial) in start.iter().enumerate() {
        let attributed: u128 = acc
            .tests()
            .iter()
            .map(|body| u128::from(body.counters[index]))
            .sum();
        assert_eq!(
            u128::from(acc.collection()[index]) + attributed,
            u128::from(boundary[index]) - u128::from(initial),
        );
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_core"), gen = coverage_windows())]
fn every_window_prefix_conserves_counters(window: WindowCase) {
    let mut acc = CoverageWindowAcc::new(window.start.clone());
    let mut before = &window.start;
    let mut bodies = 0;
    check_conservation(&acc, &window.start, before);
    for (kind, after) in &window.events {
        let collection_before = acc.collection().to_vec();
        acc.apply(kind.at(after.clone())).unwrap();
        let delta: Vec<_> = before.iter().zip(after).map(|(a, b)| b - a).collect();
        if let EventKind::Body(id) = kind {
            bodies += 1;
            let body = acc.tests().last().unwrap();
            assert_eq!(body.id, *id);
            assert_eq!(body.counters, delta);
            assert_eq!(acc.collection(), collection_before);
        } else {
            let expected: Vec<_> = collection_before
                .iter()
                .zip(delta)
                .map(|(total, step)| total + step)
                .collect();
            assert_eq!(acc.collection(), expected);
        }
        assert_eq!(acc.tests().len(), bodies);
        check_conservation(&acc, &window.start, after);
        before = after;
    }
}

fn check_rejections(acc: &mut CoverageWindowAcc, untouched: &CoverageWindowAcc, pivot: usize) {
    let mut wrong_width = untouched.boundary().to_vec();
    wrong_width.push(0);
    for kind in [EventKind::Gap, EventKind::Body(pivot), EventKind::Leftover] {
        assert_eq!(
            acc.apply(kind.at(wrong_width.clone())),
            Err(WindowError::CounterCount)
        );
        assert_eq!(acc, untouched);
        if let Some(index) = untouched.boundary().iter().rposition(|&value| value > 0) {
            // Let earlier columns increase before the decreased column is checked.
            let mut decreased: Vec<_> = untouched
                .boundary()
                .iter()
                .map(|n| n.saturating_add(1))
                .collect();
            decreased[index] = untouched.boundary()[index] - 1;
            assert_eq!(
                acc.apply(kind.at(decreased)),
                Err(WindowError::CounterDecreased)
            );
            assert_eq!(acc, untouched);
        }
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_core"), gen = coverage_windows())]
fn invalid_window_events_are_atomic(window: WindowCase) {
    let mut acc = CoverageWindowAcc::new(window.start.clone());
    let mut untouched = CoverageWindowAcc::new(window.start);
    check_rejections(&mut acc, &untouched, 0);
    for (index, (kind, snapshot)) in window.events.into_iter().enumerate() {
        acc.apply(kind.at(snapshot.clone())).unwrap();
        untouched.apply(kind.at(snapshot)).unwrap();
        assert_eq!(acc, untouched);
        check_rejections(&mut acc, &untouched, index);
    }
}
