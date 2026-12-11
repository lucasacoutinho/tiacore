use std::collections::{HashMap, HashSet};

use tiacore_core::select::{
    FullCause, GroupReason, ItemReason, OnUnknown, Selection, SelectionProblem,
};

fn full_cause(problem: &SelectionProblem) -> Option<FullCause> {
    let known: HashSet<_> = problem
        .known
        .iter()
        .chain(problem.items.iter().flat_map(|item| &item.deps))
        .chain(
            problem
                .groups
                .iter()
                .flat_map(|group| group.file.iter().chain(&group.coarse)),
        )
        .collect();
    problem.changes.iter().find_map(|path| {
        if let Some(reason) = problem.structural.get(path) {
            Some(FullCause::Structural {
                path: path.clone(),
                reason: reason.clone(),
            })
        } else if problem.on_unknown == OnUnknown::Full && !known.contains(path) {
            Some(FullCause::Unknown { path: path.clone() })
        } else {
            None
        }
    })
}

fn group_reasons(problem: &SelectionProblem) -> HashMap<String, Vec<GroupReason>> {
    let mut all = HashMap::<String, Vec<GroupReason>>::new();
    for group in &problem.groups {
        let mut reasons = Vec::new();
        if group.rerun {
            reasons.push(GroupReason::Rerun);
        }
        if let Some(file) = group
            .file
            .as_ref()
            .filter(|file| problem.changes.contains(file))
        {
            reasons.push(GroupReason::File { path: file.clone() });
        }
        for path in &group.coarse {
            let covered_by_member = problem
                .items
                .iter()
                .any(|item| item.group == group.key && item.deps.contains(path));
            if problem.changes.contains(path) && !(group.exact && covered_by_member) {
                reasons.push(GroupReason::Residue { path: path.clone() });
            }
        }
        if !reasons.is_empty() {
            all.entry(group.key.clone()).or_default().extend(reasons);
        }
    }
    all
}

fn initial_items<'a>(
    problem: &'a SelectionProblem,
    groups: &HashMap<String, Vec<GroupReason>>,
) -> (Vec<&'a str>, HashMap<String, Vec<ItemReason>>) {
    let mut seed_order = Vec::new();
    let mut reasons = HashMap::<String, Vec<ItemReason>>::new();
    for item in &problem.items {
        let group = groups.get(&item.group);
        if item.rerun || group.is_some() {
            seed_order.push(item.id.as_str());
            let why = reasons.entry(item.id.clone()).or_default();
            if item.rerun {
                why.push(ItemReason::Rerun);
            }
            why.extend(
                group
                    .into_iter()
                    .flatten()
                    .cloned()
                    .map(|reason| ItemReason::Group { reason }),
            );
        }
    }
    let mut seen_changes = HashSet::new();
    for path in &problem.changes {
        if seen_changes.insert(path) {
            for item in problem.items.iter().filter(|item| item.deps.contains(path)) {
                seed_order.push(item.id.as_str());
                reasons
                    .entry(item.id.clone())
                    .or_default()
                    .push(ItemReason::Dependency { path: path.clone() });
            }
        }
    }
    let mut seen_seeds = HashSet::new();
    seed_order.retain(|id| seen_seeds.insert(*id));
    (seed_order, reasons)
}

fn fixed_point<'a>(seeds: &[&'a str], needs: &HashMap<&'a str, &'a [String]>) -> HashSet<&'a str> {
    let mut selected: HashSet<_> = seeds.iter().copied().collect();
    loop {
        // Each round scans all edges using reachability at the start of the round.
        let next: Vec<_> = needs
            .iter()
            .filter(|(id, _)| selected.contains(*id))
            .flat_map(|(_, dependencies)| dependencies.iter().map(String::as_str))
            .collect();
        let count = selected.len();
        selected.extend(next);
        if selected.len() == count {
            return selected;
        }
    }
}

fn add_needed_by_reasons(
    seeds: &[&str],
    needs: &HashMap<&str, &[String]>,
    selected: &HashSet<&str>,
    reasons: &mut HashMap<String, Vec<ItemReason>>,
) {
    // NeededBy lists follow LIFO discovery order. Compute this presentation
    // order after the fixed point, with ranks assigned when a node is discovered.
    let affected: HashSet<_> = seeds.iter().copied().collect();
    let mut ranks: HashMap<_, _> = seeds.iter().copied().zip(0..).collect();
    let mut emitted = HashSet::new();
    while let Some(id) = ranks
        .keys()
        .copied()
        .filter(|id| !emitted.contains(id))
        .max_by_key(|id| ranks[id])
    {
        emitted.insert(id);
        for need in needs.get(id).into_iter().flat_map(|deps| deps.iter()) {
            if !affected.contains(need.as_str()) && selected.contains(need.as_str()) {
                reasons
                    .entry(need.clone())
                    .or_default()
                    .push(ItemReason::NeededBy { id: id.into() });
            }
            let next_rank = ranks.len();
            ranks.entry(need.as_str()).or_insert(next_rank);
        }
    }
}

fn sorted(values: impl Iterator<Item = String>) -> Vec<String> {
    let mut values: Vec<_> = values.collect();
    values.sort_by_cached_key(|value| value.encode_utf16().collect::<Vec<_>>());
    values
}

pub(super) fn select(problem: &SelectionProblem) -> Selection {
    if let Some(cause) = full_cause(problem) {
        return Selection::Full { cause };
    }
    let group_reasons = group_reasons(problem);
    let (seeds, mut item_reasons) = initial_items(problem, &group_reasons);
    let needs = problem
        .items
        .iter()
        .map(|item| (item.id.as_str(), item.needs.as_slice()))
        .collect();
    let selected = fixed_point(&seeds, &needs);
    add_needed_by_reasons(&seeds, &needs, &selected, &mut item_reasons);
    Selection::Only {
        items: sorted(selected.into_iter().map(str::to_owned)),
        groups: sorted(group_reasons.keys().cloned()),
        item_reasons,
        group_reasons,
    }
}
