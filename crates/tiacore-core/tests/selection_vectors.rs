use serde::Deserialize;
use tiacore_core::select::{
    select, FullCause, GroupReason, ItemReason, OnUnknown, Selection, SelectionGroup,
    SelectionItem, SelectionProblem,
};

#[derive(Deserialize)]
struct Vectors {
    version: u32,
    cases: Vec<Case>,
}

#[derive(Deserialize)]
struct Case {
    problem: Problem,
    expected: Expected,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Problem {
    items: Vec<Item>,
    groups: Vec<Group>,
    known: Vec<String>,
    structural: Vec<String>,
    on_unknown: UnknownPolicy,
    changes: Vec<String>,
}

#[derive(Deserialize)]
struct Item {
    id: String,
    group: String,
    deps: Vec<String>,
    needs: Vec<String>,
    rerun: bool,
}

#[derive(Deserialize)]
struct Group {
    key: String,
    file: Option<String>,
    coarse: Vec<String>,
    exact: bool,
    rerun: bool,
}

#[derive(Deserialize)]
#[serde(rename_all = "lowercase")]
enum UnknownPolicy {
    Full,
    Ignore,
}

#[derive(Debug, Deserialize, Eq, PartialEq)]
#[serde(rename_all = "lowercase")]
enum Expected {
    Full {
        because: String,
    },
    Only {
        items: Vec<String>,
        groups: Vec<String>,
    },
}

impl From<Problem> for SelectionProblem {
    fn from(problem: Problem) -> Self {
        Self {
            items: problem
                .items
                .into_iter()
                .map(|item| SelectionItem {
                    id: item.id,
                    group: item.group,
                    deps: item.deps,
                    needs: item.needs,
                    rerun: item.rerun,
                })
                .collect(),
            groups: problem
                .groups
                .into_iter()
                .map(|group| SelectionGroup {
                    key: group.key,
                    file: group.file,
                    coarse: group.coarse,
                    exact: group.exact,
                    rerun: group.rerun,
                })
                .collect(),
            known: problem.known,
            structural: problem
                .structural
                .into_iter()
                .map(|path| (path, "invalidator".into()))
                .collect(),
            on_unknown: match problem.on_unknown {
                UnknownPolicy::Full => OnUnknown::Full,
                UnknownPolicy::Ignore => OnUnknown::Ignore,
            },
            changes: problem.changes,
        }
    }
}

#[test]
fn agrees_with_all_500_committed_vectors() {
    let vectors: Vectors = serde_json::from_str(include_str!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../docs/protocol/conformance/selection/v1/vectors.json"
    )))
    .unwrap();
    assert_eq!(vectors.version, 1);
    assert_eq!(vectors.cases.len(), 500);
    for (index, case) in vectors.cases.into_iter().enumerate() {
        let actual = match select(&case.problem.into()) {
            Selection::Full { cause } => Expected::Full {
                because: match cause {
                    FullCause::Structural { path, .. } | FullCause::Unknown { path } => path,
                },
            },
            Selection::Only { items, groups, .. } => Expected::Only { items, groups },
        };
        assert_eq!(actual, case.expected, "selection vector {index}");
    }
}

fn item(id: &str, needs: &[&str]) -> SelectionItem {
    SelectionItem {
        id: id.into(),
        group: "g".into(),
        deps: vec![],
        needs: needs.iter().map(|need| (*need).into()).collect(),
        rerun: false,
    }
}

#[test]
fn reports_ordered_reasons_and_follows_needs_once_per_selected_id() {
    let mut a = item("😀", &["missing", "middle", "missing"]);
    a.rerun = true;
    a.deps = vec!["a.ts".into(), "a.ts".into()];
    let mut b = item("\u{e000}", &["missing"]);
    b.deps = vec!["b.ts".into()];
    let mut middle = item("middle", &["missing", "😀"]);
    middle.group = "orphan".into();
    let problem = SelectionProblem {
        items: vec![a, b, middle],
        groups: vec![SelectionGroup {
            key: "g".into(),
            file: Some("g.test.ts".into()),
            coarse: vec!["a.ts".into(), "residue".into()],
            exact: true,
            rerun: true,
        }],
        known: vec![],
        structural: Default::default(),
        on_unknown: OnUnknown::Ignore,
        changes: ["b.ts", "a.ts", "a.ts", "g.test.ts", "residue"]
            .map(str::to_owned)
            .to_vec(),
    };
    let Selection::Only {
        items,
        groups,
        item_reasons,
        group_reasons,
    } = select(&problem)
    else {
        panic!("expected selective result");
    };
    assert_eq!(items, ["middle", "missing", "😀", "\u{e000}"]);
    assert_eq!(groups, ["g"]);
    let group = vec![
        GroupReason::Rerun,
        GroupReason::File {
            path: "g.test.ts".into(),
        },
        GroupReason::Residue {
            path: "residue".into(),
        },
    ];
    assert_eq!(group_reasons["g"], group);
    let mut a_reasons = vec![ItemReason::Rerun];
    a_reasons.extend(group.into_iter().map(|reason| ItemReason::Group { reason }));
    a_reasons.push(ItemReason::Dependency {
        path: "a.ts".into(),
    });
    assert_eq!(item_reasons["😀"], a_reasons);
    assert_eq!(
        item_reasons["missing"],
        [
            ItemReason::NeededBy {
                id: "\u{e000}".into()
            },
            ItemReason::NeededBy { id: "😀".into() },
            ItemReason::NeededBy { id: "😀".into() },
            ItemReason::NeededBy {
                id: "middle".into()
            },
        ]
    );
}

#[test]
fn reports_first_trip_in_change_order_and_structural_reason_on_a_tie() {
    let mut problem = SelectionProblem {
        items: vec![],
        groups: vec![],
        known: vec![],
        structural: [("config".into(), "invalidated".into())].into(),
        on_unknown: OnUnknown::Full,
        changes: vec!["unknown".into(), "config".into()],
    };
    assert_eq!(
        select(&problem),
        Selection::Full {
            cause: FullCause::Unknown {
                path: "unknown".into()
            },
        }
    );
    problem.changes.reverse();
    assert_eq!(
        select(&problem),
        Selection::Full {
            cause: FullCause::Structural {
                path: "config".into(),
                reason: "invalidated".into()
            },
        }
    );
}
