//! `geoded`: Geode's servers, on a machine with nobody sitting at it.
//!
//! The same library the desktop app drives, driven by a process with no window.
//! It exists so a server can keep running when Geode is closed, on a box in a
//! cupboard or a rented host, and still be managed from the app. The container
//! files under `container/` are what it was written for.
//!
//! This is the shell only — the equivalent of `lib.rs` and `desktop.rs` for the
//! app. The app itself answers with the same listener and the same routes when its
//! owner manages it from another device ([`crate::manage`]), and what differs is
//! [`Guard`]. Every bit of work it does belongs to the module that owns it:
//! `server::` installs and starts servers, `paths::` knows where things live,
//! `events::` is where anything that happens goes. Nothing here reimplements a
//! command.
//!
//! # What it does
//!
//! Reads [`Settings`] from the environment, prepares `GEODE_HOME`, runs the
//! scheduled tasks every server has, serves [`api`]'s routes and [`console`]'s
//! sockets through [`serve`]'s listener, over TLS with a certificate it makes
//! for itself and whose fingerprint it says at start, and on SIGTERM stops every running
//! server the way the app stops one before exiting ([`shutdown`]).
//!
//! # What it does not do
//!
//! * **No users.** One token, held by whoever administers the host. There are
//!   no accounts, no roles and no audit of who did what; a person you give the
//!   token to can do everything.
//! * **No instances.** The app launches the game; a host runs servers. Nothing
//!   here exposes `instance::` or `launch::`, and a machine in a cupboard has
//!   no screen to render one on.
//!
//! # Moving a server here, and taking one away
//!
//! Built: [`crate::server::transfer`] is the format and both halves of the
//! work, two routes in [`api`] are this side of it, and `crate::remote` is the
//! app's. The decisions the owner made, and what each one rests on, are in
//! `server/transfer.rs`'s own header; the four worth knowing from here are:
//!
//! * **Everything in the server travels** — `server.json`, the whole of
//!   `run/`, `media/` and `backups/` — as bytes. That is not a reversal of the
//!   pack format's references-over-bytes rule: a transfer is one person's own
//!   files moving between two of their own machines, with nothing
//!   redistributed, and a host re-fetching the mods would need that person's
//!   CurseForge key and would lose any version since taken down.
//! * **The app drives both directions**, because a host cannot reach a desktop
//!   machine behind NAT — the thing `share/host.rs` already is. So the routes
//!   are an upload and a download, with ceilings of their own rather than
//!   [`api::MAX_BODY`], which is sized for settings.
//! * **Nothing is deleted until the other side is proved complete.** Verified
//!   by a per-file digest list, not by a byte count, and the delete is the
//!   mover's own second request — this host never removes a server because
//!   somebody downloaded it.
//! * **A copy arrives unshared; a move carries the password, stopped.** Two
//!   machines serving one pack under one password is two servers players
//!   cannot tell apart, and a moved server's certificate is the new machine's,
//!   so every link already handed out has to be taken again. The Share tab
//!   already knows how to say that, which is why `share.link.json` travels.

pub mod api;
pub mod console;
pub mod lock;
pub mod serve;
pub mod settings;
pub mod shutdown;
pub mod sync;
pub mod token;
mod whole;

use std::collections::HashSet;
use std::sync::{Arc, Mutex, MutexGuard};

use tokio::sync::Semaphore;

use crate::error::{Context, Result};
use crate::events::EventSink;
use crate::instance::jar::MetaCache;
use crate::manage::door::Door;
use crate::paths::Paths;
use crate::server::run::ServerRegistry;
use crate::share::identity::Identity;
use crate::share::service::ShareService;
use crate::state::AppState;
use crate::sync::SyncService;

pub use console::Console;
pub use settings::Settings;
pub use token::Token;

/// The part of [`AppState`] that a route needs.
///
/// Not a copy of it: the registry of running servers and the jobs are the very
/// ones the app's own window works with, when it is the app that is answering
/// ([`crate::manage`]). That is what lets a route call exactly the function the
/// matching Tauri command calls, with exactly the same arguments, and have each
/// of the two refuse what the other is in the middle of.
#[derive(Clone)]
pub struct Shared {
    pub paths: Paths,
    pub http: reqwest::Client,
    pub servers: ServerRegistry,
    pub jars: Arc<MetaCache>,
    pub jobs: Arc<Jobs>,
}

impl Shared {
    pub fn of(state: &AppState) -> Self {
        Self {
            paths: state.paths.clone(),
            http: state.http.clone(),
            servers: state.servers.clone(),
            jars: state.jars.clone(),
            jobs: state.jobs.clone(),
        }
    }
}

/// Who may ask for anything.
pub enum Guard {
    /// `geoded`: whoever has the token.
    Token(Token),
    /// The app: the devices paired with it, by the certificate each shows.
    Devices(Arc<Door>),
}

/// Everything a request needs, and the only thing passed to a route.
pub struct Host {
    pub state: Shared,
    /// Where the library's events go: standard output or the app's window, and
    /// every open console.
    pub sink: EventSink,
    pub console: Arc<Console>,
    pub guard: Guard,
    /// The ceiling on one server's heap, if the admin set one.
    pub max_heap_mb: Option<u32>,
    /// Console sockets left, of [`console::MAX_SOCKETS`].
    pub sockets: Arc<Semaphore>,
    /// The one transfer this host will take at a time.
    ///
    /// A staging directory is the largest thing the holder of the token can
    /// make this host allocate, so the ceiling on one arriving server is only
    /// a ceiling if there is one of them: see [`api`]'s header.
    pub transfers: Arc<Semaphore>,
    /// All of it, on a host: see [`whole`]. The app keeps it to its own window.
    pub app: Option<Arc<AppState>>,
    /// The sharing, which has to hear of a server that was deleted.
    pub share: Option<Arc<ShareService>>,
    /// The app's instances, for a device that has the same. `geoded` has none.
    pub sync: Option<Arc<SyncService>>,
    /// Why this host has no sandbox of its own, or `None` when it is in one:
    /// see [`lock`].
    pub unlocked: Option<String>,
}

/// The work this host is still doing for requests it has already answered.
///
/// An install and a backup answer 202 and go on without the connection, so
/// nothing about the request bounds them: a client retrying in a loop had one
/// more download, or one more archive of the whole world, for every request it
/// sent. So each is held to one at a time for each server, by the name it
/// reports its progress under.
///
/// Only that work, and not every install or backup there is. A scheduled
/// backup, and the software a start puts back when it is missing, take no
/// place here and can run beside one that did. Neither can pile up: the ticker
/// waits for the backup it took, and a server already starting refuses a
/// second start. Neither does a backup taken in the app's window while a device
/// takes one: each has a name of its own.
#[derive(Default)]
pub struct Jobs {
    under_way: Mutex<HashSet<String>>,
}

impl Jobs {
    fn lock(&self) -> MutexGuard<'_, HashSet<String>> {
        self.under_way.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Take the one place for a job of this name, or nothing if one is already
    /// under way.
    pub fn claim(self: &Arc<Self>, name: &str) -> Option<Job> {
        self.lock().insert(name.to_string()).then(|| Job {
            jobs: self.clone(),
            name: name.to_string(),
        })
    }

    /// The installs of a server's software among them. A backup is asked about
    /// at [`ServerRegistry::archiving_count`].
    pub fn installs(&self) -> HashSet<String> {
        self.lock().iter().filter(|name| name.starts_with("server:")).cloned().collect()
    }
}

/// A job's place among [`Jobs`], given back when it is dropped.
pub struct Job {
    jobs: Arc<Jobs>,
    name: String,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.jobs.lock().remove(&self.name);
    }
}

impl Host {
    pub fn new(state: Arc<AppState>, token: Token, max_heap_mb: Option<u32>) -> Self {
        let console = Arc::new(Console::default());
        Self {
            max_heap_mb,
            share: Some(state.share.clone()),
            app: Some(state.clone()),
            ..Self::over(Shared::of(&state), Guard::Token(token), console.clone(), console)
        }
    }

    /// A host that reports to `sink`, which passes on to `console` what happens.
    pub fn over(state: Shared, guard: Guard, sink: EventSink, console: Arc<Console>) -> Self {
        Self {
            state,
            sink,
            console,
            guard,
            max_heap_mb: None,
            sockets: Arc::new(Semaphore::new(console::MAX_SOCKETS)),
            transfers: Arc::new(Semaphore::new(1)),
            app: None,
            share: None,
            sync: None,
            unlocked: None,
        }
    }
}

/// Start the host and run until it is asked to stop. `unlocked` is why it is
/// not in a sandbox of its own, or `None` when it is in one.
pub async fn run(unlocked: Option<String>) -> Result<()> {
    let settings = Settings::from_env()?;
    let paths = Paths::new();
    paths
        .ensure_all()
        .await
        .ctx(format!("preparing {}", paths.root.display()))?;
    // Nothing can be arriving yet, so anything in `transfers/` is an upload
    // this host dropped when it was last restarted — up to 64 GiB of a disk it
    // also runs servers from, that nothing reads and nothing else would ever
    // remove. See [`crate::server::transfer::sweep`].
    crate::server::transfer::sweep(&paths).await;

    let config = crate::config::Config::load(&paths).await.unwrap_or_else(|e| {
        crate::ownlog::say(format!("starting with default settings: {e}"));
        crate::config::Config::default()
    });
    let mut host = Host::new(
        Arc::new(AppState::new(paths.clone(), config)),
        settings.token,
        settings.max_heap_mb,
    );
    host.unlocked = unlocked;
    let host = Arc::new(host);

    // What [`Settings`] noticed about how this host was configured and would
    // not refuse to start over — the token file's permissions, today. Through
    // the sink rather than printed, so it lands in a container's log beside
    // everything else; and here rather than in `settings.rs`, which has no sink
    // and should not grow one to say a sentence.
    for warning in settings.warnings {
        notice(&host.sink, warning);
    }
    if let Some(why) = &host.unlocked {
        notice(
            &host.sink,
            format!(
                "not in a sandbox of its own, so somebody who broke in would reach whatever \
                 this account can. {why}"
            ),
        );
    }
    // Only the app writes these two, so this is the app's own folder: the one
    // a host is in when nobody said otherwise.
    if paths.accounts_file().exists() || paths.hosts_file().exists() {
        notice(
            &host.sink,
            format!(
                "The Geode app keeps its sign-ins in {} too, where somebody who broke into this \
                 host could read them. Set GEODE_HOME to a folder only the host uses.",
                paths.root.display()
            ),
        );
    }

    // The scheduled backups and commands each server carries. The app runs
    // this same loop; a host that did not would be a host where a server's
    // nightly backup silently stopped happening the moment it was moved here.
    let ticker = tokio::spawn(crate::server::schedule::ticker(
        host.sink.clone(),
        paths.clone(),
        host.state.servers.clone(),
    ));

    let identity = match settings.plain_http {
        true => None,
        false => Some(Identity::for_host(&paths).await?),
    };
    let tls = identity.as_ref().map(Identity::server_config).transpose()?;
    let listener = serve::Listener::start(settings.listen, host.clone(), tls).await?;
    notice(
        &host.sink,
        format!(
            "listening on {}, data in {}",
            listener.local_addr,
            paths.root.display()
        ),
    );
    // Last on its line, so it can be picked up with a double click.
    if let Some(identity) = &identity {
        notice(
            &host.sink,
            format!(
                "certificate fingerprint, to check when Geode asks about this host: {}",
                identity.pin().to_hex()
            ),
        );
    }

    // What was shared before is again, as when the app opens.
    if let Some(app) = &host.app {
        app.share.reconcile(app, Some(host.sink.clone())).await;
    }
    // After the listener, so a server that takes a while to come up does not
    // hold off the route that would let somebody ask what is going on.
    start_the_ones_asked_for(&host).await;

    if host.unlocked.is_none() {
        lock::told_to_stop().await;
    } else {
        shutdown::asked_to_stop().await;
    }
    // The ticker first, so nothing new starts while we are stopping — a
    // scheduled backup begun now would be racing the shutdown below for the
    // same files. It does not stop one already running: `backup::create` zips
    // inside a blocking task that no abort reaches. A host killed during one
    // leaves a `.part` that is never listed as a backup, so what is lost is the
    // backup, which is the reason the grace period below is generous rather
    // than tight.
    ticker.abort();
    notice(
        &host.sink,
        "stopping: asking every running server to shut down",
    );
    listener.stop().await;
    if let Some(app) = &host.app {
        app.share.shutdown().await;
    }

    let killed = shutdown::stop_running(&host.state.servers, shutdown::STOP_LIMIT).await;
    if !killed.is_empty() {
        notice(
            &host.sink,
            format!(
                "killed after {} seconds without shutting down: {} — check these worlds",
                shutdown::STOP_LIMIT.as_secs(),
                killed.join(", ")
            ),
        );
    }
    notice(&host.sink, "stopped");
    Ok(())
}

/// Start the servers whose owner asked for them to come back.
///
/// `restart: unless-stopped` in the compose file brings back the daemon and
/// its listener, which is why a host could come up healthy — `/health`
/// answering, the container green — with every world offline and nothing
/// saying so. This is what makes that promise reach the servers.
///
/// Only the ones asked for, one switch at a time: a host that restored
/// whatever happened to be running would also restore a server stopped
/// deliberately a moment before the machine went down. Each failure is said
/// and then stepped over, because one server that will not install is not a
/// reason to leave the others down.
async fn start_the_ones_asked_for(host: &Arc<Host>) {
    let Ok(servers) = crate::server::list(&host.state.paths).await else {
        return;
    };
    for server in servers.into_iter().filter(|s| s.settings.start_with_host) {
        notice(&host.sink, format!("starting {} with the host", server.name));
        if let Err(e) = crate::server::run::start(
            &host.sink,
            &host.state.paths,
            &host.state.http,
            &host.state.servers,
            &server.id,
            host.max_heap_mb,
        )
        .await
        {
            notice(&host.sink, format!("could not start {}: {e}", server.name));
        }
    }
}

/// Something the person running the host should see, said through the sink
/// rather than printed — so it goes wherever events go, and into the host's own
/// log, which is still there when the container and its output are not.
fn notice(sink: &EventSink, message: impl Into<String>) {
    let message = message.into();
    crate::ownlog::record(&message);
    sink.emit(
        "geode://daemon",
        serde_json::json!({ "message": message }),
    );
}

#[cfg(test)]
mod tests {
    use crate::paths::Scratch;
    use crate::server::ServerKind;

    /// A host brings back the servers whose owner asked for it, and only
    /// those.
    ///
    /// `restart: unless-stopped` restores the daemon and its listener, so a
    /// host could come up with `/health` answering, the container green, and
    /// every world offline with nothing saying why. It is deliberately not
    /// "whatever was running": a server stopped a minute before the power went
    /// out should stay stopped, and which worlds are worth having online is
    /// the admin's call rather than an inference.
    #[tokio::test]
    async fn a_host_starts_the_servers_that_asked_to_come_back() {
        let scratch = Scratch::new("daemon-autostart");
        let paths = scratch.paths.clone();

        let mut wanted =
            crate::server::create(&paths, "Survival".into(), ServerKind::Paper, "1.21.1".into())
                .await
                .unwrap();
        wanted.settings.start_with_host = true;
        wanted.save(&paths).await.unwrap();

        // Left alone, and named differently so the console can be read.
        crate::server::create(&paths, "Creative".into(), ServerKind::Paper, "1.21.1".into())
            .await
            .unwrap();

        let host = super::serve::tests::host(&scratch);
        let mut lines = host.console.subscribe();
        super::start_the_ones_asked_for(&host).await;

        let mut said = Vec::new();
        while let Ok(event) = lines.try_recv() {
            if let Some(line) = event.payload.get("message").and_then(|v| v.as_str()) {
                said.push(line.to_string());
            }
        }
        let all = said.join(" | ");
        assert!(
            all.contains("starting Survival with the host"),
            "the server that asked was not started: {all}"
        );
        assert!(
            !all.contains("Creative"),
            "a server that did not ask was started: {all}"
        );
        // Neither has a jar, so the one that was asked for fails — and says
        // so rather than taking the host down with it.
        assert!(
            all.contains("could not start Survival"),
            "a failure must be said, not swallowed: {all}"
        );
        let logged = crate::ownlog::heard();
        assert!(
            logged.iter().any(|line| line.starts_with("could not start Survival")),
            "and be there to read later: {logged:?}"
        );
    }

    /// Both listeners this codebase binds clear `IPV6_V6ONLY`.
    ///
    /// Read out of the source because a run on Linux cannot measure it: the
    /// flag is off there to begin with, so
    /// `serve::tests::an_ipv6_listener_answers_an_ipv4_client_too` passes
    /// whether or not anybody set it, and `cargo test --lib` said nothing
    /// while `GEODE_LISTEN=[::]:25570` on Windows was refusing every IPv4
    /// client it had just been recommended to. `grep -rn only_v6` coming back
    /// with one site is how that was found; this is that grep, kept.
    ///
    /// Here rather than in `serve.rs` for the obvious reason: a test that
    /// looks for this call in the file it is written in would find its own
    /// spelling of it and pass on nothing at all.
    #[test]
    fn both_listeners_clear_the_windows_ipv6_only_flag() {
        for (file, source) in [
            ("daemon/serve.rs", include_str!("serve.rs")),
            ("share/host.rs", include_str!("../share/host.rs")),
        ] {
            // Comments stripped before looking, or this is satisfied by the
            // prose explaining the call instead of by the call. It was, the
            // first time it was written: `serve.rs` names the call in the doc
            // comment on its own test, so inverting the real one left this
            // green. Which is the whole failure mode this test is about.
            let code = source
                .lines()
                .filter(|line| !line.trim_start().starts_with("//"))
                .collect::<Vec<_>>()
                .join("\n");
            assert!(
                code.contains("set_only_v6(false)"),
                "{file} binds a listener without clearing IPV6_V6ONLY, so an \
                 IPv6 address there refuses every IPv4 client on Windows — \
                 including the machine's own 127.0.0.1. If the two listeners \
                 now share one bind, point this test at the file that holds it"
            );
        }
    }

    /// Nothing that compiles the desktop app compiles this module.
    ///
    /// Tauri is behind the `desktop` feature and hands the default build
    /// several Cargo features for free, so a dependency the host needs spelled
    /// out can go missing while `cargo test --lib` and `cargo clippy
    /// --all-targets` stay green — `toml`'s `serde` and `std` did exactly
    /// that. CLAUDE.md therefore asks for `--no-default-features` as well, and
    /// a rule nothing enforces is a rule a tired afternoon skips: without this
    /// a green run would mean the app builds, and the container image that
    /// nobody here builds locally would fail on whoever pulled it.
    ///
    /// Read rather than asserted in prose, in the same spirit as
    /// `commands::tests::every_command_in_this_file_is_reachable_from_the_handler_list`:
    /// the check lives in a file this crate does not otherwise touch, so the
    /// only place the two can be held to each other is here.
    #[test]
    fn ci_compiles_the_headless_build_and_not_only_the_app() {
        let workflow = include_str!("../../../.github/workflows/build.yml");

        // The `check` job alone, not the release jobs below it: a bundle is a
        // desktop app by definition and `host` builds the headless binary it
        // ships, so a `--no-default-features` in either would satisfy this
        // while a push compiled nothing of `daemon/` at all. A job's own key
        // sits at two spaces and nothing inside a job does, so the next one
        // of those ends the job.
        let starts_a_job = |line: &str| {
            line.starts_with("  ") && !line.starts_with("   ") && !line.starts_with("  #")
        };
        let checks = workflow
            .lines()
            .skip_while(|line| *line != "  check:")
            .skip(1)
            .take_while(|line| !starts_a_job(line));

        // A step that runs it, not a comment that mentions it — including the
        // comment beside the step itself, which explains why it is there.
        assert!(
            checks.into_iter().any(|line| {
                line.contains("run:")
                    && line.contains("cargo")
                    && line.contains("--no-default-features")
            }),
            "no step in build.yml's check job compiles the headless build, so \
             nothing in CI builds `geoded` or `daemon/` at all"
        );
    }

    /// The image builds its dependencies before the source is copied in, with an
    /// empty file standing in for everything the manifest names. Cargo reads
    /// them all, so a `[[test]]` with no such file stops the image from building,
    /// and nothing would say so before a release: only that builds it.
    #[test]
    fn the_image_has_a_stand_in_for_every_test_the_manifest_names() {
        let manifest: toml::Table = include_str!("../../Cargo.toml").parse().unwrap();
        let image = include_str!("../../../container/Dockerfile");
        for test in manifest["test"].as_array().unwrap() {
            let file = format!("> tests/{}.rs", test["name"].as_str().unwrap());
            assert!(image.contains(&file), "container/Dockerfile makes no stand-in {file}");
        }
    }

    /// The universal macOS bundle asks for a binary nothing builds.
    ///
    /// `tauri build --target universal-apple-darwin` lipos the *app's* binary
    /// into `target/universal-apple-darwin/release/` and stops there, but the
    /// bundler then copies every binary the crate declares out of that same
    /// directory — `geoded` included, because the Tauri CLI only skips a
    /// `[[bin]]` whose `required-features` are missing from the build command
    /// and this one has none to skip on. So the first release bundled on
    /// Windows and Linux and died on macOS: "Failed to copy binary from
    /// …/universal-apple-darwin/release/geoded".
    ///
    /// Gating `geoded` behind a feature is the fix Cargo offers and is not
    /// available: `container/Dockerfile` builds it with
    /// `--no-default-features --bin geoded`, which enables no feature at all,
    /// so a gate would stop the image producing a host binary. The release
    /// job makes the file instead, and this is what keeps it making it — the
    /// one thing standing between a macOS release and the error above.
    #[test]
    fn the_macos_release_builds_the_universal_host_the_bundler_copies() {
        let workflow = include_str!("../../../.github/workflows/build.yml");

        let made = workflow
            .find("target/universal-apple-darwin/release/geoded")
            .expect(
                "nothing in build.yml puts a universal `geoded` in the macOS out \
                 directory, so the bundler will fail copying one nothing made",
            );
        let bundled = workflow
            .find("tauri-apps/tauri-action")
            .expect("build.yml no longer runs tauri-action; this test is checking the wrong thing");
        assert!(
            made < bundled,
            "the universal `geoded` is made after `tauri build` has already \
             bundled, which is too late for it to be copied into the app"
        );
    }

    /// Adding this binary gave the crate two of them, and `cargo run` refuses
    /// to guess between them. The Tauri CLI runs plain `cargo run`, so without
    /// `default-run` the one command a person develops with —
    /// `npm run tauri dev` — stops before it compiles anything, saying only
    /// "could not determine which binary to run". It did, for one commit.
    #[test]
    fn the_host_binary_did_not_take_cargo_run_away_from_the_app() {
        let manifest = include_str!("../../Cargo.toml");
        if manifest.matches("[[bin]]").count() < 2 {
            return;
        }
        assert!(
            manifest.contains("default-run = \"geode\""),
            "Cargo.toml declares more than one binary and no `default-run`, so \
             `cargo run` — and with it `npm run tauri dev` — cannot start the app"
        );
    }
}
