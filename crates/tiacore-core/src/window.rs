use vstd::prelude::*;

verus! {

#[derive(Debug, Eq, PartialEq)]
pub enum CoverageEvent {
    Gap(Vec<u64>),
    Body { id: usize, after: Vec<u64> },
    Leftover(Vec<u64>),
}

impl CoverageEvent {
    pub open spec fn snapshot(self) -> Seq<u64> {
        match self {
            Self::Gap(snapshot) | Self::Leftover(snapshot) => snapshot@,
            Self::Body { after, .. } => after@,
        }
    }
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum WindowError {
    CounterCount,
    CounterDecreased,
}

#[derive(Debug, Eq, PartialEq)]
pub struct BodyDelta {
    pub id: usize,
    pub counters: Vec<u64>,
}

pub open spec fn sum_tests(tests: Seq<BodyDelta>, k: int) -> int
    decreases tests.len()
{
    if tests.len() == 0 {
        0
    } else {
        sum_tests(tests.drop_last(), k) + tests.last().counters@[k]
    }
}

proof fn nonnegative_test_sum(tests: Seq<BodyDelta>, k: int)
    ensures sum_tests(tests, k) >= 0
    decreases tests.len()
{
    if tests.len() > 0 {
        nonnegative_test_sum(tests.drop_last(), k);
    }
}

#[derive(Debug, Eq, PartialEq)]
pub struct CoverageWindowAcc {
    start: Vec<u64>,
    boundary: Vec<u64>,
    collection: Vec<u64>,
    tests: Vec<BodyDelta>,
}

impl CoverageWindowAcc {
    pub closed spec fn start_counters(&self) -> Seq<u64> { self.start@ }
    pub closed spec fn boundary_counters(&self) -> Seq<u64> { self.boundary@ }
    pub closed spec fn collection_counters(&self) -> Seq<u64> { self.collection@ }
    pub closed spec fn test_windows(&self) -> Seq<BodyDelta> { self.tests@ }

    pub closed spec fn conserved(&self) -> bool {
        &&& self.boundary@.len() == self.start@.len() == self.collection@.len()
        &&& forall |i: int| 0 <= i < self.tests@.len() ==>
            (#[trigger] self.tests@[i]).counters@.len() == self.start@.len()
        &&& forall |k: int| 0 <= k < self.start@.len() ==>
            (#[trigger] self.collection@[k]) + sum_tests(self.tests@, k) + self.start@[k]
                == self.boundary@[k]
    }

    pub proof fn conservation(&self, k: int)
        requires self.conserved(), 0 <= k < self.start_counters().len()
        ensures
            self.collection_counters()[k] + sum_tests(self.test_windows(), k)
                + self.start_counters()[k] == self.boundary_counters()[k],
            self.collection_counters()[k] + sum_tests(self.test_windows(), k)
                == self.boundary_counters()[k] - self.start_counters()[k],
    {}

    pub fn new(start: Vec<u64>) -> (acc: Self)
        ensures
            acc.conserved(), acc.start_counters() == start@,
            acc.boundary_counters() == start@, acc.test_windows().len() == 0,
            forall |k: int| 0 <= k < start@.len() ==> (#[trigger] acc.collection_counters()[k]) == 0,
    {
        let mut boundary = Vec::new();
        let mut collection = Vec::new();
        let mut i = 0;
        while i < start.len()
            invariant
                i <= start@.len(), boundary@.len() == i, collection@.len() == i,
                forall |k: int| 0 <= k < i ==> (#[trigger] boundary@[k]) == start@[k]
                    && collection@[k] == 0,
            decreases start.len() - i,
        {
            boundary.push(start[i]);
            collection.push(0);
            i += 1;
        }
        assert(boundary@ =~= start@);
        assert forall |k: int| 0 <= k < start@.len() implies (#[trigger] collection@[k]) == 0 by {
            assert(boundary@[k] == start@[k]);
        }
        Self { start, boundary, collection, tests: Vec::new() }
    }

    pub fn boundary(&self) -> (counters: &[u64])
        ensures counters@ == self.boundary_counters()
    {
        &self.boundary
    }

    pub fn collection(&self) -> (counters: &[u64])
        ensures counters@ == self.collection_counters()
    {
        &self.collection
    }

    pub fn tests(&self) -> (windows: &[BodyDelta])
        ensures windows@ == self.test_windows()
    {
        &self.tests
    }

    pub fn apply(&mut self, event: CoverageEvent) -> (result: Result<(), WindowError>)
        requires old(self).conserved()
        ensures
            final(self).conserved(),
            final(self).start_counters() == old(self).start_counters(),
            (result is Ok) == monotone_snapshot(old(self).boundary_counters(), event.snapshot()),
            match result {
                Ok(()) => window_step(old(self), event, final(self)),
                Err(WindowError::CounterCount) => *final(self) == *old(self)
                    && event.snapshot().len() != old(self).boundary_counters().len(),
                Err(WindowError::CounterDecreased) => *final(self) == *old(self)
                    && event.snapshot().len() == old(self).boundary_counters().len()
                    && (exists |k: int| 0 <= k < event.snapshot().len()
                        && (#[trigger] event.snapshot()[k]) < old(self).boundary_counters()[k]),
            },
    {
        let (id, after) = match event {
            CoverageEvent::Gap(after) | CoverageEvent::Leftover(after) => (None, after),
            CoverageEvent::Body { id, after } => (Some(id), after),
        };
        if after.len() != self.boundary.len() {
            return Err(WindowError::CounterCount);
        }
        let mut delta = Vec::new();
        let mut i = 0;
        while i < after.len()
            invariant
                *self == *old(self), self.conserved(), after@ == event.snapshot(),
                after@.len() == self.boundary@.len(),
                i <= after@.len(), delta@.len() == i,
                forall |k: int| 0 <= k < i ==> (#[trigger] delta@[k]) as int
                    == after@[k] - self.boundary@[k],
            decreases after.len() - i,
        {
            if after[i] < self.boundary[i] {
                assert(event.snapshot()[i as int] < old(self).boundary_counters()[i as int]);
                return Err(WindowError::CounterDecreased);
            }
            delta.push(after[i] - self.boundary[i]);
            i += 1;
        }

        assert forall |k: int| 0 <= k < event.snapshot().len() implies
            old(self).boundary_counters()[k] <= #[trigger] event.snapshot()[k] by {
            assert(delta@[k] as int == after@[k] - self.boundary@[k]);
        }
        assert(monotone_snapshot(old(self).boundary_counters(), event.snapshot()));
        if let Some(id) = id {
            self.tests.push(BodyDelta { id, counters: delta });
            assert(self.tests@.drop_last() =~= old(self).tests@);
        } else {
            let mut collection = Vec::new();
            i = 0;
            while i < delta.len()
                invariant
                    i <= delta@.len(),
                    after@.len() == delta@.len() == self.start@.len(),
                    self.conserved(),
                    forall |k: int| 0 <= k < delta@.len() ==> (#[trigger] delta@[k]) as int
                        == after@[k] - self.boundary@[k],
                    collection@.len() == i,
                    forall |k: int| 0 <= k < i ==> (#[trigger] collection@[k]) as int
                        == self.collection@[k] + delta@[k],
                decreases delta.len() - i,
            {
                proof { nonnegative_test_sum(self.tests@, i as int); }
                collection.push(self.collection[i] + delta[i]);
                i += 1;
            }
            self.collection = collection;
        }
        self.boundary = after;
        proof { inv_step(old(self), event, self); }
        Ok(())
    }
}

pub open spec fn monotone_snapshot(before: Seq<u64>, after: Seq<u64>) -> bool {
    &&& before.len() == after.len()
    &&& forall |k: int| 0 <= k < after.len() ==> before[k] <= #[trigger] after[k]
}

/// A successful step records the counter difference in exactly one place.
pub open spec fn window_step(before: &CoverageWindowAcc, event: CoverageEvent, after: &CoverageWindowAcc) -> bool {
    &&& monotone_snapshot(before.boundary_counters(), event.snapshot())
    &&& after.start_counters() == before.start_counters()
    &&& after.boundary_counters() == event.snapshot()
    &&& match event {
        CoverageEvent::Body { id, .. } => {
            let tests = after.test_windows();
            let delta = tests.last().counters@;
            &&& after.collection_counters() == before.collection_counters()
            &&& tests.drop_last() == before.test_windows()
            &&& tests.len() == before.test_windows().len() + 1
            &&& tests.last().id == id
            &&& delta.len() == event.snapshot().len()
            &&& forall |k: int| 0 <= k < delta.len() ==> (#[trigger] delta[k]) as int
                == event.snapshot()[k] - before.boundary_counters()[k]
        },
        CoverageEvent::Gap(_) | CoverageEvent::Leftover(_) => {
            let collection = after.collection_counters();
            &&& after.test_windows() == before.test_windows()
            &&& collection.len() == event.snapshot().len()
            &&& forall |k: int| 0 <= k < collection.len() ==> (#[trigger] collection[k]) as int
                == before.collection_counters()[k] + (event.snapshot()[k] - before.boundary_counters()[k])
        },
    }
}

pub proof fn inv_step(before: &CoverageWindowAcc, event: CoverageEvent, after: &CoverageWindowAcc)
    requires before.conserved(), window_step(before, event, after)
    ensures after.conserved()
{
    if event is Body {
        let tests = after.test_windows();
        assert forall |i: int| 0 <= i < tests.len() implies
            (#[trigger] tests[i]).counters@.len() == after.start_counters().len() by {
            if i < before.test_windows().len() {
                assert(tests[i] == before.test_windows()[i]);
            } else {
                assert(tests[i] == tests.last());
            }
        }
    }
    assert forall |k: int| 0 <= k < after.start_counters().len() implies
        (#[trigger] after.collection_counters()[k]) + sum_tests(after.test_windows(), k)
            + after.start_counters()[k] == after.boundary_counters()[k] by {
        before.conservation(k);
        if event is Body {
            assert(sum_tests(after.test_windows(), k) == sum_tests(before.test_windows(), k)
                + after.test_windows().last().counters@[k]);
        }
    }
}

/// Each state after the initial state is the result of the corresponding event.
pub open spec fn window_trace(events: Seq<CoverageEvent>, states: Seq<CoverageWindowAcc>) -> bool {
    &&& states.len() == events.len() + 1
    &&& forall |i: int| 0 <= i < events.len() ==>
        window_step(&states[i], #[trigger] events[i], &states[i + 1])
}

/// The trace accounts for the full counter increase since the initial snapshot.
pub proof fn conservation(events: Seq<CoverageEvent>, states: Seq<CoverageWindowAcc>)
    requires window_trace(events, states), states.first().conserved()
    ensures
        states.last().conserved(),
        states.last().start_counters() == states.first().start_counters(),
        forall |k: int| 0 <= k < states.first().start_counters().len() ==>
            (#[trigger] states.last().collection_counters()[k]) + sum_tests(states.last().test_windows(), k)
                == states.last().boundary_counters()[k] - states.first().start_counters()[k],
    decreases events.len()
{
    if events.len() > 0 {
        let prefix = events.drop_last();
        let earlier = states.drop_last();
        assert(window_trace(prefix, earlier)) by {
            assert forall |i: int| 0 <= i < prefix.len() implies
                window_step(&earlier[i], #[trigger] prefix[i], &earlier[i + 1]) by {
                assert(window_step(&states[i], events[i], &states[i + 1]));
            }
        }
        conservation(prefix, earlier);
        let i = prefix.len() as int;
        assert(window_step(&states[i], events[i], &states[i + 1]));
        inv_step(&states[i], events.last(), &states.last());
    }
    assert forall |k: int| 0 <= k < states.first().start_counters().len() implies
        (#[trigger] states.last().collection_counters()[k]) + sum_tests(states.last().test_windows(), k)
            == states.last().boundary_counters()[k] - states.first().start_counters()[k] by {
        states.last().conservation(k);
    }
}

pub proof fn gap_leaves_tests(before: &CoverageWindowAcc, event: CoverageEvent, after: &CoverageWindowAcc)
    requires event is Gap, window_step(before, event, after)
    ensures after.test_windows() == before.test_windows()
{}

pub proof fn leftover_leaves_tests(
    before: &CoverageWindowAcc, event: CoverageEvent, after: &CoverageWindowAcc,
)
    requires event is Leftover, window_step(before, event, after)
    ensures after.test_windows() == before.test_windows()
{}

pub proof fn window_split_by_leftover(
    before: &CoverageWindowAcc, first: CoverageEvent, after_first: &CoverageWindowAcc,
    leftover: CoverageEvent, after_leftover: &CoverageWindowAcc,
    second: CoverageEvent, after_second: &CoverageWindowAcc,
)
    requires
        first is Body, leftover is Leftover, second is Body, first->Body_id == second->Body_id,
        window_step(before, first, after_first), window_step(after_first, leftover, after_leftover),
        window_step(after_leftover, second, after_second),
    ensures
        after_second.test_windows().drop_last().drop_last() == before.test_windows(),
        after_second.test_windows().drop_last().last().id == first->Body_id,
        after_second.test_windows().last().id == first->Body_id,
        forall |k: int| 0 <= k < before.boundary_counters().len() ==>
            (#[trigger] sum_tests(after_second.test_windows(), k)) == sum_tests(before.test_windows(), k)
                + (first.snapshot()[k] - before.boundary_counters()[k])
                + (second.snapshot()[k] - leftover.snapshot()[k]),
        forall |k: int| 0 <= k < before.boundary_counters().len() ==>
            (#[trigger] after_second.collection_counters()[k]) as int == before.collection_counters()[k]
                + (leftover.snapshot()[k] - first.snapshot()[k]),
{
    leftover_leaves_tests(after_first, leftover, after_leftover);
    assert forall |k: int| 0 <= k < before.boundary_counters().len() implies
        (#[trigger] sum_tests(after_second.test_windows(), k)) == sum_tests(before.test_windows(), k)
            + (first.snapshot()[k] - before.boundary_counters()[k])
            + (second.snapshot()[k] - leftover.snapshot()[k]) by {
        assert(sum_tests(after_second.test_windows(), k) == sum_tests(after_first.test_windows(), k)
            + after_second.test_windows().last().counters@[k]);
        assert(sum_tests(after_first.test_windows(), k) == sum_tests(before.test_windows(), k)
            + after_first.test_windows().last().counters@[k]);
    }
}

} // verus!

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn charges_gap_and_leftover_to_collection_and_rejects_atomically() {
        let mut acc = CoverageWindowAcc::new(vec![2, 0]);
        acc.apply(CoverageEvent::Gap(vec![3, 0])).unwrap();
        acc.apply(CoverageEvent::Body {
            id: 1,
            after: vec![5, 1],
        })
        .unwrap();
        acc.apply(CoverageEvent::Leftover(vec![8, 2])).unwrap();
        acc.apply(CoverageEvent::Body {
            id: 1,
            after: vec![9, 2],
        })
        .unwrap();
        assert_eq!(acc.collection(), [4, 1]);
        assert_eq!(acc.tests()[0].counters, [2, 1]);
        assert_eq!(acc.tests()[1].counters, [1, 0]);
        assert_eq!(
            acc.apply(CoverageEvent::Gap(vec![10, 1])),
            Err(WindowError::CounterDecreased)
        );
        assert_eq!(acc.boundary(), [9, 2]);
    }

    #[test]
    fn accounts_for_the_largest_counter() {
        let mut acc = CoverageWindowAcc::new(vec![1]);
        acc.apply(CoverageEvent::Body {
            id: 0,
            after: vec![2],
        })
        .unwrap();
        acc.apply(CoverageEvent::Leftover(vec![u64::MAX])).unwrap();
        assert_eq!(acc.collection(), [u64::MAX - 2]);
    }
}
