use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex};

use crate::config::Config;
use crate::error::{Error, Result};
use crate::launch::RunningGame;
use crate::meta::ManifestCache;
use crate::paths::Paths;

/// Tracks which instances currently have a game process attached, and which
/// are spoken for without one.
///
/// A synchronous mutex is deliberate: every operation is a map lookup, and the
/// process-exit task must be able to deregister without an async context.
#[derive(Clone, Default)]
pub struct GameRegistry {
    inner: Arc<Mutex<HashMap<String, RunningGame>>>,
    /// Instances whose launch has begun and has not yet spawned a game.
    ///
    /// The map above only knows an instance once there is a process, and a
    /// launch spends the time before that updating from the server and
    /// downloading — rewriting the very files a second launch would read.
    launching: Arc<Mutex<HashSet<String>>>,
    /// Instances whose files Geode is part-way through copying or rewriting.
    ///
    /// The other half of `launching`. Asking [`Self::is_running`] before
    /// zipping a world says the game is stopped *then*; the zip goes on for
    /// minutes, and this is what a launch is refused by while it does.
    held: Arc<Mutex<Vec<Held>>>,
    /// Told whenever a launch or a game begins or ends.
    changed: Arc<tokio::sync::watch::Sender<()>>,
}

/// The jobs somebody can cancel, by the id each reports its progress under.
pub(crate) type Cancels = Arc<Mutex<HashMap<String, Arc<std::sync::atomic::AtomicBool>>>>;

/// Of those, whether one installs into the instance `id`:
/// `install:<instance>:<project>`.
pub(crate) fn is_adding_content(cancels: &Cancels, id: &str) -> bool {
    let into = format!("install:{id}:");
    cancels.lock().is_ok_and(|map| map.keys().any(|job| job.starts_with(&into)))
}

/// An instance, and which world of it — `None` for the instance whole.
type Held = (String, Option<String>);

impl GameRegistry {
    /// Take the launch of `id`, or say what is in its way.
    ///
    /// The claim lasts as long as the returned guard, which the launch holds
    /// until the game is spawned or it gives up. Every refusal is made here
    /// and not beside the caller, so nothing can start a game by a path that
    /// forgot one of them.
    pub fn claim_launch(&self, id: &str) -> Result<LaunchClaim> {
        let fresh = self
            .launching
            .lock()
            .is_ok_and(|mut launching| launching.insert(id.to_string()));
        if !fresh {
            return Err(Error::msg("that instance is already starting"));
        }
        let claim = LaunchClaim {
            launching: self.launching.clone(),
            changed: self.changed.clone(),
            id: id.to_string(),
        };
        // Both asked with the claim already taken, as whoever takes a hold
        // asks about a launch with the hold already taken. Of two that begin
        // at once, then, at least one sees the other; asking first would let
        // each miss the other and both go ahead.
        if self.is_running(id) {
            return Err(Error::msg("that instance is already running"));
        }
        if self.is_held(id) {
            return Err(Error::msg(
                "Wait for Geode to finish with this instance before starting the game. It is \
                 still copying or changing files the game would open.",
            ));
        }
        Ok(claim)
    }

    /// Whether a launch of `id` is preparing right now. What it is doing —
    /// updating from the server, renaming mods — is not to be changed under it.
    pub fn is_launching(&self, id: &str) -> bool {
        self.launching
            .lock()
            .map(|launching| launching.contains(id))
            .unwrap_or(false)
    }

    /// How many launches are preparing, with no process to show for it yet.
    ///
    /// For anything that has to know whether work is in flight without caring
    /// whose: a restart during one of these leaves an instance half-rewritten,
    /// and [`crate::update::restart_would_interrupt`] is the caller.
    pub fn launching_count(&self) -> usize {
        self.launching
            .lock()
            .map(|launching| launching.len())
            .unwrap_or(0)
    }

    /// Hold one world of `id` still, or every file it has with no world named.
    /// `None` when something already holds what was asked for.
    ///
    /// Two worlds of one instance are held side by side, so backing up three
    /// in a row is three backups at once. One world is held once: a delete let
    /// in beside a copy of the same world takes the files out from under it,
    /// and the copy reads as a success.
    pub fn hold(&self, id: &str, world: Option<&str>) -> Option<Hold> {
        let what = (id.to_string(), world.map(str::to_string));
        let mut held = self.held.lock().ok()?;
        let taken = held.iter().any(|(other, theirs)| {
            other == id && (theirs.is_none() || what.1.is_none() || *theirs == what.1)
        });
        if taken {
            return None;
        }
        held.push(what.clone());
        Some(Hold {
            held: self.held.clone(),
            what,
        })
    }

    /// Whether anything holds `id`, or any world in it.
    pub fn is_held(&self, id: &str) -> bool {
        self.held
            .lock()
            .map(|held| held.iter().any(|(other, _)| other == id))
            .unwrap_or(false)
    }

    /// Whether `id` is held whole, which a world of it being copied is not.
    pub fn is_held_whole(&self, id: &str) -> bool {
        self.held
            .lock()
            .map(|held| held.iter().any(|(other, world)| other == id && world.is_none()))
            .unwrap_or(false)
    }

    /// How many instances something holds, counted once each however many of
    /// their worlds it is.
    pub fn held_count(&self) -> usize {
        self.held
            .lock()
            .map(|held| held.iter().map(|(id, _)| id).collect::<HashSet<_>>().len())
            .unwrap_or(0)
    }

    pub fn insert(&self, instance_id: String, game: RunningGame) {
        if let Ok(mut map) = self.inner.lock() {
            map.insert(instance_id, game);
        }
        self.changed.send_replace(());
    }

    pub fn remove(&self, instance_id: &str) {
        if let Ok(mut map) = self.inner.lock() {
            map.remove(instance_id);
        }
        self.changed.send_replace(());
    }

    /// Hears of every launch that ends and every game that begins or ends.
    pub fn changes(&self) -> tokio::sync::watch::Receiver<()> {
        self.changed.subscribe()
    }

    pub fn is_running(&self, instance_id: &str) -> bool {
        self.inner
            .lock()
            .map(|m| m.contains_key(instance_id))
            .unwrap_or(false)
    }

    pub fn running_ids(&self) -> Vec<String> {
        self.inner
            .lock()
            .map(|m| m.keys().cloned().collect())
            .unwrap_or_default()
    }

    pub fn stop(&self, instance_id: &str) -> bool {
        self.inner
            .lock()
            .ok()
            .and_then(|m| m.get(instance_id).map(|g| g.request_stop()))
            .is_some()
    }

    pub fn stop_all(&self) {
        if let Ok(map) = self.inner.lock() {
            for game in map.values() {
                game.request_stop();
            }
        }
    }
}

pub struct AppState {
    pub paths: Paths,
    pub http: reqwest::Client,
    pub manifests: ManifestCache,
    pub connector: crate::connector::SupportCache,
    pub jars: Arc<crate::instance::jar::MetaCache>,
    /// Per-project file coverage, so re-resolving a plan after one edit does
    /// not re-read every mod in it.
    pub plan_support: crate::plan::resolve::SupportCache,
    /// Which CurseForge projects have a Modrinth twin, so a plan that keeps a
    /// genuinely CurseForge-only mod does not re-ask on every save.
    pub plan_twins: crate::plan::prefer::TwinCache,
    pub games: GameRegistry,
    /// Which servers have a process attached, and the pipe to each console.
    pub servers: crate::server::run::ServerRegistry,
    /// Installs of a server's software, one at a time for each.
    pub jobs: Arc<crate::daemon::Jobs>,
    /// Cached so every command does not re-read config.json from disk.
    config: tokio::sync::RwLock<Config>,
    /// Cancellation flags for in-flight installs, keyed by progress id.
    cancels: Cancels,
    /// The offline-play offer a launch's own sign-in failure left behind,
    /// until the window takes it.
    ///
    /// Parked here for the reason `pending_join` below is: the one place that
    /// knows this is worth offering is the step that failed, and the window
    /// comes and takes it afterwards. It used to be asked of the account's
    /// state instead, which answers "this account's token is stale" and not
    /// "this is what went wrong just now" — so pressing Play on an instance
    /// that was already running, which fails before a sign-in is attempted at
    /// all, put a dialog about renewing a sign-in on screen beside an error
    /// about something else entirely.
    offline_offer: Mutex<Option<OfflineOffer>>,
    /// The latest `geode://join` link, validated and normalised, until the
    /// window takes it.
    ///
    /// Every link is parked here, and the `geode://join-link` event is only a
    /// nudge to come and take it. A link that starts the app arrives before
    /// any webview exists to hear an event, and treating the slot as the one
    /// source of truth means the window handles both cases the same way —
    /// and a reload never replays a link that was already taken. A newer link
    /// replaces an older one that was never taken.
    pub pending_join: Mutex<Option<String>>,
    /// The pack server and router mapping, running while anything is shared.
    /// Shared so a listener that could not start can keep trying on a task of
    /// its own.
    pub share: std::sync::Arc<crate::share::service::ShareService>,
    /// This computer being managed from the owner's other devices. Idle in
    /// `geoded`, which is managed with its token.
    pub manage: Arc<crate::manage::service::ManageService>,
    /// The same instances on another of the owner's computers. Idle in `geoded`,
    /// which has none.
    pub sync: Arc<crate::sync::SyncService>,
}

impl AppState {
    pub fn new(paths: Paths, config: Config) -> Self {
        Self {
            paths,
            http: crate::net::client(),
            manifests: ManifestCache::new(),
            connector: crate::connector::SupportCache::new(),
            jars: Default::default(),
            plan_support: crate::plan::resolve::SupportCache::new(),
            plan_twins: crate::plan::prefer::TwinCache::new(),
            games: GameRegistry::default(),
            servers: crate::server::run::ServerRegistry::default(),
            jobs: Default::default(),
            config: tokio::sync::RwLock::new(config),
            cancels: Default::default(),
            offline_offer: Mutex::new(None),
            pending_join: Mutex::new(None),
            share: Default::default(),
            manage: Default::default(),
            sync: Default::default(),
        }
    }

    pub async fn config(&self) -> Config {
        self.config.read().await.clone()
    }

    pub async fn set_config(&self, config: Config) {
        *self.config.write().await = config;
    }

    /// The CurseForge key to search and download with, if there is one. Owned,
    /// because every caller then lends it out as `as_deref()` for the length of
    /// a command.
    pub async fn cf_key(&self) -> Option<String> {
        self.config().await.effective_curseforge_key()
    }

    pub fn register_cancel(&self, id: &str, flag: Arc<std::sync::atomic::AtomicBool>) {
        if let Ok(mut map) = self.cancels.lock() {
            map.insert(id.to_string(), flag);
        }
    }

    pub fn cancel(&self, id: &str) -> bool {
        if let Ok(map) = self.cancels.lock() {
            if let Some(flag) = map.get(id) {
                flag.store(true, std::sync::atomic::Ordering::Relaxed);
                return true;
            }
        }
        false
    }

    pub fn clear_cancel(&self, id: &str) {
        if let Ok(mut map) = self.cancels.lock() {
            map.remove(id);
        }
    }

    /// Whether a mod, or anything else that goes in a folder of its own, is
    /// being installed into the instance `id`.
    pub fn is_adding_content(&self, id: &str) -> bool {
        is_adding_content(&self.cancels, id)
    }

    /// Those jobs, for what outlives a command.
    pub(crate) fn cancels(&self) -> Cancels {
        self.cancels.clone()
    }

    /// How many installs are in flight, counted by the cancellation flags they
    /// registered, and by the place each takes that a device managing this
    /// computer asked for. The same question as [`GameRegistry::launching_count`], for
    /// the other kind of half-written instance a restart can leave behind.
    pub fn installs_in_flight(&self) -> usize {
        let mut jobs = self.jobs.installs();
        if let Ok(map) = self.cancels.lock() {
            jobs.extend(map.keys().cloned());
        }
        jobs.len()
    }

    /// Everything that would be interrupted if this process went away now,
    /// named the way a person reads it: `["2 servers", "Minecraft"]`.
    ///
    /// Here rather than in either caller because there are two —
    /// [`crate::update::restart_would_interrupt`] refusing an update, and the
    /// warning before Geode exits — and two counters would drift within a
    /// month about what "running" means. State owns both registries and both
    /// counters, and is in the headless build as well.
    ///
    /// Servers lead, because a server may have other people on it and a region
    /// file killed mid-save is somebody else's loss, where a game is the
    /// owner's own session on their own machine. Both are named: this is read
    /// out to somebody deciding whether to go ahead, and "something is
    /// running" is not a thing anybody can decide on.
    pub fn what_is_running(&self) -> Vec<String> {
        let mut what = Vec::new();
        match self.servers.running_ids().len() {
            0 => {}
            1 => what.push("a server".to_string()),
            n => what.push(format!("{n} servers")),
        }
        match self.games.running_ids().len() {
            0 => {}
            1 => what.push("Minecraft".to_string()),
            n => what.push(format!("{n} copies of Minecraft")),
        }
        // A start that has not spawned yet is in neither registry, and it is
        // the worst thing to walk into: a Spigot server is five to fifteen
        // minutes of BuildTools, a Paper one a 50 MB download, and closing the
        // window used to warn about nothing and then kill it. See
        // [`crate::server::run::ServerRegistry::starting_count`].
        match self.servers.starting_count() {
            0 => {}
            1 => what.push("a server that is still starting".to_string()),
            n => what.push(format!("{n} servers that are still starting")),
        }
        match self.servers.archiving_count() {
            0 => {}
            1 => what.push("a server Geode is still backing up or restoring".to_string()),
            n => what.push(format!("{n} servers Geode is still backing up or restoring")),
        }
        match self.games.launching_count() {
            0 => {}
            1 => what.push("a launch that is still preparing".to_string()),
            n => what.push(format!("{n} launches that are still preparing")),
        }
        // Nothing gets to finish on the way out, so a backup cut off here is
        // no backup and a restore cut off is half of one world over another.
        match self.games.held_count() {
            0 => {}
            1 => what.push("an instance Geode is still copying or changing".to_string()),
            n => what.push(format!("{n} instances Geode is still copying or changing")),
        }
        // Said by name, because the other computer is where it will be missed.
        if let Some(name) = self.sync.copying() {
            what.push(format!("a copy to or from {name}"));
        }
        match self.installs_in_flight() {
            0 => {}
            1 => what.push("an install that is still running".to_string()),
            n => what.push(format!("{n} installs that are still running")),
        }
        what
    }
    /// Leave an offline-play offer for the window: this instance's launch could
    /// not renew `username`'s sign-in, and playing offline is the way past it.
    pub fn offer_offline_play(&self, instance_id: String, username: String) {
        if let Ok(mut slot) = self.offline_offer.lock() {
            *slot = Some(OfflineOffer {
                instance_id,
                username,
            });
        }
    }

    /// Forget any offer left by an earlier launch.
    ///
    /// Called by a launch before it can refuse for any reason, so an offer is
    /// only ever answered to the failure that left it.
    pub fn clear_offline_offer(&self) {
        if let Ok(mut slot) = self.offline_offer.lock() {
            *slot = None;
        }
    }

    /// Take the offer left for `instance_id`, if the offer is for that
    /// instance.
    ///
    /// Taken rather than read, because it answers one failure once: a dialog
    /// that could be raised twice from one sign-in problem is a dialog that
    /// outlives the thing it is about.
    ///
    /// Compared before it is taken, because there is one slot for every
    /// instance. Taking first meant a question about any other instance threw
    /// the offer away: the dialog the failed launch left it for never came up,
    /// because something else on screen had asked first.
    pub fn take_offline_play_offer(&self, instance_id: &str) -> Option<String> {
        let mut slot = self.offline_offer.lock().ok()?;
        if !slot
            .as_ref()
            .is_some_and(|offer| offer.instance_id == instance_id)
        {
            return None;
        }
        slot.take().map(|offer| offer.username)
    }
}

/// A launch that could not renew its account's sign-in, and the name that
/// account would play under offline.
struct OfflineOffer {
    /// The instance whose launch failed. The window asks about the instance it
    /// just failed to start, so an offer from another one is nothing to do
    /// with the error on screen.
    instance_id: String,
    username: String,
}

/// One instance's launch, held from [`GameRegistry::claim_launch`] until
/// dropped.
///
/// A guard rather than a pair of calls, so a launch that returns early — an
/// account problem, a failed update, a panic — still frees the instance.
#[derive(Debug)]
#[must_use = "a launch is only claimed for as long as this is kept"]
pub struct LaunchClaim {
    launching: Arc<Mutex<HashSet<String>>>,
    changed: Arc<tokio::sync::watch::Sender<()>>,
    id: String,
}

impl Drop for LaunchClaim {
    fn drop(&mut self) {
        if let Ok(mut launching) = self.launching.lock() {
            launching.remove(&self.id);
        }
        self.changed.send_replace(());
    }
}

/// One world, or one instance whole, held from [`GameRegistry::hold`] until
/// dropped — a guard for the reason [`LaunchClaim`] is one.
#[derive(Debug)]
#[must_use = "nothing is held once this is dropped"]
pub struct Hold {
    held: Arc<Mutex<Vec<Held>>>,
    what: Held,
}

impl Drop for Hold {
    fn drop(&mut self) {
        if let Ok(mut held) = self.held.lock() {
            held.retain(|other| *other != self.what);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two launches of one instance would update it from its server twice at
    /// once, each over the other's files. The second is turned away until the
    /// first has the game running, or has given up.
    #[test]
    fn a_second_launch_of_the_same_instance_waits_for_the_first() {
        let games = GameRegistry::default();

        let first = games
            .claim_launch("survival")
            .expect("nothing holds it yet");
        assert!(games.is_launching("survival"));
        let refused = games.claim_launch("survival").expect_err("one is under way");
        assert_eq!(refused.to_string(), "that instance is already starting");
        // And the refusal has not let go of the claim it was refused by.
        assert!(games.is_launching("survival"));

        // Another instance is nobody else's business.
        let other = games
            .claim_launch("creative")
            .expect("a different instance");
        assert!(games.is_launching("creative"));
        drop(other);
        assert!(!games.is_launching("creative"));

        // The game is registered before the launch lets go, so there is no
        // moment between the two for a third to slip into.
        games.insert("survival".into(), RunningGame::none_really());
        drop(first);
        assert!(!games.is_launching("survival"));
        let refused = games.claim_launch("survival").expect_err("it is running");
        assert_eq!(refused.to_string(), "that instance is already running");
        assert!(!games.is_launching("survival"), "a refused launch kept its claim");

        games.remove("survival");
        assert!(games.claim_launch("survival").is_ok());
    }

    /// A launch is refused for as long as anything holds the instance, and one
    /// world held twice is the other thing a hold is for: a delete beside a
    /// copy of the same world leaves a copy with files missing that reads as
    /// whole.
    #[test]
    fn an_instance_something_holds_is_not_launched() {
        let games = GameRegistry::default();

        let home = games.hold("survival", Some("home")).expect("nothing holds it");
        assert!(games.hold("survival", Some("home")).is_none(), "one world, held twice");
        assert!(games.hold("survival", None).is_none(), "held whole around a held world");
        // Another world of the same instance is its own.
        let nether = games.hold("survival", Some("nether")).expect("a different world");
        assert_eq!(games.held_count(), 1, "one instance, however many worlds");

        let refused = games.claim_launch("survival").expect_err("two worlds are held");
        assert!(refused.to_string().starts_with("Wait for Geode to finish"), "{refused}");
        assert!(!games.is_launching("survival"), "a refused launch kept its claim");
        assert!(games.claim_launch("creative").is_ok(), "a different instance");

        // Until the last of them lets go, and not the first.
        drop(home);
        assert!(games.claim_launch("survival").is_err(), "one world is still held");
        drop(nether);
        assert!(games.claim_launch("survival").is_ok());

        // Held whole, it is held in every part.
        let whole = games.hold("survival", None).expect("nothing holds it");
        assert!(games.hold("survival", Some("home")).is_none());
        assert!(games.claim_launch("survival").is_err());
        drop(whole);
        assert!(games.claim_launch("survival").is_ok());
    }

    /// Quitting part-way through a world backup leaves half an archive, and
    /// part-way through a restore half a world, so exiting has to say so — as
    /// it does for a launch or a server's start, which are no more visible.
    #[test]
    fn an_instance_part_way_through_a_copy_is_something_to_interrupt() {
        let scratch = crate::paths::Scratch::new("state-held-running");
        let state = AppState::new(scratch.paths.clone(), crate::config::Config::default());

        let home = state.games.hold("survival", Some("home")).unwrap();
        let _nether = state.games.hold("survival", Some("nether")).unwrap();
        assert_eq!(
            state.what_is_running(),
            vec!["an instance Geode is still copying or changing".to_string()]
        );
        let _other = state.games.hold("creative", None).unwrap();
        assert_eq!(
            state.what_is_running(),
            vec!["2 instances Geode is still copying or changing".to_string()]
        );
        drop((home, _nether, _other));
        assert!(state.what_is_running().is_empty());
    }

    /// One the window started has a flag to cancel it by, and one a device asked
    /// for has none. One with both is still one.
    #[test]
    fn an_install_somebody_asked_for_from_another_device_is_something_to_interrupt() {
        let scratch = crate::paths::Scratch::new("state-remote-install");
        let state = AppState::new(scratch.paths.clone(), crate::config::Config::default());
        let job = state.jobs.claim("server:survival");
        let _backup = state.jobs.claim("server-backup:survival");
        assert_eq!(state.installs_in_flight(), 1);
        state.register_cancel("server:survival", Default::default());
        assert_eq!(state.installs_in_flight(), 1);
        drop(job);
        state.clear_cancel("server:survival");
        assert_eq!(state.installs_in_flight(), 0);
    }

    /// A start that has not spawned yet was invisible here, and that is the
    /// one nobody can get back: a Spigot build is fifteen minutes of
    /// BuildTools, and closing the window said there was nothing to interrupt
    /// and then killed it. Both callers read this one list, so an update is
    /// refused during a build for the same reason.
    #[test]
    fn a_server_part_way_through_starting_is_something_to_interrupt() {
        let scratch = crate::paths::Scratch::new("state-what-is-running");
        let state = AppState::new(scratch.paths.clone(), crate::config::Config::default());
        assert!(state.what_is_running().is_empty());

        let claim = state.servers.claim_start("survival").expect("nothing holds it");
        assert_eq!(
            state.what_is_running(),
            vec!["a server that is still starting".to_string()]
        );

        // And once there is a process it is counted once, not twice: the
        // claim outlives the registry insert by a few statements.
        let (_typed, _console) = state
            .servers
            .fake_start("survival", crate::server::ServerKind::Paper);
        assert_eq!(state.what_is_running(), vec!["a server".to_string()]);

        drop(claim);
        assert_eq!(state.what_is_running(), vec!["a server".to_string()]);

        // A backup of a running server is the running server. Of a stopped
        // one, or going back over one, it is the only thing there is to name.
        let taking = state.servers.claim_backup("survival").unwrap();
        assert_eq!(state.what_is_running(), vec!["a server".to_string()]);
        state.servers.remove("survival");
        assert_eq!(
            state.what_is_running(),
            vec!["a server Geode is still backing up or restoring".to_string()]
        );
        drop(taking);
        let _restoring = state.servers.claim_restore("survival").unwrap();
        assert_eq!(
            state.what_is_running(),
            vec!["a server Geode is still backing up or restoring".to_string()]
        );
    }

    /// The offer belongs to the failure that left it: the launch of one
    /// instance, once, and only until something else is tried.
    ///
    /// A dialog headed "Geode could not renew Notch's Microsoft sign-in" shown
    /// next to "that instance is already running" was two contradictory
    /// reasons on screen at once, which is what asking the account's state
    /// instead of the failure used to do.
    #[test]
    fn an_offline_play_offer_answers_one_launch_and_no_other() {
        let state = AppState::new(
            crate::paths::Paths {
                root: std::env::temp_dir().join("geode-offline-offer"),
            },
            crate::config::Config::default(),
        );

        // Nothing has failed, so there is nothing to offer.
        assert_eq!(state.take_offline_play_offer("survival"), None);

        state.offer_offline_play("survival".into(), "Notch".into());
        // Not the instance the dialog would be about.
        assert_eq!(state.take_offline_play_offer("creative"), None);
        // And asking about one is a question, not an answer: there is one slot
        // for every instance, and taking from it before reading whose it was
        // meant a row nobody failed to launch could destroy a live offer.
        assert_eq!(
            state.take_offline_play_offer("survival"),
            Some("Notch".to_string()),
            "an offer was destroyed by a question about another instance",
        );

        // Answered once, and not again: the error it belongs to is on screen
        // once.
        state.offer_offline_play("survival".into(), "Notch".into());
        assert_eq!(
            state.take_offline_play_offer("survival"),
            Some("Notch".to_string())
        );
        assert_eq!(state.take_offline_play_offer("survival"), None);

        // And a launch that gets as far as refusing for another reason clears
        // it first, so the refusal is answered on its own terms.
        state.offer_offline_play("survival".into(), "Notch".into());
        state.clear_offline_offer();
        assert_eq!(state.take_offline_play_offer("survival"), None);
    }
}
