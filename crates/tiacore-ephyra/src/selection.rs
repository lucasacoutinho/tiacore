use std::collections::HashMap;
use std::ops::ControlFlow;

use ephyra::{Gen, GenExt, Source};
use tiacore_core::select::{
    select, OnUnknown, Selection, SelectionGroup, SelectionItem, SelectionProblem,
};

mod reference;

#[derive(Clone, Debug)]
struct SelectionCase {
    problem: SelectionProblem,
    added_path: String,
}

fn name(index: usize) -> String {
    let prefix = if index.is_multiple_of(2) {
        '\u{e000}'
    } else {
        '\u{10000}'
    };
    format!("{prefix}{index}")
}

fn paths_from(source: &mut Source, domain: usize) -> Vec<String> {
    let count = source.int(0..=domain.min(5));
    (0..count).map(|_| name(source.index(domain))).collect()
}

fn draw_selection(source: &mut Source) -> SelectionCase {
    // Small shared pools make dependency, file and residue hits common.
    // The upper bounds keep the reference's full rescans affordable.
    let size = source.size().min(24);
    let item_count = source.int(0..=size);
    let group_count = source.int(0..=size / 3);
    let path_domain = 1 + size / 3;
    let items = (0..item_count)
        .map(|index| SelectionItem {
            id: name(index),
            group: name(source.int(0..=group_count)),
            deps: paths_from(source, path_domain),
            // Include self edges, cycles, duplicates and the ID of a missing item.
            needs: paths_from(source, item_count + 1),
            rerun: source.bool_with(0.15),
        })
        .collect();
    let groups = (0..group_count)
        .map(|index| SelectionGroup {
            key: name(index),
            file: source.bool().then(|| name(source.index(path_domain))),
            coarse: paths_from(source, path_domain),
            exact: source.bool(),
            rerun: source.bool_with(0.15),
        })
        .collect();
    let structural = if source.bool_with(0.25) {
        HashMap::from([(name(source.index(path_domain + 1)), "config changed".into())])
    } else {
        HashMap::new()
    };
    SelectionCase {
        problem: SelectionProblem {
            items,
            groups,
            known: paths_from(source, path_domain),
            structural,
            on_unknown: if source.bool() {
                OnUnknown::Ignore
            } else {
                OnUnknown::Full
            },
            changes: paths_from(source, path_domain + 1),
        },
        added_path: name(source.index(path_domain + 2)),
    }
}

#[ephyra::generator(metrics = selection_metrics)]
fn selection_cases() -> impl Gen<Value = SelectionCase> {
    draw_selection
        .with_shrink(|case, visit| {
            // Removing one row, changed path or needs edge decreases input size.
            if !case.problem.changes.is_empty() {
                let mut smaller = case.clone();
                smaller.problem.changes.pop();
                visit(smaller)?;
            }
            if !case.problem.items.is_empty() {
                let mut smaller = case.clone();
                smaller.problem.items.pop();
                visit(smaller)?;
            }
            if !case.problem.groups.is_empty() {
                let mut smaller = case.clone();
                smaller.problem.groups.pop();
                visit(smaller)?;
            }
            for (index, item) in case.problem.items.iter().enumerate() {
                if !item.needs.is_empty() {
                    let mut smaller = case.clone();
                    smaller.problem.items[index].needs.pop();
                    visit(smaller)?;
                }
            }
            ControlFlow::Continue(())
        })
        .with_mutate(|case, source| {
            let mut next = case.clone();
            let problem = &mut next.problem;
            match source.int(0..=4) {
                0 if !problem.items.is_empty() => {
                    let index = source.index(problem.items.len());
                    problem.items[index].rerun ^= true;
                }
                1 if !problem.groups.is_empty() => {
                    let index = source.index(problem.groups.len());
                    problem.groups[index].exact ^= true;
                }
                2 if !problem.items.is_empty() => {
                    let index = source.index(problem.items.len());
                    let need = name(source.int(0..=problem.items.len()));
                    problem.items[index].needs.push(need);
                }
                3 => {
                    problem.on_unknown = match problem.on_unknown {
                        OnUnknown::Full => OnUnknown::Ignore,
                        OnUnknown::Ignore => OnUnknown::Full,
                    };
                }
                _ => {
                    next.added_path = name(source.index(10));
                    problem.changes.push(case.added_path.clone());
                }
            }
            next
        })
}

fn selection_metrics(case: &SelectionCase, _: usize) -> Vec<(&'static str, f64)> {
    let p = &case.problem;
    // Raw row and edge counts show how the selection graph grows with size.
    vec![
        ("item rows", p.items.len() as f64),
        ("group rows", p.groups.len() as f64),
        (
            "needs edges",
            p.items.iter().map(|item| item.needs.len()).sum::<usize>() as f64,
        ),
        ("changed paths", p.changes.len() as f64),
    ]
}

fn check_sorted(result: &Selection) {
    if let Selection::Only { items, groups, .. } = result {
        for values in [items, groups] {
            assert!(values
                .windows(2)
                .all(|w| w[0].encode_utf16().lt(w[1].encode_utf16())));
        }
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_core"), gen = selection_cases())]
fn selection_matches_fixed_point_oracle(case: SelectionCase) {
    let actual = select(&case.problem);
    assert_eq!(actual, reference::select(&case.problem));
    check_sorted(&actual);
    match actual {
        Selection::Full { .. } => ephyra::classify(true, "full selection"),
        Selection::Only { items, groups, .. } => {
            ephyra::classify(!items.is_empty(), "items selected");
            ephyra::classify(!groups.is_empty(), "groups selected");
        }
    }
}

#[ephyra::test(config = crate::coverage_for("tiacore_core"), gen = selection_cases())]
fn appending_a_changed_path_is_monotone(case: SelectionCase) {
    let mut problem = case.problem;
    problem.changes.retain(|path| path != &case.added_path);
    let before = select(&problem);
    problem.changes.push(case.added_path);
    let after = select(&problem);
    check_sorted(&before);
    check_sorted(&after);
    match (&before, &after) {
        (_, Selection::Full { .. }) => {}
        (Selection::Full { .. }, Selection::Only { .. }) => {
            panic!("adding a change lost an existing full-selection cause")
        }
        (
            Selection::Only { items, groups, .. },
            Selection::Only {
                items: added_items,
                groups: added_groups,
                ..
            },
        ) => {
            assert!(items.iter().all(|item| added_items.contains(item)));
            assert!(groups.iter().all(|group| added_groups.contains(group)));
        }
    }
}
