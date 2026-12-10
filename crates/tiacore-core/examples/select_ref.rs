use std::io::{self, Read, Write};

use serde::{Deserialize, Serialize};
use tiacore_core::select::{
    select, FullCause, OnUnknown, Selection, SelectionGroup, SelectionItem, SelectionProblem,
};

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ModelProblem {
    items: Vec<ModelItem>,
    groups: Vec<ModelGroup>,
    known: Vec<String>,
    structural: Vec<String>,
    on_unknown: UnknownPolicy,
    changes: Vec<String>,
}

#[derive(Deserialize)]
struct ModelItem {
    id: String,
    group: String,
    deps: Vec<String>,
    needs: Vec<String>,
    rerun: bool,
}

#[derive(Deserialize)]
struct ModelGroup {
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

#[derive(Serialize)]
#[serde(rename_all = "lowercase")]
enum ModelSelection {
    Full {
        because: String,
    },
    Only {
        items: Vec<String>,
        groups: Vec<String>,
    },
}

fn main() {
    let mut input = String::new();
    io::stdin()
        .read_to_string(&mut input)
        .expect("read selection problems from stdin");
    let problems: Vec<ModelProblem> =
        serde_json::from_str(&input).expect("parse selection problems JSON");
    let answers: Vec<ModelSelection> = problems
        .into_iter()
        .map(|problem| {
            let sp = SelectionProblem {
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
            };
            match select(&sp) {
                Selection::Full { cause } => ModelSelection::Full {
                    because: match cause {
                        FullCause::Structural { path, .. } | FullCause::Unknown { path } => path,
                    },
                },
                Selection::Only { items, groups, .. } => ModelSelection::Only { items, groups },
            }
        })
        .collect();
    let stdout = io::stdout();
    let mut handle = stdout.lock();
    serde_json::to_writer(&mut handle, &answers).expect("write selection answers JSON");
    handle.write_all(b"\n").expect("write newline");
}
