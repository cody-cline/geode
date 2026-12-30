//! The same instances on two of the owner's computers, both ways.
//!
//! For somebody who plays on a PC and goes on from a laptop. Off until it is
//! turned on at both, and only between two that are paired ([`crate::manage`]),
//! over the connection that pairing made.
//!
//! The computer that is managed is the **hub** and the one that manages it is the
//! **device**, which does all the asking: a hub can be reached from anywhere and a
//! laptop cannot. A computer is only ever one of the two, so there is always one
//! place that knows who is playing.
//!
//! # What must not happen
//!
//! *Somebody plays on the laptop, the PC goes off, then so does the laptop, and
//! then they turn on the PC.* Nothing that is only in memory helps there, so
//! both write down what they know as soon as they know it:
//!
//! * The hub writes down who is about to play **before** that game may start
//!   ([`hub::Hub::turn`]), and takes it back only when that computer has handed in
//!   everything that changed. So the PC knows that the laptop has something newer,
//!   although it was off when that happened, and says so before anybody plays the
//!   older copy.
//! * The device writes down that the hub is playing, or has something new, when it
//!   hears of it ([`device::Device`]), for the same thing the other way round.
//! * Neither can know what happened while the two could not talk at all. Then each
//!   says when it last heard from the other, and if both played, both worlds are
//!   kept ([`plan`]).
//! * Files are put in place all together or not at all, and what was cut off is
//!   finished at the next start ([`apply`]).
//!
//! An instance is deleted on the other computer when somebody deletes it, and
//! never because it is not there: a disk that is not plugged in looks the same.

pub mod apply;
pub mod device;
pub mod hub;
pub mod index;
pub mod plan;
pub mod wire;
#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;

use crate::error::{Error, Result};
use crate::events::{self, EventSink};
use crate::manage::client::Computers;
use crate::manage::door::Door;
use crate::manage::service::ManageService;
use crate::net::Progress;
use crate::paths::Paths;
use crate::state::{AppState, Cancels, GameRegistry};

use device::Device;
use hub::Hub;

/// Sent with a [`SyncStatus`] whenever it is not the one sent before.
pub const STATUS_EVENT: &str = "geode://sync-status";

/// Sent when instances came, went or changed by themselves.
pub const CHANGED_EVENT: &str = "geode://instances-changed";

/// How often files are looked at for a change nobody announced: a mod dropped
/// into a folder, a setting saved.
const LOOK_AGAIN: Duration = if cfg!(test) { Duration::from_millis(150) } else { Duration::from_secs(10) };

/// And while there is nobody to send it to.
const LOOK_SELDOM: Duration = Duration::from_secs(60);

/// A game that has just ended is still being tidied up after: its playing time is
/// written down, and a command somebody set may run.
const SETTLES: Duration = if cfg!(test) { Duration::from_millis(50) } else { Duration::from_secs(1) };

/// Everything the screens show about it. Mirrored in `src/lib/types.ts`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SyncStatus {
    pub role: Role,
    pub peers: Vec<Peer>,
    /// By the instance's id. One that is not in here is on this computer only.
    pub instances: BTreeMap<String, InstanceSync>,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Role {
    #[default]
    Off,
    Hub,
    Device,
}

/// A computer this one is paired with.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Peer {
    pub id: String,
    pub name: String,
    /// This end's switch.
    pub on: bool,
    /// It is on at both ends, and they are talking.
    pub connected: bool,
    pub last_synced: Option<DateTime<Utc>>,
    /// Why nothing is copied although it is on here.
    pub problem: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceSync {
    pub state: State,
    /// The other computer's name.
    pub with: String,
    pub since: Option<DateTime<Utc>>,
    pub problem: Option<String>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum State {
    /// Both have the same, and are talking.
    Same,
    /// Nothing is new here, and the other computer cannot be reached.
    Away,
    /// Something here has not reached it, and it cannot be reached.
    Waiting,
    /// Files are on their way, or about to be.
    Copying,
    /// It did not work. It goes on trying.
    Failed,
    /// It has something newer, and cannot be reached.
    Behind,
    /// It is being played there.
    Playing,
}

/// What of the app this needs.
pub struct App {
    pub paths: Paths,
    pub games: GameRegistry,
    pub(crate) cancels: Cancels,
    pub manage: Arc<ManageService>,
    pub computers: Computers,
    pub sink: EventSink,
}

impl App {
    pub fn of(state: &AppState, computers: Computers, sink: EventSink) -> Self {
        Self {
            paths: state.paths.clone(),
            games: state.games.clone(),
            cancels: state.cancels(),
            manage: state.manage.clone(),
            computers,
            sink,
        }
    }

    /// Finish what was begun with this instance and cut off, if anything was. Until
    /// that is done nobody is to read it, or play it.
    async fn made_whole(&self, id: &str) -> Result<()> {
        if !apply::unfinished(&self.paths, id) || self.in_use_by_somebody(id) {
            return Ok(());
        }
        let Some(_hold) = self.games.hold(id, None) else { return Ok(()) };
        if apply::finish(&self.paths, id).await? {
            self.instances_changed();
        }
        Ok(())
    }

    /// Whether this instance's files may be anything but what they are meant to be
    /// just now.
    fn in_use(&self, id: &str) -> bool {
        self.in_use_by_somebody(id) || apply::unfinished(&self.paths, id)
    }

    fn in_use_by_somebody(&self, id: &str) -> bool {
        self.games.is_launching(id)
            || self.games.is_running(id)
            || self.games.is_held(id)
            || crate::state::is_adding_content(&self.cancels, id)
    }

    fn is_playing(&self, id: &str) -> bool {
        self.games.is_launching(id) || self.games.is_running(id)
    }

    fn say(&self, title: String, body: String) {
        let said = serde_json::json!({ "title": title, "body": body });
        events::emit(&Some(self.sink.clone()), "geode://notice", &said);
    }

    fn instances_changed(&self) {
        events::emit(&Some(self.sink.clone()), CHANGED_EVENT, &());
    }
}

struct Running {
    app: App,
    hub: Hub,
    device: Device,
}

#[derive(Default)]
pub struct SyncService {
    running: OnceLock<Running>,
    /// The status the window was last sent.
    told: Mutex<Option<SyncStatus>>,
    /// Something was changed here that is worth looking at now.
    poked: tokio::sync::Notify,
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|p| p.into_inner())
}

impl SyncService {
    /// Start keeping instances the same, for as long as the app runs, if it is
    /// on. Called once.
    pub fn begin(self: &Arc<Self>, app: App) {
        if !self.set_up(app) {
            return;
        }
        let service = self.clone();
        crate::rt::spawn(async move { service.run().await });
    }

    fn set_up(&self, app: App) -> bool {
        let (hub, device) = (Hub::open(&app.paths), Device::open(&app.paths));
        self.running.set(Running { app, hub, device }).is_ok()
    }

    async fn run(&self) {
        let Ok(Running { app, .. }) = self.running() else { return };
        for id in apply::all_unfinished(&app.paths) {
            if let Err(e) = app.made_whole(&id).await {
                crate::ownlog::failed(Some("instance sync"), &e.to_string());
            }
        }
        apply::sweep(&app.paths);
        tokio::join!(
            self.look_after_the_hub(),
            self.listen_to_the_hub(),
            self.look_after_the_device(),
        );
    }

    fn running(&self) -> Result<&Running> {
        self.running.get().ok_or_else(|| Error::msg("Geode is still starting. Try again in a moment."))
    }

    /// For the routes a device asks.
    pub(crate) fn hub(&self) -> Result<(&App, &Hub)> {
        self.running().map(|running| (&running.app, &running.hub))
    }

    async fn look_after_the_hub(&self) {
        let Ok(Running { app, hub, .. }) = self.running() else { return };
        let Ok(door) = app.manage.door().await else { return };
        let (mut games, mut news, mut said) = (app.games.changes(), door.news(), hub.changes());
        let began = tokio::time::Instant::now();
        let mut warned = false;
        loop {
            let allowed = hub::allowed(door);
            if !allowed.is_empty() {
                hub.look(app).await;
                // By now a laptop that is on has been heard from.
                if !warned && began.elapsed() > wire::IS_THERE {
                    warned = true;
                    hub.warn(app).await;
                }
            }
            self.tell().await;
            let there = allowed.iter().any(|device| hub.is_there(&device.id));
            let wait = if there || !warned { LOOK_AGAIN } else { LOOK_SELDOM };
            tokio::select! {
                _ = games.changed() => tokio::time::sleep(SETTLES).await,
                _ = news.changed() => {}
                _ = said.changed() => {}
                () = self.poked.notified() => {}
                () = tokio::time::sleep(wait) => {}
            }
        }
    }

    async fn listen_to_the_hub(&self) {
        let Ok(Running { app, device, .. }) = self.running() else { return };
        loop {
            device.listen(app, || self.tell()).await;
            self.tell().await;
        }
    }

    async fn look_after_the_device(&self) {
        let Ok(Running { app, device, .. }) = self.running() else { return };
        let (mut games, mut heard) = (app.games.changes(), device.heard());
        loop {
            let there = device.round(app, || self.tell()).await;
            self.tell().await;
            let wait = if there { LOOK_AGAIN } else { LOOK_SELDOM };
            tokio::select! {
                _ = games.changed() => tokio::time::sleep(SETTLES).await,
                _ = heard.changed() => {}
                () = tokio::time::sleep(wait) => {}
            }
        }
    }

    /// Look at everything now, since something was just changed.
    pub fn poke(&self) {
        self.poked.notify_one();
        if let Some(running) = self.running.get() {
            running.device.poke();
        }
    }

    pub async fn status(&self) -> Result<SyncStatus> {
        let Running { app, hub, device } = self.running()?;
        let door = app.manage.door().await?;
        if device.is_on() {
            return device.status(app).await;
        }
        let mut status = hub.status(app, door).await;
        if status.role == Role::Off {
            status.peers.extend(device.status(app).await?.peers);
        }
        Ok(status)
    }

    async fn tell(&self) {
        let (Ok(status), Ok(running)) = (self.status().await, self.running()) else { return };
        let mut told = lock(&self.told);
        if told.as_ref() != Some(&status) {
            events::emit(&Some(running.app.sink.clone()), STATUS_EVENT, &status);
            *told = Some(status);
        }
    }

    /// Let one of the paired computers have the same instances, or no longer.
    pub async fn allow(&self, id: &str, on: bool) -> Result<SyncStatus> {
        let Running { app, hub, device } = self.running()?;
        if let Some(name) = device.with(app).await.filter(|_| on) {
            return Err(one_only(&name));
        }
        let door: &Arc<Door> = app.manage.door().await?;
        door.share_instances(id, on).await?;
        if !on {
            hub.forget(id).await?;
        }
        self.poke();
        self.status().await
    }

    /// Have the same instances as a computer this one manages, or no longer.
    pub async fn follow(&self, id: &str, on: bool) -> Result<SyncStatus> {
        let Running { app, device, .. } = self.running()?;
        let allowed = hub::allowed(app.manage.door().await?);
        if let Some(other) = allowed.first().filter(|_| on) {
            return Err(one_only(&other.name));
        }
        device.follow(app, id, on).await?;
        self.poke();
        self.status().await
    }

    /// A device was taken off the list.
    pub async fn forget(&self, id: &str) -> Result<()> {
        match self.running.get() {
            Some(running) => running.hub.forget(id).await,
            None => Ok(()),
        }
    }

    /// Before a game starts: have the newest there is of its instance, and let the
    /// other computer know. Refused while it is played there, and when that
    /// computer has something newer and cannot be reached, unless somebody said
    /// they want to play `anyway`.
    pub async fn before_play(&self, id: &str, anyway: bool, progress: &Progress) -> Result<()> {
        // Only what never starts anything, such as a test, has not begun.
        let Some(Running { app, hub, device }) = self.running.get() else { return Ok(()) };
        // By this launch, which nothing else is let in beside.
        if apply::unfinished(&app.paths, id) {
            let hold = app.games.hold(id, None);
            let _hold = hold.ok_or_else(|| Error::msg("Wait for Geode to finish with this instance."))?;
            apply::finish(&app.paths, id).await?;
        }
        let may = if device.is_on() {
            device.before_play(app, id, anyway, progress).await
        } else if !hub::allowed(app.manage.door().await?).is_empty() {
            hub.before_play(id, anyway).await
        } else {
            Ok(())
        };
        // Before the refusal, so that the screen knows what to ask.
        self.tell().await;
        may
    }

    /// Before an instance is deleted, because that goes for both computers.
    pub async fn before_delete(&self, id: &str) -> Result<()> {
        let Some(Running { app, hub, device }) = self.running.get() else { return Ok(()) };
        device.before_delete(app, id).await?;
        if !hub::allowed(app.manage.door().await?).is_empty() {
            hub.before_delete(id).await?;
        }
        Ok(())
    }

    /// The other computer's name, while files are on their way between the two.
    pub fn copying(&self) -> Option<String> {
        let Running { hub, device, .. } = self.running.get()?;
        device.copying().or_else(|| hub.copying())
    }
}

/// Words of an error, for where a whole sentence stands.
fn sentence(why: &str) -> String {
    let mut chars = why.trim().trim_end_matches('.').chars();
    let first = chars.next().map(|first| first.to_uppercase().to_string()).unwrap_or_default();
    format!("{first}{}.", chars.as_str())
}

/// What a switch says while the one at the other end is off.
pub(crate) fn other_end(name: &str) -> String {
    format!("Switch this on at {name} too, under Settings, Devices.")
}

fn one_only(name: &str) -> Error {
    Error::msg(format!(
        "This computer already has the same instances as {name}. Turn that off first."
    ))
}

/// Write something down so that it is there after a power cut.
async fn write<T: Serialize>(file: &std::path::Path, what: &T) -> Result<()> {
    let folder = file.parent().unwrap_or(file).to_path_buf();
    tokio::fs::create_dir_all(&folder).await?;
    crate::server::write_atomic(file, &serde_json::to_vec(what)?).await?;
    tokio::task::spawn_blocking(move || crate::server::transfer::sync_dir(&folder))
        .await
        .map_err(|e| Error::msg(format!("saving {} failed: {e}", file.display())))?
}

/// What was written down under a name, or as nothing was yet. One that cannot be
/// read is as good as none: what is agreed on is worked out again, and that
/// deletes nothing.
fn kept_in<T: serde::de::DeserializeOwned + Default>(file: &std::path::Path) -> T {
    match std::fs::read(file) {
        Ok(bytes) => serde_json::from_slice(&bytes).unwrap_or_else(|e| {
            crate::ownlog::failed(Some("instance sync"), &format!("{}: {e}", file.display()));
            T::default()
        }),
        Err(_) => T::default(),
    }
}
