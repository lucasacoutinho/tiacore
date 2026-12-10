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
        ensures self.collection_counters()[k] + sum_tests(self.test_windows(), k)
            + self.start_counters()[k] == self.boundary_counters()[k]
    {}

    pub fn new(start: Vec<u64>) -> (acc: Self)
        ensures acc.conserved(), acc.start_counters() == start@, acc.test_windows().len() == 0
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
            match result {
                Ok(()) => final(self).boundary_counters() == event.snapshot()
                    && match event {
                        CoverageEvent::Body { id, .. } => {
                            &&& final(self).collection_counters() == old(self).collection_counters()
                            &&& final(self).test_windows().drop_last() == old(self).test_windows()
                            &&& final(self).test_windows().len() == old(self).test_windows().len() + 1
                            &&& final(self).test_windows().last().id == id
                            &&& forall |k: int| 0 <= k < event.snapshot().len() ==>
                                (#[trigger] final(self).test_windows().last().counters@[k]) as int
                                    == event.snapshot()[k] - old(self).boundary_counters()[k]
                        },
                        _ => final(self).test_windows() == old(self).test_windows(),
                    },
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

        if let Some(id) = id {
            self.tests.push(BodyDelta { id, counters: delta });
            assert(self.tests@.drop_last() =~= old(self).tests@);
            assert forall |k: int| 0 <= k < after@.len() implies
                (#[trigger] self.collection@[k]) + sum_tests(self.tests@, k) + self.start@[k]
                    == after@[k] by {
                assert(sum_tests(self.tests@, k) ==
                    sum_tests(old(self).tests@, k) + self.tests@.last().counters@[k]);
            }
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
        Ok(())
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
