use crate::canonical::sort_utf16;
use crate::indexed::{contains, Interner};
use std::collections::{HashMap, HashSet};
use vstd::prelude::*;

pub use tiacore_scalar::{change_trip_kind, gate_denial, is_residue, must_run, replayable};

verus! {

broadcast use {vstd::seq_lib::group_seq_properties, Seq::lemma_push_to_set_commute, vstd::set_lib::range_set_properties};

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum OnUnknown {
    Full,
    Ignore,
}

#[derive(Clone, Copy, Debug, Eq, PartialEq)]
pub enum TripKind {
    Structural,
    Unknown,
}

#[derive(Debug)]
pub struct IndexedItem {
    pub id: usize,
    pub group: usize,
    pub deps: Vec<usize>,
    pub rerun: bool,
}

#[derive(Debug)]
pub struct IndexedGroup {
    pub key: usize,
    pub file: Option<usize>,
    pub coarse: Vec<usize>,
    pub exact: bool,
    pub rerun: bool,
}

#[derive(Debug)]
pub struct IndexedProblem {
    pub items: Vec<IndexedItem>,
    pub groups: Vec<IndexedGroup>,
    /// One adjacency list per item ID, including IDs that occur only in `needs`.
    pub needs: Vec<Vec<usize>>,
    pub group_count: usize,
    pub known: Vec<usize>,
    pub structural: Vec<usize>,
    pub on_unknown: OnUnknown,
    pub changes: Vec<usize>,
}

#[derive(Debug)]
pub enum IndexedSelection {
    Full { path: usize, kind: TripKind },
    Only {
        items: Vec<bool>,
        groups: Vec<bool>,
        affected: Vec<bool>,
        /// Processing order of the LIFO dependency traversal.
        visit_order: Vec<usize>,
    },
}

impl IndexedProblem {
    pub open spec fn well_formed(&self) -> bool {
        &&& forall |i: int| 0 <= i < self.items@.len() ==> (#[trigger] self.items@[i]).id < self.needs@.len()
            && self.items@[i].group < self.group_count
        &&& forall |i: int| 0 <= i < self.groups@.len() ==> (#[trigger] self.groups@[i]).key < self.group_count
        &&& forall |id: usize, need: usize| id < self.needs@.len()
            && (#[trigger] self.needs@[id as int]@.contains(need)) ==> need < self.needs@.len()
    }
}

pub open spec fn member_dep(p: &IndexedProblem, key: usize, path: usize, end: int) -> bool {
    exists |i: int| 0 <= i < end && (#[trigger] p.items@[i]).group == key
        && p.items@[i].deps@.contains(path)
}

fn has_member_dep(p: &IndexedProblem, key: usize, path: usize) -> (found: bool)
    ensures found == member_dep(p, key, path, p.items@.len() as int)
{
    let mut i = 0;
    while i < p.items.len()
        invariant i <= p.items@.len(), !member_dep(p, key, path, i as int),
        decreases p.items.len() - i,
    {
        let item = &p.items[i];
        if item.group == key && contains(&item.deps, path) {
            assert(member_dep(p, key, path, p.items@.len() as int));
            return true;
        }
        i += 1;
    }
    false
}

pub open spec fn whole_hit(p: &IndexedProblem, g: &IndexedGroup) -> bool {
    g.rerun || (exists |path: usize| #[trigger] p.changes@.contains(path)
        && (g.file == Some(path) || (g.coarse@.contains(path)
            && (!g.exact || !member_dep(p, g.key, path, p.items@.len() as int)))))
}

fn residue(p: &IndexedProblem, g: &IndexedGroup, path: usize) -> (found: bool)
    ensures found == (!g.exact || !member_dep(p, g.key, path, p.items@.len() as int))
{
    !g.exact || !has_member_dep(p, g.key, path)
}

fn whole_group(p: &IndexedProblem, g: &IndexedGroup) -> (hit: bool)
    ensures hit == whole_hit(p, g)
{
    if g.rerun {
        return true;
    }
    if let Some(file) = g.file {
        if contains(&p.changes, file) {
            assert(whole_hit(p, g));
            return true;
        }
    }
    let mut i = 0;
    while i < g.coarse.len()
        invariant
            i <= g.coarse@.len(),
            forall |j: int| 0 <= j < i && p.changes@.contains(#[trigger] g.coarse@[j])
                ==> g.exact && member_dep(p, g.key, g.coarse@[j], p.items@.len() as int),
        decreases g.coarse.len() - i,
    {
        let path = g.coarse[i];
        if contains(&p.changes, path) && residue(p, g, path) {
            assert(g.coarse@.contains(path));
            assert(whole_hit(p, g));
            return true;
        }
        i += 1;
    }
    assert(!whole_hit(p, g)) by {
        if whole_hit(p, g) {
            let path = choose |path: usize| p.changes@.contains(path)
                && (g.file == Some(path) || (g.coarse@.contains(path)
                    && (!g.exact || !member_dep(p, g.key, path, p.items@.len() as int))));
            let j = choose |j: int| 0 <= j < g.coarse@.len() && g.coarse@[j] == path;
            assert(g.coarse@[j] == path);
        }
    }
    false
}

pub open spec fn group_before(p: &IndexedProblem, key: usize, end: int) -> bool {
    exists |i: int| 0 <= i < end && (#[trigger] p.groups@[i]).key == key && whole_hit(p, &p.groups@[i])
}

pub open spec fn group_hit(p: &IndexedProblem, key: usize) -> bool {
    group_before(p, key, p.groups@.len() as int)
}

pub open spec fn base_before(p: &IndexedProblem, id: usize, end: int) -> bool {
    exists |i: int| 0 <= i < end && (#[trigger] p.items@[i]).id == id
        && (p.items@[i].rerun || group_hit(p, p.items@[i].group))
}

pub open spec fn dep_before(p: &IndexedProblem, id: usize, change: int, item: int) -> bool {
    exists |c: int, i: int| 0 <= c < p.changes@.len() && 0 <= i < p.items@.len()
        && (c < change || (c == change && i < item))
        && (#[trigger] p.items@[i]).id == id && p.items@[i].deps@.contains(#[trigger] p.changes@[c])
}

pub open spec fn affected(p: &IndexedProblem, id: usize) -> bool {
    base_before(p, id, p.items@.len() as int) || dep_before(p, id, p.changes@.len() as int, 0)
}

pub open spec fn known_in_groups(p: &IndexedProblem, path: usize, end: int) -> bool {
    exists |i: int| 0 <= i < end
        && ((#[trigger] p.groups@[i]).file == Some(path) || p.groups@[i].coarse@.contains(path))
}

pub open spec fn known_in_items(p: &IndexedProblem, path: usize, end: int) -> bool {
    exists |i: int| 0 <= i < end && (#[trigger] p.items@[i]).deps@.contains(path)
}

pub open spec fn is_known(p: &IndexedProblem, path: usize) -> bool {
    p.known@.contains(path) || known_in_groups(p, path, p.groups@.len() as int)
        || known_in_items(p, path, p.items@.len() as int)
}

fn known_path(p: &IndexedProblem, path: usize) -> (known: bool)
    ensures known == is_known(p, path)
{
    if contains(&p.known, path) {
        return true;
    }
    let mut i = 0;
    while i < p.groups.len()
        invariant i <= p.groups@.len(), !known_in_groups(p, path, i as int),
        decreases p.groups.len() - i,
    {
        let group = &p.groups[i];
        if matches!(group.file, Some(file) if file == path) || contains(&group.coarse, path) {
            assert(known_in_groups(p, path, p.groups@.len() as int));
            return true;
        }
        i += 1;
    }

    i = 0;
    while i < p.items.len()
        invariant i <= p.items@.len(), !known_in_items(p, path, i as int),
        decreases p.items.len() - i,
    {
        if contains(&p.items[i].deps, path) {
            assert(known_in_items(p, path, p.items@.len() as int));
            return true;
        }
        i += 1;
    }
    false
}

pub open spec fn trip(p: &IndexedProblem, path: usize) -> Option<TripKind> {
    if p.structural@.contains(path) {
        Some(TripKind::Structural)
    } else if p.on_unknown is Full && !is_known(p, path) {
        Some(TripKind::Unknown)
    } else {
        None
    }
}

fn first_trip(p: &IndexedProblem) -> (result: Option<(usize, TripKind)>)
    ensures
        match result {
            Some((path, kind)) => exists |i: int| 0 <= i < p.changes@.len()
                && (#[trigger] p.changes@[i]) == path && trip(p, path) == Some(kind)
                && (forall |j: int| 0 <= j < i ==> trip(p, #[trigger] p.changes@[j]) is None),
            None => forall |i: int| 0 <= i < p.changes@.len() ==> trip(p, #[trigger] p.changes@[i]) is None,
        },
{
    let mut i = 0;
    while i < p.changes.len()
        invariant
            i <= p.changes@.len(),
            forall |j: int| 0 <= j < i ==> trip(p, #[trigger] p.changes@[j]) is None,
        decreases p.changes.len() - i,
    {
        let path = p.changes[i];
        if contains(&p.structural, path) {
            return Some((path, TripKind::Structural));
        }
        if matches!(p.on_unknown, OnUnknown::Full) && !known_path(p, path) {
            return Some((path, TripKind::Unknown));
        }
        i += 1;
    }
    None
}

pub open spec fn flag_set(flags: Seq<bool>) -> Set<usize> {
    Set::range(0usize, flags.len() as usize).filter(|id: usize| flags[id as int])
}

pub proof fn flag_lookup(flags: Seq<bool>, id: usize)
    requires flags.len() <= usize::MAX
    ensures flag_set(flags).contains(id) == (id < flags.len() && flags[id as int])
{
    let range = Set::range(0usize, flags.len() as usize);
    vstd::set_lib::range_set_properties(0usize, flags.len() as usize);
    vstd::set::lemma_set_filter(range, |key: usize| flags[key as int], id);
    assert(range.contains(id) == (id < flags.len()));
}

fn clear_flags(count: usize) -> (flags: Vec<bool>)
    ensures flags@.len() == count, flag_set(flags@) =~= Set::empty()
{
    let mut result = Vec::new();
    let mut i = 0;
    while i < count
        invariant result@.len() == i, i <= count, flag_set(result@) =~= Set::empty(),
        decreases count - i,
    {
        result.push(false);
        i += 1;
    }
    result
}

fn group_flags(p: &IndexedProblem) -> (groups: Vec<bool>)
    requires p.well_formed()
    ensures groups@.len() == p.group_count,
        forall |key: usize| (#[trigger] flag_set(groups@).contains(key)) ==
            (key < p.group_count && group_hit(p, key)),
{
    let mut groups = clear_flags(p.group_count);
    let mut i = 0;
    while i < p.groups.len()
        invariant
            p.well_formed(), i <= p.groups@.len(), groups@.len() == p.group_count,
            forall |key: usize| flag_set(groups@).contains(key)
                == (key < p.group_count && group_before(p, key, i as int)),
        decreases p.groups.len() - i,
    {
        let group = &p.groups[i];
        let ghost before = groups@;
        if whole_group(p, group) {
            groups[group.key] = true;
        }
        proof {
            assert forall |key: usize| flag_set(groups@).contains(key)
                == (key < p.group_count && group_before(p, key, i as int + 1)) by {
                assert(group_before(p, key, i as int + 1)
                    == (group_before(p, key, i as int) || (key == group.key && whole_hit(p, group))));
                assert(flag_set(before).contains(key)
                    == (key < p.group_count && group_before(p, key, i as int)));
            }
        }
        i += 1;
    }
    groups
}

fn enqueue(pending: &mut Vec<usize>, flags: &mut [bool], id: usize)
    requires
        id < old(flags)@.len(),
        old(pending)@.contains(id) ==> old(flags)@[id as int],
    ensures
        final(flags)@.len() == old(flags)@.len(),
        flag_set(final(flags)@) =~= flag_set(old(flags)@).insert(id),
        final(pending)@ == if old(flags)@[id as int] {
            old(pending)@
        } else {
            old(pending)@.push(id)
        },
        old(pending)@.no_duplicates() ==> final(pending)@.no_duplicates(),
        final(pending)@.to_set() =~= if old(flags)@[id as int] {
            old(pending)@.to_set()
        } else {
            old(pending)@.to_set().insert(id)
        },
{
    if !flags[id] {
        flags[id] = true;
        pending.push(id);
        assert(flags@ =~= old(flags)@.update(id as int, true));
        proof {
            if old(pending)@.no_duplicates() {
                crate::indexed::push_unique(old(pending)@, id);
            }
        }
    }
    assert forall |key: usize| flag_set(flags@).contains(key)
        == flag_set(old(flags)@).insert(id).contains(key) by {
        assert(flag_set(flags@).contains(key) == (key < flags@.len() && flags@[key as int]));
        assert(flag_set(old(flags)@).contains(key)
            == (key < old(flags)@.len() && old(flags)@[key as int]));
    }
}


fn seeds(p: &IndexedProblem, group_flags: &[bool]) -> (result: (Vec<usize>, Vec<bool>))
    requires p.well_formed(), group_flags@.len() == p.group_count,
        forall |key: usize| (#[trigger] flag_set(group_flags@).contains(key)) ==
            (key < p.group_count && group_hit(p, key)),
    ensures
        result.1@.len() == p.needs@.len(),
        result.0@.no_duplicates(),
        result.0@.to_set() =~= flag_set(result.1@),
        forall |id: usize| #![trigger flag_set(result.1@).contains(id)] #![trigger affected(p, id)]
            flag_set(result.1@).contains(id) == affected(p, id),
{
    let mut pending = Vec::new();
    let mut flags = clear_flags(p.needs.len());
    let mut row = 0;
    while row < p.items.len()
        invariant
            p.well_formed(), group_flags@.len() == p.group_count,
            forall |key: usize| (#[trigger] flag_set(group_flags@).contains(key)) ==
                (key < p.group_count && group_hit(p, key)),
            row <= p.items@.len(), flags@.len() == p.needs@.len(),
            pending@.no_duplicates(), pending@.to_set() =~= flag_set(flags@),
            forall |id: usize| (#[trigger] flag_set(flags@).contains(id)) == base_before(p, id, row as int),
        decreases p.items.len() - row,
    {
        let item = &p.items[row];
        let ghost before = flags@;
        let early = item.rerun || group_flags[item.group];
        proof { flag_lookup(group_flags@, item.group); }
        assert(early == (item.rerun || group_hit(p, item.group)));
        if early {
            assert(pending@.contains(item.id) ==> pending@.to_set().contains(item.id));
            assert(pending@.to_set().contains(item.id) ==> flag_set(flags@).contains(item.id));
            proof {
                    assert(flags.len() == flags@.len());
                    flag_lookup(flags@, item.id);
                }
            enqueue(&mut pending, &mut flags, item.id);
        }
        proof {
            assert forall |id: usize| (#[trigger] flag_set(flags@).contains(id)) == base_before(p, id, row as int + 1)
            by {
                assert(base_before(p, id, row as int + 1) == (base_before(p, id, row as int)
                    || (id == item.id && (item.rerun || group_hit(p, item.group)))));
                assert(flag_set(before).contains(id) == base_before(p, id, row as int));
            }
        }
        row += 1;
    }
    let mut c = 0;
    while c < p.changes.len()
        invariant
            p.well_formed(), c <= p.changes@.len(), flags@.len() == p.needs@.len(),
            pending@.no_duplicates(), pending@.to_set() =~= flag_set(flags@),
            forall |id: usize| (#[trigger] flag_set(flags@).contains(id)) ==
                (base_before(p, id, p.items@.len() as int) || dep_before(p, id, c as int, 0)),
        decreases p.changes.len() - c,
    {
        row = 0;
        while row < p.items.len()
            invariant
                p.well_formed(), c < p.changes@.len(), row <= p.items@.len(),
                flags@.len() == p.needs@.len(), pending@.no_duplicates(),
                pending@.to_set() =~= flag_set(flags@),
                forall |id: usize| (#[trigger] flag_set(flags@).contains(id)) ==
                    (base_before(p, id, p.items@.len() as int) || dep_before(p, id, c as int, row as int)),
            decreases p.items.len() - row,
        {
            let item = &p.items[row];
            let ghost before = flags@;
            if contains(&item.deps, p.changes[c]) {
                assert(pending@.contains(item.id) ==> pending@.to_set().contains(item.id));
                assert(pending@.to_set().contains(item.id) ==> flag_set(flags@).contains(item.id));
                proof {
                    assert(flags.len() == flags@.len());
                    flag_lookup(flags@, item.id);
                }
                enqueue(&mut pending, &mut flags, item.id);
            }
            proof {
                assert forall |id: usize| (#[trigger] flag_set(flags@).contains(id)) ==
                    (base_before(p, id, p.items@.len() as int) || dep_before(p, id, c as int, row as int + 1))
                by {
                    assert(dep_before(p, id, c as int, row as int + 1) ==
                        (dep_before(p, id, c as int, row as int)
                            || (id == item.id && item.deps@.contains(p.changes@[c as int]))));
                    assert(flag_set(before).contains(id) ==
                        (base_before(p, id, p.items@.len() as int) || dep_before(p, id, c as int, row as int)));
                }
            }
            row += 1;
        }
        assert forall |id: usize| (#[trigger] flag_set(flags@).contains(id)) ==
            (base_before(p, id, p.items@.len() as int) || dep_before(p, id, c as int + 1, 0))
        by {
            assert(dep_before(p, id, c as int, row as int) == dep_before(p, id, c as int + 1, 0));
        }
        c += 1;
    }
    assert forall |id: usize| (#[trigger] flag_set(flags@).contains(id)) == affected(p, id) by {
        assert(flag_set(flags@).contains(id) ==
            (base_before(p, id, p.items@.len() as int) || dep_before(p, id, c as int, 0)));
    }
    (pending, flags)
}

pub open spec fn contains_seeds(p: &IndexedProblem, keys: Set<usize>) -> bool {
    forall |id: usize| #[trigger] affected(p, id) ==> keys.contains(id)
}

pub open spec fn closed(p: &IndexedProblem, keys: Set<usize>) -> bool {
    forall |id: usize, need: usize| id < p.needs@.len() && keys.contains(id)
        && (#[trigger] p.needs@[id as int]@.contains(need)) ==> keys.contains(need)
}

/// Inductive reachability, represented as membership in every seed-containing closed set.
pub open spec fn needed(p: &IndexedProblem, id: usize) -> bool {
    forall |keys: Set<usize>| #![trigger contains_seeds(p, keys), closed(p, keys)]
        contains_seeds(p, keys) && closed(p, keys) ==> keys.contains(id)
}

proof fn needed_by(p: &IndexedProblem, id: usize, need: usize)
    requires needed(p, id), id < p.needs@.len(), p.needs@[id as int]@.contains(need)
    ensures needed(p, need)
{
    assert forall |keys: Set<usize>| #![trigger contains_seeds(p, keys), closed(p, keys)]
        contains_seeds(p, keys) && closed(p, keys) implies keys.contains(need)
    by {
        assert(keys.contains(id));
    }
}

#[allow(clippy::manual_while_let_some)]
fn close(
    p: &IndexedProblem, mut pending: Vec<usize>, mut selected: Vec<bool>,
) -> (result: (Vec<bool>, Vec<usize>))
    requires
        p.well_formed(), selected@.len() == p.needs@.len(), pending@.no_duplicates(),
        pending@.to_set() =~= flag_set(selected@),
        forall |id: usize| #![trigger flag_set(selected@).contains(id)] #![trigger affected(p, id)]
            flag_set(selected@).contains(id) == affected(p, id),
    ensures
        result.0@.len() == p.needs@.len(),
        contains_seeds(p, flag_set(result.0@)),
        closed(p, flag_set(result.0@)),
        forall |id: usize| (#[trigger] flag_set(result.0@).contains(id)) ==> needed(p, id),
        result.1@.no_duplicates(), result.1@.to_set() =~= flag_set(result.0@),
{
    let mut order = Vec::new();
    let ghost mut remaining = Set::range(0usize, p.needs.len());
    proof { vstd::set_lib::range_set_properties(0usize, p.needs@.len() as usize); }
    assert forall |id: usize| (#[trigger] flag_set(selected@).contains(id)) implies needed(p, id) by {
        assert(affected(p, id));
        assert forall |keys: Set<usize>| #![trigger contains_seeds(p, keys), closed(p, keys)]
            contains_seeds(p, keys) && closed(p, keys) implies keys.contains(id) by {}
    }
    while !pending.is_empty()
        invariant
            p.well_formed(), selected@.len() == p.needs@.len(),
            contains_seeds(p, flag_set(selected@)),
            forall |id: usize| (#[trigger] flag_set(selected@).contains(id)) ==> needed(p, id),
            pending@.no_duplicates(), order@.no_duplicates(),
            flag_set(selected@) =~= pending@.to_set().union(order@.to_set()),
            forall |id: usize| pending@.contains(id) ==> !order@.contains(id),
            forall |id: usize, need: usize| id < p.needs@.len() && order@.contains(id)
                && (#[trigger] p.needs@[id as int]@.contains(need))
                ==> flag_set(selected@).contains(need),
            forall |id: usize| remaining.contains(id) == (id < p.needs@.len() && !order@.contains(id)),
        decreases remaining.len(),
    {
        let ghost before_pending = pending@;
        let id = pending.pop().unwrap();
        assert(before_pending =~= pending@.push(id));
        proof { crate::indexed::unique_last(before_pending); }
        assert(pending@ =~= before_pending.drop_last());
        assert(before_pending.contains(id));
        assert(!order@.contains(id));
        assert(flag_set(selected@).contains(id));
        assert(remaining.contains(id));
        assert(flag_set(selected@) =~= pending@.to_set().union(order@.to_set()).insert(id));
        assert(needed(p, id));
        let mut j = 0;
        while j < p.needs[id].len()
            invariant
                p.well_formed(), selected@.len() == p.needs@.len(), id < p.needs@.len(),
                j <= p.needs@[id as int]@.len(), needed(p, id),
                contains_seeds(p, flag_set(selected@)),
                forall |key: usize| (#[trigger] flag_set(selected@).contains(key)) ==> needed(p, key),
                pending@.no_duplicates(), order@.no_duplicates(),
                flag_set(selected@) =~= pending@.to_set().union(order@.to_set()).insert(id),
                forall |key: usize| pending@.contains(key) ==> key != id && !order@.contains(key),
                forall |key: usize, need: usize| key < p.needs@.len() && order@.contains(key)
                    && (#[trigger] p.needs@[key as int]@.contains(need))
                    ==> flag_set(selected@).contains(need),
                forall |k: int| 0 <= k < j ==>
                    flag_set(selected@).contains(#[trigger] p.needs@[id as int]@[k]),
            decreases p.needs@[id as int]@.len() - j,
        {
            let need = p.needs[id][j];
            assert(p.needs@[id as int]@.contains(need));
            proof { needed_by(p, id, need); }
            let ghost before = flag_set(selected@);
            let ghost pending_before = pending@;
            assert(pending@.contains(need) ==> pending@.to_set().contains(need));
            assert(pending@.to_set().contains(need) ==> before.contains(need));
            proof {
                assert(selected.len() == selected@.len());
                flag_lookup(selected@, need);
            }
            enqueue(&mut pending, &mut selected, need);
            proof {
                assert(flag_set(selected@) =~= before.insert(need));
                assert(flag_set(selected@) =~= pending@.to_set().union(order@.to_set()).insert(id));
                assert forall |key: usize| pending@.contains(key)
                    implies key != id && !order@.contains(key) by {
                    if pending_before.contains(key) {
                    } else {
                        assert(!before.contains(need));
                        assert(key == need);
                    }
                }
            }
            j += 1;
        }
        proof {
            assert forall |need: usize| p.needs@[id as int]@.contains(need) implies
                flag_set(selected@).contains(need) by {
                let k = choose |k: int| 0 <= k < p.needs@[id as int]@.len() && p.needs@[id as int]@[k] == need;
                assert(p.needs@[id as int]@[k] == need);
            }
            let before = remaining;
            remaining = before.remove(id);
            vstd::set::lemma_set_remove_len(before, id);
        }
        let ghost before_order = order@;
        order.push(id);
        proof {
            crate::indexed::push_unique(before_order, id);
            assert(flag_set(selected@) =~= pending@.to_set().union(order@.to_set()));
        }
    }
    assert(closed(p, flag_set(selected@)));
    (selected, order)
}

pub open spec fn selection_contract(p: &IndexedProblem, result: &IndexedSelection) -> bool {
    match result {
        IndexedSelection::Full { path, kind } => exists |i: int| 0 <= i < p.changes@.len()
            && (#[trigger] p.changes@[i]) == *path && trip(p, *path) == Some(*kind)
            && (forall |j: int| 0 <= j < i ==> trip(p, #[trigger] p.changes@[j]) is None),
        IndexedSelection::Only { items, groups, affected: seeds, visit_order } => {
            &&& forall |i: int| 0 <= i < p.changes@.len() ==> trip(p, #[trigger] p.changes@[i]) is None
            &&& items@.len() == p.needs@.len()
            &&& forall |key: usize| (#[trigger] flag_set(groups@).contains(key)) ==
                (key < p.group_count && group_hit(p, key))
            &&& forall |id: usize| flag_set(seeds@).contains(id) == affected(p, id)
            &&& contains_seeds(p, flag_set(items@))
            &&& closed(p, flag_set(items@))
            &&& forall |id: usize| (#[trigger] flag_set(items@).contains(id)) ==> needed(p, id)
            &&& visit_order@.no_duplicates() && visit_order@.to_set() =~= flag_set(items@)
        },
    }
}

pub fn select_indexed(p: &IndexedProblem) -> (selection: IndexedSelection)
    requires p.well_formed()
    ensures selection_contract(p, &selection)
{
    if let Some((path, kind)) = first_trip(p) {
        return IndexedSelection::Full { path, kind };
    }
    let groups = group_flags(p);
    let (pending, affected) = seeds(p, &groups);
    let mut selected = Vec::new();
    let mut i = 0;
    while i < affected.len()
        invariant i <= affected@.len(), selected@ =~= affected@.take(i as int),
        decreases affected.len() - i,
    {
        selected.push(affected[i]);
        assert(affected@.take(i as int).push(affected@[i as int]) =~= affected@.take(i as int + 1));
        i += 1;
    }
    assert(selected@ =~= affected@);
    let (items, visit_order) = close(p, pending, selected);
    IndexedSelection::Only { items, groups, affected, visit_order }
}

/// The selected flags form a dependency-closed set.
pub proof fn select_closed(p: &IndexedProblem, result: &IndexedSelection)
    requires selection_contract(p, result), result is Only
    ensures forall |id: usize, need: usize|
        flag_set(result->Only_items@).contains(id)
        && (#[trigger] p.needs@[id as int]@.contains(need))
        ==> id < p.needs@.len() && flag_set(result->Only_items@).contains(need)
{
    assert(result->Only_items.len() == result->Only_items@.len());
    let items = result->Only_items@;
    assert forall |id: usize, need: usize|
        flag_set(items).contains(id) && (#[trigger] p.needs@[id as int]@.contains(need))
        implies id < p.needs@.len() && flag_set(items).contains(need) by {
        flag_lookup(items, id);
        assert(closed(p, flag_set(items)));
    }
}

pub proof fn selected_in_catalog(p: &IndexedProblem, result: &IndexedSelection)
    requires p.well_formed(), selection_contract(p, result), result is Only
    ensures
        forall |id: usize| (#[trigger] flag_set(result->Only_items@).contains(id))
            ==> id < p.needs@.len(),
        forall |key: usize| (#[trigger] flag_set(result->Only_groups@).contains(key))
            ==> key < p.group_count,
{
    assert(result->Only_items.len() == result->Only_items@.len());
    assert forall |id: usize| (#[trigger] flag_set(result->Only_items@).contains(id))
        implies id < p.needs@.len() by {
        flag_lookup(result->Only_items@, id);
    }
}

pub proof fn select_full_trips(p: &IndexedProblem, result: &IndexedSelection)
    requires selection_contract(p, result), result is Full
    ensures
        p.changes@.contains(result->Full_path),
        trip(p, result->Full_path) == Some(result->Full_kind),
{
    let i = choose |i: int| 0 <= i < p.changes@.len()
        && p.changes@[i] == result->Full_path
        && trip(p, result->Full_path) == Some(result->Full_kind)
        && (forall |j: int| 0 <= j < i ==> trip(p, #[trigger] p.changes@[j]) is None);
    assert(p.changes@[i] == result->Full_path);
}

pub proof fn failsafe_structural(p: &IndexedProblem, result: &IndexedSelection, path: usize)
    requires
        selection_contract(p, result), p.changes@.contains(path), p.structural@.contains(path),
    ensures result is Full
{
    if result is Only {
        let i = choose |i: int| 0 <= i < p.changes@.len() && p.changes@[i] == path;
        assert(trip(p, p.changes@[i]) is None);
    }
}

pub proof fn failsafe_unknown(p: &IndexedProblem, result: &IndexedSelection, path: usize)
    requires
        selection_contract(p, result), p.changes@.contains(path), p.on_unknown is Full,
        !is_known(p, path),
    ensures result is Full
{
    if result is Only {
        let i = choose |i: int| 0 <= i < p.changes@.len() && p.changes@[i] == path;
        assert(trip(p, p.changes@[i]) is None);
    }
}

pub proof fn sound_deps(
    p: &IndexedProblem, result: &IndexedSelection, row: int, change: int,
)
    requires
        selection_contract(p, result), result is Only, 0 <= row < p.items@.len(),
        0 <= change < p.changes@.len(), p.items@[row].deps@.contains(p.changes@[change]),
    ensures flag_set(result->Only_items@).contains(p.items@[row].id)
{
    assert(dep_before(p, p.items@[row].id, p.changes@.len() as int, 0));
        assert(affected(p, p.items@[row].id));
}

pub proof fn sound_rerun(p: &IndexedProblem, result: &IndexedSelection, row: int)
    requires
        selection_contract(p, result), result is Only, 0 <= row < p.items@.len(), p.items@[row].rerun,
    ensures flag_set(result->Only_items@).contains(p.items@[row].id)
{
    assert(base_before(p, p.items@[row].id, p.items@.len() as int));
        assert(affected(p, p.items@[row].id));
}

pub proof fn sound_groups(p: &IndexedProblem, result: &IndexedSelection, row: int)
    requires
        p.well_formed(), selection_contract(p, result), result is Only,
        0 <= row < p.groups@.len(), whole_hit(p, &p.groups@[row]),
    ensures
        flag_set(result->Only_groups@).contains(p.groups@[row].key),
        forall |i: int| 0 <= i < p.items@.len() && (#[trigger] p.items@[i]).group == p.groups@[row].key
            ==> flag_set(result->Only_items@).contains(p.items@[i].id),
{
    let key = p.groups@[row].key;
    assert(group_hit(p, key));
    assert forall |i: int| 0 <= i < p.items@.len() && (#[trigger] p.items@[i]).group == key
        implies flag_set(result->Only_items@).contains(p.items@[i].id) by {
        assert(base_before(p, p.items@[i].id, p.items@.len() as int));
        assert(affected(p, p.items@[i].id));
    }
}

pub proof fn justified(p: &IndexedProblem, result: &IndexedSelection, id: usize)
    requires
        selection_contract(p, result), result is Only, flag_set(result->Only_items@).contains(id),
    ensures needed(p, id)
{}

pub open spec fn same_evidence(p: &IndexedProblem, q: &IndexedProblem) -> bool {
    &&& p.items@ == q.items@
    &&& p.groups@ == q.groups@
    &&& p.needs@ == q.needs@
    &&& p.group_count == q.group_count
    &&& p.known@ == q.known@
    &&& p.structural@ == q.structural@
    &&& p.on_unknown == q.on_unknown
}

pub open spec fn more_changes(p: &IndexedProblem, q: &IndexedProblem) -> bool {
    p.changes@.to_set().subset_of(q.changes@.to_set())
}

proof fn group_monotone(p: &IndexedProblem, q: &IndexedProblem, key: usize)
    requires same_evidence(p, q), more_changes(p, q), group_hit(p, key)
    ensures group_hit(q, key)
{
    let row = choose |i: int| 0 <= i < p.groups@.len()
        && p.groups@[i].key == key && whole_hit(p, &p.groups@[i]);
    let g = &p.groups@[row];
    if !g.rerun {
        let path = choose |path: usize| p.changes@.contains(path)
            && (g.file == Some(path) || (g.coarse@.contains(path)
                && (!g.exact || !member_dep(p, g.key, path, p.items@.len() as int))));
        assert(p.changes@.to_set().contains(path));
        assert(q.changes@.to_set().contains(path));
        assert(q.changes@.contains(path));
        assert(member_dep(p, g.key, path, p.items@.len() as int)
            == member_dep(q, g.key, path, q.items@.len() as int));
    }
    assert(whole_hit(q, &q.groups@[row]));
}

proof fn affected_monotone(p: &IndexedProblem, q: &IndexedProblem, id: usize)
    requires same_evidence(p, q), more_changes(p, q), affected(p, id)
    ensures affected(q, id)
{
    if base_before(p, id, p.items@.len() as int) {
        let i = choose |i: int| 0 <= i < p.items@.len() && p.items@[i].id == id
            && (p.items@[i].rerun || group_hit(p, p.items@[i].group));
        if !p.items@[i].rerun {
            group_monotone(p, q, p.items@[i].group);
        }
        assert(base_before(q, id, q.items@.len() as int));
    } else {
        let (c, i) = choose |c: int, i: int| 0 <= c < p.changes@.len() && 0 <= i < p.items@.len()
            && p.items@[i].id == id && p.items@[i].deps@.contains(p.changes@[c]);
        let path = p.changes@[c];
        assert(p.changes@.contains(path));
        assert(p.changes@.to_set().contains(path));
        assert(q.changes@.to_set().contains(path));
        assert(q.changes@.contains(path));
        let j = choose |j: int| 0 <= j < q.changes@.len() && q.changes@[j] == path;
        assert(q.items@[i].deps@.contains(q.changes@[j]));
        assert(dep_before(q, id, q.changes@.len() as int, 0));
    }
}

pub proof fn monotone_in_changes(
    p: &IndexedProblem, q: &IndexedProblem, before: &IndexedSelection, after: &IndexedSelection,
)
    requires
        same_evidence(p, q), more_changes(p, q),
        selection_contract(p, before), selection_contract(q, after),
    ensures
        after is Only ==> before is Only
            && flag_set(before->Only_items@).subset_of(flag_set(after->Only_items@))
            && flag_set(before->Only_groups@).subset_of(flag_set(after->Only_groups@)),
{
    if after is Only {
        if let IndexedSelection::Full { path, kind } = before {
            let i = choose |i: int| 0 <= i < p.changes@.len() && p.changes@[i] == *path
                && trip(p, *path) == Some(*kind)
                && (forall |j: int| 0 <= j < i ==> trip(p, #[trigger] p.changes@[j]) is None);
            assert(p.changes@.contains(*path));
            assert(p.changes@.to_set().contains(*path));
            assert(q.changes@.to_set().contains(*path));
            assert(q.changes@.contains(*path));
            let j = choose |j: int| 0 <= j < q.changes@.len() && q.changes@[j] == *path;
            assert(trip(q, q.changes@[j]) is None);
            assert(is_known(p, *path) == is_known(q, *path));
            assert(trip(p, p.changes@[i]) == trip(q, q.changes@[j]));
            assert(false);
        } else {
            let target = flag_set(after->Only_items@);
            assert forall |id: usize| #[trigger] affected(p, id) implies target.contains(id) by {
                affected_monotone(p, q, id);
                assert(contains_seeds(q, target));
            }
            assert(contains_seeds(p, target));
            assert(closed(p, target)) by {
                assert forall |id: usize, need: usize| id < p.needs@.len() && target.contains(id)
                    && (#[trigger] p.needs@[id as int]@.contains(need)) implies target.contains(need)
                by {
                    assert(closed(q, target));
                }
            }
            assert forall |id: usize| flag_set(before->Only_items@).contains(id) implies target.contains(id) by {
                justified(p, before, id);
            }
            assert forall |key: usize| flag_set(before->Only_groups@).contains(key)
                implies flag_set(after->Only_groups@).contains(key) by {
                group_monotone(p, q, key);
            }
        }
    }
}

} // verus!

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectionItem {
    pub id: String,
    pub group: String,
    pub deps: Vec<String>,
    pub needs: Vec<String>,
    pub rerun: bool,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub struct SelectionGroup {
    pub key: String,
    pub file: Option<String>,
    pub coarse: Vec<String>,
    pub exact: bool,
    pub rerun: bool,
}

#[derive(Clone, Debug)]
pub struct SelectionProblem {
    pub items: Vec<SelectionItem>,
    pub groups: Vec<SelectionGroup>,
    pub known: Vec<String>,
    pub structural: HashMap<String, String>,
    pub on_unknown: OnUnknown,
    pub changes: Vec<String>,
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum FullCause {
    Structural { path: String, reason: String },
    Unknown { path: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum GroupReason {
    Rerun,
    File { path: String },
    Residue { path: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum ItemReason {
    Rerun,
    Dependency { path: String },
    Group { reason: GroupReason },
    NeededBy { id: String },
}

#[derive(Clone, Debug, Eq, PartialEq)]
pub enum Selection {
    Full {
        cause: FullCause,
    },
    Only {
        items: Vec<String>,
        groups: Vec<String>,
        item_reasons: HashMap<String, Vec<ItemReason>>,
        group_reasons: HashMap<String, Vec<GroupReason>>,
    },
}

struct InternedProblem<'a> {
    problem: IndexedProblem,
    items: Interner<'a>,
    groups: Interner<'a>,
    paths: Interner<'a>,
}

fn intern(problem: &SelectionProblem) -> InternedProblem<'_> {
    let mut items = Interner::default();
    let mut groups = Interner::default();
    let mut paths = Interner::default();
    let mut needs = Vec::new();
    let indexed_items = problem
        .items
        .iter()
        .map(|item| {
            let id = items.id(&item.id);
            let dependencies = item.needs.iter().map(|need| items.id(need)).collect();
            needs.resize_with(items.names.len(), Vec::new);
            needs[id] = dependencies;
            IndexedItem {
                id,
                group: groups.id(&item.group),
                deps: item.deps.iter().map(|dep| paths.id(dep)).collect(),
                rerun: item.rerun,
            }
        })
        .collect();
    let indexed_groups = problem
        .groups
        .iter()
        .map(|group| IndexedGroup {
            key: groups.id(&group.key),
            file: group.file.as_ref().map(|file| paths.id(file)),
            coarse: group.coarse.iter().map(|path| paths.id(path)).collect(),
            exact: group.exact,
            rerun: group.rerun,
        })
        .collect();
    let indexed = IndexedProblem {
        items: indexed_items,
        groups: indexed_groups,
        needs,
        group_count: groups.names.len(),
        known: problem.known.iter().map(|path| paths.id(path)).collect(),
        structural: problem
            .structural
            .keys()
            .map(|path| paths.id(path))
            .collect(),
        on_unknown: problem.on_unknown,
        changes: problem.changes.iter().map(|path| paths.id(path)).collect(),
    };
    InternedProblem {
        problem: indexed,
        items,
        groups,
        paths,
    }
}

pub fn select(problem: &SelectionProblem) -> Selection {
    let interned = intern(problem);
    let indexed = &interned.problem;
    let (items, groups, affected, visit_order) = match select_indexed(indexed) {
        IndexedSelection::Full { path, kind } => {
            let name = interned.paths.names[path];
            let cause = match kind {
                TripKind::Structural => FullCause::Structural {
                    path: name.to_owned(),
                    reason: problem.structural[name].clone(),
                },
                TripKind::Unknown => FullCause::Unknown {
                    path: name.to_owned(),
                },
            };
            return Selection::Full { cause };
        }
        IndexedSelection::Only {
            items,
            groups,
            affected,
            visit_order,
        } => (items, groups, affected, visit_order),
    };
    let changes: HashSet<_> = indexed.changes.iter().copied().collect();
    let mut group_reasons = HashMap::<String, Vec<GroupReason>>::new();
    for group in &indexed.groups {
        let key = interned.groups.names[group.key];
        let mut reasons = Vec::new();
        if group.rerun {
            reasons.push(GroupReason::Rerun);
        }
        if let Some(file) = group.file.filter(|file| changes.contains(file)) {
            reasons.push(GroupReason::File {
                path: interned.paths.names[file].to_owned(),
            });
        }
        for &path in &group.coarse {
            if changes.contains(&path) && residue(indexed, group, path) {
                reasons.push(GroupReason::Residue {
                    path: interned.paths.names[path].to_owned(),
                });
            }
        }
        if !reasons.is_empty() {
            group_reasons
                .entry(key.to_owned())
                .or_default()
                .extend(reasons);
        }
    }
    let mut item_reasons = HashMap::<String, Vec<ItemReason>>::new();
    let mut items_by_dep = HashMap::<usize, Vec<usize>>::new();
    for item in &indexed.items {
        let id = interned.items.names[item.id];
        if item.rerun {
            item_reasons
                .entry(id.to_owned())
                .or_default()
                .push(ItemReason::Rerun);
        }
        if let Some(reasons) = group_reasons.get(interned.groups.names[item.group]) {
            item_reasons.entry(id.to_owned()).or_default().extend(
                reasons
                    .iter()
                    .cloned()
                    .map(|reason| ItemReason::Group { reason }),
            );
        }
        let mut seen = HashSet::new();
        for &dep in &item.deps {
            if seen.insert(dep) {
                items_by_dep.entry(dep).or_default().push(item.id);
            }
        }
    }
    let mut seen = HashSet::new();
    for &path in &indexed.changes {
        if seen.insert(path) {
            for id in items_by_dep.get(&path).into_iter().flatten() {
                item_reasons
                    .entry(interned.items.names[*id].to_owned())
                    .or_default()
                    .push(ItemReason::Dependency {
                        path: interned.paths.names[path].to_owned(),
                    });
            }
        }
    }
    for id in visit_order {
        for &need in &indexed.needs[id] {
            if !affected[need] {
                item_reasons
                    .entry(interned.items.names[need].to_owned())
                    .or_default()
                    .push(ItemReason::NeededBy {
                        id: interned.items.names[id].to_owned(),
                    });
            }
        }
    }

    fn sorted_names(flags: Vec<bool>, names: Vec<&str>) -> Vec<String> {
        let mut selected: Vec<_> = flags
            .into_iter()
            .zip(names)
            .filter(|(selected, _)| *selected)
            .map(|(_, name)| name.to_owned())
            .collect();
        sort_utf16(&mut selected);
        selected
    }
    Selection::Only {
        items: sorted_names(items, interned.items.names),
        groups: sorted_names(groups, interned.groups.names),
        item_reasons,
        group_reasons,
    }
}
