//! The computer that asks: it finds out what is new on either, and copies it.

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use futures::StreamExt;
use serde::{Deserialize, Serialize};
use serde_json::json;
use tokio::sync::watch;

use super::apply::{self, Arrived};
use super::index::{self, world_of, Index};
use super::plan::{plan, Base, Known};
use super::wire::{in_order, may_pass, receive, send, Apply, Done, Files, List, Listed, Turn, Who, WAITS};
use super::{lock, App, InstanceSync, Peer, Role, State, SyncStatus};
use crate::error::{Error, Result};
use crate::instance::Instance;
use crate::manage::client::{Refused, Said};
use crate::net::Progress;
use crate::paths::Paths;

/// Whether two files that differ by a capital letter are one file here.
pub const CAPITALS_ARE_THE_SAME: bool = cfg!(any(windows, target_os = "macos"));

/// How long an answer that takes no copying may take.
const ANSWERS: Duration = Duration::from_secs(120);

/// Between looking for a hub that cannot be reached.
const LOOK_AGAIN: Duration = Duration::from_millis(if cfg!(test) { 200 } else { 5_000 });
const LOOK_SELDOM: Duration = Duration::from_secs(30);

/// How long Play waits to hear from the hub.
const LOOKS_FOR: Duration = Duration::from_secs(6);

/// How long to leave an instance alone after it could not be copied, doubling
/// from one to the other.
const FIRST_REST: Duration = Duration::from_secs(20);
const LONGEST_REST: Duration = Duration::from_secs(10 * 60);

/// What `sync/device.json` holds.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Kept {
    /// The computer whose instances these are too, by its id in the list of them.
    with: Option<String>,
    /// See [`List::store`].
    store: String,
    pairs: Vec<Pair>,
    /// When those began to be the same.
    since: Option<DateTime<Utc>>,
    /// When it was last heard from.
    heard: Option<DateTime<Utc>>,
}

/// One instance, on both computers.
#[derive(Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
struct Pair {
    /// What the last agreement about it is kept under.
    key: String,
    /// Its id on each.
    here: String,
    there: String,
    /// When each was made. An id can come round again, for something else.
    made_here: i64,
    made_there: i64,
    /// Each had it before anybody compared the two.
    apart: bool,
    /// What each was when both were last the same.
    stamps: Option<(String, String)>,
    /// When that was.
    step: Option<DateTime<Utc>>,
    /// The hub has something newer, or is playing, and since when.
    behind: Option<DateTime<Utc>>,
    /// Somebody deleted it here, and the hub has not heard.
    gone: bool,
}

/// Why nothing came of a try.
enum No {
    /// It cannot be reached.
    Away,
    /// Something is using it. It is tried again.
    Later(String),
    Never(Error),
}

impl From<Error> for No {
    fn from(e: Error) -> Self {
        Self::Never(e)
    }
}

impl From<Refused> for No {
    fn from(refused: Refused) -> Self {
        match refused {
            Refused::Away => Self::Away,
            Refused::Said(409, why) => Self::Later(why),
            Refused::Said(_, why) => Self::Never(Error::msg(why)),
        }
    }
}

pub struct Device {
    paths: Paths,
    kept: Mutex<Kept>,
    file: tokio::sync::Mutex<()>,
    /// What the hub said last. Nothing while it cannot be reached.
    list: watch::Sender<Option<List>>,
    /// No list from before this says what was done since.
    after: Mutex<u64>,
    /// Why it says nothing, when that is something to do something about.
    problem: Mutex<Option<String>>,
    /// How much further its clock is than this one's, in milliseconds.
    ahead: Mutex<i64>,
    /// One instance is looked after at a time.
    working: tokio::sync::Mutex<()>,
    /// The one being copied, and the hub's name.
    copying: Mutex<Option<(String, String)>>,
    /// What could not be copied, why, and when to try again.
    failed: Mutex<HashMap<String, (String, Instant, Duration)>>,
    /// Instances nobody has told the hub of yet, and what they were like the last
    /// time. One that is still being installed is another each time.
    fresh: Mutex<HashMap<String, String>>,
    /// The games that ran the last time.
    ran: Mutex<HashSet<String>>,
    /// The ones with something the hub has not, while it cannot be reached.
    waiting: Mutex<HashSet<String>>,
    /// How many wait to play. Whatever else is being copied makes way: what has
    /// arrived of it stays.
    hurry: watch::Sender<usize>,
    /// How often the hub was looked for and not found.
    tries: watch::Sender<usize>,
}

/// What Play says when the other computer has something newer.
pub fn newer_there(name: &str) -> Error {
    Error::msg(format!(
        "{name} has newer changes to this instance, and cannot be reached. Open Geode there to get \
         them, or choose to play the older copy."
    ))
}

impl Device {
    pub fn open(paths: &Paths) -> Self {
        Self {
            paths: paths.clone(),
            kept: Mutex::new(super::kept_in(&file(paths))),
            file: Default::default(),
            list: watch::Sender::new(None),
            after: Default::default(),
            problem: Default::default(),
            ahead: Default::default(),
            working: Default::default(),
            copying: Default::default(),
            failed: Default::default(),
            fresh: Default::default(),
            ran: Default::default(),
            waiting: Default::default(),
            hurry: Default::default(),
            tries: Default::default(),
        }
    }

    fn kept(&self) -> Kept {
        lock(&self.kept).clone()
    }

    async fn keep(&self, change: impl FnOnce(&mut Kept)) -> Result<()> {
        let _one = self.file.lock().await;
        let mut now = self.kept();
        change(&mut now);
        if now == *lock(&self.kept) {
            return Ok(());
        }
        super::write(&file(&self.paths), &now).await?;
        *lock(&self.kept) = now;
        Ok(())
    }

    /// Change what is written down about one instance.
    async fn keep_pair(&self, key: &str, change: impl FnOnce(&mut Pair)) -> Result<()> {
        self.keep(|kept| {
            if let Some(pair) = kept.pairs.iter_mut().find(|pair| pair.key == key) {
                change(pair);
            }
        })
        .await
    }

    /// What both have once the hub has done what it is about to be asked.
    fn expected(&self, key: &str) -> PathBuf {
        self.paths.sync_base(&format!("{key}.next"))
    }

    async fn forget_base(&self, key: &str) {
        let _ = tokio::fs::remove_file(self.paths.sync_base(key)).await;
        let _ = tokio::fs::remove_file(self.expected(key)).await;
    }

    async fn drop_pair(&self, key: &str) -> Result<()> {
        self.forget_base(key).await;
        self.keep(|kept| kept.pairs.retain(|pair| pair.key != key)).await
    }

    pub fn is_on(&self) -> bool {
        lock(&self.kept).with.is_some()
    }

    /// The name of the computer whose instances these are too.
    pub async fn with(&self, app: &App) -> Option<String> {
        let id = self.kept().with?;
        let known = app.computers.paired().await.unwrap_or_default();
        Some(known.into_iter().find(|computer| computer.id == id).map_or_else(
            || "the other computer".to_string(),
            |computer| computer.name,
        ))
    }

    /// Hears whenever the hub said something, or stopped.
    pub fn heard(&self) -> watch::Receiver<Option<List>> {
        self.list.subscribe()
    }

    pub fn poke(&self) {
        lock(&self.failed).clear();
        self.list.send_modify(|_| {});
    }

    #[cfg(test)]
    pub fn reaches(&self) -> bool {
        self.list.borrow().is_some()
    }

    pub fn copying(&self) -> Option<String> {
        lock(&self.copying).as_ref().map(|(_, name)| name.clone())
    }

    pub async fn follow(&self, app: &App, id: &str, on: bool) -> Result<()> {
        let known = app.computers.paired().await?;
        if on && !known.iter().any(|computer| computer.id == id) {
            return Err(Error::msg("That computer is no longer in your list. Add it again."));
        }
        let was = self.kept().with;
        if on && was.as_deref().is_some_and(|was| was != id) {
            let name = self.with(app).await.unwrap_or_default();
            return Err(super::one_only(&name));
        }
        if !on && was.as_deref() != Some(id) {
            return Ok(());
        }
        self.keep(|kept| kept.with = on.then(|| id.to_string())).await?;
        self.silent(None);
        Ok(())
    }

    fn silent(&self, problem: Option<String>) {
        *lock(&self.problem) = problem;
        *lock(&self.after) = 0;
        self.list.send_if_modified(|list| list.take().is_some());
    }

    // -----------------------------------------------------------------------
    // Hearing from the hub
    // -----------------------------------------------------------------------

    /// Follow what the hub has until it stops saying. Then wait a little.
    pub async fn listen<F: std::future::Future<Output = ()>>(&self, app: &App, tell: impl Fn() -> F) {
        let mut seen = 0;
        while let Some(with) = self.kept().with {
            let asked = Utc::now().timestamp_millis();
            let heard = app
                .computers
                .send(&with, "GET", &since(seen), Said::Nothing, Some(WAITS * 2))
                .await;
            let list = match heard {
                Ok(answer) => said::<List>(answer).await,
                Err(refused) => Err(refused),
            };
            if self.kept().with.as_ref() != Some(&with) {
                return;
            }
            let list = match list {
                Ok(list) => list,
                Err(refused) => {
                    let why = match refused {
                        Refused::Away => None,
                        Refused::Said(_, why) => Some(why),
                    };
                    self.silent(why);
                    break;
                }
            };
            // Asked about when it began as well as when it ended, a wait would be
            // taken for a clock that is behind.
            if seen == 0 {
                *lock(&self.ahead) = list.now - (asked + Utc::now().timestamp_millis()) / 2;
            }
            seen = list.rev;
            if let Err(e) = self.note(&list).await {
                crate::ownlog::failed(Some("instance sync"), &e.to_string());
            }
            *lock(&self.problem) = None;
            self.list.send_replace(Some(list));
            tell().await;
        }
        self.tries.send_modify(|tries| *tries += 1);
        tell().await;
        let on = self.is_on();
        let mut heard = self.list.subscribe();
        heard.mark_unchanged();
        let wait = if on && lock(&self.problem).is_none() { LOOK_AGAIN } else { LOOK_SELDOM };
        // Turned on, or somebody is about to play.
        let _ = tokio::time::timeout(wait, heard.changed()).await;
    }

    /// Write down what the hub has that is not here yet, at once: it may be gone
    /// before any of it is.
    async fn note(&self, list: &List) -> Result<()> {
        let now = Utc::now();
        self.keep(|kept| {
            // Rarely, since this is asked all the time.
            if kept.heard.map_or(true, |heard| now - heard > chrono::Duration::seconds(30)) {
                kept.heard = Some(now);
            }
            if kept.store != list.store {
                return;
            }
            for pair in &mut kept.pairs {
                let Some(there) = there(list, pair) else { continue };
                let playing = there.playing.as_ref().filter(|playing| playing.who == Who::Other);
                let same = pair.stamps.as_ref().map(|(_, there)| there) == there.stamp.as_ref();
                match (playing, &there.stamp) {
                    (Some(playing), _) => pair.behind = Some(playing.since),
                    // Being changed right now, so there is something newer soon.
                    (None, None) => {}
                    (None, Some(_)) if same => pair.behind = None,
                    (None, Some(_)) => pair.behind = pair.behind.or(Some(now)),
                }
            }
        })
        .await
    }

    // -----------------------------------------------------------------------
    // Bringing both to the same
    // -----------------------------------------------------------------------

    /// Do whatever there is to do. Answers whether the hub can be reached, and
    /// calls `tell` when what a status says may have changed.
    pub async fn round<F: std::future::Future<Output = ()>>(
        &self,
        app: &App,
        tell: impl Fn() -> F,
    ) -> bool {
        if !self.is_on() {
            return false;
        }
        self.say_what_stayed(app).await;
        let Some(list) = self.list.borrow().clone() else {
            let mut waiting = HashSet::new();
            for pair in self.kept().pairs {
                if self.has_news(app, &pair).await {
                    waiting.insert(pair.key);
                }
            }
            *lock(&self.waiting) = waiting;
            return false;
        };
        if list.rev < *lock(&self.after) {
            // The one that says what was done last is on its way.
            return true;
        }
        if let Err(No::Never(e)) = self.agree(app, &list).await {
            crate::ownlog::failed(Some("instance sync"), &e.to_string());
            return true;
        }
        for pair in self.kept().pairs {
            if pair.gone || !self.is_on() {
                continue;
            }
            let resting = lock(&self.failed).get(&pair.key).is_some_and(|(_, until, _)| Instant::now() < *until);
            if resting {
                continue;
            }
            if *self.hurry.borrow() > 0 {
                break;
            }
            match self.bring(app, &pair.key, false, None, &tell).await {
                Ok(_) | Err(No::Later(_)) => drop(lock(&self.failed).remove(&pair.key)),
                Err(No::Away) => {
                    self.silent(None);
                    break;
                }
                Err(No::Never(e)) => {
                    let why = super::sentence(&e.to_string());
                    let mut failed = lock(&self.failed);
                    let rest = failed.get(&pair.key).map_or(FIRST_REST, |(_, _, rest)| (*rest * 2).min(LONGEST_REST));
                    if failed.get(&pair.key).map(|(before, ..)| before) != Some(&why) {
                        crate::ownlog::failed(Some("instance sync"), &why);
                    }
                    failed.insert(pair.key.clone(), (why, Instant::now() + rest, rest));
                }
            }
        }
        true
    }

    /// When a game has ended and the hub is not there to hear of it, say so once:
    /// it is the last moment at which somebody can do something about it.
    async fn say_what_stayed(&self, app: &App) {
        let running: HashSet<String> = app.games.running_ids().into_iter().collect();
        let ran = std::mem::replace(&mut *lock(&self.ran), running.clone());
        if self.list.borrow().is_some() {
            return;
        }
        for id in ran.difference(&running) {
            if !self.kept().pairs.iter().any(|pair| pair.here == *id) {
                continue;
            }
            let Ok(instance) = crate::instance::load(&app.paths, id).await else { continue };
            let name = self.with(app).await.unwrap_or_default();
            app.say(
                format!("{} is not copied to {name} yet", instance.name),
                format!(
                    "{name} could not be reached. Before you play it there, open Geode on both \
                     computers and leave it open until it is copied."
                ),
            );
        }
    }

    /// Settle which instance here is which there, and what was deleted.
    async fn agree(&self, app: &App, list: &List) -> Result<(), No> {
        let _one = self.working.lock().await;
        if self.kept().store != list.store {
            for pair in self.kept().pairs {
                self.drop_pair(&pair.key).await?;
            }
            self.keep(|kept| {
                kept.store = list.store.clone();
                kept.since = Some(Utc::now());
            })
            .await?;
        }
        let mine = crate::instance::list(&app.paths).await?;
        for pair in self.kept().pairs {
            self.still(app, list, &pair, here(&mine, &pair)).await?;
        }

        let new: Vec<&Listed> = {
            let pairs = self.kept().pairs;
            let known = |listed: &&Listed| pairs.iter().any(|pair| there(list, pair) == Some(*listed));
            list.instances.iter().filter(|listed| !known(listed)).collect()
        };
        for listed in new {
            let pairs = self.kept().pairs;
            let twin = mine.iter().find(|mine| {
                here_is_none(&pairs, mine) && are_one(mine, listed)
            });
            let id = match twin {
                Some(twin) => twin.id.clone(),
                None => free_id(&listed.id, |id| {
                    apply::is_taken(&app.paths, id) || pairs.iter().any(|pair| pair.here == id)
                }),
            };
            self.new_pair(Pair {
                here: id,
                there: listed.id.clone(),
                made_here: twin.map_or(listed.created_at, |twin| twin.created_at),
                made_there: listed.created_at,
                apart: twin.is_some(),
                ..Default::default()
            })
            .await?;
        }

        let pairs = self.kept().pairs;
        let mut fresh = HashMap::new();
        for instance in mine.iter().filter(|mine| here_is_none(&pairs, mine)) {
            if app.in_use(&instance.id) {
                continue;
            }
            let Ok(index) = index::read(&app.paths, &instance.id).await else { continue };
            let stamp = index.stamp();
            // Still being installed, for all anybody can tell.
            if lock(&self.fresh).get(&instance.id) != Some(&stamp) {
                fresh.insert(instance.id.clone(), stamp);
                continue;
            }
            // From before the two had one list, in which nobody could tell it from
            // the one that is there. Since then it is somebody's own choice.
            let before = self.kept().since.is_some_and(|since| instance.created_at <= since.timestamp());
            if before && list.instances.iter().any(|listed| listed.name == instance.name) {
                let mut named = instance.clone();
                named.name = format!("{} ({})", instance.name, crate::daemon::api::our_name());
                named.save(&app.paths).await?;
                app.instances_changed();
            }
            let pairs = self.kept().pairs;
            self.new_pair(Pair {
                here: instance.id.clone(),
                there: free_id(&instance.id, |id| {
                    list.instances.iter().any(|listed| listed.id == id)
                        || pairs.iter().any(|pair| pair.there == id)
                }),
                made_here: instance.created_at,
                made_there: instance.created_at,
                ..Default::default()
            })
            .await?;
        }
        *lock(&self.fresh) = fresh;
        Ok(())
    }

    async fn new_pair(&self, pair: Pair) -> Result<()> {
        let key = uuid::Uuid::new_v4().to_string();
        self.keep(|kept| kept.pairs.push(Pair { key, ..pair })).await
    }

    /// Whether a pair is still one, and if not, which of the two is to go.
    async fn still(
        &self,
        app: &App,
        list: &List,
        pair: &Pair,
        mine: Option<&Instance>,
    ) -> Result<(), No> {
        let theirs = there(list, pair);
        // Nothing to go by: both are looked at as if for the first time.
        let anew = || async {
            self.forget_base(&pair.key).await;
            let taken = apply::is_taken(&app.paths, &pair.here);
            let id = free_id(&pair.there, |id| {
                apply::is_taken(&app.paths, id)
                    || self.kept().pairs.iter().any(|other| other.key != pair.key && other.here == id)
            });
            self.keep_pair(&pair.key, |pair| {
                pair.stamps = None;
                pair.gone = false;
                pair.apart = false;
                pair.made_here = pair.made_there;
                if taken {
                    pair.here = id;
                }
            })
            .await
        };
        match (mine, theirs) {
            (Some(_), _) if pair.gone => {
                // Asked of the disk, since it may be gone by now.
                if app.paths.instance(&pair.here).exists() && !app.games.is_held(&pair.here) {
                    self.keep_pair(&pair.key, |pair| pair.gone = false).await?;
                }
            }
            (_, None) if pair.gone => self.drop_pair(&pair.key).await?,
            (_, Some(theirs)) if pair.gone => {
                let Some(stamp) = theirs.stamp.clone().filter(|_| theirs.playing.is_none()) else {
                    return Ok(());
                };
                if pair.stamps.as_ref().map(|(_, there)| there) != Some(&stamp) {
                    // Changed there since, by somebody who still wants it.
                    return Ok(anew().await?);
                }
                let path = format!("/v1/sync/instances/{}", pair.there);
                let done: Done = self.ask(app, "DELETE", &path, &json!({ "from": stamp })).await?;
                self.has_done(&done);
                self.drop_pair(&pair.key).await?;
            }
            (Some(_), Some(_)) => {}
            (None, None) => self.drop_pair(&pair.key).await?,
            // Gone from here, and nobody deleted it.
            (None, Some(_)) => {
                // Or somebody made one of that name before this one had come.
                let taken = apply::is_taken(&app.paths, &pair.here)
                    && !apply::unfinished(&app.paths, &pair.here)
                    && !app.games.is_held(&pair.here);
                if pair.stamps.is_some() || taken {
                    anew().await?;
                }
            }
            (Some(mine), None) => {
                let deleted = list.deleted.contains(&pair.there);
                if !deleted || pair.stamps.is_none() {
                    return Ok(self.drop_pair(&pair.key).await?);
                }
                let hold = app.games.hold(&mine.id, None);
                let Some(_hold) = hold.filter(|_| !app.is_playing(&mine.id)) else { return Ok(()) };
                let now = index::read(&app.paths, &mine.id).await?.stamp();
                if pair.stamps.as_ref().is_some_and(|(here, _)| *here == now) {
                    crate::instance::delete(&app.paths, &mine.id).await?;
                    app.instances_changed();
                }
                // And one that was changed here since is new to the hub.
                self.drop_pair(&pair.key).await?;
            }
        }
        Ok(())
    }

    /// Make one instance the same on both. Answers whether it is.
    ///
    /// `to_play` when its game is about to start here, which has a progress bar of
    /// its own.
    async fn bring<F: std::future::Future<Output = ()>>(
        &self,
        app: &App,
        key: &str,
        to_play: bool,
        progress: Option<&Progress>,
        tell: &impl Fn() -> F,
    ) -> Result<bool, No> {
        let _one = self.working.lock().await;
        let hurry = (!to_play).then(|| self.hurry.subscribe());
        let pairs = self.kept().pairs;
        let Some(pair) = pairs.into_iter().find(|pair| pair.key == key && !pair.gone) else {
            return Ok(false);
        };
        let list = self.list.borrow().clone().ok_or(No::Away)?;
        let theirs = there(&list, &pair).cloned();
        if theirs.is_none() && (list.rev < *lock(&self.after) || pair.stamps.is_some()) {
            // Not what the list said a moment ago. It is settled the next time.
            return Ok(false);
        }
        let playing = theirs.as_ref().and_then(|theirs| theirs.playing.as_ref());
        let ours = playing.is_some_and(|playing| playing.who == Who::You);
        if app.is_playing(&pair.here) && !to_play {
            // Begun while the hub could not be reached.
            if playing.is_none() && theirs.is_some() {
                let begun = Turn { take: true, stamp: String::new(), begun: true };
                self.turn(app, &pair, begun).await?;
            }
            return Ok(false);
        }
        if playing.is_some() && !ours || !to_play && app.in_use(&pair.here) {
            return Ok(false);
        }

        if !to_play {
            app.made_whole(&pair.here).await?;
        }
        let exists = apply::is_taken(&app.paths, &pair.here);
        if exists && !self.is_ours(app, &pair).await {
            // Somebody else's of that name. This one gets another the next time.
            return Ok(false);
        }
        let mut here = if exists { index::read(&app.paths, &pair.here).await? } else { Index::default() };
        let there = match &theirs {
            None => Index::default(),
            Some(Listed { problem: Some(why), .. }) => return Err(Error::msg(why.clone()).into()),
            Some(Listed { stamp: None, .. }) => return Ok(false),
            Some(Listed { stamp: Some(stamp), .. }) => {
                let same = pair.stamps.as_ref().is_some_and(|(h, t)| *h == here.stamp() && t == stamp);
                if same {
                    if ours && !to_play {
                        self.turn(app, &pair, done_with(stamp)).await?;
                    }
                    return Ok(true);
                }
                let path = format!("/v1/sync/instances/{}", pair.there);
                said(app.computers.send(&self.hub()?, "GET", &path, Said::Nothing, Some(ANSWERS)).await?).await?
            }
        };

        let name = self.with(app).await.unwrap_or_default();
        *lock(&self.copying) = Some((pair.here.clone(), name.clone()));
        tell().await;
        let own;
        let progress = match progress {
            Some(progress) => progress,
            None => {
                own = Progress::new(app.sink.clone(), format!("sync:{}", pair.here));
                &own
            }
        };
        let done = self.copy(app, &pair, &mut here, &there, theirs.is_none(), &name, progress, hurry, ours).await;
        *lock(&self.copying) = None;
        if !to_play {
            // Quietly: it is tried again, and the instance says how it is.
            let nothing: Result<()> = Ok(());
            progress.settle(&nothing).await;
        }
        let stamp = done?;
        if !to_play {
            self.turn(app, &pair, done_with(&stamp)).await?;
        }
        Ok(true)
    }

    /// Copy what differs, the hub first. Answers with what the hub has then.
    #[allow(clippy::too_many_arguments)]
    async fn copy(
        &self,
        app: &App,
        pair: &Pair,
        here: &mut Index,
        there: &Index,
        new_there: bool,
        name: &str,
        progress: &Progress,
        mut hurry: Option<watch::Receiver<usize>>,
        ours: bool,
    ) -> Result<String, No> {
        let new_here = here.record.is_empty();
        let agreed = |file: PathBuf| async move {
            serde_json::from_slice::<Base>(&tokio::fs::read(file).await.ok()?).ok()
        };
        let base = match agreed(self.expected(&pair.key)).await.filter(|next| next.is(there)) {
            // It did what it was asked, and this computer went off before it heard.
            Some(next) => Some(next),
            None => agreed(self.paths.sync_base(&pair.key)).await,
        };
        // One side without any is one that is to get it all.
        let empty = Base::default();
        let known = match &base {
            Some(base) if !new_here && !new_there => Known::Since(base),
            None if pair.apart => Known::Apart,
            _ => Known::Since(&empty),
        };
        let ahead = *lock(&self.ahead);
        let one_case = CAPITALS_ARE_THE_SAME
            || self.list.borrow().as_ref().is_some_and(|list| list.windows);
        let mut plan = plan(here, there, known, ahead, one_case);
        if !plan.worlds.is_empty() {
            for world in &plan.worlds {
                self.keep_both(app, pair, world, name).await?;
            }
            *here = index::read(&app.paths, &pair.here).await?;
            plan = super::plan::plan(here, there, known, ahead, one_case);
            if !plan.worlds.is_empty() {
                return Err(No::Later("a world is still being changed".into()));
            }
        }

        let route = |what: &str| format!("/v1/sync/instances/{}/{what}", pair.there);
        let (bring, bytes) = in_order(apply::missing(&app.paths, &pair.here, here, &plan.here));
        if !bring.is_empty() {
            apply::room_for(&app.paths, bytes, &crate::daemon::api::our_name())?;
            progress.stage(&format!("Copying from {name}"), bytes).await;
            let asked = serde_json::to_vec(&bring).map_err(Error::from)?;
            let answer = app
                .computers
                .send(&self.hub()?, "POST", &route("files"), Said::Bytes(asked.into()), None)
                .await?;
            let arrived = Arrived::of(&app.paths, &pair.here);
            let body = answer.bytes_stream();
            let bringing = receive(Box::pin(body), arrived, Some(bring), progress);
            unless_hurried(&mut hurry, bringing).await?.map_err(lost)?;
        }
        let stamp = if plan.there.is_empty() {
            there.stamp()
        } else {
            let mut paths = plan.there.put.keys().chain(&plan.there.delete);
            if hurry.is_some() && !ours && !new_there && paths.any(|path| world_of(path).is_some()) {
                // Played while the hub was off. It has to know before it has all of
                // it, or somebody starts the older one there meanwhile.
                self.turn(app, pair, Turn { take: true, stamp: String::new(), begun: true }).await?;
            }
            let give: Files = self.ask(app, "POST", &route("missing"), &plan.there).await?;
            if !give.is_empty() {
                progress.stage(&format!("Copying to {name}"), give.iter().map(|(_, entry)| entry.size).sum()).await;
                let root = app.paths.instance(&pair.here);
                // It names them back, so it is asked of our own list and not theirs.
                let known = |(path, entry): &(String, _)| plan.there.put.get(path) == Some(entry);
                if !give.iter().all(known) {
                    return Err(Error::msg(format!("{name} asked for something else than was offered")).into());
                }
                let body = send(root, give, true, progress.clone()).boxed();
                let body = reqwest::Body::wrap_stream(body);
                let (hub, route) = (self.hub()?, route("store"));
                let giving = app.computers.send(&hub, "POST", &route, Said::Stream(body), None);
                unless_hurried(&mut hurry, giving).await??;
            }
            // Only when all of it is here already: then this is what both have the
            // moment the hub has done it, whether or not anybody hears of that.
            if plan.here.is_empty() {
                super::write(&self.expected(&pair.key), &plan.next).await?;
            }
            let asked = Apply { from: (!new_there).then(|| there.stamp()), change: plan.there };
            let done: Done = self.ask(app, "POST", &route("apply"), &asked).await?;
            self.has_done(&done);
            // Something else happened there meanwhile. The next time says what.
            done.stamp.ok_or_else(|| No::Later("it was changed there meanwhile".into()))?
        };

        if !plan.here.is_empty() {
            let later = || No::Later("this instance is in use".into());
            let _hold = app.games.hold(&pair.here, None).ok_or_else(later)?;
            if app.games.is_running(&pair.here) {
                return Err(later());
            }
            let still = match new_here {
                true => !apply::is_taken(&app.paths, &pair.here),
                false => index::read(&app.paths, &pair.here).await?.stamp() == here.stamp(),
            };
            if !still {
                return Err(later());
            }
            apply::apply(&app.paths, &pair.here, here, plan.here.clone()).await?;
            app.instances_changed();
        }
        let now = index::read(&app.paths, &pair.here).await?;
        // Whatever else happened to it is found the next time.
        let ours = if plan.here.explains(here, &now) { now.stamp() } else { String::new() };
        super::write(&self.paths.sync_base(&pair.key), &plan.next).await?;
        let _ = tokio::fs::remove_file(self.expected(&pair.key)).await;
        self.keep_pair(&pair.key, |pair| {
            pair.stamps = Some((ours, stamp.clone()));
            pair.step = Some(Utc::now());
            pair.behind = None;
            pair.apart = false;
            pair.made_here = pair.made_there;
        })
        .await?;
        Ok(stamp)
    }

    /// A world somebody played on both computers before either heard of the other.
    /// Ours gets another name, and then both are new to one of the two.
    async fn keep_both(&self, app: &App, pair: &Pair, world: &str, name: &str) -> Result<(), No> {
        let later = || No::Later("this world is in use".into());
        let _hold = app.games.hold(&pair.here, Some(world)).ok_or_else(later)?;
        if app.games.is_running(&pair.here) {
            return Err(later());
        }
        let us = crate::daemon::api::our_name();
        let now = crate::instance::worlds::set_apart(&app.paths, &pair.here, world, &us).await?;
        app.say(
            format!("“{world}” was played on both computers"),
            format!(
                "Neither had the other's changes, so both are kept: “{world}” is the one from \
                 {name}, and “{now}” is the one from here. Delete the one you do not want."
            ),
        );
        Ok(())
    }

    /// Whether what is in the folder of a pair is that instance, and not another
    /// somebody has made since.
    async fn is_ours(&self, app: &App, pair: &Pair) -> bool {
        crate::instance::load(&app.paths, &pair.here).await.is_ok_and(|mine| is_here(pair, &mine))
    }

    async fn turn(&self, app: &App, pair: &Pair, asked: Turn) -> Result<(), No> {
        let path = format!("/v1/sync/instances/{}/turn", pair.there);
        let done: Done = self.ask(app, "POST", &path, &asked).await?;
        self.has_done(&done);
        Ok(())
    }

    fn has_done(&self, done: &Done) {
        *lock(&self.after) = done.rev;
    }

    fn hub(&self) -> Result<String, No> {
        self.kept().with.ok_or(No::Away)
    }

    async fn ask<T: serde::de::DeserializeOwned>(
        &self,
        app: &App,
        method: &str,
        path: &str,
        body: &impl Serialize,
    ) -> Result<T, No> {
        let body = serde_json::to_vec(body).map_err(Error::from)?;
        // Putting a large world in place takes a while on a slow disk.
        let within = Some(ANSWERS * 5);
        let answer = app.computers.send(&self.hub()?, method, path, Said::Bytes(body.into()), within).await?;
        Ok(said(answer).await?)
    }

    // -----------------------------------------------------------------------
    // At this computer
    // -----------------------------------------------------------------------

    pub async fn before_play(
        &self,
        app: &App,
        id: &str,
        anyway: bool,
        progress: &Progress,
    ) -> Result<()> {
        let pair = || self.kept().pairs.into_iter().find(|pair| pair.here == id && !pair.gone);
        let Some(known) = pair() else { return Ok(()) };
        if !self.is_ours(app, &known).await {
            return Ok(());
        }
        let (key, name) = (known.key, self.with(app).await.unwrap_or_default());
        if self.list.borrow().is_none() {
            progress.stage(&format!("Asking {name} whether anything is new"), 0).await;
            self.look_now().await;
        }
        let theirs = || {
            let list = self.list.borrow().clone()?;
            there(&list, &pair()?).cloned()
        };
        if let Some(theirs) = theirs() {
            if let Some(playing) = theirs.playing.filter(|playing| playing.who == Who::Other) {
                let who = if playing.name.is_empty() { &name } else { &playing.name };
                return Err(Error::msg(format!("{who} is playing this now. Quit it there first.")));
            }
            let brought = async {
                if !self.bring(app, &key, true, Some(progress), &|| async {}).await? {
                    return Err(No::Later("It is still being changed there".into()));
                }
                let pair = pair().ok_or(No::Away)?;
                let (_, stamp) = pair.stamps.clone().unwrap_or_default();
                self.turn(app, &pair, Turn { take: true, stamp, begun: false }).await
            };
            self.hurry.send_modify(|waiting| *waiting += 1);
            let brought = brought.await;
            self.hurry.send_modify(|waiting| *waiting -= 1);
            match brought {
                Ok(()) => return Ok(()),
                // It went away just now.
                Err(No::Away) => self.silent(None),
                Err(_) if anyway => return Ok(()),
                Err(No::Later(why)) => {
                    return Err(Error::msg(format!(
                        "Geode could not get the newest copy from {name} ({why}). Try again in a \
                         moment."
                    )))
                }
                Err(No::Never(e)) => {
                    let failed = (super::sentence(&e.to_string()), Instant::now(), FIRST_REST);
                    lock(&self.failed).insert(key, failed);
                    return Err(Error::msg(format!(
                        "Geode could not get the newest copy from {name}: {e}"
                    )))
                }
            }
        }
        if pair().is_some_and(|pair| pair.behind.is_some()) && !anyway {
            return Err(newer_there(&name));
        }
        Ok(())
    }

    /// Look for the hub once more before going by what is written down about it:
    /// Geode may only just have started.
    async fn look_now(&self) {
        let (mut list, mut tries) = (self.list.subscribe(), self.tries.subscribe());
        self.list.send_modify(|_| {});
        let found = async {
            tokio::select! {
                _ = list.wait_for(|list| list.is_some()) => {}
                _ = tries.changed() => {}
            }
        };
        let _ = tokio::time::timeout(LOOKS_FOR, found).await;
    }

    pub async fn before_delete(&self, app: &App, id: &str) -> Result<()> {
        let Some(pair) = self.kept().pairs.into_iter().find(|pair| pair.here == id && !pair.gone) else {
            return Ok(());
        };
        if !self.is_ours(app, &pair).await {
            return Ok(());
        }
        if !self.is_on() {
            // Only here, then. It comes back if this is turned on again.
            return self.drop_pair(&pair.key).await;
        }
        self.keep_pair(&pair.key, |pair| pair.gone = true).await
    }

    pub async fn status(&self, app: &App) -> Result<SyncStatus> {
        let (kept, list) = (self.kept(), self.list.borrow().clone());
        let problem = lock(&self.problem).clone();
        let last = kept.pairs.iter().filter_map(|pair| pair.step).max();
        let known = app.computers.paired().await?;
        let name = self.with(app).await.unwrap_or_default();
        let peers = known.into_iter().map(|computer| {
            let on = kept.with.as_ref() == Some(&computer.id);
            Peer {
                on,
                connected: on && list.is_some(),
                last_synced: last.filter(|_| on),
                problem: match computer.removed {
                    true => Some(format!(
                        "This computer was removed on {}. Pair it again there.",
                        computer.name
                    )),
                    false => problem.clone(),
                }
                .filter(|_| on),
                id: computer.id,
                name: computer.name,
            }
        });
        let mut status = SyncStatus { peers: peers.collect(), ..Default::default() };
        if kept.with.is_none() {
            return Ok(status);
        }
        status.role = Role::Device;
        let copying = lock(&self.copying).as_ref().map(|(id, _)| id.clone());
        for pair in kept.pairs.iter().filter(|pair| !pair.gone) {
            let (mut state, mut since, mut why) = (State::Same, pair.step, None);
            let theirs = list.as_ref().and_then(|list| there(list, pair));
            let playing = theirs.and_then(|theirs| theirs.playing.as_ref());
            if let Some(playing) = playing.filter(|playing| playing.who == Who::Other) {
                (state, since) = (State::Playing, Some(playing.since));
            } else if copying.as_ref() == Some(&pair.here) {
                state = State::Copying;
            } else if list.is_some() {
                if let Some((said, ..)) = lock(&self.failed).get(&pair.key) {
                    (state, why) = (State::Failed, Some(said.clone()));
                } else if pair.stamps.is_none() || pair.behind.is_some() {
                    state = State::Copying;
                }
            } else if pair.behind.is_some() {
                (state, since) = (State::Behind, pair.behind);
            } else if app.is_playing(&pair.here) || lock(&self.waiting).contains(&pair.key) {
                state = State::Waiting;
            } else {
                (state, since) = (State::Away, kept.heard);
            }
            let said = InstanceSync { state, with: name.clone(), since, problem: why };
            status.instances.insert(pair.here.clone(), said);
        }
        Ok(status)
    }

    /// Whether this computer has something the hub has not.
    async fn has_news(&self, app: &App, pair: &Pair) -> bool {
        let Some((here, _)) = &pair.stamps else { return true };
        index::read(&app.paths, &pair.here).await.is_ok_and(|now| now.stamp() != *here)
    }
}

fn done_with(stamp: &str) -> Turn {
    Turn { take: false, stamp: stamp.to_string(), begun: false }
}

/// Do this, unless somebody wants to play and it is not for that.
async fn unless_hurried<T>(
    hurry: &mut Option<watch::Receiver<usize>>,
    work: impl std::future::Future<Output = T>,
) -> Result<T, No> {
    let Some(hurry) = hurry else { return Ok(work.await) };
    tokio::select! {
        done = work => Ok(done),
        _ = hurry.wait_for(|waiting| *waiting > 0) => {
            Err(No::Later("another instance goes first".into()))
        }
    }
}

fn lost(e: Error) -> No {
    match may_pass(&e) {
        true => No::Later(e.to_string()),
        false => No::Never(e),
    }
}

fn since(rev: u64) -> String {
    format!("/v1/sync/since/{rev}/{}", env!("CARGO_PKG_VERSION"))
}

fn there<'a>(list: &'a List, pair: &Pair) -> Option<&'a Listed> {
    let same = |listed: &&Listed| listed.id == pair.there && listed.created_at == pair.made_there;
    list.instances.iter().find(same)
}

fn here<'a>(mine: &'a [Instance], pair: &Pair) -> Option<&'a Instance> {
    mine.iter().find(|mine| is_here(pair, mine))
}

/// Made on either: it takes the hub's date when both are first the same.
fn is_here(pair: &Pair, mine: &Instance) -> bool {
    mine.id == pair.here && [pair.made_here, pair.made_there].contains(&mine.created_at)
}

fn here_is_none(pairs: &[Pair], mine: &Instance) -> bool {
    !pairs.iter().any(|pair| is_here(pair, mine))
}

/// Whether two that nobody has compared are the same instance: joined from the
/// same server, or one is a copy of the other.
fn are_one(mine: &Instance, listed: &Listed) -> bool {
    let joined = mine.joined_server_id.is_some() && mine.joined_server_id == listed.joined_server_id;
    joined || (mine.id == listed.id && mine.created_at == listed.created_at && mine.created_at != 0)
}

fn free_id(wanted: &str, taken: impl Fn(&str) -> bool) -> String {
    let more = (2..).map(|n| format!("{wanted}-{n}"));
    std::iter::once(wanted.to_string()).chain(more).find(|id| !taken(id)).expect("there is always another")
}

/// What an answer says.
async fn said<T: serde::de::DeserializeOwned>(answer: reqwest::Response) -> Result<T, Refused> {
    let bytes = answer.bytes().await.map_err(|_| Refused::Away)?;
    serde_json::from_slice(&bytes)
        .map_err(|_| Refused::Said(500, "The other computer answered with something Geode cannot read.".into()))
}

fn file(paths: &Paths) -> PathBuf {
    paths.sync_dir().join("device.json")
}
