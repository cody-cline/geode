//! The computer both agree by: what it has, and who is playing.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use tokio::sync::watch;

use super::apply::{self, Arrived};
use super::index::{self, may_travel, Index};
use super::plan::Change;
use super::wire::{Apply, Done, Files, List, Listed, Playing, Turn, Who, IS_THERE, WAITS};
use super::{lock, App, InstanceSync, Peer, Role, State, SyncStatus};
use crate::error::{Error, Result};
use crate::manage::door::{self, Door, Kind};
use crate::paths::Paths;

/// The devices that are to have the same instances.
pub fn allowed(door: &Door) -> Vec<door::Device> {
    let kept = door.kept();
    let on = kept.enabled;
    kept.devices.into_iter().filter(|device| on && device.instances).collect()
}

/// What `sync/hub.json` holds.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Kept {
    /// See [`List::store`].
    store: String,
    /// Which device plays an instance, or did and has not handed in what changed.
    turns: BTreeMap<String, Held>,
    deleted: BTreeSet<String>,
    /// What each device had of each instance when it was last the same on both.
    steps: BTreeMap<String, BTreeMap<String, Step>>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Held {
    device: String,
    name: String,
    since: DateTime<Utc>,
}

#[derive(Clone, PartialEq, Serialize, Deserialize)]
struct Step {
    stamp: String,
    at: DateTime<Utc>,
}

pub struct Hub {
    paths: Paths,
    kept: Mutex<Kept>,
    /// One change to the file at a time.
    file: tokio::sync::Mutex<()>,
    /// Every instance as it was last looked at.
    listed: Mutex<Option<Vec<Listed>>>,
    /// One look at a time.
    looking: tokio::sync::Mutex<()>,
    /// See [`List::rev`].
    rev: watch::Sender<u64>,
    /// When each device last asked for anything.
    heard: Mutex<HashMap<String, Instant>>,
    /// The games started here, and when.
    here: Mutex<HashMap<String, DateTime<Utc>>>,
    /// The instances a device is sending or fetching files of.
    copying: Arc<Mutex<Vec<(String, String)>>>,
}

/// Files of an instance being on their way, for as long as this is kept.
pub struct Copying {
    all: Arc<Mutex<Vec<(String, String)>>>,
    this: (String, String),
}

impl Drop for Copying {
    fn drop(&mut self) {
        let mut all = lock(&self.all);
        if let Some(at) = all.iter().position(|other| *other == self.this) {
            all.swap_remove(at);
        }
    }
}

/// Why a device does not get what it asked for.
pub enum No {
    /// Not now. It looks again, and asks for something else.
    Later(String),
    Never(Error),
}

impl From<Error> for No {
    fn from(e: Error) -> Self {
        Self::Never(e)
    }
}

fn changed_meanwhile() -> No {
    No::Later("this instance was changed meanwhile".into())
}

impl Hub {
    pub fn open(paths: &Paths) -> Self {
        let mut kept: Kept = super::kept_in(&file(paths));
        if kept.store.is_empty() {
            kept.store = uuid::Uuid::new_v4().to_string();
        }
        Self {
            paths: paths.clone(),
            kept: Mutex::new(kept),
            file: Default::default(),
            listed: Default::default(),
            looking: Default::default(),
            // Later than any the last Geode here gave out.
            rev: watch::Sender::new(Utc::now().timestamp_millis() as u64),
            heard: Default::default(),
            here: Default::default(),
            copying: Default::default(),
        }
    }

    /// Change what is written down, and have it on the disk before this returns.
    async fn keep(&self, change: impl FnOnce(&mut Kept)) -> Result<()> {
        let _one = self.file.lock().await;
        let mut now = lock(&self.kept).clone();
        change(&mut now);
        if now == *lock(&self.kept) && file(&self.paths).exists() {
            return Ok(());
        }
        super::write(&file(&self.paths), &now).await?;
        *lock(&self.kept) = now;
        Ok(())
    }

    /// Something in the list is new. Answers with the first that has it.
    fn news(&self) -> u64 {
        self.rev.send_modify(|rev| *rev += 1);
        *self.rev.borrow()
    }

    /// Hears of whatever is new in the list, and of files starting to travel.
    pub fn changes(&self) -> watch::Receiver<u64> {
        self.rev.subscribe()
    }

    pub fn is_there(&self, device: &str) -> bool {
        lock(&self.heard).get(device).is_some_and(|heard| heard.elapsed() < IS_THERE)
    }

    pub fn heard_from(&self, device: &str) {
        let before = lock(&self.heard).insert(device.to_string(), Instant::now());
        // While nobody is there the files are hardly looked at, and what is in the
        // list may have changed since.
        if before.map_or(true, |before| before.elapsed() >= IS_THERE) {
            self.news();
        }
    }

    pub fn copies(&self, id: &str, device: &str) -> Copying {
        let this = (id.to_string(), device.to_string());
        lock(&self.copying).push(this.clone());
        self.news();
        Copying { all: self.copying.clone(), this }
    }

    pub fn copying(&self) -> Option<String> {
        lock(&self.copying).first().map(|(_, device)| device.clone())
    }

    /// See what every instance is like now, and let whoever waits know if that is
    /// news.
    pub async fn look(&self, app: &App) {
        let _one = self.looking.lock().await;
        let mut now = Vec::new();
        for instance in crate::instance::list(&app.paths).await.unwrap_or_default() {
            let id = instance.id;
            let (mut stamp, mut problem) = (None, None);
            if let Err(e) = app.made_whole(&id).await {
                problem = Some(super::sentence(&e.to_string()));
            }
            if !app.in_use(&id) {
                match index::read(&app.paths, &id).await {
                    // Asked again, because reading it takes a while.
                    Ok(index) if !app.in_use(&id) => stamp = Some(index.stamp()),
                    Ok(_) => {}
                    Err(e) => problem = Some(super::sentence(&e.to_string())),
                }
            }
            let playing = {
                let mut here = lock(&self.here);
                if !app.is_playing(&id) {
                    here.remove(&id);
                    None
                } else {
                    let since = *here.entry(id.clone()).or_insert_with(Utc::now);
                    // Whose name this is, the device knows.
                    Some(Playing { who: Who::Other, name: String::new(), since })
                }
            };
            now.push(Listed {
                name: instance.name,
                created_at: instance.created_at,
                joined_server_id: instance.joined_server_id,
                id,
                stamp,
                problem,
                playing,
            });
        }
        // Somebody made another of a name that was deleted once. A delete holds the
        // instance from before it is noted until it is gone.
        let again = |id: &String| {
            now.iter().any(|listed| listed.id == *id)
                && !app.games.is_held(id)
                && app.paths.instance(id).join("instance.json").exists()
        };
        if lock(&self.kept).deleted.iter().any(again) {
            let noted = self.keep(|kept| kept.deleted.retain(|id| !again(id))).await;
            if let Err(e) = noted {
                crate::ownlog::failed(Some("instance sync"), &e.to_string());
            }
        }
        let new = {
            let mut listed = lock(&self.listed);
            let new = listed.as_ref() != Some(&now);
            *listed = Some(now);
            new
        };
        if new {
            self.news();
        }
    }

    /// Everything there is, once something is newer than `seen`, or after a while.
    pub async fn list(&self, app: &App, device: &str, seen: u64) -> List {
        self.heard_from(device);
        if lock(&self.listed).is_none() {
            self.look(app).await;
        }
        let mut rev = self.rev.subscribe();
        let _ = tokio::time::timeout(WAITS, rev.wait_for(|rev| *rev != seen)).await;
        self.heard_from(device);
        let rev = *rev.borrow();
        let kept = lock(&self.kept).clone();
        let mut instances = lock(&self.listed).clone().unwrap_or_default();
        for listed in &mut instances {
            if let Some(turn) = kept.turns.get(&listed.id) {
                let who = if turn.device == device { Who::You } else { Who::Other };
                listed.playing = Some(Playing { who, name: turn.name.clone(), since: turn.since });
            }
        }
        List {
            rev,
            store: kept.store,
            now: Utc::now().timestamp_millis(),
            windows: super::device::CAPITALS_ARE_THE_SAME,
            instances,
            deleted: kept.deleted,
        }
    }

    /// Read an instance nothing is writing to.
    pub async fn index(&self, app: &App, id: &str) -> Result<Index, No> {
        let in_use = || No::Later("this instance is in use".into());
        if app.in_use(id) {
            return Err(in_use());
        }
        let index = index::read(&app.paths, id).await?;
        if app.in_use(id) {
            return Err(in_use());
        }
        Ok(index)
    }

    /// The folder these files are in.
    pub fn folder(&self, id: &str, files: &Files) -> Result<PathBuf> {
        crate::instance::one_name(id)?;
        match files.iter().find(|(path, _)| !may_travel(path)) {
            Some((path, _)) => Err(Error::msg(format!("'{path}' is not a file of an instance"))),
            None => Ok(self.paths.instance(id)),
        }
    }

    pub fn arrived(&self, id: &str) -> Result<Arrived> {
        crate::instance::one_name(id)?;
        Ok(Arrived::of(&self.paths, id))
    }

    /// What has to be sent before `change` can be made.
    pub async fn missing(&self, id: &str, change: Change) -> Result<Files> {
        crate::instance::one_name(id)?;
        let index = index::read(&self.paths, id).await.unwrap_or_default();
        let missing = apply::missing(&self.paths, id, &index, &change);
        let bytes = missing.values().map(|entry| entry.size).sum();
        apply::room_for(&self.paths, bytes, &crate::daemon::api::our_name())?;
        Ok(missing.into_iter().collect())
    }

    /// Make an instance what a device worked out it should be.
    pub async fn apply(&self, app: &App, device: &str, id: &str, asked: Apply) -> Result<Done, No> {
        crate::instance::one_name(id)?;
        app.made_whole(id).await?;
        let mine = self.mine(device, id);
        let _hold = app
            .games
            .hold(id, None)
            .filter(|_| !app.is_playing(id) && mine)
            .filter(|_| !crate::state::is_adding_content(&app.cancels, id))
            .ok_or_else(|| No::Later("this instance is in use".into()))?;
        let new = asked.from.is_none();
        let before = if new {
            if apply::is_taken(&self.paths, id) {
                return Err(changed_meanwhile());
            }
            Index::default()
        } else {
            index::read(&app.paths, id).await?
        };
        if asked.from.is_some_and(|from| from != before.stamp()) {
            return Err(changed_meanwhile());
        }
        apply::apply(&app.paths, id, &before, asked.change.clone()).await?;
        let now = index::read(&app.paths, id).await?;
        // Something else that happened to it is not known to the device.
        let stamp = asked.change.explains(&before, &now).then(|| now.stamp());
        if new {
            self.keep(|kept| kept.deleted.retain(|deleted| deleted != id)).await?;
        }
        app.instances_changed();
        drop(_hold);
        self.look(app).await;
        Ok(Done { stamp, rev: self.news() })
    }

    /// Whether nobody but this device is playing it, as far as is written down.
    fn mine(&self, device: &str, id: &str) -> bool {
        lock(&self.kept).turns.get(id).map_or(true, |turn| turn.device == device)
    }

    /// A device is about to play, or has handed in everything. On the disk before
    /// it hears that it may.
    pub async fn turn(
        &self,
        app: &App,
        device: &door::Device,
        id: &str,
        asked: Turn,
    ) -> Result<Done, No> {
        crate::instance::one_name(id)?;
        if asked.take {
            if app.is_playing(id) {
                return Err(No::Later("It is being played there now. Quit it there first.".into()));
            }
            if let Some(turn) = lock(&self.kept).turns.get(id).filter(|turn| turn.device != device.id) {
                return Err(No::Later(format!("{} is playing this now. Quit it there first.", turn.name)));
            }
            if !asked.begun && self.index(app, id).await?.stamp() != asked.stamp {
                return Err(changed_meanwhile());
            }
        }
        let now = Utc::now();
        self.keep(|kept| {
            if asked.take {
                kept.turns.entry(id.into()).or_insert(Held {
                    device: device.id.clone(),
                    name: device.name.clone(),
                    since: now,
                });
            } else if kept.turns.get(id).is_some_and(|turn| turn.device == device.id) {
                kept.turns.remove(id);
            }
            if !asked.begun {
                let steps = kept.steps.entry(device.id.clone()).or_default();
                steps.insert(id.into(), Step { stamp: asked.stamp.clone(), at: now });
            }
        })
        .await?;
        // Asked again, now that it is written down. Play here looks there after it
        // began, so of two that are pressed at once at least one is refused.
        if asked.take && app.is_playing(id) {
            self.keep(|kept| drop(kept.turns.remove(id))).await?;
            return Err(No::Later("It is being played there now. Quit it there first.".into()));
        }
        Ok(Done { stamp: Some(asked.stamp), rev: self.news() })
    }

    /// Somebody deleted it on the device, and nothing happened to it since.
    pub async fn delete(&self, app: &App, device: &str, id: &str, from: &str) -> Result<Done, No> {
        crate::instance::one_name(id)?;
        let mine = self.mine(device, id);
        let _hold = app
            .games
            .hold(id, None)
            .filter(|_| !app.is_playing(id) && mine)
            .ok_or_else(|| No::Later("this instance is in use".into()))?;
        if index::read(&app.paths, id).await?.stamp() != from {
            return Err(changed_meanwhile());
        }
        self.note_deleted(id).await?;
        crate::instance::delete(&app.paths, id).await?;
        app.instances_changed();
        drop(_hold);
        self.look(app).await;
        Ok(Done { stamp: None, rev: self.news() })
    }

    async fn note_deleted(&self, id: &str) -> Result<()> {
        self.keep(|kept| {
            kept.deleted.insert(id.to_string());
            kept.turns.remove(id);
            kept.steps.values_mut().for_each(|steps| drop(steps.remove(id)));
        })
        .await
    }

    // -----------------------------------------------------------------------
    // At this computer
    // -----------------------------------------------------------------------

    pub async fn before_play(&self, id: &str, anyway: bool) -> Result<()> {
        let turn = lock(&self.kept).turns.get(id).cloned();
        if let Some(turn) = turn {
            let name = turn.name;
            if self.is_there(&turn.device) {
                return Err(Error::msg(format!(
                    "{name} is still playing this, or still copying what changed. Quit it there \
                     first. If that does not help, close Geode there."
                )));
            }
            if !anyway {
                return Err(super::device::newer_there(&name));
            }
            self.keep(|kept| drop(kept.turns.remove(id))).await?;
        }
        lock(&self.here).insert(id.to_string(), Utc::now());
        if let Some(listed) = lock(&self.listed).iter_mut().flatten().find(|listed| listed.id == id) {
            listed.stamp = None;
            listed.playing = Some(Playing { who: Who::Other, name: String::new(), since: Utc::now() });
        }
        // Heard by a device that waits before the game has even started.
        self.news();
        Ok(())
    }

    pub async fn before_delete(&self, id: &str) -> Result<()> {
        let turn = lock(&self.kept).turns.get(id).cloned();
        if let Some(turn) = turn.filter(|turn| self.is_there(&turn.device)) {
            return Err(Error::msg(format!("{} is playing this now. Quit it there first.", turn.name)));
        }
        self.note_deleted(id).await
    }

    /// A device no longer has the same instances.
    pub async fn forget(&self, device: &str) -> Result<()> {
        self.keep(|kept| {
            kept.turns.retain(|_, turn| turn.device != device);
            kept.steps.remove(device);
        })
        .await?;
        self.news();
        Ok(())
    }

    /// Say which instances a device that is not there has something newer of. Once
    /// after a start, for whoever has just turned this computer on.
    pub async fn warn(&self, app: &App) {
        let turns = lock(&self.kept).turns.clone();
        for (id, turn) in turns {
            if self.is_there(&turn.device) {
                continue;
            }
            let Ok(instance) = crate::instance::load(&app.paths, &id).await else { continue };
            app.say(
                format!("{} has newer changes to {}", turn.name, instance.name),
                format!(
                    "It was played there and those changes are not here yet. Open Geode on {} to \
                     get them.",
                    turn.name
                ),
            );
        }
    }

    pub async fn status(&self, app: &App, door: &Door) -> SyncStatus {
        let kept = lock(&self.kept).clone();
        let steps = |device: &str| kept.steps.get(device);
        let peers = door.kept().devices.into_iter().filter(|device| device.kind == Kind::Computer);
        let peers = peers.map(|device| {
            let connected = device.instances && self.is_there(&device.id);
            Peer {
                connected,
                on: device.instances,
                last_synced: steps(&device.id).and_then(|steps| steps.values().map(|step| step.at).max()),
                problem: (device.instances && !connected && steps(&device.id).is_none()).then(|| {
                    super::other_end(&device.name)
                }),
                id: device.id,
                name: device.name,
            }
        });
        let allowed = allowed(door);
        let mut status = SyncStatus {
            role: if allowed.is_empty() { Role::Off } else { Role::Hub },
            peers: peers.collect(),
            ..Default::default()
        };
        let listed = lock(&self.listed).clone().unwrap_or_default();
        let on_their_way = lock(&self.copying).clone();
        for Listed { id, stamp, problem, .. } in listed {
            let said = |state, with: &str, since| InstanceSync {
                state,
                with: with.to_string(),
                since,
                problem: None,
            };
            if let Some(turn) = kept.turns.get(&id).filter(|_| !allowed.is_empty()) {
                let copied = on_their_way.contains(&(id.clone(), turn.name.clone()));
                let state = match self.is_there(&turn.device) {
                    true if copied => State::Copying,
                    true => State::Playing,
                    false => State::Behind,
                };
                status.instances.insert(id, said(state, &turn.name, Some(turn.since)));
                continue;
            }
            let of_each = allowed.iter().filter_map(|device| {
                let there = self.is_there(&device.id);
                let step = steps(&device.id).and_then(|steps| steps.get(&id));
                if let Some(problem) = &problem {
                    let failed = said(State::Failed, &device.name, None);
                    return Some(InstanceSync { problem: Some(problem.clone()), ..failed });
                }
                let new = stamp.is_none() || stamp.as_ref() != step.map(|step| &step.stamp);
                let copied = on_their_way.contains(&(id.clone(), device.name.clone()));
                let state = match (there, new) {
                    (true, _) if copied => State::Copying,
                    // In use here, so it is not even tried.
                    (true, _) if app.in_use(&id) => State::Same,
                    (true, true) => State::Copying,
                    (true, false) => State::Same,
                    // One that has never been turned on over there.
                    (false, _) if steps(&device.id).is_none() => return None,
                    (false, true) => State::Waiting,
                    (false, false) => State::Away,
                };
                let since = match state {
                    State::Away => device.last_seen,
                    _ => step.map(|step| step.at),
                };
                Some(said(state, &device.name, since))
            });
            if let Some(worst) = of_each.max_by_key(|said| said.state) {
                status.instances.insert(id, worst);
            }
        }
        status
    }
}

fn file(paths: &Paths) -> PathBuf {
    paths.sync_dir().join("hub.json")
}
