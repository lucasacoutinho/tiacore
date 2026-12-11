use std::{
    collections::BTreeMap,
    fs::{self, File},
    path::Path,
    time::UNIX_EPOCH,
};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tear_host::{expect_eq, g, Choice, Failure};
use tempfile::TempDir;
use tiacore_store::{
    lock::lock_path,
    state_files::{objects_path, read_manifest, state_path, NO_GRAPH},
    FileGraphStore, MemoryGraphStore,
};
use tiacore_wire::{
    canonical::sha256_hex,
    ports::{GraphCommitResult, GraphStore, StoredGraph},
    runtime_graph::{CachedTestState::*, TiaRuntimeGraph},
};

use crate::{
    graph_fixture::{cache_path, checked, graph, offer, result, timestamp},
    lifecycle::{generated, Lifecycle},
};

pub struct StoreCommit;

#[derive(Deserialize, Serialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Action {
    Replace {
        value: u64,
    },
    Update {
        slot: usize,
        duration: u64,
    },
    Race {
        slot: usize,
        mode: Race,
        duration: u64,
    },
    Reclaim {
        owner: Owner,
        value: u64,
    },
    Damage {
        target: Damage,
    },
    Recover,
    Purge,
}

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Race {
    Disjoint,
    Conflict,
    Duration,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    Expired,
    Unreadable,
}

#[derive(Deserialize, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Damage {
    Manifest,
    Segment,
}

#[derive(Default, Serialize)]
pub struct Model {
    revision: u64,
    graph: Option<TiaRuntimeGraph>,
    damaged: bool,
}

pub struct App {
    dir: TempDir,
    memory: MemoryGraphStore,
    file: FileGraphStore,
    revision: u64,
}

impl Default for App {
    fn default() -> Self {
        Self {
            dir: tempfile::tempdir().expect("create store trial directory"),
            memory: MemoryGraphStore::new(),
            file: FileGraphStore::new(),
            revision: 0,
        }
    }
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
pub struct Observation {
    effect: Effect,
    memory: Option<TiaRuntimeGraph>,
    file: Option<TiaRuntimeGraph>,
}

#[derive(Debug, Deserialize, PartialEq, Serialize)]
#[serde(rename_all = "snake_case")]
enum Effect {
    Committed,
    Merged,
    Conflict,
    Damaged,
    Purged,
}

const TESTS: [&str; 3] = ["a", "b", "c"];

fn disjoint_state(
    state: tiacore_wire::runtime_graph::CachedTestState,
) -> tiacore_wire::runtime_graph::CachedTestState {
    if state == Skipped {
        Failed
    } else {
        Skipped
    }
}

fn replacement(revision: u64, value: u64) -> TiaRuntimeGraph {
    let mut graph = graph(
        format!("revision-{revision}"),
        format!("fp-{value}"),
        revision,
    );
    for id in TESTS {
        graph.results.insert(id.into(), result(id, Passed, value));
    }
    let extra = format!("revision-{revision}");
    graph
        .results
        .insert(extra.clone(), result(&extra, Passed, value));
    graph
}

fn update(
    mut graph: TiaRuntimeGraph,
    revision: u64,
    slot: usize,
    duration: u64,
) -> TiaRuntimeGraph {
    let id = TESTS[slot];
    graph
        .results
        .insert(id.into(), result(id, Passed, duration));
    graph.updated_at = timestamp(revision);
    graph
}

impl App {
    fn read(&self) -> Result<StoredGraph, Failure> {
        let memory = self.memory.read("cache");
        let file = self.file.read(cache_path(self.dir.path()));
        expect_eq!("store snapshot and digest", file, memory);
        Ok(memory)
    }

    fn commit(
        &self,
        expected: &StoredGraph,
        graph: TiaRuntimeGraph,
    ) -> Result<GraphCommitResult, Failure> {
        let offer = offer(expected, graph);
        let memory = checked("memory commit", self.memory.commit("cache", offer.clone()))?;
        let file = checked(
            "file commit",
            self.file.commit(cache_path(self.dir.path()), offer),
        )?;
        expect_eq!("store commit reply", file, memory);
        let _ = self.read()?;
        Ok(memory)
    }

    fn write(&self, graph: TiaRuntimeGraph) -> Result<Effect, Failure> {
        let expected = self.read()?;
        let reply = self.commit(&expected, graph.clone())?;
        expect_eq!(
            "single writer",
            reply,
            GraphCommitResult::Committed { graph }
        );
        Ok(Effect::Committed)
    }

    fn race(&self, slot: usize, mode: Race, duration: u64) -> Result<Effect, Failure> {
        let base = self.read()?;
        let original = base.graph.as_ref().expect("race starts with a graph");
        let id = TESTS[slot];
        let mut first = original.clone();
        let new_state = match original.results[id].state {
            Passed => Failed,
            Failed | Skipped => Passed,
        };
        first
            .results
            .insert(id.into(), result(id, new_state, duration));
        first.updated_at = timestamp(self.revision - 1);
        let reply = self.commit(&base, first.clone())?;
        expect_eq!(
            "first writer",
            reply,
            GraphCommitResult::Committed { graph: first }
        );

        let before = self.read()?;
        let manifest = state_path(self.dir.path());
        let manifest_before = checked("read manifest", fs::read(&manifest))?;
        let objects_before = self.objects()?;
        let mut second = original.clone();
        second.updated_at = timestamp(self.revision);
        match mode {
            Race::Disjoint => {
                let other = TESTS[(slot + 1) % TESTS.len()];
                let state = disjoint_state(original.results[other].state);
                second
                    .results
                    .insert(other.into(), result(other, state, duration));
            }
            Race::Conflict => {
                let state = disjoint_state(original.results[id].state);
                second
                    .results
                    .insert(id.into(), result(id, state, duration + 1));
            }
            Race::Duration => {
                second.results.get_mut(id).unwrap().duration = Some((duration + 1) as f64)
            }
        }
        match self.commit(&base, second)? {
            GraphCommitResult::Merged { graph } => {
                expect_eq!("merged graph persisted", self.read()?.graph, Some(graph));
                Ok(Effect::Merged)
            }
            GraphCommitResult::Conflict { graph } => {
                expect_eq!("conflict reply", graph, before.graph);
                expect_eq!("conflict preserves snapshot", self.read()?, before);
                expect_eq!(
                    "conflict preserves manifest",
                    checked("read manifest", fs::read(manifest))?,
                    manifest_before
                );
                expect_eq!(
                    "conflict preserves objects",
                    self.objects()?,
                    objects_before
                );
                Ok(Effect::Conflict)
            }
            GraphCommitResult::Committed { .. } => Err(Failure::assert(
                "stale writer",
                "stale snapshot was accepted as current",
            )),
        }
    }

    fn objects(&self) -> Result<BTreeMap<String, String>, Failure> {
        let mut objects = BTreeMap::new();
        let dir = objects_path(self.dir.path());
        if dir.is_dir() {
            for entry in checked("list store objects", fs::read_dir(dir))? {
                let entry = checked("read object entry", entry)?;
                let digest = sha256_hex(&checked("read object", fs::read(entry.path()))?);
                let name = entry.file_name().to_string_lossy().into_owned();
                expect_eq!("content-addressed object", name, format!("{digest}.json"));
                objects.insert(name, digest);
            }
        }
        Ok(objects)
    }

    fn reclaim(&self, owner: Owner, value: u64) -> Result<Effect, Failure> {
        let path = lock_path(self.dir.path());
        checked("create stale lock", fs::create_dir(&path))?;
        let owner_path = path.join("owner.json");
        match owner {
            Owner::Expired => checked(
                "write expired lock owner",
                fs::write(
                    owner_path,
                    json!({
                        "createdAt": 0, "hostname": "tear-remote", "pid": 1, "token": "expired"
                    })
                    .to_string(),
                ),
            )?,
            Owner::Unreadable => {
                checked("create unreadable owner", fs::create_dir(owner_path))?;
                let lock = checked("open lock directory", File::open(&path))?;
                checked("age unreadable owner", lock.set_modified(UNIX_EPOCH))?;
            }
        }
        let effect = self.write(replacement(self.revision, value))?;
        for entry in checked("list store cache", fs::read_dir(self.dir.path()))? {
            let entry = checked("read cache entry", entry)?;
            expect_eq!(
                "lock directories removed",
                entry
                    .file_name()
                    .to_string_lossy()
                    .starts_with("state.lock"),
                false
            );
        }
        Ok(effect)
    }

    fn damage(&self, target: Damage) -> Result<Effect, Failure> {
        let before = self.read()?;
        let dir = self.dir.path();
        match target {
            Damage::Manifest => {
                checked("truncate manifest", File::create(state_path(dir)))?;
            }
            Damage::Segment => {
                let object = result_object(dir)?;
                let mut body = checked("read segment", fs::read(&object))?;
                body[0] ^= 1;
                checked("damage segment", fs::write(&object, body))?;
            }
        };
        expect_eq!(
            "disk corruption is a cache miss",
            self.file.read(cache_path(dir)),
            NO_GRAPH
        );
        expect_eq!(
            "corruption leaves memory intact",
            self.memory.read("cache"),
            before
        );
        Ok(Effect::Damaged)
    }

    fn recover(&self) -> Result<Effect, Failure> {
        let base = self.memory.read("cache");
        let file = self.file.read(cache_path(self.dir.path()));
        expect_eq!("recovery starts at a cache miss", file, NO_GRAPH);
        let mut graph = base
            .graph
            .clone()
            .expect("memory retains the last good graph");
        graph.updated_at = timestamp(self.revision);
        let expected = GraphCommitResult::Committed {
            graph: graph.clone(),
        };
        let memory = checked(
            "recover memory",
            self.memory.commit("cache", offer(&base, graph.clone())),
        )?;
        let file = checked(
            "recover file",
            self.file
                .commit(cache_path(self.dir.path()), offer(&file, graph)),
        )?;
        expect_eq!("memory recovery result", memory, expected);
        expect_eq!("file recovery result", file, expected);
        let _ = self.objects()?;
        Ok(Effect::Committed)
    }

    fn purge(&self) -> Result<Effect, Failure> {
        let before = self.objects()?;
        let dir = self.dir.path();
        checked("purge memory", self.memory.purge("cache"))?;
        checked("purge file", self.file.purge(cache_path(dir)))?;
        expect_eq!("purge removed manifest", state_path(dir).exists(), false);
        expect_eq!("purge preserves object contents", self.objects()?, before);
        expect_eq!("empty after purge", self.read()?, NO_GRAPH);
        Ok(Effect::Purged)
    }
}

fn result_object(dir: &Path) -> Result<std::path::PathBuf, Failure> {
    let manifest =
        read_manifest(dir).ok_or_else(|| Failure::assert("damage segment", "missing manifest"))?;
    let segment = manifest
        .references("results")
        .and_then(|segments| segments.first())
        .ok_or_else(|| Failure::assert("damage segment", "missing results segment"))?;
    Ok(objects_path(dir).join(format!("{}.json", segment.sha256)))
}

impl Lifecycle for StoreCommit {
    const ID: &str = "store_commit_lifecycle";
    const DESCRIPTION: &str = "Compare file and memory graph commits under overwrite, stale writers, lock reclaim, corruption and purge";
    type Action = Action;
    type Model = Model;
    type App = App;
    type Observation = Observation;

    fn choices(model: &Model) -> Vec<Choice<Action>> {
        if model.damaged {
            return vec![generated("recover", [])];
        }
        let value = || ("value", g::int(1, 20));
        let slot = || ("slot", g::int(0, 2));
        let duration = || ("duration", g::int(21, 99));
        let mut choices = vec![
            generated("replace", [value()]).weight(2),
            generated(
                "reclaim",
                [("owner", g::element(["expired", "unreadable"])), value()],
            ),
        ];
        if model.graph.is_some() {
            choices.extend([
                generated("update", [slot(), duration()]).weight(3),
                generated(
                    "race",
                    [
                        slot(),
                        duration(),
                        ("mode", g::element(["disjoint", "conflict", "duration"])),
                    ],
                )
                .weight(5),
                generated("damage", [("target", g::element(["manifest", "segment"]))]).weight(2),
                generated("purge", []),
            ]);
        }
        choices
    }

    fn advance(model: &mut Model, action: Action) -> Observation {
        model.revision += 2;
        let revision = model.revision;
        let effect = match action {
            Action::Replace { value } | Action::Reclaim { value, .. } => {
                model.graph = Some(replacement(revision, value));
                Effect::Committed
            }
            Action::Update { slot, duration } => {
                model.graph = model
                    .graph
                    .take()
                    .map(|graph| update(graph, revision, slot, duration));
                Effect::Committed
            }
            Action::Race {
                slot,
                mode,
                duration,
            } => {
                let graph = model.graph.as_mut().unwrap();
                let id = TESTS[slot];
                let state = if graph.results[id].state == Passed {
                    Failed
                } else {
                    Passed
                };
                graph.results.insert(id.into(), result(id, state, duration));
                graph.updated_at = timestamp(revision - 1);
                match mode {
                    Race::Conflict => Effect::Conflict,
                    Race::Disjoint | Race::Duration => {
                        if matches!(mode, Race::Disjoint) {
                            let other = TESTS[(slot + 1) % TESTS.len()];
                            let state = disjoint_state(graph.results[other].state);
                            graph
                                .results
                                .insert(other.into(), result(other, state, duration));
                        }
                        graph.updated_at = timestamp(revision);
                        Effect::Merged
                    }
                }
            }
            Action::Damage { .. } => {
                model.damaged = true;
                Effect::Damaged
            }
            Action::Recover => {
                model.damaged = false;
                model.graph.as_mut().unwrap().updated_at = timestamp(revision);
                Effect::Committed
            }
            Action::Purge => {
                model.graph = None;
                Effect::Purged
            }
        };
        Observation {
            effect,
            memory: model.graph.clone(),
            file: if model.damaged {
                None
            } else {
                model.graph.clone()
            },
        }
    }

    fn apply(app: &mut App, action: Action) -> Result<Observation, Failure> {
        app.revision += 2;
        let effect = match action {
            Action::Replace { value } => app.write(replacement(app.revision, value))?,
            Action::Update { slot, duration } => {
                let graph = app.read()?.graph.expect("update starts with a graph");
                app.write(update(graph, app.revision, slot, duration))?
            }
            Action::Race {
                slot,
                mode,
                duration,
            } => app.race(slot, mode, duration)?,
            Action::Reclaim { owner, value } => app.reclaim(owner, value)?,
            Action::Damage { target } => app.damage(target)?,
            Action::Recover => app.recover()?,
            Action::Purge => app.purge()?,
        };
        let memory = app.memory.read("cache");
        let file = app.file.read(cache_path(app.dir.path()));
        if effect != Effect::Damaged {
            expect_eq!("store snapshot and digest", file, memory);
        }
        Ok(Observation {
            effect,
            memory: memory.graph,
            file: file.graph,
        })
    }
}
