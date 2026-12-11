use crate::lifecycle::{generated, Lifecycle};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use tear_host::{expect_eq, g, Choice, Failure};
use tiacore_core::{
    select::{
        select, FullCause, OnUnknown, Selection, SelectionGroup, SelectionItem, SelectionProblem,
    },
    update::{update_full, update_partial, FileEvidence, TestEdge},
    verdict::{compute_verdict, Guards, Verdict, VerdictInput, VerdictIssue},
};
use tiacore_scalar::{
    must_run, replayable, verdict_verified, STATE_FAILED, STATE_PASSED, STATE_SKIPPED,
};

const SUITES: usize = 3;
const SOURCES: usize = 6;
const ITEMS: usize = 6;
const CONFIG: usize = 12;
const FILES: [&str; 14] = [
    "src/0.rs",
    "src/1.rs",
    "src/2.rs",
    "src/3.rs",
    "src/4.rs",
    "src/5.rs",
    "tests/0.rs",
    "tests/1.rs",
    "tests/2.rs",
    "fixtures/0",
    "fixtures/1",
    "fixtures/2",
    "project.toml",
    "unknown.txt",
];
const STRUCTURAL_REASON: &str = "project configuration";

pub struct SelectionUpdate;

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Edit {
        path: usize,
    },
    Discover {
        item: usize,
    },
    Prerequisite {
        item: usize,
        needs: usize,
        enabled: bool,
    },
    Structural {
        path: usize,
        enabled: bool,
    },
    UnknownPolicy {
        full: bool,
    },
    Run {
        #[serde(flatten)]
        run: Run,
    },
}

#[derive(Clone, Copy, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum GuardFault {
    None,
    Selective,
    Full,
    Outcome,
    Dependency,
    Coverage,
}

#[derive(Deserialize, Serialize)]
pub struct Run {
    full: bool,
    shift: usize,
    collection: Option<usize>,
    marked: usize,
    outcome: u8,
    omit: Option<usize>,
    fault: GuardFault,
    coverage_checked: bool,
}

impl Run {
    fn body(&self, item: usize) -> [usize; 2] {
        [item, (item + self.shift) % SOURCES]
    }

    fn collection(&self, suite: usize, executed: &[usize]) -> Vec<usize> {
        self.collection
            .filter(|_| !executed.is_empty())
            .map(|path| (path + suite) % SOURCES)
            .into_iter()
            .collect()
    }

    fn actual(&self, planned: &[usize]) -> Vec<usize> {
        planned
            .iter()
            .copied()
            .filter(|item| Some(*item) != self.omit)
            .collect()
    }

    fn outcome(&self, item: usize) -> u8 {
        if item == self.marked {
            self.outcome
        } else {
            STATE_PASSED
        }
    }

    fn guards(&self) -> Guards {
        Guards {
            selective_complete: self.fault != GuardFault::Selective,
            full_complete: self.fault != GuardFault::Full,
            outcomes_equal: self.fault != GuardFault::Outcome,
            dependencies_equal: self.fault != GuardFault::Dependency,
            coverage_checked: self.coverage_checked,
            coverage_equal: self.fault != GuardFault::Coverage,
        }
    }
}

fn item_name(item: usize) -> String {
    format!("item-{item}")
}
fn suite_name(suite: usize) -> String {
    format!("suite-{suite}")
}
fn suite_of(item: usize) -> usize {
    item % SUITES
}
fn suite_file(suite: usize) -> usize {
    SOURCES + suite
}
fn coarse(suite: usize) -> [usize; 2] {
    [suite, SOURCES + SUITES + suite]
}

#[derive(Serialize)]
struct Project {
    live: BTreeSet<usize>,
    needs: [BTreeSet<usize>; ITEMS],
    structural: BTreeSet<usize>,
    changes: Vec<usize>,
    unknown_full: bool,
    cached: BTreeMap<usize, u8>,
}

impl Default for Project {
    fn default() -> Self {
        let mut needs = std::array::from_fn(|_| BTreeSet::new());
        needs[0].insert(2);
        needs[2].insert(1);
        Self {
            live: BTreeSet::from([0, 1, 2, 3]),
            needs,
            structural: BTreeSet::from([CONFIG]),
            changes: Vec::new(),
            unknown_full: true,
            cached: BTreeMap::new(),
        }
    }
}

impl Project {
    fn edit(&mut self, action: &Action) {
        match *action {
            Action::Edit { path } => self.changes.push(path),
            Action::Discover { item } => {
                self.live.insert(item);
            }
            Action::Prerequisite {
                item,
                needs,
                enabled: true,
            } => {
                self.needs[item].insert(needs);
            }
            Action::Prerequisite {
                item,
                needs,
                enabled: false,
            } => {
                self.needs[item].remove(&needs);
            }
            Action::Structural {
                path,
                enabled: true,
            } => {
                self.structural.insert(path);
            }
            Action::Structural {
                path,
                enabled: false,
            } => {
                self.structural.remove(&path);
            }
            Action::UnknownPolicy { full } => self.unknown_full = full,
            Action::Run { .. } => {}
        }
    }

    fn record(&mut self, executed: &[usize], run: &Run, verified: bool) {
        self.cached
            .extend(executed.iter().map(|&id| (id, run.outcome(id))));
        if verified {
            self.changes.clear();
        }
    }
}

#[derive(Clone, Debug, Default, Deserialize, PartialEq, Serialize)]
struct Evidence {
    collection: BTreeSet<usize>,
    tests: BTreeMap<usize, BTreeSet<usize>>,
}

#[derive(Default, Serialize)]
pub struct Model {
    project: Project,
    evidence: [Evidence; SUITES],
}

pub struct App {
    project: Project,
    evidence: [FileEvidence; SUITES],
}

impl Default for App {
    fn default() -> Self {
        Self {
            project: Project::default(),
            evidence: std::array::from_fn(|_| FileEvidence {
                collection: Vec::new(),
                tests: Vec::new(),
            }),
        }
    }
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
enum Plan {
    Structural {
        path: String,
        reason: String,
    },
    Unknown {
        path: String,
    },
    Only {
        items: Vec<String>,
        groups: Vec<String>,
    },
}

impl Plan {
    fn selected(&self, id: usize) -> (bool, bool) {
        match self {
            Self::Only { items, groups } => (
                items.contains(&item_name(id)),
                groups.contains(&suite_name(suite_of(id))),
            ),
            Self::Structural { .. } | Self::Unknown { .. } => (true, true),
        }
    }
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
struct RunView {
    executed: Vec<usize>,
    missed: Vec<String>,
    issues: Vec<String>,
    verified: bool,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
pub struct Observation {
    selection: Plan,
    must_run: Vec<usize>,
    evidence: [Evidence; SUITES],
    run: Option<RunView>,
}

impl Model {
    fn select(&self) -> (Plan, Vec<usize>) {
        let p = &self.project;
        for &path in &p.changes {
            let full = if p.structural.contains(&path) {
                Plan::Structural {
                    path: FILES[path].to_owned(),
                    reason: STRUCTURAL_REASON.to_owned(),
                }
            } else if p.unknown_full && path >= CONFIG {
                Plan::Unknown {
                    path: FILES[path].to_owned(),
                }
            } else {
                continue;
            };
            return (full, p.live.iter().copied().collect());
        }
        let changes: BTreeSet<_> = p.changes.iter().copied().collect();
        let groups: BTreeSet<_> = (0..SUITES)
            .filter(|&suite| {
                changes.contains(&suite_file(suite))
                    || coarse(suite).into_iter().any(|path| {
                        changes.contains(&path)
                            && (suite == 1
                                || self.evidence[suite]
                                    .tests
                                    .values()
                                    .all(|deps| !deps.contains(&path)))
                    })
            })
            .collect();
        let mut items: BTreeSet<_> = p
            .live
            .iter()
            .copied()
            .filter(|&id| {
                let suite = suite_of(id);
                p.cached.get(&id).is_none_or(|&state| state == STATE_FAILED)
                    || groups.contains(&suite)
                    || self.evidence[suite]
                        .tests
                        .get(&id)
                        .is_none_or(|deps| !deps.is_disjoint(&changes))
            })
            .collect();
        loop {
            let mut closed = items.clone();
            for &id in &items {
                closed.extend(&p.needs[id]);
            }
            if closed == items {
                break;
            }
            items = closed;
        }
        (
            Plan::Only {
                items: items.iter().copied().map(item_name).collect(),
                groups: groups.into_iter().map(suite_name).collect(),
            },
            items.into_iter().collect(),
        )
    }

    fn execute(&mut self, run: &Run, selected: Vec<usize>) -> RunView {
        let planned = if run.full {
            self.project.live.iter().copied().collect()
        } else {
            selected
        };
        let executed = run.actual(&planned);
        for (suite, evidence) in self.evidence.iter_mut().enumerate() {
            let ids: Vec<_> = executed
                .iter()
                .copied()
                .filter(|&id| suite_of(id) == suite)
                .collect();
            if run.full {
                *evidence = Evidence::default();
            }
            evidence.collection.extend(run.collection(suite, &ids));
            for id in ids {
                evidence.tests.insert(id, BTreeSet::from(run.body(id)));
            }
            for deps in evidence.tests.values_mut() {
                deps.extend(&evidence.collection);
            }
        }
        let missed: Vec<_> = planned
            .into_iter()
            .filter(|id| !executed.contains(id))
            .map(item_name)
            .collect();
        let issues: Vec<_> = [
            (!missed.is_empty(), "SelectionMiss"),
            (
                run.fault == GuardFault::Selective,
                "IncompleteSelectiveGraph",
            ),
            (run.fault == GuardFault::Full, "IncompleteFullGraph"),
            (run.fault == GuardFault::Outcome, "OutcomeMismatch"),
            (run.fault == GuardFault::Dependency, "DependencyMismatch"),
            (
                run.coverage_checked && run.fault == GuardFault::Coverage,
                "CoverageMismatch",
            ),
        ]
        .into_iter()
        .filter(|(present, _)| *present)
        .map(|(_, issue)| issue.to_owned())
        .collect();
        let verified = issues.is_empty();
        self.project.record(&executed, run, verified);
        RunView {
            executed,
            missed,
            issues,
            verified,
        }
    }
}

impl App {
    fn select(&self) -> Result<(Plan, Vec<usize>), Failure> {
        let p = &self.project;
        let groups = (0..SUITES)
            .map(|suite| SelectionGroup {
                key: suite_name(suite),
                file: Some(FILES[suite_file(suite)].to_owned()),
                coarse: coarse(suite).map(|path| FILES[path].to_owned()).to_vec(),
                exact: suite != 1,
                rerun: false,
            })
            .collect();
        let items = p
            .live
            .iter()
            .map(|&id| {
                let suite = suite_of(id);
                let edge = self.evidence[suite].tests.iter().find(|edge| edge.id == id);
                SelectionItem {
                    id: item_name(id),
                    group: suite_name(suite),
                    deps: edge
                        .into_iter()
                        .flat_map(|edge| &edge.deps)
                        .map(|&path| FILES[path].to_owned())
                        .collect(),
                    needs: p.needs[id].iter().copied().map(item_name).collect(),
                    rerun: edge.is_none()
                        || p.cached.get(&id).is_none_or(|&state| state == STATE_FAILED),
                }
            })
            .collect();
        let plan = match select(&SelectionProblem {
            items,
            groups,
            known: FILES[..SOURCES]
                .iter()
                .map(|path| (*path).to_owned())
                .collect(),
            structural: p
                .structural
                .iter()
                .map(|&path| (FILES[path].to_owned(), STRUCTURAL_REASON.to_owned()))
                .collect(),
            on_unknown: if p.unknown_full {
                OnUnknown::Full
            } else {
                OnUnknown::Ignore
            },
            changes: p
                .changes
                .iter()
                .map(|&path| FILES[path].to_owned())
                .collect(),
        }) {
            Selection::Only { items, groups, .. } => Plan::Only { items, groups },
            Selection::Full {
                cause: FullCause::Structural { path, reason },
            } => Plan::Structural { path, reason },
            Selection::Full {
                cause: FullCause::Unknown { path },
            } => Plan::Unknown { path },
        };
        let mut scheduled = Vec::new();
        for &id in &p.live {
            let state = p.cached.get(&id).copied().unwrap_or(STATE_PASSED);
            let (item, group) = plan.selected(id);
            let run = must_run(state, item, group);
            expect_eq!("replay-duality", replayable(state, item, group), !run);
            if run {
                scheduled.push(id);
            }
        }
        Ok((plan, scheduled))
    }

    fn execute(&mut self, run: &Run, selected: Vec<usize>) -> Result<RunView, Failure> {
        let planned = if run.full {
            self.project.live.iter().copied().collect()
        } else {
            selected
        };
        let executed = run.actual(&planned);
        for (suite, evidence) in self.evidence.iter_mut().enumerate() {
            let ids: Vec<_> = executed
                .iter()
                .copied()
                .filter(|&id| suite_of(id) == suite)
                .collect();
            let collection = run.collection(suite, &ids);
            let edges: Vec<_> = ids
                .iter()
                .map(|&id| TestEdge {
                    id,
                    deps: run.body(id).to_vec(),
                })
                .collect();
            if run.full {
                *evidence = update_full(collection, &edges);
            } else if !edges.is_empty() {
                *evidence = update_partial(evidence, &collection, &edges);
            }
        }
        let guards = run.guards();
        let Verdict {
            missed,
            issues,
            verified,
        } = compute_verdict(&VerdictInput {
            expected: planned.into_iter().map(item_name).collect(),
            executed: executed.iter().copied().map(item_name).collect(),
            guards,
        });
        let scalar = verdict_verified(
            missed.len() as u64,
            guards.selective_complete,
            guards.full_complete,
            guards.outcomes_equal,
            guards.dependencies_equal,
            guards.coverage_checked,
            guards.coverage_equal,
        );
        expect_eq!("scalar-verdict", verified, scalar);
        self.project.record(&executed, run, verified);
        Ok(RunView {
            executed,
            missed,
            issues: issues.into_iter().map(issue_name).collect(),
            verified,
        })
    }
}

fn issue_name(issue: VerdictIssue) -> String {
    format!("{issue:?}")
}

impl Lifecycle for SelectionUpdate {
    const ID: &str = "selection_update_lifecycle";
    const DESCRIPTION: &str = "Evolve a project graph and compare full and selective runs against independent selection and evidence models";
    type Action = Action;
    type Model = Model;
    type App = App;
    type Observation = Observation;

    fn choices(model: &Model) -> Vec<Choice<Action>> {
        let live = || g::element(&model.project.live);
        let flag = g::boolean;
        let mut choices = vec![
            generated("edit", [("path", g::element(0..FILES.len()))]).weight(5),
            generated(
                "prerequisite",
                [("item", live()), ("needs", live()), ("enabled", flag())],
            ),
            generated(
                "structural",
                [
                    ("path", g::element([0, CONFIG, CONFIG + 1])),
                    ("enabled", flag()),
                ],
            ),
            generated("unknown_policy", [("full", flag())]),
            generated(
                "run",
                [
                    (
                        "full",
                        g::frequency([(2, g::constant(true)), (3, g::constant(false))]),
                    ),
                    ("shift", g::element(0..SOURCES)),
                    ("collection", g::option(g::element(0..SOURCES))),
                    ("marked", live()),
                    (
                        "outcome",
                        g::element([STATE_PASSED, STATE_FAILED, STATE_SKIPPED]),
                    ),
                    (
                        "omit",
                        g::frequency([(5, g::constant(None::<usize>)), (1, live())]),
                    ),
                    (
                        "fault",
                        g::frequency([
                            (6, g::constant(GuardFault::None)),
                            (
                                1,
                                g::element([
                                    GuardFault::Selective,
                                    GuardFault::Full,
                                    GuardFault::Outcome,
                                    GuardFault::Dependency,
                                    GuardFault::Coverage,
                                ]),
                            ),
                        ]),
                    ),
                    ("coverage_checked", flag()),
                ],
            )
            .weight(6),
        ];
        if model.project.live.len() < ITEMS {
            choices.push(generated(
                "discover",
                [(
                    "item",
                    g::element((0..ITEMS).filter(|id| !model.project.live.contains(id))),
                )],
            ));
        }
        choices
    }

    fn advance(model: &mut Model, action: Action) -> Observation {
        model.project.edit(&action);
        let run = if let Action::Run { run } = action {
            Some(model.execute(&run, model.select().1))
        } else {
            None
        };
        let (selection, must_run) = model.select();
        Observation {
            selection,
            must_run,
            evidence: model.evidence.clone(),
            run,
        }
    }

    fn apply(app: &mut App, action: Action) -> Result<Observation, Failure> {
        let before = app.select()?;
        app.project.edit(&action);
        let run = if let Action::Run { run } = &action {
            Some(app.execute(run, before.1.clone())?)
        } else {
            None
        };
        let (selection, must_run) = app.select()?;
        if matches!(action, Action::Edit { .. }) {
            expect_eq!(
                "monotone-items",
                before.1.iter().all(|id| must_run.contains(id)),
                true
            );
            if let (Plan::Only { groups: before, .. }, Plan::Only { groups: after, .. }) =
                (&before.0, &selection)
            {
                expect_eq!(
                    "monotone-groups",
                    before.iter().all(|id| after.contains(id)),
                    true
                );
            }
        }
        let evidence = std::array::from_fn(|suite| {
            let file = &app.evidence[suite];
            Evidence {
                collection: file.collection.iter().copied().collect(),
                tests: file
                    .tests
                    .iter()
                    .map(|edge| (edge.id, edge.deps.iter().copied().collect()))
                    .collect(),
            }
        });
        for (file, view) in app.evidence.iter().zip(&evidence) {
            expect_eq!("unique-evidence-items", file.tests.len(), view.tests.len());
        }
        Ok(Observation {
            selection,
            must_run,
            evidence,
            run,
        })
    }
}
