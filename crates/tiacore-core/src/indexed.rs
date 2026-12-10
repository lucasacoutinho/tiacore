use vstd::prelude::*;

verus! {

pub(crate) fn contains(values: &[usize], value: usize) -> (found: bool)
    ensures found == values@.contains(value)
{
    let mut i = 0;
    while i < values.len()
        invariant
            i <= values@.len(),
            !values@.take(i as int).contains(value),
        decreases values.len() - i,
    {
        if values[i] == value {
            assert(values@[i as int] == value);
            return true;
        }
        i += 1;
    }
    assert(values@.take(i as int) =~= values@);
    false
}

pub(crate) fn append(out: &mut Vec<usize>, values: &[usize])
    ensures final(out)@ == old(out)@ + values@
{
    let mut i = 0;
    while i < values.len()
        invariant
            i <= values@.len(),
            out@ == old(out)@ + values@.take(i as int),
        decreases values.len() - i,
    {
        out.push(values[i]);
        assert(values@.take(i as int).push(values@[i as int]) =~= values@.take(i as int + 1));
        i += 1;
    }
    assert(values@.take(i as int) =~= values@);
}

pub(crate) proof fn push_unique<T>(before: Seq<T>, value: T)
    requires before.no_duplicates(), !before.contains(value)
    ensures before.push(value).no_duplicates()
{
    assert forall |i: int, j: int| 0 <= i < j < before.push(value).len()
        implies before.push(value)[i] != before.push(value)[j] by {
        if j == before.len() {
            assert(before[i] != value);
        } else {
            assert(before[i] != before[j]);
        }
    }
}

pub(crate) proof fn unique_last<T>(seq: Seq<T>)
    requires seq.len() > 0, seq.no_duplicates()
    ensures !seq.drop_last().contains(seq.last()), seq.drop_last().no_duplicates()
{
    if seq.drop_last().contains(seq.last()) {
        let i = choose |i: int| 0 <= i < seq.drop_last().len() && seq.drop_last()[i] == seq.last();
        assert(seq[i] != seq[seq.len() - 1]);
    }
}

} // verus!

/// Assigns dense IDs in first-seen order.
#[derive(Default)]
pub(crate) struct Interner<'a> {
    indices: std::collections::HashMap<&'a str, usize>,
    pub(crate) names: Vec<&'a str>,
}

impl<'a> Interner<'a> {
    pub(crate) fn id(&mut self, name: &'a str) -> usize {
        *self.indices.entry(name).or_insert_with(|| {
            let id = self.names.len();
            self.names.push(name);
            id
        })
    }
}
