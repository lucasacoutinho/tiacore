use crate::lifecycle::{generated, Lifecycle};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet, HashSet};
use tear_host::{expect_eq, g, Choice, Failure};
use tiacore_core::retention::{prune_candidates, ArchiveFile, RetentionPolicy};

const GRACE_MS: u64 = 600_000;
const START_MS: u64 = 2 * GRACE_MS;

pub struct Retention;

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Advance { millis: u64 },
    Add { age: u64 },
    Touch { id: usize },
    Protect { id: usize, shield: bool },
    Prune { keep: u64, max_age: Option<u64> },
}

#[derive(Serialize)]
pub struct Model {
    now: u64,
    next: usize,
    modified: BTreeMap<usize, u64>,
    references: BTreeSet<usize>,
}

impl Default for Model {
    fn default() -> Self {
        Self {
            now: START_MS,
            next: 0,
            modified: BTreeMap::new(),
            references: BTreeSet::new(),
        }
    }
}

pub struct App {
    now: f64,
    next: usize,
    archives: Vec<ArchiveFile>,
    references: HashSet<String>,
}

impl Default for App {
    fn default() -> Self {
        Self {
            now: START_MS as f64,
            next: 0,
            archives: Vec::new(),
            references: HashSet::new(),
        }
    }
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
pub struct Observation {
    now_ms: f64,
    deleted: Vec<String>,
    archives: Vec<(String, f64)>,
    references: BTreeSet<String>,
}

fn key(id: usize) -> String {
    format!("tiacore-{id:024x}.zip")
}

impl Model {
    fn prune(&mut self, keep: u64, max_age: Option<u64>) -> Vec<usize> {
        let order = |id| (std::cmp::Reverse(self.modified[&id]), id);
        let mut deleted: Vec<_> = self
            .modified
            .iter()
            .filter_map(|(&id, &modified)| {
                let age = self.now - modified;
                let outranking = self
                    .modified
                    .keys()
                    .filter(|&&other| order(other) < order(id))
                    .count() as u64;
                (age >= GRACE_MS
                    && !self.references.contains(&id)
                    && (outranking >= keep || max_age.is_some_and(|limit| age > limit)))
                .then_some(id)
            })
            .collect();
        deleted.sort_by_key(|&id| order(id));
        for id in &deleted {
            self.modified.remove(id);
        }
        deleted
    }
}

impl App {
    fn prune(&mut self, keep: u64, max_age: Option<u64>) -> Result<Vec<String>, Failure> {
        let policy = RetentionPolicy {
            keep,
            max_age_ms: max_age.map(|age| age as f64),
        };
        let mut deleted = Vec::new();
        for archive in prune_candidates(&self.archives, policy, self.now, &self.references) {
            expect_eq!(
                "grace-protection",
                self.now - archive.modified_ms >= GRACE_MS as f64,
                true
            );
            expect_eq!(
                "reference-protection",
                self.references.contains(&archive.key),
                false
            );
            deleted.push(archive.key.clone());
        }
        let deleted_keys: HashSet<_> = deleted.iter().collect();
        self.archives
            .retain(|archive| !deleted_keys.contains(&archive.key));
        let aged_unreferenced = self
            .archives
            .iter()
            .filter(|archive| {
                self.now - archive.modified_ms >= GRACE_MS as f64
                    && !self.references.contains(&archive.key)
            })
            .count() as u64;
        expect_eq!("retention-bound", aged_unreferenced <= keep, true);
        Ok(deleted)
    }
}

impl Lifecycle for Retention {
    const ID: &str = "retention_policy_lifecycle";
    const DESCRIPTION: &str = "Prune an evolving archive store using a simulated clock, retention limits and reference shields";
    type Action = Action;
    type Model = Model;
    type App = App;
    type Observation = Observation;

    fn choices(model: &Model) -> Vec<Choice<Action>> {
        let mut choices = vec![
            generated(
                "advance",
                [(
                    "millis",
                    g::element([1, GRACE_MS - 1, GRACE_MS, GRACE_MS + 1]),
                )],
            )
            .weight(2),
            generated(
                "add",
                [(
                    "age",
                    g::element([0, 0, GRACE_MS - 1, GRACE_MS, GRACE_MS + 1]),
                )],
            )
            .weight(4),
            generated(
                "prune",
                [
                    ("keep", g::int(0, 5)),
                    (
                        "max_age",
                        g::option(g::element([GRACE_MS - 1, GRACE_MS, 2 * GRACE_MS])),
                    ),
                ],
            )
            .weight(2),
        ];
        if !model.modified.is_empty() {
            let id = || g::element(model.modified.keys());
            choices.extend([
                generated("touch", [("id", id())]),
                generated("protect", [("id", id()), ("shield", g::boolean())]).weight(2),
            ]);
        }
        choices
    }

    fn advance(model: &mut Model, action: Action) -> Observation {
        let mut deleted = Vec::new();
        match action {
            Action::Advance { millis } => model.now += millis,
            Action::Add { age } => {
                model.modified.insert(model.next, model.now - age);
                model.next += 1;
            }
            Action::Touch { id } => {
                model.modified.insert(id, model.now);
            }
            Action::Protect { id, shield: true } => {
                model.references.insert(id);
            }
            Action::Protect { id, shield: false } => {
                model.references.remove(&id);
            }
            Action::Prune { keep, max_age } => deleted = model.prune(keep, max_age),
        }
        Observation {
            now_ms: model.now as f64,
            deleted: deleted.into_iter().map(key).collect(),
            archives: model
                .modified
                .iter()
                .map(|(&id, &time)| (key(id), time as f64))
                .collect(),
            references: model.references.iter().copied().map(key).collect(),
        }
    }

    fn apply(app: &mut App, action: Action) -> Result<Observation, Failure> {
        let mut deleted = Vec::new();
        match action {
            Action::Advance { millis } => app.now += millis as f64,
            Action::Add { age } => {
                app.archives.push(ArchiveFile {
                    key: key(app.next),
                    modified_ms: app.now - age as f64,
                });
                app.next += 1;
            }
            Action::Touch { id } => {
                let key = key(id);
                let archive = app
                    .archives
                    .iter_mut()
                    .find(|archive| archive.key == key)
                    .ok_or_else(|| Failure::assert("touch", format!("archive {key} is absent")))?;
                archive.modified_ms = app.now;
            }
            Action::Protect { id, shield: true } => {
                app.references.insert(key(id));
            }
            Action::Protect { id, shield: false } => {
                app.references.remove(&key(id));
            }
            Action::Prune { keep, max_age } => deleted = app.prune(keep, max_age)?,
        }
        Ok(Observation {
            now_ms: app.now,
            deleted,
            archives: app
                .archives
                .iter()
                .map(|archive| (archive.key.clone(), archive.modified_ms))
                .collect(),
            references: app.references.iter().cloned().collect(),
        })
    }
}
