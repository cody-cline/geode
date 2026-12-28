//! Answering what the pack host asks: Geode's side of a join.
//!
//! [`super::host`] is the process strangers talk to. It is started here, asks
//! its questions here, and is ended here. What makes that worth a second
//! process is that this side believes none of it: whoever breaks into the
//! other one can ask what a player could ask, as [`super::wire`] writes it
//! down, and is told what a player would be told. So everything that decides
//! anything is on this side — whether a code opens a server, how many packs
//! are built at once and how much of the disk they may take — and the share
//! codes and the certificate's key never leave it.

use std::collections::HashMap;
use std::future::Future;
use std::net::{Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use rustls::sign::Signer;
use serde::Serialize;
use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio::sync::{mpsc, watch, Notify, Semaphore};
use tokio::task::AbortHandle;
use tokio::time::Instant;

use crate::error::{Error, Result};
use crate::events::{self, EventSink};
use crate::net::Progress;
use crate::paths::Paths;
use crate::server::share::{ServerShare, Shared};
use crate::server::Server;

use super::host::{Limits, PackInfo};
use super::identity::Identity;
use super::wire::{self, Answer, Ask, Listen, Said, Start, Started};

/// Sent with a [`PackFailed`] when a player's request could not be answered
/// because the server's pack would not build. What the player is told carries
/// no reason at all, so without this nobody but a terminal ever learns of it.
pub const PACK_FAILED_EVENT: &str = "geode://share-pack-failed";

/// Bytes of built packs kept on disk for downloads under way, together.
///
/// Every download sends a pack built for it alone, kept until its connection
/// ends, so without this someone with the code reading each of
/// [`Limits::downloads`] downloads at the minimum pace keeps as many copies of a
/// big pack on the admin's disk for days. Enough for every download at once of
/// a pack up to 256 MiB, and for two at once of the largest a player's Geode
/// accepts.
///
/// A download holds room from the moment it counts: as much as its server's
/// pack took when last built, so one there is no room for is refused before
/// its pack is built rather than after; then as much as its own pack takes.
/// Past the limit a new download is told the server is busy.
///
/// Not quite the most there can be on disk. A pack still being written counts
/// as what the last one built for its server took, and as nothing before there
/// is one, so up to [`MAX_BUILDS`] can come out bigger than what is held for
/// them before anybody knows.
pub(super) const OUTGOING_LIMIT: u64 = 8 << 30;

/// How long a pack found to be bigger than [`Limits::pack`] is taken to be so
/// still, before it is built again to see.
///
/// The only way to learn how big a pack is is to build it, and every joined
/// player's Geode asks each time they press Play, so without this a server past
/// the limit is hashed, compressed and thrown away whole for every one of them.
/// It cannot be remembered for good for the same reason: nothing else would
/// notice the admin taking mods out until sharing next started. Stopping
/// `config/` or a file being sent from the Share tab does not wait for this:
/// see [`Answers::revoke`].
const TOO_BIG_FOR: Duration = Duration::from_secs(60);

/// How long a server's description is answered from the one last worked out.
///
/// Working one out reads every jar in the server's `mods/` and `client-mods/`,
/// and hashes the ones added by hand and any config sent for its revision,
/// which for a few hundred mods takes a while, and a preview's connection holds
/// its place for all of it — a connection that showed a code is never dropped
/// for a newcomer. Worked out one at a time and reused for this long, a flood
/// of previews costs one read of the mods every few seconds, and is otherwise
/// answered at once.
///
/// A revision answered from here can be a few seconds older than the server,
/// so a check made inside that window can be told nothing has changed when
/// something just did. Nothing is missed by it: what a player keeps is the
/// revision carried by the pack they actually received, never the one a
/// description named, so the next check — seconds later — compares against the
/// server as it is now and updates then.
const PREVIEW_FRESH: Duration = Duration::from_secs(5);

/// Packs being built at once. Building one hashes and compresses a server's
/// mods, which is real work for the admin's disk and processor, and every
/// request for a pack starts one; past this they wait their turn.
const MAX_BUILDS: usize = 2;


/// Answers that may be waiting for the pack host to read them. It has at most
/// one question under way for each connection, so more than this unread is one
/// that has stopped listening, and it is ended rather than kept in memory.
const UNREAD: usize = 1024;

/// How long the pack host may take to say it is listening.
const START_WITHIN: Duration = Duration::from_secs(20);

/// How long it may take to leave once it is told to.
#[cfg(not(test))]
const LEAVE_WITHIN: Duration = Duration::from_secs(1);

/// The running pack host.
pub struct Host {
    pub local_addr: SocketAddr,
    /// Why nothing keeps it from the rest of this computer, in words for the
    /// admin, or `None` when something does.
    pub unsandboxed: Option<&'static str>,
    answers: Arc<Answers>,
    stop: watch::Sender<bool>,
    ended: watch::Receiver<bool>,
    #[cfg(test)]
    pub(super) gate: Arc<super::host::Gate>,
}

impl Host {
    /// Listen on `port` over IPv4 and IPv6 both, and serve until [`Host::stop`].
    ///
    /// Port 0 binds any free port, which is what tests use; the address actually
    /// bound is in `local_addr`.
    ///
    /// `sink` is where what only the admin can put right is reported: a pack
    /// that would not build. Nothing a player does is announced through it.
    pub async fn start(paths: Paths, port: u16, sink: Option<EventSink>) -> Result<Self> {
        Self::start_with(paths, port, Limits::default(), sink).await
    }

    /// [`Host::start`], with limits a test can wait out.
    pub(super) async fn start_with(
        paths: Paths,
        port: u16,
        limits: Limits,
        sink: Option<EventSink>,
    ) -> Result<Self> {
        let identity = Identity::load_or_create(&paths).await?;

        // A pack is built to a file per request and removed once sent. A crash
        // mid-send leaves one behind; clear those rather than accumulate them.
        let packs = outgoing(&paths);
        let _ = tokio::fs::remove_dir_all(&packs).await;
        tokio::fs::create_dir_all(&packs).await?;

        let Launched {
            mut from,
            mut to,
            process,
            listen,
            unsandboxed,
            #[cfg(test)]
            gate,
        } = launch(&packs, port, limits).await?;

        let certificate = hex::encode(&identity.cert_der);
        let started = async {
            wire::say(&mut to, &Start { listen, certificate }).await.ok()?;
            wire::hear(&mut from, wire::LONGEST).await
        };
        let port = match tokio::time::timeout(START_WITHIN, started).await {
            Ok(Some(Started::On(port))) => port,
            Ok(Some(Started::Refused(why))) => {
                return Err(cannot_listen(port, std::io::Error::from_raw_os_error(why)));
            }
            _ => {
                let why = process.complaint().await;
                return Err(Error::msg(format!(
                    "the part of Geode that answers players would not start. {why}"
                )));
            }
        };

        let (out, mut queue) = mpsc::channel(UNREAD);
        let answers = Arc::new(Answers::new(paths, limits, identity.signer()?, out, sink));
        let (stop, mut stopped) = watch::channel(false);
        let (has_ended, ended) = watch::channel(false);
        tokio::spawn({
            let answers = answers.clone();
            async move {
                let said = async move {
                    while let Some(answer) = queue.recv().await {
                        if wire::say(&mut to, &answer).await.is_err() {
                            break;
                        }
                    }
                };
                tokio::select! {
                    () = answers.hear(&mut from) => {}
                    () = said => {}
                    () = answers.unread.notified() => {}
                    _ = stopped.changed() => {}
                }
                // Its end of the pipe went with `said`, which is how it is told
                // to leave.
                process.leave(from).await;
                answers.lock().asked.clear();
                let _ = has_ended.send(true);
            }
        });

        Ok(Self {
            local_addr: SocketAddr::from((Ipv6Addr::UNSPECIFIED, port)),
            unsandboxed,
            answers,
            stop,
            ended,
            #[cfg(test)]
            gate,
        })
    }

    /// Cut every connection whose server's share is no longer the one its code
    /// matched: the server unshared, given a new code, or changed in whether
    /// it sends `config/`.
    ///
    /// Shares are read fresh for every request, so a change turns the next
    /// request away, or answers it as changed, without this. What this is for
    /// is the preview or download already under way, which would otherwise run
    /// on with a code the admin has taken back — or send a `config/` the admin
    /// has stopped sending. Nothing is cut when what is shared cannot be read.
    pub async fn cut_revoked(&self, paths: &Paths) {
        if let Ok(shared) = crate::server::share::list(paths).await {
            self.answers.revoke(&shared);
        }
    }

    /// Stop accepting, and cut every connection this host let in. The port is
    /// released as soon as this returns, and a download in flight does not run
    /// on beside whatever listens next.
    pub async fn stop(self) {
        let _ = self.stop.send(true);
        self.ended().await;
    }

    /// Resolves once the process is gone, whether it was stopped or fell over.
    pub fn ended(&self) -> impl Future<Output = ()> + Send + 'static {
        let mut ended = self.ended.clone();
        async move {
            let _ = ended.wait_for(|ended| *ended).await;
        }
    }

    /// End as if whatever is on the other side had been crashed.
    #[cfg(test)]
    pub(super) fn fall_over(&self) {
        self.answers.unread.notify_one();
    }

    pub fn has_ended(&self) -> bool {
        *self.ended.borrow()
    }
}

fn cannot_listen(port: u16, why: std::io::Error) -> Error {
    Error::msg(format!(
        "could not listen on port {port} for sharing: {why} — another program may be using it"
    ))
}

/// A pack host that has been started and has said nothing yet.
struct Launched {
    from: BufReader<Box<dyn AsyncRead + Send + Unpin>>,
    to: Box<dyn AsyncWrite + Send + Unpin>,
    process: Process,
    listen: Listen,
    unsandboxed: Option<&'static str>,
    #[cfg(test)]
    gate: Arc<super::host::Gate>,
}

/// What starts as one of Geode's parts, when it is not this program itself.
static PROGRAM: std::sync::OnceLock<PathBuf> = std::sync::OnceLock::new();

/// Start `program` as the pack host, and to open packs, from now on. For a test,
/// which is not one of Geode's programs and so cannot be started again as one.
pub fn start_as(program: impl Into<PathBuf>) {
    let _ = PROGRAM.set(program.into());
}

/// This program, to be started again as one of its parts that strangers have a
/// hand in: with only `reach` and no network, where a sandbox can be made, and
/// why not where it cannot.
#[cfg(not(test))]
pub(crate) async fn again(
    reach: crate::sandbox::Reach,
) -> Result<(tokio::process::Command, Option<&'static str>)> {
    use crate::sandbox;
    use tokio::process::Command;

    let program = match PROGRAM.get() {
        Some(program) => program.clone(),
        None => std::env::current_exe()?,
    };
    let unsandboxed = sandbox::unavailable().await;
    let mut command = if unsandboxed.is_some() {
        Command::new(&program)
    } else {
        let reach = reach.read(needed_to_run(&program));
        #[cfg(target_os = "linux")]
        let reach = reach.option(["--unshare-net"]);
        sandbox::command(&program, &reach)
    };
    // Not Geode's environment, which can hold anything. Only what finds the
    // program's own libraries, and Windows' networking.
    command.env_clear();
    for name in ["PATH", "LD_LIBRARY_PATH", "SystemRoot"] {
        if let Some(value) = std::env::var_os(name) {
            command.env(name, value);
        }
    }
    Ok((command, unsandboxed))
}

/// Start this program again as the pack host, sandboxed where that can be done.
#[cfg(not(test))]
async fn launch(packs: &Path, port: u16, _: Limits) -> Result<Launched> {
    use tokio::io::AsyncReadExt;

    let (mut command, unsandboxed) = again(crate::sandbox::Reach::default().read(packs)).await?;
    // Linux lets a port that is already open be handed over, and a process that
    // has that needs no other way to the network: not to the internet, not to
    // the rest of the house, and not to whatever else listens on this computer.
    #[cfg(target_os = "linux")]
    let handed = super::host::listen(port).map_err(|e| cannot_listen(port, e))?;
    #[cfg(target_os = "linux")]
    let listen = {
        let number = std::os::fd::AsRawFd::as_raw_fd(&handed);
        // SAFETY: one system call, on a number that is open until after the
        // spawn. Here rather than where the port is opened, or anything else
        // Geode starts in between would get it too.
        unsafe {
            command.pre_exec(move || match libc::fcntl(number, libc::F_SETFD, 0) {
                -1 => Err(std::io::Error::last_os_error()),
                _ => Ok(()),
            });
        }
        Listen::Handed(number)
    };
    #[cfg(not(target_os = "linux"))]
    let listen = Listen::Port(port);
    command.arg(super::host::MODE).arg(packs);
    let mut child = command
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .kill_on_drop(true)
        .spawn()?;
    // From here on the port is the other process's alone.
    #[cfg(target_os = "linux")]
    drop(handed);

    let gone = || Error::msg("the pack host was started without its pipes");
    let mut stderr = child.stderr.take().ok_or_else(gone)?;
    Ok(Launched {
        from: BufReader::new(Box::new(child.stdout.take().ok_or_else(gone)?)),
        to: Box::new(child.stdin.take().ok_or_else(gone)?),
        process: Process {
            child,
            complaint: tokio::spawn(async move {
                let mut said = Vec::new();
                let _ = (&mut stderr).take(500).read_to_end(&mut said).await;
                // Read and dropped, or it would wait for ever to say more.
                let _ = tokio::io::copy(&mut stderr, &mut tokio::io::sink()).await;
                String::from_utf8_lossy(&said).trim().to_string()
            }),
        },
        listen,
        unsandboxed,
    })
}

/// What `program` cannot run without. Itself, and in an AppImage the libraries
/// packed beside it.
#[cfg(not(test))]
fn needed_to_run(program: &Path) -> PathBuf {
    std::env::var_os("APPDIR")
        .map(PathBuf::from)
        .filter(|image| program.starts_with(image))
        .unwrap_or_else(|| program.to_path_buf())
}

#[cfg(not(test))]
struct Process {
    child: tokio::process::Child,
    /// The beginning of what it wrote to standard error, once that is closed.
    complaint: tokio::task::JoinHandle<String>,
}

#[cfg(not(test))]
impl Process {
    /// Wait for it to leave, now that it has been told to, or make it.
    async fn leave(mut self, mut from: impl AsyncRead + Unpin) {
        if tokio::time::timeout(LEAVE_WITHIN, self.child.wait()).await.is_ok() {
            return;
        }
        let _ = self.child.kill().await;
        // What was killed is bubblewrap, and what is inside goes a moment after
        // it. Once nobody holds the other end of this, nobody holds the port.
        let mut nowhere = tokio::io::sink();
        let left = tokio::io::copy(&mut from, &mut nowhere);
        let _ = tokio::time::timeout(LEAVE_WITHIN, left).await;
    }

    /// Why it would not start, in its own words or the system's.
    async fn complaint(mut self) -> String {
        let _ = self.child.kill().await;
        self.complaint.await.unwrap_or_default()
    }
}

/// The same pack host on a thread of its own, for the tests in this crate: they
/// are not a program that can be started again. `tests/pack_host.rs` is where
/// the real process is.
#[cfg(test)]
async fn launch(packs: &Path, port: u16, limits: Limits) -> Result<Launched> {
    let gate = Arc::new(super::host::Gate::holding(limits));
    let (to, theirs_in) = tokio::io::duplex(64 * 1024);
    let (theirs_out, from) = tokio::io::duplex(64 * 1024);
    let (packs, its_gate) = (packs.to_path_buf(), gate.clone());
    let thread = std::thread::spawn(move || {
        let runtime = tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .enable_all()
            .build()
            .unwrap();
        runtime.block_on(super::host::run(packs, theirs_in, theirs_out, its_gate));
    });
    Ok(Launched {
        from: BufReader::new(Box::new(from)),
        to: Box::new(to),
        process: Process(thread),
        listen: Listen::Port(port),
        unsandboxed: None,
        gate,
    })
}

#[cfg(test)]
struct Process(std::thread::JoinHandle<()>);

#[cfg(test)]
impl Process {
    async fn leave(self, _: impl AsyncRead + Unpin) {
        let _ = tokio::task::spawn_blocking(move || self.0.join()).await;
    }

    async fn complaint(self) -> String {
        "It is a thread in a test.".into()
    }
}

/// What Geode knows and the pack host does not.
pub(super) struct Answers {
    paths: Paths,
    limits: Limits,
    key: Box<dyn Signer>,
    /// What to tell the pack host next.
    out: mpsc::Sender<Answer>,
    /// Told when it has stopped reading what it is told.
    unread: Notify,
    state: Mutex<State>,
    /// Held by each pack being built.
    builds: Arc<Semaphore>,
    previews: Previews,
    alerts: Alerts,
}

#[derive(Default)]
pub(super) struct State {
    /// How many times shares have been checked again by [`Answers::revoke`], so
    /// a code being looked up, or a pack being built, can tell that one was
    /// meanwhile.
    revocations: u64,
    last_door: u64,
    /// The servers whose code has been shown, each as it was shared then.
    doors: Vec<Door>,
    /// What the pack host is waiting for or sending, by question.
    asked: HashMap<u64, Asked>,
    /// Bytes each server's pack took when last built, by server id: the room
    /// a new download of it holds on disk until its own pack is built.
    sizes: HashMap<String, u64>,
    /// Servers whose pack came out bigger than [`Limits::pack`], by server id:
    /// when, and how big. Apart from `sizes`, which would have such a server's
    /// players told it is busy, and never build it again.
    too_big: HashMap<String, (Instant, u64)>,
}

struct Door {
    number: u64,
    server: String,
    share: ServerShare,
}

/// A pack or a description somebody is waiting for. Dropping it is giving up on
/// the work, and removing the pack if there is one.
struct Asked {
    door: u64,
    pack: bool,
    /// Bytes of disk held for the pack, which stays there until whoever is
    /// downloading it has gone: counted against [`OUTGOING_LIMIT`].
    holds: u64,
    file: Option<TempFile>,
    work: AbortHandle,
}

impl Drop for Asked {
    fn drop(&mut self) {
        self.work.abort();
    }
}

impl State {
    /// Bytes of disk every download together holds for its pack.
    fn held(&self) -> u64 {
        self.asked.values().map(|asked| asked.holds).sum()
    }

    /// The number of the door to `server` as `share` shares it, the same one
    /// every time it is asked for.
    pub(super) fn door(&mut self, server: String, share: ServerShare) -> u64 {
        if let Some(door) = self.doors.iter().find(|d| d.server == server && d.share == share) {
            return door.number;
        }
        self.last_door += 1;
        self.doors.push(Door { number: self.last_door, server, share });
        self.last_door
    }
}

impl Answers {
    fn new(
        paths: Paths,
        limits: Limits,
        key: Box<dyn Signer>,
        out: mpsc::Sender<Answer>,
        sink: Option<EventSink>,
    ) -> Self {
        Self {
            paths,
            limits,
            key,
            out,
            unread: Notify::new(),
            state: Mutex::default(),
            builds: Arc::new(Semaphore::new(MAX_BUILDS)),
            previews: Previews::default(),
            alerts: Alerts {
                sink,
                told: Mutex::default(),
            },
        }
    }

    pub(super) fn lock(&self) -> MutexGuard<'_, State> {
        self.state.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn say(&self, answer: Answer) {
        if self.out.try_send(answer).is_err() {
            self.unread.notify_one();
        }
    }

    /// Answer what the pack host asks, until it goes or says something it has
    /// no business saying.
    ///
    /// One at a time but for what takes a while, so asking as fast as it can
    /// gets it one busy thread here and nothing more.
    async fn hear(self: &Arc<Self>, from: &mut (impl tokio::io::AsyncBufRead + Unpin)) {
        while let Some(ask) = wire::hear(from, wire::LONGEST).await {
            match ask {
                Ask::Open { n, code, describe } => self.open(n, &code, describe).await,
                Ask::Describe { n, door } => self.begin(n, door, false),
                Ask::Pack { n, door } => self.begin(n, door, true),
                Ask::Sign { n, handshake } => {
                    let said = self.sign(&handshake).map_or(Said::Failed, Said::Signed);
                    self.say(Answer::To { n, said });
                }
                Ask::Done { n } => {
                    self.lock().asked.remove(&n);
                }
            }
        }
    }

    /// Say which door `code` opens.
    async fn open(&self, n: u64, code: &str, describe: bool) {
        loop {
            let revocations = self.lock().revocations;
            let Some((id, share, server)) = shared_server(&self.paths, code).await else {
                let said = Said::Refused;
                return self.say(Answer::To { n, said });
            };
            let mut state = self.lock();
            // The admin changed what is shared while this was being looked up,
            // and this may be a code they took back.
            if state.revocations != revocations {
                continue;
            }
            let said = match super::pack::client_loader(&server) {
                Err(e) => Said::Cannot(e.to_string()),
                Ok(_) => Said::Opened {
                    door: state.door(id, share),
                    info: self.previews.fresh(&server.id).filter(|_| describe).map(Box::new),
                },
            };
            // Said while `state` is held, so a door is never said to be closed
            // before it is said to be open.
            return self.say(Answer::To { n, said });
        }
    }

    /// Sign a handshake, and nothing that is not one.
    fn sign(&self, handshake: &str) -> Option<String> {
        let handshake = hex::decode(handshake).ok().filter(|bytes| is_handshake(bytes))?;
        self.key.sign(&handshake).ok().map(hex::encode)
    }

    /// Start on the pack or the description behind `door`, or say that there
    /// are too many already.
    ///
    /// The pack host counts these too, by who is asking, and refuses first.
    /// This is for the day it does not.
    fn begin(self: &Arc<Self>, n: u64, door: u64, pack: bool) {
        let mut state = self.lock();
        let Some(server) = state.doors.iter().find(|d| d.number == door).map(|d| d.server.clone())
        else {
            let said = Said::Failed;
            return self.say(Answer::To { n, said });
        };
        // As much as its server's pack was when last built, until this one is.
        let holds = if pack { state.sizes.get(&server).copied().unwrap_or(0) } else { 0 };
        let most = if pack { self.limits.downloads } else { self.limits.previews };
        if state.asked.contains_key(&n)
            || state.asked.values().filter(|asked| asked.pack == pack).count() >= most
            || state.held() + holds > self.limits.outgoing
        {
            let said = Said::Busy;
            return self.say(Answer::To { n, said });
        }
        let answers = self.clone();
        let work = tokio::spawn(async move { answers.work(n, door, &server, pack).await }).abort_handle();
        state.asked.insert(n, Asked { door, pack, holds, file: None, work });
    }

    async fn work(self: &Arc<Self>, n: u64, door: u64, id: &str, pack: bool) {
        let said = match crate::server::load(&self.paths, id).await {
            Err(_) => Said::Failed,
            Ok(server) => {
                let answer = if pack {
                    let built = self.pack(&server).await;
                    built.map(|(file, bytes)| self.keep(n, door, id, file, bytes))
                } else {
                    let (paths, described) = (self.paths.clone(), server.clone());
                    let work =
                        async move { super::pack::server_pack_info(&paths, &described).await };
                    self.previews.describe(id, work).await.map(Box::new).map(Said::Described)
                };
                answer.unwrap_or_else(|e| {
                    // The real reason stays on this side. It can name paths
                    // under the admin's home directory, which are nobody else's
                    // business — so it goes to Geode's own log, to the terminal
                    // for a headless run, and to the admin's own screen, and
                    // never to the process that talks to players.
                    crate::ownlog::say(format!("sharing {id} failed: {e}"));
                    self.alerts.failed(&server, &e.to_string());
                    Said::Failed
                })
            }
        };
        if !matches!(said, Said::Pack { .. }) {
            self.lock().asked.remove(&n);
        }
        self.say(Answer::To { n, said });
    }

    /// Hold room on disk for the pack built for `n`, `bytes` long, in place of
    /// what it held until now, and remember the size for the next download of
    /// its server.
    ///
    /// Busy, with the pack not to be sent, when that would take what every
    /// download holds past [`OUTGOING_LIMIT`], or when nobody is waiting for it
    /// any more.
    fn keep(&self, n: u64, door: u64, server: &str, file: TempFile, bytes: u64) -> Said {
        let mut state = self.lock();
        state.sizes.insert(server.to_string(), bytes);
        let held = state.held();
        let Some(asked) = state.asked.get_mut(&n).filter(|asked| asked.door == door) else {
            return Said::Busy;
        };
        if held - asked.holds + bytes > self.limits.outgoing {
            return Said::Busy;
        }
        let name = file.0.file_name().unwrap_or_default().to_string_lossy().into_owned();
        asked.holds = bytes;
        asked.file = Some(file);
        Said::Pack { file: name }
    }

    /// How big `server`'s pack came out when it was too big for anybody to be
    /// sent, if that was found out within [`TOO_BIG_FOR`].
    fn too_big(&self, server: &str) -> Option<u64> {
        let state = self.lock();
        let (at, bytes) = state.too_big.get(server)?;
        (at.elapsed() < TOO_BIG_FOR).then_some(*bytes)
    }

    /// Close every door whose server is no longer shared as it was when its
    /// code was shown, going by `shared`: with another code, or changed in
    /// whether it sends `config/`, which a pack built before the change may
    /// hold. Turning that on closes it too, rather than keep sending packs
    /// without what the admin now sends.
    ///
    /// A server missing from `shared` has been unshared — unless it is missing
    /// because its own share file could not be read. Its players are left be
    /// then, the way the listener is left running, rather than cut off from a
    /// server that may well still be shared. Another server's unreadable file
    /// says nothing about this one. A share that was changed is always known
    /// for what it is.
    ///
    /// Also forgets every pack found too big to send, since a change to what
    /// is shared is the likeliest thing to have made one fit. Every server's,
    /// whichever was changed: all it costs the others is one more build.
    pub(super) fn revoke(&self, shared: &Shared) {
        let mut state = self.lock();
        state.revocations += 1;
        state.too_big.clear();
        let mut doors = Vec::new();
        state.doors.retain(|door| {
            let open = match shared.servers.iter().find(|(id, _)| *id == door.server) {
                Some((_, share)) => *share == door.share,
                None => shared.unreadable.contains(&door.server),
            };
            if !open {
                doors.push(door.number);
            }
            open
        });
        // Their packs go now, whether or not the pack host lets go of them.
        state.asked.retain(|_, asked| !doors.contains(&asked.door));
        // Even when there are none: a request that looked its code up before
        // this looks it up again.
        self.say(Answer::Close { doors });
    }

    /// Build the server's pack, and say how big it is.
    ///
    /// One bigger than [`Limits::pack`], the most a player's Geode takes, is an
    /// error, not "busy": it is never sent however few others are downloading, and
    /// only the admin can do anything about it.
    async fn pack(self: &Arc<Self>, server: &Server) -> Result<(TempFile, u64)> {
        let limit = self.limits.pack.min(self.limits.outgoing);
        let too_big = move |bytes: u64| {
            Error::msg(format!(
                "its pack is {} MB, and players can download {} MB at most. Mods from Modrinth and \
                 CurseForge are sent as links, so what adds up is jars added by hand and settings files.",
                bytes >> 20,
                limit >> 20
            ))
        };
        // Waiting for a turn is given up along with the request, so a player who
        // hangs up while queued starts no build.
        let turn = self
            .builds
            .clone()
            .acquire_owned()
            .await
            .expect("the build queue is never closed");
        // Asked with the turn in hand: whoever queued behind the build that found
        // this out did so before it was known.
        if let Some(bytes) = self.too_big(&server.id) {
            return Err(too_big(bytes));
        }
        // Read before the build reads the share, so a change it may have missed is
        // told from one it cannot have.
        let revocations = self.lock().revocations;
        let name = format!("{}-{}.geodepack", server.id, uuid::Uuid::new_v4());
        let path = outgoing(&self.paths).join(name);

        // Once started, the build is a task of its own that keeps its turn and its
        // file's cleanup until it has truly finished. The pack is written on a
        // blocking thread, which dropping a future does not stop: a build owned by
        // the request would give up its turn while that thread was still writing,
        // so hanging up mid-build would start builds without limit, and its file
        // could be removed before the thread created it and then left behind.
        let (answers, server) = (self.clone(), server.clone());
        let build = tokio::spawn(async move {
            let _turn = turn;
            let file = TempFile(path.clone());
            let progress = Progress::silent("share");
            super::pack::export_server(&answers.paths, &server, path.clone(), &progress).await?;
            // Here rather than where the pack is sent, so it is known before
            // the turn is given up, and known even if nobody is waiting. Not
            // if shares were checked again meanwhile: this may be the size of
            // what the admin has just stopped sending.
            let len = tokio::fs::metadata(&path).await?.len();
            if len > limit {
                let mut state = answers.lock();
                if state.revocations == revocations {
                    state.too_big.insert(server.id, (Instant::now(), len));
                }
                return Err(too_big(len));
            }
            Ok((file, len))
        });
        build
            .await
            .map_err(|e| Error::msg(format!("building the pack stopped: {e}")))?
    }
}

/// Whether these are the bytes a TLS server signs to prove a certificate is its
/// own, and so not something else somebody would like this machine's name under.
fn is_handshake(bytes: &[u8]) -> bool {
    // TLS 1.3: sixty-four spaces, what is being signed, a zero, and a hash.
    let v13 = bytes
        .strip_prefix(&[b' '; 64])
        .and_then(|rest| rest.strip_prefix(b"TLS 1.3, server CertificateVerify\0"))
        .is_some_and(|hash| matches!(hash.len(), 32 | 48));
    // TLS 1.2: two random numbers of thirty-two bytes, a named curve, and a
    // point on it with its length in front.
    let v12 = matches!(bytes.get(64..), Some([3, _, _, len, point @ ..]) if point.len() == *len as usize);
    v13 || v12
}


/// The shared server `code` opens, read fresh from disk so sharing,
/// unsharing and a new code take effect on the very next request.
///
/// Read from the share files, which nothing but sharing writes, rather than
/// from `server.json`, which a backup or an install can rewrite with a copy
/// loaded before the code last changed.
///
/// Comes with the server's id as sharing knows it and the share it has, which
/// is what [`Answers::revoke`] later checks the door against.
async fn shared_server(paths: &Paths, code: &str) -> Option<(String, ServerShare, Server)> {
    let shared = crate::server::share::list(paths).await.ok()?;
    let (id, share) = shared
        .servers
        .into_iter()
        .find(|(_, share)| share.code.matches(code))?;
    let server = crate::server::load(paths, &id).await.ok()?;
    Some((id, share, server))
}

/// How often one server's failures are worth saying again.
///
/// The notice is a toast, which is gone from the screen in seconds; a rule
/// that said it once a listener run would make an admin who was away from
/// their machine for those seconds as uninformed as a line on stderr does,
/// which is the silent failure this exists to end. A minute is long enough
/// that a server failing every player over and over is still one notice they
/// can read, and short enough that the next player to press Play tells an
/// admin who has come back.
const ALERT_AGAIN_AFTER: Duration = Duration::from_secs(60);

/// What the admin is told when a server cannot answer its players.
///
/// A player whose pack will not build is told only to ask the admin, so this
/// is the whole of what the admin gets. Every joined player's Geode asks again
/// each time they press Play, and a server that cannot build its pack fails
/// every one of them — so **each server is named at most once every
/// [`ALERT_AGAIN_AFTER`]**, which is enough to say that it is broken and is
/// not a toast per player.
struct Alerts {
    sink: Option<EventSink>,
    /// By server id, when each was last reported.
    told: Mutex<HashMap<String, Instant>>,
}

/// Why a server could not answer, for the admin's own screen.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PackFailed {
    server_id: String,
    server_name: String,
    /// The reason in full, paths and all: this goes nowhere but here.
    error: String,
}

impl Alerts {
    fn failed(&self, server: &Server, error: &str) {
        {
            let mut told = self.told.lock().unwrap_or_else(|p| p.into_inner());
            let now = Instant::now();
            if told
                .get(&server.id)
                .is_some_and(|last| now.duration_since(*last) < ALERT_AGAIN_AFTER)
            {
                return;
            }
            told.insert(server.id.clone(), now);
        }
        events::emit(
            &self.sink,
            PACK_FAILED_EVENT,
            &PackFailed {
                server_id: server.id.clone(),
                server_name: server.name.clone(),
                error: error.to_string(),
            },
        );
    }
}

/// Shared servers' descriptions, as last worked out.
#[derive(Default)]
pub(super) struct Previews {
    /// By server id, with when each was worked out.
    known: Arc<Mutex<HashMap<String, (Instant, PackInfo)>>>,
    /// Held while a description is worked out, so only one is at a time.
    working: Arc<tokio::sync::Mutex<()>>,
}

impl Previews {
    /// `server`'s description: the one last worked out, if that was within
    /// [`PREVIEW_FRESH`], or else what `work` finds once no other description
    /// is being worked out.
    ///
    /// The work is a task of its own that keeps its turn, and keeps what it
    /// found, even once the request waiting on it is dropped. It reads the
    /// server's mods on a blocking thread, which dropping a future does not
    /// stop: a work owned by the request would hand its turn on while that
    /// thread still read, so hanging up over and over would read the mods as
    /// many times at once.
    pub(super) async fn describe<W>(&self, server: &str, work: W) -> Result<PackInfo>
    where
        W: Future<Output = Result<PackInfo>> + Send + 'static,
    {
        if let Some(info) = self.fresh(server) {
            return Ok(info);
        }
        let turn = self.working.clone().lock_owned().await;
        // Whoever had the turn before may have just worked this one out.
        if let Some(info) = self.fresh(server) {
            return Ok(info);
        }
        let (known, server) = (self.known.clone(), server.to_string());
        tokio::spawn(async move {
            let _turn = turn;
            let info = work.await?;
            known
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .insert(server, (Instant::now(), info.clone()));
            Ok(info)
        })
        .await
        .map_err(|e| Error::msg(format!("describing the server stopped: {e}")))?
    }

    fn fresh(&self, server: &str) -> Option<PackInfo> {
        let known = self.known.lock().unwrap_or_else(|p| p.into_inner());
        let (at, info) = known.get(server)?;
        (at.elapsed() < PREVIEW_FRESH).then(|| info.clone())
    }
}

fn outgoing(paths: &Paths) -> PathBuf {
    paths.share_dir().join("outgoing")
}

/// Removes a file when dropped.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}


#[cfg(test)]
pub(super) mod tests {
    //! What this side decides on its own, whatever the pack host does: which
    //! packs are built, how many are kept, and what it will not be talked into.
    //! [`host`]'s tests have both sides at once, over the wire.
    //!
    //! [`host`]: super::super::host

    use std::pin::pin;
    use std::time::Instant;

    use super::super::host::tests::{
        a_description, outgoing_files, outgoing_files_removed, pin_of, share_a_server, shared_with,
    };
    use super::super::host::PACK_PATH;
    use super::super::trust::{Trust, TrustedClient};
    use super::*;
    use crate::paths::Scratch;
    use crate::server::ServerKind;
    use crate::share::code::Code;

    /// This side alone, and what it would tell the pack host.
    pub(crate) async fn answers(
        paths: &Paths,
        limits: Limits,
    ) -> (Arc<Answers>, mpsc::Receiver<Answer>) {
        let key = Identity::load_or_create(paths).await.unwrap().signer().unwrap();
        tokio::fs::create_dir_all(outgoing(paths)).await.unwrap();
        let (out, said) = mpsc::channel(UNREAD);
        (Arc::new(Answers::new(paths.clone(), limits, key, out, None)), said)
    }

    /// The same, keeping no more than `outgoing` bytes of built packs on disk.
    async fn keeping(paths: &Paths, outgoing: u64) -> Arc<Answers> {
        answers(paths, Limits { outgoing, ..Limits::default() }).await.0
    }

    /// Everything `lines` gets out of this side, said by a pack host in the
    /// hands of whoever broke into it.
    async fn told(
        answers: &Arc<Answers>,
        said: &mut mpsc::Receiver<Answer>,
        lines: &[String],
    ) -> Vec<Answer> {
        let lines = lines.join("\n") + "\n";
        answers.hear(&mut BufReader::new(lines.as_bytes())).await;
        std::iter::from_fn(|| said.try_recv().ok()).collect()
    }

    fn line(ask: Ask) -> String {
        serde_json::to_string(&ask).unwrap()
    }

    /// Whoever breaks into the pack host can say anything at all to this side.
    /// Nothing that is not one of its few questions is answered, or anything
    /// after it.
    #[tokio::test]
    async fn a_pack_host_that_says_what_it_should_not_is_not_heard_out() {
        let scratch = Scratch::new("answers-hostile");
        let (_, code) = share_a_server(&scratch.paths, 0).await;
        let (answers, mut said) = answers(&scratch.paths, Limits::default()).await;
        let open = |code: &str| line(Ask::Open { n: 1, code: code.into(), describe: false });

        for wrong in [
            "not json".to_string(),
            r#"{"Read":{"n":1,"file":"accounts.json"}}"#.into(),
            r#"{"Pack":{"n":1,"door":"../accounts.json"}}"#.into(),
            r#"{"Pack":{"n":1,"door":1,"file":"../accounts.json"}}"#.into(),
            open(&"A".repeat(wire::LONGEST as usize)),
        ] {
            let after = open(code.raw());
            let heard = told(&answers, &mut said, &[wrong.clone(), after]).await;
            assert!(heard.is_empty(), "{wrong} got {heard:?}");
        }
        // The one after it is good: nothing but what came first was wrong.
        let heard = told(&answers, &mut said, &[open(code.raw())]).await;
        assert!(
            matches!(heard[..], [Answer::To { n: 1, said: Said::Opened { door: 1, .. } }]),
            "{heard:?}"
        );
        // One that stops part way through a line has said nothing.
        answers.hear(&mut BufReader::new(open(code.raw()).as_bytes())).await;
        assert!(said.try_recv().is_err());
    }

    /// A door is only as good as the code that opened it: numbers that were
    /// never given out open nothing, and neither does one since taken back.
    #[tokio::test]
    async fn a_pack_host_gets_nothing_for_a_door_no_code_opened() {
        let scratch = Scratch::new("answers-doors");
        share_a_server(&scratch.paths, 0).await;
        let (answers, mut said) = answers(&scratch.paths, Limits::default()).await;
        let ask = |door| [line(Ask::Pack { n: 1, door }), line(Ask::Describe { n: 2, door })];
        let nothing = |heard: Vec<Answer>| {
            heard.len() == 2
                && heard.iter().all(|a| matches!(a, Answer::To { said: Said::Failed, .. }))
        };
        for door in [0, 1, 2, u64::MAX] {
            let heard = told(&answers, &mut said, &ask(door)).await;
            assert!(nothing(heard), "door {door} opened");
        }

        let door = answers.lock().door("survival".into(), shared_with(&Code::generate()));
        answers.begin(1, door, true);
        assert_eq!(answers.lock().asked.len(), 1);
        answers.revoke(&crate::server::share::list(&scratch.paths).await.unwrap());
        assert!(answers.lock().asked.is_empty(), "a pack went on being built for an old code");
        // On a fast enough computer the pack was built before the code went,
        // and that answer comes first.
        while !matches!(said.recv().await.unwrap(), Answer::Close { .. }) {}
        assert!(nothing(told(&answers, &mut said, &ask(door)).await), "an old code still worked");
        // A build that had begun runs to its end first.
        assert!(outgoing_files_removed(&scratch.paths).await);
    }

    /// The pack host counts what is under way before it asks. One that does not
    /// gets no more out of this computer for it.
    #[tokio::test]
    async fn a_pack_host_that_asks_for_too_much_is_told_no_here_too() {
        let scratch = Scratch::new("answers-too-much");
        let limits = Limits { downloads: 2, previews: 1, ..Limits::default() };
        let (answers, mut said) = answers(&scratch.paths, limits).await;
        let door = answers.lock().door("survival".into(), shared_with(&Code::generate()));
        for n in 0..50 {
            answers.begin(n, door, n % 2 == 0);
        }
        // The same question again is one more, and does not replace the first.
        answers.begin(0, door, true);
        assert_eq!(answers.lock().asked.len(), 3);
        let busy = std::iter::from_fn(|| said.try_recv().ok())
            .filter(|a| matches!(a, Answer::To { said: Said::Busy, .. }));
        assert_eq!(busy.count(), 48);
    }

    /// The key proves this machine is the one a link names, so it signs what a
    /// handshake needs signed and nothing else somebody would like it to.
    #[tokio::test]
    async fn only_a_handshake_is_signed() {
        let scratch = Scratch::new("answers-sign");
        let (answers, _said) = answers(&scratch.paths, Limits::default()).await;
        let signs = |bytes: &[u8]| answers.sign(&hex::encode(bytes)).is_some();
        let spaces = [b' '; 64];
        let v13 = |who: &str, hash: usize| {
            [&spaces, format!("TLS 1.3, {who} CertificateVerify\0").as_bytes(), &vec![7; hash]].concat()
        };
        let v12 = |curve: u8, says: u8, key: usize| [&[7; 64][..], &[curve, 0, 23, says], &vec![7; key]].concat();

        assert!(signs(&v13("server", 32)) && signs(&v13("server", 48)) && signs(&v12(3, 65, 65)));
        for not_one in [
            v13("client", 32),
            v13("server", 33),
            v13("server", 0),
            v12(1, 65, 65),
            v12(3, 65, 64),
            b"anything else".to_vec(),
            Identity::load_or_create(&scratch.paths).await.unwrap().cert_der,
            Vec::new(),
        ] {
            assert!(!signs(&not_one), "signed {not_one:?}");
        }
    }

    /// Every download keeps its own copy of the pack on disk, and holds room
    /// for it from the start — as much as its server's pack took when last
    /// built. So past the limit a new one is refused before its pack is built,
    /// not a whole build later, as each of a crowd arriving at once used to be.
    /// A pack built bigger than the room left is not sent, and nobody is
    /// dropped to make room for anything.
    #[tokio::test]
    async fn packs_kept_on_disk_are_held_to_a_limit() {
        let scratch = Scratch::new("answers-outgoing");
        let limits = Limits { outgoing: 10 << 20, ..Limits::default() };
        let (answers, mut said) = answers(&scratch.paths, limits).await;
        let door = answers.lock().door("survival".into(), shared_with(&Code::generate()));
        // Nothing here waits, so nothing begun gets as far as building.
        let mut begins = |n| {
            answers.begin(n, door, true);
            said.try_recv().is_err()
        };
        let keep = |n: u64, bytes| {
            let file = TempFile(outgoing(&scratch.paths).join(n.to_string()));
            matches!(answers.keep(n, door, "survival", file, bytes), Said::Pack { .. })
        };
        let gone = |n| drop(answers.lock().asked.remove(&n));

        // No pack built yet to go by: the first holds nothing until its own is.
        assert!(begins(1));
        assert_eq!(answers.lock().held(), 0);
        assert!(keep(1, 4 << 20), "a pack inside the limit was refused");

        // Then each holds room for 4 MiB before its pack is built, and the one
        // there is no room for is refused at once.
        assert!(begins(2));
        assert_eq!(answers.lock().held(), 8 << 20);
        assert!(!begins(3), "a download was let in whose pack could not be kept");

        // Built bigger than the room it held, past the limit: not sent, and
        // nobody is dropped for it.
        assert!(!keep(2, 7 << 20), "a pack was kept past the limit");
        assert!(answers.lock().asked.contains_key(&1), "a download was dropped to make room");

        // Its size is what the next download holds room for.
        gone(2);
        assert!(!begins(3), "a download held room for less than its server's pack last took");
        gone(1);
        assert!(begins(3));
        assert_eq!(answers.lock().held(), 7 << 20);
    }

    /// Finding out that a pack is too big to send takes building all of it, so
    /// it is found out once and not again for everybody who presses Play. Only
    /// for a while, though: building it again is also the only way to notice
    /// the admin has taken something out.
    ///
    /// What is shared is made to fit in between, so a build is told from an
    /// answer by which of the two comes back.
    #[tokio::test]
    async fn a_pack_too_big_to_send_is_not_built_again_for_every_request() {
        let scratch = Scratch::new("host-too-large-again");
        let (server, code) = share_a_server(&scratch.paths, 2 * 1024 * 1024).await;
        let limits = Limits {
            outgoing: 1 << 20,
            ..Limits::default()
        };
        let host = Host::start_with(scratch.paths.clone(), 0, limits, None)
            .await
            .unwrap();
        let port = host.local_addr.port();
        let pin = pin_of(&scratch.paths).await;
        let ask = || async {
            TrustedClient::new(Trust::Pinned(pin))
                .unwrap()
                .client
                .get(format!("https://127.0.0.1:{port}{PACK_PATH}"))
                .bearer_auth(code.raw())
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .unwrap()
                .status()
        };

        assert_eq!(ask().await, reqwest::StatusCode::INTERNAL_SERVER_ERROR);
        let mods = scratch.paths.server_run(&server.id).join("mods");
        tokio::fs::remove_file(mods.join("filler.jar")).await.unwrap();
        assert_eq!(
            ask().await,
            reqwest::StatusCode::INTERNAL_SERVER_ERROR,
            "the pack was built a second time straight after the first"
        );

        // A while gone by, wound back rather than waited out.
        host.answers
            .lock()
            .too_big
            .get_mut(&server.id)
            .expect("what the build found was kept")
            .0 -= TOO_BIG_FOR;
        assert_eq!(
            ask().await,
            reqwest::StatusCode::OK,
            "a server whose pack fits again is still refused"
        );

        host.stop().await;
    }

    /// The rule that keeps one broken server from being a toast a player, and
    /// the other half of it: a notice is a toast that leaves the screen in
    /// seconds, so a server still failing once the interval is up is worth
    /// telling an admin who was not at their machine for those seconds.
    #[tokio::test]
    async fn a_server_that_keeps_failing_is_said_again_once_the_interval_is_up() {
        let recorder = Arc::new(crate::events::Recorder::default());
        let alerts = Alerts {
            sink: Some(recorder.clone()),
            told: Mutex::default(),
        };
        let named = |server: &Server| {
            recorder
                .events()
                .into_iter()
                .filter(|(topic, payload)| {
                    topic == PACK_FAILED_EVENT && payload["serverId"] == server.id.as_str()
                })
                .count()
        };
        let mut survival = Server::new("Survival".into(), ServerKind::Fabric, "1.21.1".into());
        survival.id = "survival".into();
        let mut creative = survival.clone();
        creative.id = "creative".into();
        creative.name = "Creative".into();

        alerts.failed(&survival, "no room on disk");
        alerts.failed(&survival, "no room on disk");
        assert_eq!(named(&survival), 1, "a toast a player");
        // Another server failing is its own news, whenever it happens.
        alerts.failed(&creative, "no room on disk");
        assert_eq!(named(&creative), 1);

        // The interval gone by, wound back rather than waited out.
        alerts.told.lock().unwrap().insert(
            survival.id.clone(),
            tokio::time::Instant::now() - ALERT_AGAIN_AFTER,
        );
        alerts.failed(&survival, "no room on disk");
        assert_eq!(
            named(&survival),
            2,
            "a server still failing said nothing to an admin who missed the first"
        );
        assert_eq!(named(&creative), 1, "one server's clock moved another's");
    }

    /// A flood of previews reads a server's mods once, not once each — and a
    /// player hanging up while they are read starts no second reading beside
    /// the first. A description older than [`PREVIEW_FRESH`] is worked out
    /// again.
    #[tokio::test(start_paused = true)]
    async fn previews_read_a_servers_mods_once_however_many_ask() {
        use std::sync::atomic::{AtomicUsize, Ordering};

        let previews = Arc::new(Previews::default());
        let readings = Arc::new(AtomicUsize::new(0));
        let ask = || {
            let (previews, readings) = (previews.clone(), readings.clone());
            tokio::spawn(async move {
                let work = async move {
                    readings.fetch_add(1, Ordering::SeqCst);
                    // A few hundred jars.
                    tokio::time::sleep(Duration::from_secs(3)).await;
                    Ok(a_description())
                };
                previews.describe("survival", work).await
            })
        };
        let read = || readings.load(Ordering::SeqCst);

        // The first to ask hangs up while the mods are being read.
        let first = ask();
        tokio::time::sleep(Duration::from_secs(1)).await;
        assert_eq!(read(), 1);
        first.abort();
        assert!(first.await.unwrap_err().is_cancelled());

        // A crowd asks meanwhile.
        let crowd: Vec<_> = (0..100).map(|_| ask()).collect();
        for asked in crowd {
            assert_eq!(asked.await.unwrap().unwrap().mods, 300);
        }
        assert_eq!(read(), 1, "the mods were read more than once");

        // A second before it is too old, and once it is.
        tokio::time::sleep(PREVIEW_FRESH - Duration::from_secs(1)).await;
        ask().await.unwrap().unwrap();
        assert_eq!(read(), 1);
        tokio::time::sleep(Duration::from_secs(1)).await;
        ask().await.unwrap().unwrap();
        assert_eq!(read(), 2, "a description was kept past its time");
    }

    /// Every request for a pack starts a build, so they take turns: while the
    /// turns are all taken, a request builds nothing.
    #[tokio::test]
    async fn a_pack_is_not_built_until_it_has_a_turn() {
        let scratch = Scratch::new("host-queue");
        let (server, _) = share_a_server(&scratch.paths, 0).await;
        let answers = keeping(&scratch.paths, OUTGOING_LIMIT).await;
        let every = MAX_BUILDS as u32;
        let taken = answers.builds.clone().acquire_many_owned(every).await.unwrap();

        let waiting = tokio::spawn({
            let answers = answers.clone();
            async move { answers.pack(&server).await }
        });
        tokio::time::sleep(Duration::from_millis(500)).await;
        assert!(!waiting.is_finished(), "a pack was built while every turn was taken");
        assert_eq!(outgoing_files(&scratch.paths), 0);

        drop(taken);
        let (file, _) = tokio::time::timeout(Duration::from_secs(30), waiting)
            .await
            .expect("the pack was built once its turn came")
            .unwrap()
            .unwrap();
        assert_eq!(outgoing_files(&scratch.paths), 1, "kept while it is held");
        drop(file);
        assert_eq!(outgoing_files(&scratch.paths), 0, "and removed with it");
    }

    /// A player hanging up mid-build does not stop the writer, which works on
    /// a thread of its own — so the build keeps its turn until the writer is
    /// done, or hanging up over and over would start builds without limit, and
    /// its file goes once it is.
    ///
    /// Both ways a build nobody is waiting for can end, since each removes the
    /// file from a place of its own: with a pack that could have been sent, and
    /// with one too big to be.
    #[tokio::test]
    async fn a_build_whose_player_hung_up_keeps_its_turn_until_it_is_done() {
        for (outgoing, too_big) in [(OUTGOING_LIMIT, false), (1 << 20, true)] {
            let scratch = Scratch::new("host-hangup");
            // Enough that the writer is still compressing when the player leaves.
            let (server, _) = share_a_server(&scratch.paths, 4 * 1024 * 1024).await;
            let answers = keeping(&scratch.paths, outgoing).await;
            let builds = answers.builds.clone();

            let request = tokio::spawn({
                let answers = answers.clone();
                async move { answers.pack(&server).await }
            });
            let writing = Instant::now();
            while outgoing_files(&scratch.paths) == 0 {
                assert!(writing.elapsed() < Duration::from_secs(30), "the writer never started");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            request.abort();
            assert!(request.await.is_err_and(|e| e.is_cancelled()));
            assert_eq!(
                builds.available_permits(),
                MAX_BUILDS - 1,
                "the turn was given back while the writer still ran"
            );

            let finishing = Instant::now();
            while builds.available_permits() < MAX_BUILDS {
                assert!(finishing.elapsed() < Duration::from_secs(30), "the build never finished");
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            assert_eq!(
                outgoing_files(&scratch.paths),
                0,
                "the abandoned build left its file behind, with {outgoing} bytes kept for downloads"
            );
            // And whoever has the turn next is not to find out all over again.
            assert_eq!(
                answers.too_big("survival").is_some(),
                too_big,
                "what a build nobody waited for found, with {outgoing} bytes kept for downloads"
            );
        }
    }

    /// Everybody who pressed Play while the pack was being built is waiting for
    /// a turn by the time it turns out too big, so that is asked about once
    /// they have one: before it, all of them would build it again.
    ///
    /// What is shared is made to fit in between, so a build is told from an
    /// answer by which of the two comes back.
    #[tokio::test]
    async fn a_request_queued_behind_a_build_too_big_to_send_is_answered_without_another() {
        let scratch = Scratch::new("host-too-large-queue");
        let (server, _) = share_a_server(&scratch.paths, 2 * 1024 * 1024).await;
        let answers = keeping(&scratch.paths, 1 << 20).await;
        let others = MAX_BUILDS as u32 - 1;
        let _taken = answers.builds.clone().acquire_many_owned(others).await.unwrap();

        let mut first = pin!(answers.pack(&server));
        assert!(futures::poll!(first.as_mut()).is_pending());
        assert_eq!(answers.builds.available_permits(), 0, "the first request has the last turn");
        let mut queued = pin!(answers.pack(&server));
        assert!(futures::poll!(queued.as_mut()).is_pending());

        assert!(first.await.is_err(), "a pack past the limit was sent");
        let mods = scratch.paths.server_run(&server.id).join("mods");
        tokio::fs::remove_file(mods.join("filler.jar")).await.unwrap();
        assert!(queued.await.is_err(), "the pack was built again for a request in the queue");
    }

    /// What makes a pack too big is most likely files sent as bytes, so what
    /// the admin does about it is most likely on the Share tab — which Geode is
    /// told about there and then, and need not wait to find out. That goes for
    /// a build the change overtook as well: what it found is about the share as
    /// it was.
    #[tokio::test]
    async fn a_pack_too_big_to_send_is_built_again_once_its_share_is_changed() {
        let scratch = Scratch::new("host-too-large-changed");
        let (server, code) = share_a_server(&scratch.paths, 0).await;
        let mut filler = vec![0u8; 2 * 1024 * 1024];
        getrandom::fill(&mut filler).unwrap();
        let config = scratch.paths.server_run(&server.id).join("config");
        tokio::fs::create_dir_all(&config).await.unwrap();
        tokio::fs::write(config.join("filler.dat"), filler).await.unwrap();
        let answers = keeping(&scratch.paths, 1 << 20).await;
        let (paths, id) = (&scratch.paths, &server.id);
        let build = || answers.pack(&server);
        let send_config = |include_config: bool| {
            let share = ServerShare {
                include_config,
                ..shared_with(&code)
            };
            async move { crate::server::share::save(paths, id, &share).await.unwrap() }
        };
        let told = || async { answers.revoke(&crate::server::share::list(paths).await.unwrap()) };

        send_config(true).await;
        assert!(build().await.is_err(), "a pack past the limit was sent");
        send_config(false).await;
        told().await;
        assert!(build().await.is_ok(), "refused for a config/ no longer sent");

        // Told of a change with a build already begun, which goes on to find
        // the pack as it was before it.
        send_config(true).await;
        let mut begun = pin!(build());
        assert!(futures::poll!(begun.as_mut()).is_pending());
        told().await;
        assert!(begun.await.is_err(), "a pack past the limit was sent");
        send_config(false).await;
        assert!(build().await.is_ok(), "refused for what a build begun before the change found");
    }
}
