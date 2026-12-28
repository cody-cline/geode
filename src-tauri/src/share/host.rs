//! The pack host: the one part of Geode strangers on the internet can talk to.
//!
//! One TLS listener on one port, for every server this machine shares. A
//! request names no server; the share code in its `Authorization` header is
//! what picks one, so the port reveals nothing about how many servers are
//! behind it and a guessed server id gets nobody anywhere.
//!
//! ```text
//! GET /geode/v1/info   Authorization: Bearer <code>   → PackInfo as JSON
//! GET /geode/v1/pack   Authorization: Bearer <code>   → the client .geodepack
//! ```
//!
//! Anything else is a 404, and a missing or wrong code is a 401 after a short,
//! fixed delay — the same body and the same delay whichever was wrong.
//!
//! It runs as a process of its own, sandboxed, and is written as if somebody
//! had already broken into it. It holds no share code, no key and no list of
//! servers, and can read one folder: the packs being sent. Everything else it
//! asks Geode for, down a pipe, in the few words of [`super::wire`], and
//! [`super::answers`] is where Geode decides what to say.
//!
//! This is reachable from the whole internet by design, so it is written to be
//! cheap to refuse: a cap on connections from any one source and on
//! connections in all, both checked before any TLS is spent on them, with room
//! made for a newcomer by dropping the oldest connection that has not shown a
//! code, from the busiest source; short deadlines on the TLS handshake and the
//! request headers; no keep-alive; a queue for building packs; and nothing
//! built or read from disk until a code has matched.
//!
//! A code is not a promise of good behaviour either. It is in every player's
//! link, and links get passed around, so a connection that showed one is held
//! to limits of its own: a download that falls below a slow minimum pace is
//! cut; only so many downloads run at once, from any one source and in all,
//! keeping only so much of the disk; a preview is answered from a description
//! worked out moments ago; and every connection is cut the moment its server's
//! share is no longer the one it showed its code against, or the listener
//! stops.

use std::cmp::Reverse;
use std::collections::HashMap;
use std::convert::Infallible;
use std::io::ErrorKind;
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::Duration;

use futures::TryStreamExt;
use http_body_util::{combinators::UnsyncBoxBody, BodyExt, Full, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::header::{AUTHORIZATION, CACHE_CONTROL, CONTENT_LENGTH, CONTENT_TYPE};
use hyper::{Method, Request, Response, StatusCode};
use hyper_util::rt::{TokioIo, TokioTimer};
use rustls::pki_types::CertificateDer;
use rustls::sign::{CertifiedKey, Signer, SigningKey, SingleCertAndKey};
use rustls::{SignatureAlgorithm, SignatureScheme};
use serde::{Deserialize, Serialize};
use socket2::{Domain, Protocol, Socket, Type};
use tokio::io::{AsyncRead, AsyncWrite, BufReader};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{mpsc, oneshot, Notify};
use tokio::time::Instant;
use tokio_rustls::TlsAcceptor;
use tokio_util::io::ReaderStream;

use super::answers::OUTGOING_LIMIT;
pub use super::answers::{Host, PACK_FAILED_EVENT};
use super::identity::SCHEME;
use super::join::MAX_PACK_BYTES;
use super::wire::{self, Answer, Ask, Listen, Said, Start, Started};

/// What makes this program the pack host instead of what it usually is. The
/// folder it reads packs from comes after it.
pub(super) const MODE: &str = "answer-players";

/// The request paths, shared with the client in [`super::join`].
pub const INFO_PATH: &str = "/geode/v1/info";
pub const PACK_PATH: &str = "/geode/v1/pack";

/// Connections one source may hold at once; past this, its new ones are closed
/// unread. A player makes one at a time — the preview, then the download — so
/// this still lets a household behind one address join together, while
/// somebody opening connections and sending nothing gets this many and no
/// more. Not applied to the machine itself or the local network, where one
/// address can be every player at once: see [`stands_for_many`].
const PER_SOURCE: usize = 8;

/// Connections served at once, from every source together, kept well inside
/// the few hundred open files some systems allow a process by default.
///
/// Reaching it does not shut anybody out. A newcomer takes the place of a
/// connection that has not shown a code yet, from whichever source holds the
/// most — so filling the listener to keep a player out takes a connection from
/// each of this many addresses, not [`PER_SOURCE`] from a handful. When every
/// place is held by a connection that did show one, the newcomer takes the
/// oldest of those that is between requests instead, which its client simply
/// opens again; a connection sending a pack or waiting on a description is
/// never taken, and nobody is ever closed unread. Nor can connections that
/// showed a code fill it for long: at most [`MAX_DOWNLOADS`] of them are
/// downloads and at most [`MAX_PREVIEWS`] are waiting on a description, which
/// holds its place until that description has been handed on — worked out for
/// it, or answered from one worked out in the last few seconds, see
/// [`PREVIEW_FRESH`].
const MAX_CONNECTIONS: usize = 128;

/// How long a connection may take to finish TLS, and then to send its request
/// headers. Both short: a real client does either in well under a second even
/// across an ocean, and until it has, nothing says it is a player at all.
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const HEADER_TIMEOUT: Duration = Duration::from_secs(5);

/// The window an answer's pace is measured over. Once the answer has started,
/// it must hand on at least [`MIN_PROGRESS`] in every window of this length, or
/// the connection is cut.
///
/// A download is held open by the player reading it, so without this one that
/// stops reading — or whose network vanished without a word — keeps its
/// connection, and the pack file being sent, for as long as it likes; and so
/// does one that reads a few kilobytes now and then, which asking only for
/// *some* progress would never catch.
///
/// Measured window by window from when the answer started, not from when the
/// connection opened, so a big pack on a slow upload is never cut while it is
/// still moving. Two minutes, because data handed on sits in buffers until the
/// player's side takes it, and a slow link takes a while to empty them. For the
/// same reason an answer that has handed on all of itself is not held to the
/// pace any more — only emptying those buffers is left — but it is cut if that
/// has still not finished a window later.
const STALL_LIMIT: Duration = Duration::from_secs(2 * 60);

/// The least an answer must hand on in each [`STALL_LIMIT`] window: about two
/// kilobytes a second.
///
/// Safely below any real player's link. A 1 Mbit upload — slower than almost
/// any connection an admin shares from — split evenly between
/// [`MAX_DOWNLOADS`] players still gives each nearly twice this, and a player
/// on any ordinary connection takes many times it. What does fall below it is
/// a reader that barely reads, which is exactly what it is there to cut.
const MIN_PROGRESS: u64 = 256 * 1024;

/// Pack downloads at once, from every source together. Well below
/// [`MAX_CONNECTIONS`], so however many a code holder starts, there are always
/// places left for a player's preview and for newcomers to show their code.
///
/// A download counts from the moment its code matches — waiting its turn to be
/// built, being built, being sent — until its connection ends. When every one
/// is taken, a new one is told the server is busy, and nobody is dropped for
/// it, not even the slowest. Players sharing an upload too narrow for all of
/// them are slow together, so dropping the slowest for each new request cuts
/// one of them short every time and none finishes; and it would not keep a
/// code holder out, whose requests still waiting for their packs, or only just
/// started, have no pace to judge.
///
/// So someone with the code who keeps asking can keep these places busy: from
/// eight addresses, at [`DOWNLOADS_PER_SOURCE`] each; from fewer when a pack of
/// several GiB reaches [`OUTGOING_LIMIT`] first; or from one through a tunnel.
/// They still cannot keep a player from a preview, and a new code cuts every
/// one of them at once.
const MAX_DOWNLOADS: usize = 32;

/// Downloads one source may run at once: half the connections it may hold.
/// Enough for a household behind one address to download together, and it
/// means keeping every download place busy takes eight addresses, not four.
/// Like [`PER_SOURCE`], not applied where one address stands for many.
const DOWNLOADS_PER_SOURCE: usize = PER_SOURCE / 2;

/// Previews waiting on a description at once, from every source together.
///
/// A description is worked out one at a time and reused for [`PREVIEW_FRESH`],
/// so a queue deeper than this hands nobody their answer any sooner: it only
/// holds places while it waits. Past it a preview that would have to wait is
/// told the server is busy answering others, at once, the way a download past
/// [`MAX_DOWNLOADS`] is — while one whose description was worked out in the
/// last few seconds joins no queue and is answered as ever.
/// Between them they leave [`MAX_CONNECTIONS`] less this many and
/// [`MAX_DOWNLOADS`] — most of the listener — places that nobody with the code
/// can occupy, however many connections they open.
const MAX_PREVIEWS: usize = 16;

/// Added before every refusal of a code. Guessing is already hopeless against
/// fifty bits; this just makes it hopeless more slowly.
const REFUSAL_DELAY: Duration = Duration::from_millis(400);

/// What a download is told when there is no room for it: every download place
/// taken, or every one its address may have, or [`OUTGOING_LIMIT`] reached.
/// Not when to try again, which is when some download ends — in seconds, or in
/// hours for a big pack on a slow upload.
const BUSY: &str = "this server is busy sending its pack to other players — try again later";

/// What a preview is told when every place for one is taken: [`MAX_PREVIEWS`]
/// are already waiting on a description. Not the same wait as [`BUSY`], and not
/// the same words: one description is being worked out for all of them, so
/// asking again in a moment is answered from it.
const DESCRIBING: &str = "this server is busy answering other players — try again in a moment";

/// What a player is told when their answer could not be had. The reason is not
/// in it, nor known here: the admin's own Geode says it to them.
const FAILED: &str = "the server could not prepare its pack — ask its admin to check Geode";

/// The limits a code holder's connections are held to, together so a test can
/// shrink them. The last two are about packs on disk, which are Geode's to
/// keep: see [`super::answers`].
#[derive(Debug, Clone, Copy)]
pub(super) struct Limits {
    /// [`STALL_LIMIT`].
    pub window: Duration,
    /// [`MIN_PROGRESS`].
    pub min_progress: u64,
    /// [`MAX_DOWNLOADS`].
    pub downloads: usize,
    /// [`MAX_PREVIEWS`].
    pub previews: usize,
    /// [`MAX_PACK_BYTES`].
    pub pack: u64,
    /// [`OUTGOING_LIMIT`].
    pub outgoing: u64,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            window: STALL_LIMIT,
            min_progress: MIN_PROGRESS,
            downloads: MAX_DOWNLOADS,
            previews: MAX_PREVIEWS,
            pack: MAX_PACK_BYTES,
            outgoing: OUTGOING_LIMIT,
        }
    }
}

type Body = UnsyncBoxBody<Bytes, std::io::Error>;

/// What a player sees before deciding to import.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PackInfo {
    pub name: String,
    pub mc_version: String,
    /// The client loader: `vanilla`, `fabric`, `forge`, `neoforge`.
    pub loader: String,
    pub loader_version: String,
    /// Mods in the pack, counting references as well as bundled jars.
    pub mods: usize,
    /// Of `mods`, how many only the server needs. A player may keep these
    /// turned off. Zero from a Geode older than this.
    #[serde(default)]
    pub server_mods: usize,
    /// The server software, for display: `paper`, `neoforge`, …
    pub server_kind: String,
    /// Settings files the server sends from its own `config/` folder: the
    /// admin's mod settings, which land in the player's instance on import and
    /// replace whatever is there again on every update.
    ///
    /// Said before a player imports because nothing else in the preview says
    /// it. Mods and the server list are both named, and config was the one
    /// thing that arrived — and kept arriving — with nobody ever told.
    ///
    /// Zero from a server that sends none, and `None` from a Geode too old to
    /// say. Those are different answers: the pack that follows is held to the
    /// first — see [`super::join::check_matches`] — and there is nothing to
    /// hold the second to.
    #[serde(default)]
    pub config_files: Option<usize>,
    /// Whether those files are the player's to keep once they have them.
    ///
    /// The one thing a player asks about them, and the server answers it
    /// rather than naming the behaviour it chose: a bool cannot fail to read
    /// the way a policy name invented by a newer Geode would, and a
    /// description that will not parse leaves a player unable to check their
    /// server for changes at all.
    ///
    /// False from a server that replaces them on every update — which is what
    /// sending a config folder has always done, and what a Geode older than
    /// this reads as.
    #[serde(default)]
    pub config_kept: bool,
    /// Whether the admin can push an individual setting into those files
    /// afterwards.
    ///
    /// A second bool rather than the behaviour's name, for the reason
    /// `config_kept` is one: a name a newer Geode invented would stop an older
    /// one reading the description at all. Together they say which of the
    /// three a player is getting, and both are false from a Geode older than
    /// this — which is what sending a config folder has always been.
    ///
    /// Only ever true with `config_kept`. The files are the player's, and what
    /// the admin changes later reaches them one setting at a time instead of
    /// as a file that replaces theirs.
    #[serde(default)]
    pub config_pushed: bool,
    /// Changes exactly when what a player receives changes, so a joined
    /// instance can tell whether it is behind. Empty from a Geode older than
    /// this.
    #[serde(default)]
    pub revision: String,
    /// The server's id on the admin's machine, so a player's Geode recognises
    /// the same server under a new password. Empty from a Geode older than
    /// this.
    #[serde(default)]
    pub server_id: String,
    /// How the server should appear in its players' multiplayer list: shown to
    /// a player before they import, and re-read on every Play afterwards.
    ///
    /// This is the carrier that keeps the row in step. It is deliberately
    /// *not* part of `revision`: a rename would otherwise re-download the
    /// whole pack for every player, and the revision already leaves the
    /// server's own name out for that very reason. `None` from a Geode older
    /// than this, and from an admin who has not set one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub listing: Option<super::manifest::Listing>,
    /// How much memory the admin says this pack needs. Read on every Play and
    /// left out of `revision`, as the listing is: changing it is no reason to
    /// download a pack again. Only a default — see [`Instance::memory_mb`].
    ///
    /// [`Instance::memory_mb`]: crate::instance::Instance::memory_mb
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub memory_mb: Option<u32>,
}

/// Be the pack host, and nothing else, if that is what this process was started
/// for. Both of Geode's programs ask before they do anything at all.
pub fn run_if_asked() {
    let mut args = std::env::args_os().skip(1);
    if !args.next().is_some_and(|mode| mode == MODE) {
        return;
    }
    let packs = PathBuf::from(args.next().unwrap_or_default());
    // Before there is a second thread, which this would not reach.
    #[cfg(target_os = "linux")]
    if let Err(e) = super::offline::go_offline() {
        use std::io::Write;
        // Geode reads this out to the admin.
        let _ = writeln!(std::io::stderr(), "It could not give up the network: {e}.");
        std::process::exit(1);
    }
    if let Ok(runtime) = tokio::runtime::Runtime::new() {
        runtime.block_on(run(packs, tokio::io::stdin(), tokio::io::stdout(), Arc::default()));
    }
    // Rather than returning, which would wait for the thread that reads the
    // pipe, and so for Geode to say one more thing.
    std::process::exit(0);
}

/// Answer players until Geode stops listening to this process, or is gone.
///
/// Geode going is the end of `from`, on every system and however it went. A
/// pack host with no Geode behind it could only refuse everybody.
pub(super) async fn run(
    packs: PathBuf,
    from: impl AsyncRead + Unpin,
    mut to: impl AsyncWrite + Unpin,
    gate: Arc<Gate>,
) {
    let mut from = BufReader::new(from);
    let Some(Start { listen: at, certificate }) = wire::hear(&mut from, u64::MAX).await else {
        return;
    };
    let listener = match at {
        Listen::Port(port) => listen(port),
        Listen::Handed(number) => handed(number),
    };
    let listener = match listener.and_then(TcpListener::from_std) {
        Ok(listener) => listener,
        Err(e) => {
            let why = Started::Refused(e.raw_os_error().unwrap_or_default());
            let _ = wire::say(&mut to, &why).await;
            return;
        }
    };
    let port = listener.local_addr().map_or(0, |addr| addr.port());
    if wire::say(&mut to, &Started::On(port)).await.is_err() {
        return;
    }

    let (asks, mut asked) = mpsc::unbounded_channel();
    let geode = Arc::new(Geode {
        asks,
        next: AtomicU64::default(),
        waiting: Mutex::default(),
    });
    let tls = tls(hex::decode(certificate).unwrap_or_default(), &geode);
    tokio::select! {
        () = accept(listener, tls, packs.into(), gate.clone(), geode.clone()) => {}
        () = geode.hear(&mut from, &gate) => {}
        () = async {
            while let Some(ask) = asked.recv().await {
                if wire::say(&mut to, &ask).await.is_err() {
                    break;
                }
            }
        } => {}
    }
}

/// The listener Geode opened for this process.
#[cfg(unix)]
fn handed(number: i32) -> std::io::Result<std::net::TcpListener> {
    use std::os::fd::FromRawFd;
    // SAFETY: Geode left a listener open under this number for this process to
    // take, and it is taken once.
    Ok(unsafe { std::net::TcpListener::from_raw_fd(number) })
}

#[cfg(not(unix))]
fn handed(_: i32) -> std::io::Result<std::net::TcpListener> {
    Err(ErrorKind::Unsupported.into())
}

async fn accept(
    listener: TcpListener,
    tls: Arc<rustls::ServerConfig>,
    packs: Arc<Path>,
    gate: Arc<Gate>,
    geode: Arc<Geode>,
) {
    let acceptor = TlsAcceptor::from(tls);
    loop {
        let (tcp, peer) = match listener.accept().await {
            Ok(accepted) => accepted,
            // Out of file descriptors and the like. Pause rather than spin on
            // an error that will repeat immediately.
            Err(_) => {
                tokio::time::sleep(Duration::from_millis(100)).await;
                continue;
            }
        };
        // Over a limit: close it unread, before any TLS is spent on it.
        let Some(admitted) = gate.admit(peer.ip()) else {
            continue;
        };
        let admitted = Arc::new(admitted);
        let (acceptor, packs, geode) = (acceptor.clone(), packs.clone(), geode.clone());
        tokio::spawn(async move {
            // Dropping the connection drops the response it was sending, and
            // with it the question that keeps its pack file there.
            tokio::select! {
                () = serve(tcp, acceptor, packs, geode, admitted.clone()) => {}
                () = admitted.cut.notified() => {}
                () = admitted.stalled() => {}
            }
        });
    }
}

/// Geode, which is another process: everything this one can ask it.
#[derive(Debug)]
struct Geode {
    asks: mpsc::UnboundedSender<Ask>,
    next: AtomicU64,
    /// Who is waiting for the answer to which question.
    waiting: Mutex<HashMap<u64, oneshot::Sender<Said>>>,
}

impl Geode {
    fn waiting(&self) -> MutexGuard<'_, HashMap<u64, oneshot::Sender<Said>>> {
        self.waiting.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn ask(self: &Arc<Self>, question: impl FnOnce(u64) -> Ask) -> Question {
        let n = self.next.fetch_add(1, Ordering::Relaxed);
        let (tell, answer) = oneshot::channel();
        self.waiting().insert(n, tell);
        let _ = self.asks.send(question(n));
        Question { geode: self.clone(), n, answer }
    }

    /// Pass on what Geode says, until it says no more.
    async fn hear(&self, from: &mut BufReader<impl AsyncRead + Unpin>, gate: &Gate) {
        while let Some(answer) = wire::hear(from, u64::MAX).await {
            match answer {
                Answer::Close { doors } => gate.revoke(&doors),
                Answer::To { n, said } => {
                    if let Some(tell) = self.waiting().remove(&n) {
                        let _ = tell.send(said);
                    }
                }
            }
        }
    }
}

/// Something asked of Geode. Dropping it says the answer is not wanted any
/// more, nor the pack file that came with it.
struct Question {
    geode: Arc<Geode>,
    n: u64,
    answer: oneshot::Receiver<Said>,
}

impl Question {
    /// `None` only when Geode has gone, and this process is about to.
    async fn answer(&mut self) -> Option<Said> {
        (&mut self.answer).await.ok()
    }
}

impl Drop for Question {
    fn drop(&mut self) {
        self.geode.waiting().remove(&self.n);
        let _ = self.geode.asks.send(Ask::Done { n: self.n });
    }
}

/// TLS 1.2 and 1.3 with no client authentication, showing `certificate` and
/// asking Geode for every signature that proves it is ours to show.
fn tls(certificate: Vec<u8>, geode: &Arc<Geode>) -> Arc<rustls::ServerConfig> {
    let shown = vec![CertificateDer::from(certificate)];
    let key = CertifiedKey::new(shown, Arc::new(KeyInGeode(geode.clone())));
    let provider = Arc::new(rustls::crypto::ring::default_provider());
    let config = rustls::ServerConfig::builder_with_provider(provider)
        .with_safe_default_protocol_versions()
        .expect("ring speaks both versions")
        .with_no_client_auth()
        .with_cert_resolver(Arc::new(SingleCertAndKey::from(key)));
    Arc::new(config)
}

/// The key that goes with the certificate, which never comes here.
///
/// Players trust that certificate for as long as they have the link, so a
/// stolen key would pass somebody else off as this machine for good. What can
/// be taken from here is a signature on one handshake, which is no use for
/// another.
#[derive(Debug)]
struct KeyInGeode(Arc<Geode>);

impl SigningKey for KeyInGeode {
    fn choose_scheme(&self, offered: &[SignatureScheme]) -> Option<Box<dyn Signer>> {
        offered.contains(&SCHEME).then(|| Box::new(KeyInGeode(self.0.clone())) as _)
    }

    fn algorithm(&self) -> SignatureAlgorithm {
        SignatureAlgorithm::ECDSA
    }
}

impl Signer for KeyInGeode {
    /// rustls has no way to wait for this without holding up the thread, so the
    /// runtime is told that it is being held up.
    fn sign(&self, handshake: &[u8]) -> Result<Vec<u8>, rustls::Error> {
        let handshake = hex::encode(handshake);
        let mut question = self.0.ask(|n| Ask::Sign { n, handshake });
        let said = tokio::task::block_in_place(|| {
            tokio::runtime::Handle::current().block_on(question.answer())
        });
        match said {
            Some(Said::Signed(signature)) => hex::decode(signature).ok(),
            _ => None,
        }
        .ok_or_else(|| rustls::Error::General("Geode did not sign this".into()))
    }

    fn scheme(&self) -> SignatureScheme {
        SCHEME
    }
}

/// A listening socket on every address, IPv4 and IPv6 alike.
///
/// Settings accepts an IPv6 public address, and a name with only an AAAA
/// record, and an admin behind carrier-grade NAT may be reachable no other
/// way — a listener on IPv4 alone refuses every player those links send. One
/// dual-stack socket rather than a listener per family, so IPv4 players arrive
/// as IPv4-mapped addresses through the same accept loop and are counted
/// against the same limits. `IPV6_V6ONLY` is cleared by hand: Linux leaves it
/// off, but Windows turns it on.
///
/// A machine with no IPv6 at all cannot make that socket, and gets IPv4 alone
/// rather than no sharing. Any other failure — the port being taken, above
/// all — is reported as it is, not taken as a reason to fall back to IPv4 and
/// quietly refuse the players who arrive over IPv6.
pub(super) fn listen(port: u16) -> std::io::Result<std::net::TcpListener> {
    let v4 = SocketAddr::from((Ipv4Addr::UNSPECIFIED, port));
    let dual = Socket::new(Domain::IPV6, Type::STREAM, Some(Protocol::TCP))
        .and_then(|socket| socket.set_only_v6(false).map(|()| socket));
    match dual {
        Ok(socket) => {
            already_taken(v4)?;
            match bound(socket, SocketAddr::from((Ipv6Addr::UNSPECIFIED, port))) {
                Err(e) if e.kind() == ErrorKind::AddrNotAvailable => {
                    bound(Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?, v4)
                }
                listening => listening,
            }
        }
        Err(_) => bound(Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP))?, v4),
    }
}

/// Refuse if something already holds this address and port.
///
/// `listen` asks about the IPv4 wildcard. Only Linux treats a dual-stack `[::]`
/// bind as clashing with a socket already on `0.0.0.0`. macOS and Windows both
/// bind it happily — measured on the runners, with and without `SO_REUSEADDR`,
/// so it is the dual-stack rule rather than that option. Without this, sharing
/// on those two comes up believing it owns a port whose IPv4 players are all
/// reaching something else, and reports itself as listening while it does.
///
/// The IPv4 wildcard refuses correctly on all three, so it is what gets asked.
/// Asked with the same `SO_REUSEADDR` the real bind uses, or a port whose last
/// connections are still in TIME_WAIT would read as somebody else's. The
/// socket is dropped immediately: this is a question, not a reservation, and
/// the dual-stack socket below is what actually serves. A port taken in the
/// moment between the two is the same race `bound` already has with the rest
/// of the machine, and it narrows a real failure to a rare one.
pub(crate) fn already_taken(at: SocketAddr) -> std::io::Result<()> {
    // Port 0 is a fresh port each time, so there is nothing it could clash
    // with and the answer would be about a different port anyway.
    if at.port() == 0 {
        return Ok(());
    }
    let probe = Socket::new(Domain::for_address(at), Type::STREAM, Some(Protocol::TCP))?;
    #[cfg(not(windows))]
    probe.set_reuse_address(true)?;
    probe.bind(&at.into())?;
    // Not on Windows, whose firewall asks about any program that listens for
    // other computers, and where a bind alone is refused as well.
    #[cfg(not(windows))]
    probe.listen(1)?;
    Ok(())
}

fn bound(socket: Socket, addr: SocketAddr) -> std::io::Result<std::net::TcpListener> {
    // What tokio's own bind does, and for the same reason: a port given up a
    // moment ago, its last connections still waiting out TIME_WAIT, can be
    // listened on again. Not on Windows, where the same option lets a second
    // program take a port that is in use.
    #[cfg(not(windows))]
    socket.set_reuse_address(true)?;
    socket.bind(&addr.into())?;
    socket.listen(1024)?;
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

/// Connections being served, oldest first.
#[derive(Default)]
pub(super) struct Gate {
    occupancy: Mutex<Occupancy>,
    limits: Limits,
}

#[derive(Default)]
struct Occupancy {
    next_id: u64,
    /// How many times Geode has said which doors are closed, so a request can
    /// tell that it did while its own code was being looked up.
    revocations: u64,
    /// At most [`MAX_CONNECTIONS`], so a scan of it is cheap.
    places: Vec<Place>,
}

struct Place {
    id: u64,
    source: IpAddr,
    /// Whether the source can be many players at once, so is not held to one
    /// source's share: see [`stands_for_many`].
    many: bool,
    /// What the connection's code opened, once it showed one that did: a
    /// player, never dropped to make room for anyone, and cut once Geode says
    /// the door is closed, because that server is no longer shared as it was.
    door: Option<u64>,
    /// Asked for a pack with that code, so counts against [`MAX_DOWNLOADS`].
    downloading: bool,
    /// Waiting on its server's description, so counts against
    /// [`MAX_PREVIEWS`], until that description has been handed on.
    describing: bool,
    cut: Arc<Notify>,
}

/// How much of its answer a connection has handed on, window by window.
#[derive(Default)]
struct Flow {
    /// When the current window began: when the answer started, then the end of
    /// each window after it. `None` until the answer starts.
    window_began: Option<Instant>,
    /// Bytes handed on in the current window.
    this_window: u64,
    /// When the whole answer had been handed on, leaving only what sits in
    /// buffers on its way to the player.
    finished: Option<Instant>,
}

impl Occupancy {
    /// Take a place away, and tell its connection to end.
    fn cut(&mut self, index: usize) {
        self.places.remove(index).cut.notify_one();
    }
}

impl Gate {
    #[cfg(test)]
    pub(super) fn holding(limits: Limits) -> Self {
        Self { limits, ..Self::default() }
    }

    fn lock(&self) -> MutexGuard<'_, Occupancy> {
        self.occupancy.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Let a connection from `peer` in, unless its source already holds its
    /// share, or every place is taken by a player.
    ///
    /// When the listener is full, the connection dropped for the newcomer is
    /// the oldest without a code from the source holding the most. Someone
    /// filling the listener from a few addresses loses their own connections
    /// first, and a player's one connection outlasts every source with two.
    /// When every place is held by a connection that did show a code, the
    /// oldest between requests goes instead — never one sending a pack or
    /// waiting on a description. There is always one of those to take:
    /// [`MAX_DOWNLOADS`] and [`MAX_PREVIEWS`] together stay well inside
    /// [`MAX_CONNECTIONS`], so the two of them can never hold every place.
    /// Raise either until they can, and a newcomer is closed unread again.
    ///
    /// A source is ranked by what it holds up to [`PER_SOURCE`], never past
    /// it: a source that stands for many skips that cap, and without the
    /// clamp one of those holding nine would outrank every address in the
    /// world, which can hold eight, and lose its newcomers first.
    fn admit(self: &Arc<Self>, peer: IpAddr) -> Option<Admitted> {
        let (source, many) = (source_of(peer), stands_for_many(peer.to_canonical()));
        let mut occupancy = self.lock();
        let held_by =
            |places: &[Place], source: IpAddr| places.iter().filter(|p| p.source == source).count();

        if !many && held_by(&occupancy.places, source) >= PER_SOURCE {
            return None;
        }
        if occupancy.places.len() >= MAX_CONNECTIONS {
            let oldest_from_busiest = |places: &[Place], spare: fn(&Place) -> bool| {
                places
                    .iter()
                    .enumerate()
                    .filter(|(_, place)| spare(place))
                    .max_by_key(|(i, place)| {
                        (held_by(places, place.source).min(PER_SOURCE), Reverse(*i))
                    })
                    .map(|(i, _)| i)
            };
            let spare = oldest_from_busiest(&occupancy.places, |place| place.door.is_none())
                .or_else(|| {
                    oldest_from_busiest(&occupancy.places, |place| {
                        !place.downloading && !place.describing
                    })
                })?;
            occupancy.cut(spare);
        }

        let id = occupancy.next_id;
        occupancy.next_id += 1;
        let cut = Arc::new(Notify::new());
        occupancy.places.push(Place {
            id,
            source,
            many,
            door: None,
            downloading: false,
            describing: false,
            cut: cut.clone(),
        });
        Some(Admitted {
            gate: self.clone(),
            id,
            cut,
            flow: Mutex::default(),
        })
    }

    fn revocations(&self) -> u64 {
        self.lock().revocations
    }

    /// Cut every connection that came in through one of `doors`, which no
    /// longer open.
    fn revoke(&self, doors: &[u64]) {
        let mut occupancy = self.lock();
        occupancy.revocations += 1;
        occupancy.places.retain(|place| {
            let keep = !place.door.is_some_and(|door| doors.contains(&door));
            if !keep {
                place.cut.notify_one();
            }
            keep
        });
    }
}

/// A connection's place at the [`Gate`], given back when it is dropped.
struct Admitted {
    gate: Arc<Gate>,
    id: u64,
    /// Told when the place is taken away: given to a newcomer, its server no
    /// longer shared as it was.
    cut: Arc<Notify>,
    flow: Mutex<Flow>,
}

impl Admitted {
    /// The connection showed a code that opens `door`.
    ///
    /// Refused — look the code up again — when Geode has closed doors since
    /// `revocations` was read, which is done before the lookup. This may be one
    /// of them, closed before this connection was there to be cut for it;
    /// taking it as proof now would let a download run on with a code already
    /// taken back.
    fn prove(&self, door: u64, revocations: u64) -> bool {
        let mut occupancy = self.gate.lock();
        if occupancy.revocations != revocations {
            return false;
        }
        if let Some(place) = occupancy
            .places
            .iter_mut()
            .find(|place| place.id == self.id)
        {
            place.door = Some(door);
        }
        true
    }

    /// Count the connection as a download.
    ///
    /// False, with nothing counted, when every download place is taken, or
    /// every one its source may have — or when this connection has lost its
    /// own place already.
    fn start_download(&self) -> bool {
        let limits = self.gate.limits;
        let mut occupancy = self.gate.lock();
        let Some(index) = occupancy
            .places
            .iter()
            .position(|place| place.id == self.id)
        else {
            return false;
        };
        let place = &occupancy.places[index];
        let downloads = occupancy.places.iter().filter(|p| p.downloading);
        let from_source = downloads.clone().filter(|p| p.source == place.source);
        if downloads.count() >= limits.downloads
            || (!place.many && from_source.count() >= DOWNLOADS_PER_SOURCE)
        {
            return false;
        }
        occupancy.places[index].downloading = true;
        true
    }

    /// Count the connection as a preview waiting on its server's description.
    ///
    /// False, with nothing counted, when every preview place is taken — or
    /// when this connection has lost its own place already.
    fn start_preview(&self) -> bool {
        let limits = self.gate.limits;
        let mut occupancy = self.gate.lock();
        if occupancy.places.iter().filter(|p| p.describing).count() >= limits.previews {
            return false;
        }
        let Some(place) = occupancy
            .places
            .iter_mut()
            .find(|place| place.id == self.id)
        else {
            return false;
        };
        place.describing = true;
        true
    }

    /// The description has been handed on, so the connection stops counting:
    /// an answered preview holds no place for the next one.
    fn finish_preview(&self) {
        let mut occupancy = self.gate.lock();
        if let Some(place) = occupancy
            .places
            .iter_mut()
            .find(|place| place.id == self.id)
        {
            place.describing = false;
        }
    }

    fn flow(&self) -> MutexGuard<'_, Flow> {
        self.flow.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// The answer handed on `bytes` more.
    fn sent(&self, bytes: usize) {
        let mut flow = self.flow();
        flow.window_began.get_or_insert_with(Instant::now);
        flow.this_window += bytes as u64;
    }

    /// The answer has handed on all of itself.
    fn finished(&self) {
        self.flow().finished.get_or_insert_with(Instant::now);
    }

    /// Finishes when the connection has fallen too far behind to keep: a whole
    /// window in which its answer handed on less than the minimum, or a whole
    /// window since it handed on the last of itself.
    ///
    /// Before the answer starts there is no pace to judge and no deadline
    /// here. [`HANDSHAKE_TIMEOUT`] and [`HEADER_TIMEOUT`] end that wait while
    /// the request has not even been read; after it, the build finishing or
    /// the mods being read is what ends it, and what is bounded is not how
    /// long one connection waits but how many can be waiting at all — the
    /// [`MAX_BUILDS`] queue a pack waits in, the [`MAX_PREVIEWS`] queue a
    /// description waits in. A deadline of its own here would cut the preview
    /// of a large cold server, or a pack queued behind a long build, while
    /// both were going exactly as they should.
    async fn stalled(&self) {
        let Limits {
            window,
            min_progress,
            ..
        } = self.gate.limits;
        loop {
            let wake = {
                let mut flow = self.flow();
                let now = Instant::now();
                match (flow.finished, flow.window_began) {
                    (Some(finished), _) if now >= finished + window => return,
                    (Some(finished), _) => finished + window,
                    (None, None) => now + window,
                    (None, Some(began)) if now < began + window => began + window,
                    (None, Some(_)) if flow.this_window < min_progress => return,
                    (None, Some(began)) => {
                        flow.this_window = 0;
                        flow.window_began = Some(began + window);
                        began + window * 2
                    }
                }
            };
            tokio::time::sleep_until(wake).await;
        }
    }
}

impl Drop for Admitted {
    fn drop(&mut self) {
        let mut occupancy = self.gate.lock();
        // Not there if it was given to a newcomer.
        occupancy.places.retain(|place| place.id != self.id);
    }
}

/// The source a connection is counted against.
///
/// An IPv4 player reaches the dual-stack listener as an IPv4-mapped IPv6
/// address, and is turned back into IPv4 here. That matters twice over: a host
/// counts the same however it arrives, and every IPv4 address in the world is
/// not lumped into the one `::ffff:0:0/56` prefix below.
///
/// IPv6 is counted by `/56`, not by address. A home is commonly handed a `/56`
/// and a machine a `/64` inside one, and every address in them is that
/// subscriber's to use, so counting by anything narrower would let one of them
/// take a source's share many times over just by connecting from as many
/// addresses as it has.
pub(crate) fn source_of(peer: IpAddr) -> IpAddr {
    match peer.to_canonical() {
        IpAddr::V6(v6) => IpAddr::V6(Ipv6Addr::from(u128::from(v6) & (u128::MAX << 72))),
        v4 => v4,
    }
}

/// Whether one address here can be many players at once, so is not held to
/// [`PER_SOURCE`]: this machine, which is where a tunnel's agent or a reverse
/// proxy on it connects from, and the local network, where a proxy on another
/// machine, a router looping players back in, or a LAN party all arrive as
/// one address. Nobody on the internet can connect from one of these, except
/// through something the admin set up.
fn stands_for_many(peer: IpAddr) -> bool {
    match peer {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => {
            let first = v6.segments()[0];
            // Unique local `fc00::/7`, and link-local `fe80::/10`.
            v6.is_loopback() || first & 0xfe00 == 0xfc00 || first & 0xffc0 == 0xfe80
        }
    }
}

/// One connection, start to finish: the handshake, its one request, the answer.
async fn serve(
    tcp: TcpStream,
    acceptor: TlsAcceptor,
    packs: Arc<Path>,
    geode: Arc<Geode>,
    admitted: Arc<Admitted>,
) {
    let Ok(Ok(tls)) = tokio::time::timeout(HANDSHAKE_TIMEOUT, acceptor.accept(tcp)).await else {
        return;
    };
    let service = hyper::service::service_fn(move |request| {
        let (packs, geode, admitted) = (packs.clone(), geode.clone(), admitted.clone());
        async move {
            let response = respond(&packs, &geode, &admitted, request).await;
            Ok::<_, Infallible>(response.map(|body| watched(body, admitted)))
        }
    });
    let _ = hyper::server::conn::http1::Builder::new()
        .timer(TokioTimer::new())
        .header_read_timeout(HEADER_TIMEOUT)
        .keep_alive(false)
        .serve_connection(TokioIo::new(tls), service)
        .await;
}

/// A body that counts what is taken from it as handed on — which is only as
/// fast as the player reads, since nothing more is taken while what was
/// already sent sits unread — and marks the answer finished when it is
/// dropped, which the connection does once it has taken all of it.
fn watched(body: Body, admitted: Arc<Admitted>) -> Body {
    let finish = Finish(admitted);
    body.map_frame(move |frame| {
        if let Some(data) = frame.data_ref() {
            finish.0.sent(data.len());
        }
        frame
    })
    .boxed_unsync()
}

/// Marks an answer finished when dropped, along with the body it rides in.
struct Finish(Arc<Admitted>);

impl Drop for Finish {
    fn drop(&mut self) {
        self.0.finished();
    }
}

async fn respond(
    packs: &Path,
    geode: &Arc<Geode>,
    admitted: &Admitted,
    request: Request<Incoming>,
) -> Response<Body> {
    let path = request.uri().path();
    if request.method() != Method::GET || (path != INFO_PATH && path != PACK_PATH) {
        return message(StatusCode::NOT_FOUND, "not found");
    }
    let want_pack = path == PACK_PATH;

    let (door, info) = loop {
        let revocations = admitted.gate.revocations();
        let said = match bearer(&request) {
            Some(code) => {
                let (code, describe) = (code.to_string(), !want_pack);
                geode.ask(|n| Ask::Open { n, code, describe }).answer().await
            }
            None => None,
        };
        match said {
            Some(Said::Opened { door, info }) => {
                if admitted.prove(door, revocations) {
                    break (door, info);
                }
            }
            // Said in Geode's own words, and only after the code matched: it is
            // written for the player, and says nothing about this machine.
            Some(Said::Cannot(why)) => return message(StatusCode::CONFLICT, &why),
            _ => {
                tokio::time::sleep(REFUSAL_DELAY).await;
                return message(
                    StatusCode::UNAUTHORIZED,
                    "that password is not accepted here",
                );
            }
        }
    };

    if want_pack {
        // Said at once, with no delay: this player's code is good, and the
        // sooner they know to come back, the sooner they do.
        if !admitted.start_download() {
            return message(StatusCode::SERVICE_UNAVAILABLE, BUSY);
        }
        let mut question = geode.ask(|n| Ask::Pack { n, door });
        return match question.answer().await {
            Some(Said::Pack { file }) => match send(&packs.join(file), question).await {
                Ok(response) => response,
                Err(_) => message(StatusCode::INTERNAL_SERVER_ERROR, FAILED),
            },
            Some(Said::Busy) => message(StatusCode::SERVICE_UNAVAILABLE, BUSY),
            _ => message(StatusCode::INTERNAL_SERVER_ERROR, FAILED),
        };
    }

    // Already worked out, and handed over without waiting on anything, so it
    // costs no preview place: the ceiling is on the queue behind the
    // description being worked out, and this request never joins it. However
    // deep that queue is, a player whose answer is in hand gets it.
    if let Some(info) = info {
        return json(StatusCode::OK, &info);
    }
    if !admitted.start_preview() {
        return message(StatusCode::SERVICE_UNAVAILABLE, DESCRIBING);
    }
    let said = geode.ask(|n| Ask::Describe { n, door }).answer().await;
    // As soon as it has an answer, not when its connection ends: the next
    // preview waiting to be let in can have this place now. From here until the
    // answer is written this connection is a candidate for a newcomer's place,
    // and losing it there costs a description it has to ask for again — cheaper
    // than holding one of the few preview places for as long as a code holder
    // chooses not to read their answer.
    admitted.finish_preview();
    match said {
        Some(Said::Described(info)) => json(StatusCode::OK, &info),
        Some(Said::Busy) => message(StatusCode::SERVICE_UNAVAILABLE, DESCRIBING),
        _ => message(StatusCode::INTERNAL_SERVER_ERROR, FAILED),
    }
}

/// The code a request presented, if it presented one that could be a code.
fn bearer(request: &Request<Incoming>) -> Option<&str> {
    request
        .headers()
        .get(AUTHORIZATION)?
        .to_str()
        .ok()?
        .strip_prefix("Bearer ")
        .map(str::trim)
        .filter(|code| code.len() <= wire::LONGEST_CODE)
}

/// Stream the pack Geode built for `question`.
async fn send(file: &Path, question: Question) -> std::io::Result<Response<Body>> {
    let file = tokio::fs::File::open(file).await?;
    let len = file.metadata().await?.len();
    // The question rides inside the stream, so the file lives exactly as long
    // as the response that is sending it — through a slow download, and no
    // longer.
    let stream = ReaderStream::new(file).map_ok(move |chunk| {
        let _held = &question;
        Frame::data(chunk)
    });

    Ok(Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/zip")
        .header(CONTENT_LENGTH, len)
        .header(CACHE_CONTROL, "no-store")
        .body(StreamBody::new(stream).boxed_unsync())
        .expect("a response built from fixed, valid parts"))
}

fn json<T: Serialize>(status: StatusCode, value: &T) -> Response<Body> {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/json")
        .header(CACHE_CONTROL, "no-store")
        .body(Full::new(Bytes::from(bytes)).map_err(|never| match never {}).boxed_unsync())
        .expect("a response built from fixed, valid parts")
}

fn message(status: StatusCode, text: &str) -> Response<Body> {
    json(status, &serde_json::json!({ "error": text }))
}

#[cfg(test)]
pub(super) mod tests {
    //! The listener against the connections that would keep players out: one
    //! source holding every slot, a download nobody reads or reads barely at
    //! all, a crowd of pack requests, a code taken back while it is still in
    //! use — and a player who can only reach it over IPv6.

    use std::time::Instant;

    use rustls::client::danger::{HandshakeSignatureValid, ServerCertVerified, ServerCertVerifier};
    use rustls::pki_types::{CertificateDer, ServerName, UnixTime};
    use rustls::{DigitallySignedStruct, SignatureScheme};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    use super::super::answers::tests::answers;
    use super::super::answers::{Answers, Previews};
    use super::*;
    use crate::events::EventSink;
    use crate::paths::{Paths, Scratch};
    use crate::server::share::{ServerShare, Shared};
    use crate::server::{Server, ServerKind};
    use crate::share::code::Code;
    use crate::share::identity::Identity;
    use crate::share::link::Pin;
    use crate::share::trust::{Trust, TrustedClient};

    /// A shared Fabric server on disk, with `filler` bytes of a jar that does
    /// not compress.
    pub(crate) async fn share_a_server(paths: &Paths, filler: usize) -> (Server, Code) {
        let mut server = Server::new("Survival".into(), ServerKind::Fabric, "1.21.1".into());
        server.id = "survival".into();
        server.build = "0.16.9".into();
        let code = Code::generate();
        if filler > 0 {
            let mut bytes = vec![0u8; filler];
            getrandom::fill(&mut bytes).unwrap();
            let mods = paths.server_run(&server.id).join("mods");
            tokio::fs::create_dir_all(&mods).await.unwrap();
            tokio::fs::write(mods.join("filler.jar"), bytes).await.unwrap();
        }
        server.save(paths).await.unwrap();
        crate::server::share::save(
            paths,
            &server.id,
            &ServerShare {
                code: code.clone(),
                include_config: false,
                settings: Default::default(),
                picked: Vec::new(),
                listing: None,
                shared: true,
                forbidden: Vec::new(),
                player_memory_mb: None,
            },
        )
        .await
        .unwrap();
        (server, code)
    }

    pub(crate) async fn pin_of(paths: &Paths) -> Pin {
        Identity::load_or_create(paths).await.unwrap().pin()
    }

    /// What a player's Geode asks first, the way it asks: pinned TLS, the code
    /// as a bearer token.
    async fn info(host: &str, port: u16, pin: Pin, code: &Code) -> reqwest::Result<PackInfo> {
        TrustedClient::new(Trust::Pinned(pin))
            .unwrap()
            .client
            .get(format!("https://{host}:{port}{INFO_PATH}"))
            .bearer_auth(code.raw())
            .timeout(Duration::from_secs(10))
            .send()
            .await?
            .error_for_status()?
            .json()
            .await
    }

    pub(crate) fn outgoing_files(paths: &Paths) -> usize {
        std::fs::read_dir(paths.share_dir().join("outgoing")).map_or(0, |entries| entries.count())
    }

    /// Open `how_many` connections, letting the host accept between each.
    ///
    /// `connect` here is blocking and the test runtime is single-threaded, so
    /// building the whole crowd in a `map` never lets the accept loop run and
    /// every one of them lands in the kernel's pending queue instead. Linux
    /// takes that: the backlog asked for is 1024 and `somaxconn` is far above
    /// it. macOS caps `somaxconn` at 128, which is `MAX_CONNECTIONS` exactly,
    /// so the connection after that has nowhere to wait and times out — which
    /// is a fact about the test's own impatience, not about the host.
    async fn crowd_of(how_many: usize, port: u16) -> Vec<TcpStream> {
        let mut made = Vec::with_capacity(how_many);
        for _ in 0..how_many {
            made.push(connect_from(Ipv4Addr::LOCALHOST, port, None));
            tokio::task::yield_now().await;
        }
        made
    }

    /// A TCP connection to the host on loopback, made from `local`.
    fn connect_from(local: Ipv4Addr, port: u16, recv_buffer: Option<usize>) -> TcpStream {
        let socket = Socket::new(Domain::IPV4, Type::STREAM, Some(Protocol::TCP)).unwrap();
        if let Some(size) = recv_buffer {
            // Before connecting, or the window it offers is already agreed.
            socket.set_recv_buffer_size(size).unwrap();
        }
        socket.bind(&SocketAddr::from((local, 0)).into()).unwrap();
        socket
            .connect(&SocketAddr::from((Ipv4Addr::LOCALHOST, port)).into())
            .unwrap();
        socket.set_nonblocking(true).unwrap();
        TcpStream::from_std(socket.into()).unwrap()
    }

    /// Whether the host has closed this connection, waiting up to `wait` to
    /// find out. The host never speaks first, so anything but silence is it
    /// hanging up.
    async fn closed_within(socket: &mut TcpStream, wait: Duration) -> bool {
        tokio::time::timeout(wait, socket.read(&mut [0u8; 1])).await.is_ok()
    }

    /// Takes any certificate. The test using it is about how long the host
    /// keeps a connection; trusting the host is `trust.rs`'s to test.
    #[derive(Debug)]
    struct AnyCertificate;

    impl ServerCertVerifier for AnyCertificate {
        fn verify_server_cert(
            &self,
            _end_entity: &CertificateDer<'_>,
            _intermediates: &[CertificateDer<'_>],
            _server_name: &ServerName<'_>,
            _ocsp_response: &[u8],
            _now: UnixTime,
        ) -> std::result::Result<ServerCertVerified, rustls::Error> {
            Ok(ServerCertVerified::assertion())
        }

        fn verify_tls12_signature(
            &self,
            _message: &[u8],
            _cert: &CertificateDer<'_>,
            _dss: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }

        fn verify_tls13_signature(
            &self,
            _message: &[u8],
            _cert: &CertificateDer<'_>,
            _dss: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            rustls::crypto::ring::default_provider()
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    /// TLS to the host over a connection whose receive buffer is `recv_buffer`
    /// bytes, so a reader that stops reading stops the host's sending soon
    /// after — rather than after however many megabytes loopback will buffer.
    async fn tls_to(port: u16, recv_buffer: usize) -> tokio_rustls::client::TlsStream<TcpStream> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ClientConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .dangerous()
            .with_custom_certificate_verifier(Arc::new(AnyCertificate))
            .with_no_client_auth();
        let tcp = connect_from(Ipv4Addr::LOCALHOST, port, Some(recv_buffer));
        tokio_rustls::TlsConnector::from(Arc::new(config))
            .connect(ServerName::try_from("geode-share.invalid").unwrap(), tcp)
            .await
            .unwrap()
    }

    /// Read a response up to the end of its headers. Returns the headers and
    /// how many bytes of body came with them.
    async fn read_head(tls: &mut tokio_rustls::client::TlsStream<TcpStream>) -> (String, usize) {
        let mut received = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = tls.read(&mut chunk).await.unwrap();
            assert!(n > 0, "the host hung up before answering");
            received.extend_from_slice(&chunk[..n]);
            if let Some(end) = received.windows(4).position(|w| w == b"\r\n\r\n") {
                let head = String::from_utf8_lossy(&received[..end]).to_string();
                return (head, received.len() - end - 4);
            }
        }
    }

    /// Ask for the pack over a connection with a small receive buffer, and read
    /// only its headers — so the host is left with the download under way,
    /// waiting on a reader. Returns the connection, how many bytes of the pack
    /// have arrived, and how many there are.
    pub(crate) async fn ask_for_pack(
        port: u16,
        code: &Code,
    ) -> (tokio_rustls::client::TlsStream<TcpStream>, usize, usize) {
        let mut tls = tls_to(port, 4096).await;
        let request = format!(
            "GET {PACK_PATH} HTTP/1.1\r\nHost: geode\r\nAuthorization: Bearer {}\r\n\r\n",
            code.raw()
        );
        tls.write_all(request.as_bytes()).await.unwrap();
        let (head, received) = read_head(&mut tls).await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let length = head
            .lines()
            .find_map(|line| {
                let line = line.to_ascii_lowercase();
                line.strip_prefix("content-length:")
                    .map(|value| value.trim().parse().unwrap())
            })
            .expect("the pack's length is sent");
        (tls, received, length)
    }

    /// Read until the host is done sending. Returns how many bytes of the body
    /// arrived in all, and the error the end came with: `UnexpectedEof` for a
    /// connection cut without TLS's goodbye.
    pub(crate) async fn read_rest(
        tls: &mut tokio_rustls::client::TlsStream<TcpStream>,
        mut received: usize,
    ) -> (usize, Option<ErrorKind>) {
        let mut chunk = [0u8; 64 * 1024];
        loop {
            match tls.read(&mut chunk).await {
                Ok(0) => return (received, None),
                Ok(n) => received += n,
                Err(e) => return (received, Some(e.kind())),
            }
        }
    }

    /// Wait for every pack file to be removed, which happens once the response
    /// sending it is dropped.
    pub(crate) async fn outgoing_files_removed(paths: &Paths) -> bool {
        let waiting = Instant::now();
        while outgoing_files(paths) > 0 {
            if waiting.elapsed() > Duration::from_secs(5) {
                return false;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        true
    }

    #[test]
    fn a_source_is_one_ipv4_address_or_one_ipv6_prefix() {
        let ip = |text: &str| text.parse::<IpAddr>().unwrap();

        // IPv4 through the dual-stack listener is IPv4, one address at a time.
        assert_eq!(source_of(ip("::ffff:203.0.113.7")), ip("203.0.113.7"));
        assert_eq!(source_of(ip("203.0.113.7")), ip("203.0.113.7"));
        assert_ne!(
            source_of(ip("::ffff:203.0.113.7")),
            source_of(ip("::ffff:203.0.113.8"))
        );

        // IPv6 is one /56, however many addresses inside it connect.
        assert_eq!(source_of(ip("2001:db8:1:2::5")), ip("2001:db8:1::"));
        assert_eq!(
            source_of(ip("2001:db8:1:2::5")),
            source_of(ip("2001:db8:1:ff:1:2:3:4"))
        );
        assert_ne!(
            source_of(ip("2001:db8:1:2::5")),
            source_of(ip("2001:db8:1:100::5"))
        );
    }

    /// A source's share, and a place given back when its connection ends —
    /// without which every source would be shut out for good after its first
    /// few.
    #[test]
    fn the_gate_counts_by_source_and_forgets_what_has_left() {
        let gate = Arc::new(Gate::default());
        let one: IpAddr = "::ffff:198.51.100.1".parse().unwrap();

        let mut from_one: Vec<Admitted> =
            (0..PER_SOURCE).map(|_| gate.admit(one).unwrap()).collect();
        assert!(gate.admit(one).is_none(), "one source past its limit");
        assert!(
            gate.admit("198.51.100.1".parse().unwrap()).is_none(),
            "the same source over IPv4"
        );
        assert!(
            gate.admit("198.51.100.2".parse().unwrap()).is_some(),
            "another source"
        );
        drop(from_one.pop());
        assert!(
            gate.admit(one).is_some(),
            "a place given back is free again"
        );
        drop(from_one);

        assert!(gate.lock().places.is_empty());
    }

    /// Everyone arriving through a tunnel's agent or a proxy comes from one
    /// address, and so does a household behind a router that loops them back
    /// in; holding those to one source's share would let eight players in.
    #[test]
    fn this_machine_and_the_local_network_are_not_held_to_one_sources_share() {
        for address in [
            "127.0.0.1",
            "::ffff:127.0.0.1",
            "::1",
            "192.168.1.20",
            "10.0.0.5",
            "172.16.4.1",
            "169.254.3.3",
            "fd12:3456::1",
            "fe80::1",
        ] {
            let gate = Arc::new(Gate::default());
            let held: Vec<Option<Admitted>> = (0..PER_SOURCE * 4)
                .map(|_| gate.admit(address.parse().unwrap()))
                .collect();
            assert!(held.iter().all(Option::is_some), "{address} was limited");
        }
        for address in ["203.0.113.1", "100.64.0.1", "2001:db8::1", "::"] {
            assert!(!stands_for_many(address.parse().unwrap()), "{address}");
        }
    }

    /// Whether the connection has been told to end. Asking takes the telling
    /// with it, so each connection is asked once.
    fn cut_off(admitted: &Admitted) -> bool {
        use futures::FutureExt;
        admitted.cut.notified().now_or_never().is_some()
    }

    /// A share with `code`, sending no `config/`.
    pub(crate) fn shared_with(code: &Code) -> ServerShare {
        ServerShare {
            code: code.clone(),
            include_config: false,
            settings: Default::default(),
            picked: Vec::new(),
            listing: None,
            shared: true,
            forbidden: Vec::new(),
            player_memory_mb: None,
        }
    }

    /// A connection let in from `peer` that showed the code for a door.
    fn proven(gate: &Arc<Gate>, peer: IpAddr) -> Admitted {
        let admitted = gate.admit(peer).expect("a connection was turned away");
        assert!(admitted.prove(1, gate.revocations()));
        admitted
    }

    fn downloads(gate: &Gate) -> usize {
        gate.lock()
            .places
            .iter()
            .filter(|place| place.downloading)
            .count()
    }

    fn v4(n: u32) -> IpAddr {
        IpAddr::V4(Ipv4Addr::from(0xcb00_7100 + n))
    }

    /// The listener full of connections that have shown no code, from a few
    /// sources at their share each: a newcomer still gets in, and the place it
    /// takes is always from a source holding more than the players do — never a
    /// player's one connection, and never a connection that showed a code while
    /// one that has not is there to take. Full of connections that all showed
    /// one, the newcomer takes the oldest between requests instead: a download
    /// under way is still not touched, and nobody is closed unread.
    #[test]
    fn a_full_gate_makes_room_from_the_busiest_source_and_never_from_a_player() {
        let gate = Arc::new(Gate::default());

        let downloading = proven(&gate, v4(200));
        assert!(downloading.start_download());
        let waiting = gate.admit(v4(201)).unwrap();
        let crowd: Vec<Admitted> = (0..MAX_CONNECTIONS - 2)
            .map(|n| gate.admit(v4((n / PER_SOURCE) as u32)).unwrap())
            .collect();

        // Each newcomer is a fresh address, so its own share never stops it.
        let mut newcomers = Vec::new();
        for n in 0..100 {
            newcomers.push(
                gate.admit(v4(1000 + n))
                    .expect("a newcomer was turned away"),
            );
            assert_eq!(gate.lock().places.len(), MAX_CONNECTIONS);
        }
        let dropped: Vec<bool> = crowd.iter().map(cut_off).collect();
        assert_eq!(dropped.iter().filter(|&&d| d).count(), 100);
        // The oldest of the first source went first.
        assert!(dropped[0]);
        assert!(
            !cut_off(&downloading),
            "a player downloading lost its place"
        );
        assert!(
            !cut_off(&waiting),
            "a player's one connection went before a source with two"
        );
        assert!(newcomers.iter().all(|n| !cut_off(n)));

        drop((crowd, newcomers, waiting));
        assert_eq!(
            gate.lock().places.len(),
            1,
            "given-up places are gone"
        );

        // Every place held by someone who showed a code: the oldest of them
        // holding nothing in flight goes, which its client opens again, rather
        // than the newcomer being closed unread.
        let players: Vec<Admitted> = (1..MAX_CONNECTIONS as u32)
            .map(|n| proven(&gate, v4(2000 + n)))
            .collect();
        let newcomer = gate.admit(v4(9999)).expect("a newcomer was closed unread");
        assert!(
            !cut_off(&downloading),
            "a download under way was dropped for a newcomer"
        );
        assert!(
            cut_off(&players[0]),
            "the place given up was not the oldest between requests"
        );
        assert!(players.iter().skip(1).all(|p| !cut_off(p)));
        drop((downloading, newcomer));
    }

    /// A source that stands for many is held to no share of the listener, so a
    /// tunnel or a local network can hold more places than any address in the
    /// world may. Ranked by every one of them it would be the busiest for good,
    /// and the players behind it would lose their newcomers first, to the very
    /// crowd the ranking is there to answer. It is ranked by what any source
    /// may hold and no further.
    #[test]
    fn an_exempt_source_is_not_the_first_to_lose_a_newcomer() {
        let gate = Arc::new(Gate::default());
        let tunnel: IpAddr = "127.0.0.1".parse().unwrap();

        // Fourteen addresses at their share and a fifteenth just under it, and
        // then the tunnel with one place more than any of them may hold — and
        // newer than all of them. The fourteen at their share tie for busiest,
        // the tie broken by age, so the place to go is the very first.
        let capped: Vec<Admitted> = (0..MAX_CONNECTIONS - PER_SOURCE - 1)
            .map(|n| gate.admit(v4((n / PER_SOURCE) as u32)).unwrap())
            .collect();
        let exempt: Vec<Admitted> = (0..PER_SOURCE + 1)
            .map(|_| gate.admit(tunnel).expect("a source that stands for many"))
            .collect();
        assert_eq!(gate.lock().places.len(), MAX_CONNECTIONS);

        let newcomer = gate.admit(v4(9999)).expect("a newcomer was turned away");
        assert!(
            exempt.iter().all(|place| !cut_off(place)),
            "a tunnel's newcomer went before one from a source at its share"
        );
        assert!(
            cut_off(&capped[0]),
            "the place given up was not the oldest of a source at its share"
        );
        drop(newcomer);
    }

    /// Both sides of a change to what is shared: Geode, which closes doors, and
    /// the gate, which cuts whoever came in through them.
    struct Sides {
        gate: Arc<Gate>,
        answers: Arc<Answers>,
        said: mpsc::Receiver<Answer>,
    }

    impl Sides {
        async fn of(paths: &Paths) -> Self {
            let (answers, said) = answers(paths, Limits::default()).await;
            Self { gate: Arc::default(), answers, said }
        }

        /// A connection let in from `peer` that showed the code `share` had.
        fn proven(&self, peer: IpAddr, server: &str, share: &ServerShare) -> Admitted {
            let door = self.answers.lock().door(server.into(), share.clone());
            let admitted = self.gate.admit(peer).expect("a connection was turned away");
            assert!(admitted.prove(door, self.gate.revocations()));
            admitted
        }

        fn shares_are(&mut self, shared: &Shared) {
            self.answers.revoke(shared);
            let Ok(Answer::Close { doors }) = self.said.try_recv() else {
                panic!("the pack host was told nothing");
            };
            self.gate.revoke(&doors);
        }
    }

    /// A code taken back cuts the connections that showed it, and nothing else:
    /// not another server's players, not connections that showed no code.
    #[tokio::test]
    async fn a_code_taken_back_cuts_the_connections_that_showed_it() {
        let scratch = Scratch::new("host-taken-back");
        let mut sides = Sides::of(&scratch.paths).await;
        let gate = sides.gate.clone();
        let (old, new, other) = (Code::generate(), Code::generate(), Code::generate());
        let shared = |servers: &[(&str, &Code)], unreadable: &[&str]| Shared {
            servers: servers
                .iter()
                .map(|(id, code)| (id.to_string(), shared_with(code)))
                .collect(),
            unreadable: unreadable.iter().map(|id| id.to_string()).collect(),
        };

        let on_old = sides.proven(v4(1), "survival", &shared_with(&old));
        let on_other = sides.proven(v4(2), "creative", &shared_with(&other));
        let no_code = gate.admit(v4(3)).unwrap();

        // Checked again with nothing changed: nobody is cut.
        sides.shares_are(&shared(&[("survival", &old), ("creative", &other)], &[]));
        assert_eq!(gate.lock().places.len(), 3);

        // Survival's code replaced.
        sides.shares_are(&shared(&[("survival", &new), ("creative", &other)], &[]));
        assert!(cut_off(&on_old), "a download ran on with a replaced code");
        assert_eq!(gate.lock().places.len(), 2, "its place was not given back");

        // Creative missing because its own share file cannot be read: it may
        // well still be shared, so its players are left be.
        sides.shares_are(&shared(&[("survival", &new)], &["creative"]));
        assert_eq!(gate.lock().places.len(), 2);
        // Another server's file that cannot be read says nothing about
        // creative: its absence means it was unshared.
        sides.shares_are(&shared(&[("survival", &new)], &["old"]));
        assert!(
            cut_off(&on_other),
            "a download ran on from an unshared server"
        );
        assert!(
            !cut_off(&no_code),
            "a connection that showed no code was cut"
        );

        // A request that looked its code up before a check, and shows it after,
        // is sent to look it up again rather than taken at its word.
        let late = gate.admit(v4(4)).unwrap();
        let before = gate.revocations();
        sides.shares_are(&shared(&[("survival", &new)], &[]));
        assert!(
            !late.prove(1, before),
            "a code looked up before it was taken back was accepted after"
        );
        assert!(late.prove(2, gate.revocations()));
    }

    /// Whether a server sends its `config/` is read when its pack is built, so
    /// a pack built with it keeps it while it streams. Stopping sending it
    /// cuts the connections that came in before, as a new code does; so does
    /// starting, since their packs lack what the admin now sends.
    #[tokio::test]
    async fn a_change_to_whether_config_is_sent_cuts_the_connections_that_came_before() {
        let scratch = Scratch::new("host-config-changed");
        let mut sides = Sides::of(&scratch.paths).await;
        let without = shared_with(&Code::generate());
        let with = ServerShare {
            include_config: true,
            listing: None,
            ..without.clone()
        };
        let shared = |share: &ServerShare| Shared {
            servers: vec![("survival".to_string(), share.clone())],
            unreadable: Vec::new(),
        };

        let sending_config = sides.proven(v4(1), "survival", &with);
        let not_sending = sides.proven(v4(2), "survival", &without);

        sides.shares_are(&shared(&with));
        assert!(!cut_off(&sending_config));
        assert!(
            cut_off(&not_sending),
            "a pack without config/ ran on once config/ was sent"
        );
        sides.shares_are(&shared(&without));
        assert!(
            cut_off(&sending_config),
            "a pack with config/ ran on once config/ stopped being sent"
        );
    }

    /// A body of `count` frames of `size` bytes, taken as the test takes them.
    fn frames(size: usize, count: usize) -> Body {
        let bytes = Bytes::from(vec![7u8; size]);
        StreamBody::new(futures::stream::iter(
            std::iter::repeat_with(move || Ok(Frame::data(bytes.clone()))).take(count),
        ))
        .boxed_unsync()
    }

    /// A download read a little every so often never stops moving, and asking
    /// only for some progress kept it for good. What counts is how much it
    /// hands on: a trickle is cut the moment its first window ends, however
    /// steadily its frames keep coming.
    #[tokio::test(start_paused = true)]
    async fn a_trickle_is_cut_when_its_window_ends_though_it_never_stops() {
        use tokio::time::Instant;
        let gate = Arc::new(Gate::default());
        let admitted = Arc::new(gate.admit("203.0.113.1".parse().unwrap()).unwrap());

        let mut stalled = Box::pin(admitted.stalled());
        // Not started: a pack being built for ten minutes is not a stall.
        assert!(tokio::time::timeout(STALL_LIMIT * 5, &mut stalled)
            .await
            .is_err());

        // 16 KiB every ten seconds: 192 KiB a window, short of the minimum.
        let mut body = watched(frames(16 * 1024, 1000), admitted.clone());
        assert!(body.frame().await.is_some());
        let started = Instant::now();
        while tokio::time::timeout(Duration::from_secs(10), &mut stalled)
            .await
            .is_err()
        {
            assert!(
                started.elapsed() < STALL_LIMIT * 5,
                "a trickle was never cut"
            );
            assert!(body.frame().await.is_some());
        }
        assert_eq!(started.elapsed(), STALL_LIMIT);
    }

    /// A download that keeps up with the minimum is never cut, however long it
    /// runs. Once all of it has been handed on it need not keep up any more —
    /// what is left sits in buffers on its way to the player — but that gets
    /// one window more, not forever.
    #[tokio::test(start_paused = true)]
    async fn a_download_that_keeps_up_is_never_cut_and_a_finished_one_gets_one_window_more() {
        use tokio::time::Instant;
        let gate = Arc::new(Gate::default());
        let admitted = Arc::new(gate.admit("203.0.113.1".parse().unwrap()).unwrap());
        let mut stalled = Box::pin(admitted.stalled());

        // 64 KiB every ten seconds: 768 KiB a window, for ten windows.
        let mut body = watched(frames(64 * 1024, 121), admitted.clone());
        for _ in 0..120 {
            assert!(body.frame().await.is_some());
            assert!(
                tokio::time::timeout(Duration::from_secs(10), &mut stalled)
                    .await
                    .is_err(),
                "cut off while keeping up"
            );
        }

        // Ten seconds into a fresh window, the last frame is taken and the body
        // is done with: far less than the minimum in this window, and still not
        // cut when it ends, only a whole window after the last of it went.
        assert!(tokio::time::timeout(Duration::from_secs(10), &mut stalled)
            .await
            .is_err());
        assert!(body.frame().await.is_some());
        drop(body);
        let finished = Instant::now();
        tokio::time::timeout(STALL_LIMIT * 2, &mut stalled)
            .await
            .expect("an answer handed on in full was kept for good");
        assert_eq!(finished.elapsed(), STALL_LIMIT);
    }

    /// `count` downloads, each from an address of its own, numbered from
    /// `from`.
    fn start_downloads(gate: &Arc<Gate>, from: u32, count: usize) -> Vec<Admitted> {
        (from..from + count as u32)
            .map(|n| {
                let download = proven(gate, v4(n));
                assert!(download.start_download(), "download {n} was turned away");
                download
            })
            .collect()
    }

    /// Every download place taken: a new download is told to wait, and nobody
    /// is cut for it, however slowly the others go. Players sharing an upload
    /// too narrow for all of them go slowly together — here a 2 Mbit upload
    /// split between every place, under 8 KiB a second each for ten minutes —
    /// and cutting the slowest for a newcomer cut one of them short at every
    /// click, so none ever finished. A download that ends gives its place back.
    #[tokio::test(start_paused = true)]
    async fn a_new_download_cuts_nobody_however_slowly_the_others_go() {
        let gate = Arc::new(Gate::default());
        let mut held = start_downloads(&gate, 0, MAX_DOWNLOADS);
        for _ in 0..600 {
            for download in &held {
                download.sent(7 * 1024 + 512);
            }
            tokio::time::advance(Duration::from_secs(1)).await;
        }

        let newcomer = proven(&gate, v4(1000));
        assert!(
            !newcomer.start_download(),
            "a download was let in past the limit"
        );
        assert!(
            held.iter().all(|download| !cut_off(download)),
            "a download was cut for a newcomer"
        );
        assert_eq!(downloads(&gate), MAX_DOWNLOADS);

        drop(held.pop());
        assert!(
            newcomer.start_download(),
            "a place given back was not free again"
        );
    }

    /// One address gets only its share of the download places, so keeping
    /// every one busy — reading, or not, or waiting for packs to be built —
    /// takes many addresses. A player from another address still gets one.
    /// Through a tunnel, where every player is one address, the share does not
    /// apply: see the test of a code holder behind one.
    #[test]
    fn one_address_gets_only_its_share_of_the_download_places() {
        let gate = Arc::new(Gate::default());
        let theirs: Vec<Admitted> = (0..PER_SOURCE)
            .map(|_| proven(&gate, v4(1)))
            .collect();
        let started = theirs
            .iter()
            .filter(|download| download.start_download())
            .count();
        assert_eq!(
            started, DOWNLOADS_PER_SOURCE,
            "one address took more than its share"
        );
        let player = proven(&gate, v4(2));
        assert!(
            player.start_download(),
            "a player from another address was turned away"
        );
    }

    /// Over the network, with room on disk for one copy of the pack: once the
    /// first player's pack is built, a second player is told the server is
    /// busy without another being built for them, while the first download
    /// runs to its end.
    #[tokio::test]
    async fn a_pack_with_no_room_on_disk_is_not_sent() {
        let scratch = Scratch::new("host-outgoing");
        let (_, code) = share_a_server(&scratch.paths, 4 * 1024 * 1024).await;
        let limits = Limits {
            outgoing: 6 << 20,
            ..Limits::default()
        };
        let host = Host::start_with(scratch.paths.clone(), 0, limits, None)
            .await
            .unwrap();
        let port = host.local_addr.port();
        let pin = pin_of(&scratch.paths).await;

        let (mut first, received, length) = ask_for_pack(port, &code).await;
        assert!(length > 4 << 20, "the pack is smaller than its filler");

        let response = TrustedClient::new(Trust::Pinned(pin))
            .unwrap()
            .client
            .get(format!("https://127.0.0.1:{port}{PACK_PATH}"))
            .bearer_auth(code.raw())
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
        let said: serde_json::Value = response.json().await.unwrap();
        assert_eq!(said["error"], BUSY);
        assert_eq!(
            outgoing_files(&scratch.paths),
            1,
            "a pack with no room was kept"
        );

        let (received, _) = read_rest(&mut first, received).await;
        assert_eq!(received, length, "the download under way was cut");

        host.stop().await;
    }

    /// A pack bigger than the room on disk for every download together is not
    /// sent to anybody, however few are downloading. Saying the server is busy
    /// would have the player try again for nothing, and tell the admin nothing:
    /// the player is told to ask the admin instead, and the admin's Geode says
    /// why.
    #[tokio::test]
    async fn a_pack_bigger_than_the_room_for_every_download_is_not_sent() {
        let scratch = Scratch::new("host-too-large");
        let (_, code) = share_a_server(&scratch.paths, 2 * 1024 * 1024).await;
        let limits = Limits {
            outgoing: 1 << 20,
            ..Limits::default()
        };
        let host = Host::start_with(scratch.paths.clone(), 0, limits, None)
            .await
            .unwrap();
        let port = host.local_addr.port();
        let pin = pin_of(&scratch.paths).await;

        let response = TrustedClient::new(Trust::Pinned(pin))
            .unwrap()
            .client
            .get(format!("https://127.0.0.1:{port}{PACK_PATH}"))
            .bearer_auth(code.raw())
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .unwrap();
        assert_eq!(
            response.status(),
            reqwest::StatusCode::INTERNAL_SERVER_ERROR
        );
        let said: serde_json::Value = response.json().await.unwrap();
        assert_ne!(said["error"], BUSY);
        assert!(
            outgoing_files_removed(&scratch.paths).await,
            "a pack that was not sent was kept"
        );

        host.stop().await;
    }

    /// The player is told nothing but to ask the admin, so the admin has to be
    /// told something: which server, and why. Said once here because both
    /// requests land inside [`ALERT_AGAIN_AFTER`]; that it is said again after
    /// that is
    /// [`a_server_that_keeps_failing_is_said_again_once_the_interval_is_up`].
    #[tokio::test]
    async fn a_pack_that_will_not_build_tells_the_admin_which_server_and_not_per_player() {
        let scratch = Scratch::new("host-build-told");
        let (_, code) = share_a_server(&scratch.paths, 2 * 1024 * 1024).await;
        // More than any player would accept, though there is room for it here,
        // which is a failure every request after the first repeats exactly.
        let limits = Limits {
            pack: 1 << 20,
            ..Limits::default()
        };
        let recorder = Arc::new(crate::events::Recorder::default());
        let sink: Option<EventSink> = Some(recorder.clone());
        let host = Host::start_with(scratch.paths.clone(), 0, limits, sink)
            .await
            .unwrap();
        let port = host.local_addr.port();
        let pin = pin_of(&scratch.paths).await;

        for asked in 1..=2 {
            let response = TrustedClient::new(Trust::Pinned(pin))
                .unwrap()
                .client
                .get(format!("https://127.0.0.1:{port}{PACK_PATH}"))
                .bearer_auth(code.raw())
                .timeout(Duration::from_secs(10))
                .send()
                .await
                .unwrap();
            assert_eq!(
                response.status(),
                reqwest::StatusCode::INTERNAL_SERVER_ERROR,
                "request {asked}"
            );
            // And the player is told exactly as little as before.
            let said: serde_json::Value = response.json().await.unwrap();
            assert_eq!(
                said["error"],
                "the server could not prepare its pack — ask its admin to check Geode"
            );
        }

        let told: Vec<serde_json::Value> = recorder
            .events()
            .into_iter()
            .filter(|(topic, _)| topic == PACK_FAILED_EVENT)
            .map(|(_, payload)| payload)
            .collect();
        assert_eq!(told.len(), 1, "a notice a player, not one a server: {told:?}");
        assert_eq!(told[0]["serverId"], serde_json::json!("survival"));
        assert_eq!(told[0]["serverName"], serde_json::json!("Survival"));
        assert!(
            told[0]["error"]
                .as_str()
                .is_some_and(|e| e.contains("players can download 1 MB at most")),
            "{told:?}"
        );

        host.stop().await;
    }

    /// What working a server's description out finds, for a test that supplies
    /// the work itself.
    pub(crate) fn a_description() -> PackInfo {
        PackInfo {
            name: "Survival".into(),
            mc_version: "1.21.1".into(),
            loader: "fabric".into(),
            loader_version: "0.16.9".into(),
            mods: 300,
            server_mods: 0,
            server_kind: "fabric".into(),
            config_files: Some(0),
            config_kept: false,
            config_pushed: false,
            revision: "r".into(),
            server_id: "survival".into(),
            listing: None,
            memory_mb: None,
        }
    }

    /// The other half of the attack a code holder could still run: prove every
    /// place and ask each of them for a description, so they all queue behind
    /// the one being worked out and the listener is full of connections that
    /// showed a code. Only [`MAX_PREVIEWS`] of them wait; the rest are told the
    /// server is busy answering, at once, and their connections end. A player
    /// arriving while it is still full takes the place of one between requests
    /// rather than being closed unread, and once the description is handed on
    /// they ask for their own.
    #[test]
    fn a_gate_full_of_previews_still_lets_a_new_player_in() {
        let gate = Arc::new(Gate::default());
        let held: Vec<Admitted> = (0..MAX_CONNECTIONS as u32)
            .map(|n| proven(&gate, v4(n)))
            .collect();
        let waiting = held.iter().filter(|c| c.start_preview()).count();
        assert_eq!(waiting, MAX_PREVIEWS, "a queue deeper than the ceiling");

        let player = gate.admit(v4(9000)).expect("a player was closed unread");
        assert!(player.prove(1, gate.revocations()));
        assert_eq!(
            held.iter()
                .take(MAX_PREVIEWS)
                .filter(|c| cut_off(c))
                .count(),
            0,
            "a preview waiting on a description was dropped for a newcomer"
        );
        assert!(
            cut_off(&held[MAX_PREVIEWS]),
            "the place given up was not the oldest between requests"
        );

        for answered in held.iter().take(MAX_PREVIEWS) {
            answered.finish_preview();
        }
        assert!(
            player.start_preview(),
            "a player waited behind previews already answered"
        );
    }

    /// A large cold server's description takes a while, and the preview waiting
    /// on it keeps its place for all of it: neither the ceiling nor a listener
    /// filling up around it cuts a wait that is going exactly as it should.
    #[tokio::test(start_paused = true)]
    async fn a_slow_description_is_still_answered() {
        let gate = Arc::new(Gate::default());
        let previews = Arc::new(Previews::default());

        let player = proven(&gate, v4(1));
        assert!(player.start_preview());
        let asked = tokio::spawn({
            let previews = previews.clone();
            async move {
                let work = async {
                    // A few hundred jars, a cold cache and a slow disk.
                    tokio::time::sleep(Duration::from_secs(90)).await;
                    Ok(a_description())
                };
                previews.describe("survival", work).await
            }
        });
        tokio::time::sleep(Duration::from_secs(1)).await;

        // Every other place taken by a code holder, and then newcomers past it.
        let _crowd: Vec<Admitted> = (0..MAX_CONNECTIONS as u32 - 1)
            .map(|n| proven(&gate, v4(100 + n)))
            .collect();
        let _newcomers: Vec<Admitted> = (0..50)
            .map(|n| {
                gate.admit(v4(1000 + n))
                    .expect("a newcomer was closed unread")
            })
            .collect();
        assert!(
            !cut_off(&player),
            "a description under way was cut to make room"
        );

        let described = tokio::time::timeout(Duration::from_secs(300), asked)
            .await
            .expect("the description never arrived")
            .unwrap()
            .unwrap();
        assert_eq!(described.mods, 300);
    }

    /// Through a tunnel every player is 127.0.0.1, which no source's share
    /// applies to. Someone there with the code asks for the pack on every
    /// connection they can open: they get [`MAX_DOWNLOADS`] downloads, and
    /// every other request is told to wait and its connection ends. Previews
    /// are answered from a description already worked out, so what they can
    /// keep in the places left, beyond a moment, are connections that have not
    /// shown a code — which a newcomer takes. So a player's preview still gets
    /// in.
    #[test]
    fn a_code_holder_behind_a_tunnel_cannot_keep_a_player_from_a_preview() {
        let tunnel: IpAddr = "127.0.0.1".parse().unwrap();
        let gate = Arc::new(Gate::default());

        let mut held = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            let connection = proven(&gate, tunnel);
            if connection.start_download() {
                held.push(connection);
            } else {
                drop(connection);
                held.push(gate.admit(tunnel).unwrap());
            }
        }
        assert_eq!(gate.lock().places.len(), MAX_CONNECTIONS);
        assert_eq!(downloads(&gate), MAX_DOWNLOADS);

        let player = gate.admit(tunnel).expect("a player's preview was shut out");
        assert!(player.prove(1, gate.revocations()));
        assert_eq!(held.iter().filter(|c| cut_off(c)).count(), 1);
        assert_eq!(
            downloads(&gate),
            MAX_DOWNLOADS,
            "a download made room for a preview"
        );
    }

    /// The attack the listener used to fall to: one machine opens more
    /// connections than it serves and says nothing on any of them. Now a player
    /// still gets in, and the connections that make room are the idle ones,
    /// oldest first.
    ///
    /// On loopback, which is not held to one source's share, so every idle
    /// connection is let in and the listener really is full. Linux only,
    /// because only Linux answers on all of `127.0.0.0/8`, which is what lets
    /// 127.0.0.2 be a second machine on one computer.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_listener_full_of_idle_connections_still_lets_a_player_in() {
        let scratch = Scratch::new("host-crowd");
        let (_, code) = share_a_server(&scratch.paths, 0).await;
        let host = Host::start(scratch.paths.clone(), 0, None).await.unwrap();
        let port = host.local_addr.port();
        let pin = pin_of(&scratch.paths).await;

        let crowd = Ipv4Addr::new(127, 0, 0, 2);
        let extra = 4;
        let mut idle: Vec<TcpStream> = (0..MAX_CONNECTIONS + extra)
            .map(|_| connect_from(crowd, port, None))
            .collect();
        // The last few each took the place of one before them; once the last
        // of those has been closed, every connection has been through the gate.
        assert!(
            closed_within(&mut idle[extra - 1], Duration::from_secs(3)).await,
            "the host never made room for the last connection"
        );

        let served = info("127.0.0.1", port, pin, &code).await;
        assert_eq!(
            served.map(|info| info.name).map_err(|e| format!("{e:?}")),
            Ok("Survival".to_string()),
            "a player was locked out by idle connections"
        );

        // The player took one more. Well inside the handshake deadline, so no
        // other connection has been closed for taking too long — which is why
        // they are all looked at at once, not one after another.
        let closed = futures::future::join_all(
            idle.iter_mut()
                .map(|socket| closed_within(socket, Duration::from_millis(50))),
        )
        .await;
        for (i, closed) in closed.into_iter().enumerate() {
            assert_eq!(closed, i <= extra, "idle connection {i}");
        }

        host.stop().await;
    }

    /// A player downloading through a tunnel shares its one address with
    /// everyone else coming through it, so is the oldest connection from the
    /// busiest source when a crowd arrives the same way. Having shown the code
    /// is what keeps its download going.
    #[tokio::test]
    async fn a_download_under_way_is_never_dropped_to_make_room() {
        let scratch = Scratch::new("host-proven");
        let (_, code) = share_a_server(&scratch.paths, 4 * 1024 * 1024).await;
        let host = Host::start(scratch.paths.clone(), 0, None).await.unwrap();
        let port = host.local_addr.port();

        let mut tls = tls_to(port, 4096).await;
        let request = format!(
            "GET {PACK_PATH} HTTP/1.1\r\nHost: geode\r\nAuthorization: Bearer {}\r\n\r\n",
            code.raw()
        );
        tls.write_all(request.as_bytes()).await.unwrap();
        let (head, mut received) = read_head(&mut tls).await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let length: usize = head
            .lines()
            .find_map(|line| {
                let line = line.to_ascii_lowercase();
                line.strip_prefix("content-length:")
                    .map(|value| value.trim().parse().unwrap())
            })
            .unwrap();

        let extra = 4;
        let mut idle: Vec<TcpStream> = crowd_of(MAX_CONNECTIONS + extra, port).await;
        assert!(
            closed_within(&mut idle[extra - 1], Duration::from_secs(3)).await,
            "the host never made room for the last connection"
        );

        let mut chunk = [0u8; 64 * 1024];
        loop {
            match tls.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => received += n,
            }
        }
        assert_eq!(received, length, "the download was dropped for a newcomer");

        host.stop().await;
    }

    /// A player who asks for the pack and then stops reading would otherwise
    /// keep the connection, and the pack file on the admin's disk, for as long
    /// as they left the socket open.
    ///
    /// The first window is not the one that cuts it: filling the buffers
    /// between the two ends hands on far more than the minimum. The window
    /// after, with nothing read, is.
    ///
    /// How much those buffers take, and how soon, is the system's to decide.
    /// Windows' sometimes take less than [`MIN_PROGRESS`] at first and go on
    /// taking more for a window or two, so the minimum here is one the first
    /// window always passes, and which later window cuts it is not asked.
    #[tokio::test]
    async fn a_download_nobody_reads_is_cut_off_once_it_stalls() {
        let scratch = Scratch::new("host-stall");
        // Megabytes that do not compress, so the pack outlasts every buffer
        // between the two ends — a little under two, measured on loopback —
        // and the host really is left waiting to send.
        let (_, code) = share_a_server(&scratch.paths, 4 * 1024 * 1024).await;
        let limit = Duration::from_secs(3);
        let limits = Limits {
            window: limit,
            min_progress: 16 * 1024,
            ..Limits::default()
        };
        let host = Host::start_with(scratch.paths.clone(), 0, limits, None)
            .await
            .unwrap();

        let mut tls = tls_to(host.local_addr.port(), 4096).await;
        let request = format!(
            "GET {PACK_PATH} HTTP/1.1\r\nHost: geode\r\nAuthorization: Bearer {}\r\n\r\n",
            code.raw()
        );
        tls.write_all(request.as_bytes()).await.unwrap();
        let (head, mut received) = read_head(&mut tls).await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        let length: usize = head
            .lines()
            .find_map(|line| {
                let line = line.to_ascii_lowercase();
                line.strip_prefix("content-length:").map(|value| value.trim().parse().unwrap())
            })
            .expect("the pack's length is sent");

        // Nothing more is read. The host is still sending, so its file is there,
        // and stays there past the first window: waiting on a player is not yet
        // a stall.
        let stopped = Instant::now();
        tokio::time::sleep_until((stopped + limit * 3 / 2).into()).await;
        assert_eq!(
            outgoing_files(&scratch.paths),
            1,
            "cut off in its first window, or never sending"
        );

        while outgoing_files(&scratch.paths) > 0 {
            assert!(
                stopped.elapsed() < limit * 8,
                "a download nobody reads still holds its pack file long after it stopped moving"
            );
            tokio::time::sleep(Duration::from_millis(100)).await;
        }

        // Reading again gets what was already on its way, then the end — short
        // of the whole pack, and without TLS's goodbye, because it was cut off.
        let mut chunk = [0u8; 64 * 1024];
        let ended = loop {
            match tls.read(&mut chunk).await {
                Ok(0) => break None,
                Ok(n) => received += n,
                Err(e) => break Some(e.kind()),
            }
        };
        assert!(received < length, "all {length} bytes arrived");
        assert_eq!(ended, Some(ErrorKind::UnexpectedEof));

        host.stop().await;
    }

    /// A host on a port from below the range the system hands out for port 0.
    ///
    /// A port from that range can be one another test was handed a moment ago
    /// by binding port 0 and letting go again — which is how
    /// `share::service`'s tests pick theirs — and taking it makes that test's
    /// listener fail to start. The longer a listener is held, the likelier
    /// that is, and the two tests below hold one for seconds at a time (the
    /// stall test above does too, and takes the same chance by asking for port
    /// 0). Below the range no such promise exists, but a port there may
    /// already be somebody's, so try a few.
    async fn host_on_a_quiet_port(paths: &Paths, limits: Limits) -> Host {
        let mut refused = None;
        for port in 24700..24710 {
            match Host::start_with(paths.clone(), port, limits, None).await {
                Ok(host) => return host,
                Err(e) => refused = Some(e.to_string()),
            }
        }
        panic!("no free port to listen on: {}", refused.unwrap_or_default());
    }

    /// Read a download at `bytes` every `window`, until the whole pack has
    /// arrived or the host hangs up. Returns how many bytes of the body
    /// arrived in all, and the error the end came with.
    async fn read_at_a_pace(
        tls: &mut tokio_rustls::client::TlsStream<TcpStream>,
        mut received: usize,
        length: usize,
        bytes: usize,
        window: Duration,
    ) -> (usize, Option<ErrorKind>) {
        let mut chunk = [0u8; 16 * 1024];
        while received < length {
            let next = tokio::time::Instant::now() + window;
            let mut taken = 0;
            while taken < bytes && received < length {
                let want = chunk.len().min(bytes - taken);
                match tls.read(&mut chunk[..want]).await {
                    Ok(0) => return (received, None),
                    Ok(n) => (taken, received) = (taken + n, received + n),
                    Err(e) => return (received, Some(e.kind())),
                }
            }
            tokio::time::sleep_until(next).await;
        }
        (received, None)
    }

    /// A player on a slow link reads steadily — four times the floor in every
    /// window, which is still a trickle — and is never cut. Over a real socket,
    /// because what the watchdog counts as handed on is what hyper could write,
    /// and hyper writes only what the player has drained: the guarantee is
    /// about a real download's pacing, not about frames a test hands it.
    #[tokio::test]
    async fn a_download_read_slowly_but_steadily_is_not_cut_off() {
        let scratch = Scratch::new("host-steady");
        // More than every buffer between the two ends holds, so most of the
        // pack is handed on at the pace the reader sets, window after window.
        let (_, code) = share_a_server(&scratch.paths, 8 * 1024 * 1024).await;
        let window = Duration::from_secs(1);
        let limits = Limits {
            window,
            min_progress: 512 * 1024,
            ..Limits::default()
        };
        let host = host_on_a_quiet_port(&scratch.paths, limits).await;

        let (mut tls, received, length) = ask_for_pack(host.local_addr.port(), &code).await;
        let (received, _) =
            read_at_a_pace(&mut tls, received, length, 2 * 1024 * 1024, window).await;
        assert_eq!(
            received, length,
            "a download that never stopped moving was cut off"
        );

        host.stop().await;
    }

    /// And the same reader a quarter of the floor instead: the first window
    /// fills the buffers between the two ends and passes, and the next one,
    /// which is the reader's own pace, does not.
    #[tokio::test]
    async fn a_download_read_below_the_floor_is_cut_off() {
        let scratch = Scratch::new("host-below");
        let (_, code) = share_a_server(&scratch.paths, 8 * 1024 * 1024).await;
        let window = Duration::from_secs(1);
        let limits = Limits {
            window,
            min_progress: 512 * 1024,
            ..Limits::default()
        };
        let host = host_on_a_quiet_port(&scratch.paths, limits).await;

        let (mut tls, received, length) = ask_for_pack(host.local_addr.port(), &code).await;
        let (received, ended) =
            read_at_a_pace(&mut tls, received, length, 128 * 1024, window).await;
        assert!(
            received < length,
            "all {length} bytes arrived to a reader below the floor"
        );
        assert_eq!(ended, Some(ErrorKind::UnexpectedEof));

        host.stop().await;
    }

    /// A new code cuts off everyone holding the old one: not only on their next
    /// request, but in the middle of a download they already started.
    #[tokio::test]
    async fn a_new_code_cuts_off_a_download_started_with_the_old_one() {
        let scratch = Scratch::new("host-rotate");
        let (server, code) = share_a_server(&scratch.paths, 4 * 1024 * 1024).await;
        let host = Host::start(scratch.paths.clone(), 0, None).await.unwrap();

        let (mut tls, mut received, length) = ask_for_pack(host.local_addr.port(), &code).await;
        // Under way, and slowly: a little is read, and then no more for now.
        let mut chunk = [0u8; 16 * 1024];
        received += tls.read(&mut chunk).await.unwrap();

        let replaced = ServerShare {
            code: Code::generate(),
            include_config: false,
            settings: Default::default(),
            picked: Vec::new(),
            listing: None,
            shared: true,
            forbidden: Vec::new(),
            player_memory_mb: None,
        };
        crate::server::share::save(&scratch.paths, &server.id, &replaced)
            .await
            .unwrap();
        host.cut_revoked(&scratch.paths).await;

        // What was already on its way arrives, then the end, short of the pack.
        let (received, ended) = read_rest(&mut tls, received).await;
        assert!(
            received < length,
            "all {length} bytes arrived on a code taken back"
        );
        assert_eq!(ended, Some(ErrorKind::UnexpectedEof));
        assert!(
            outgoing_files_removed(&scratch.paths).await,
            "the pack file outlived its download"
        );

        host.stop().await;
    }

    /// Unsharing a server cuts off its downloads under way, and so does
    /// stopping the listener, which used to leave them running beside whatever
    /// listened next.
    #[tokio::test]
    async fn unsharing_or_stopping_cuts_off_downloads_under_way() {
        let scratch = Scratch::new("host-unshare");
        let (server, code) = share_a_server(&scratch.paths, 4 * 1024 * 1024).await;
        let host = Host::start(scratch.paths.clone(), 0, None).await.unwrap();
        let port = host.local_addr.port();

        let (mut tls, received, length) = ask_for_pack(port, &code).await;
        crate::server::share::stop(&scratch.paths, &server.id)
            .await
            .unwrap();
        host.cut_revoked(&scratch.paths).await;
        let (received, ended) = read_rest(&mut tls, received).await;
        assert!(
            received < length,
            "all {length} bytes arrived from a server unshared"
        );
        assert_eq!(ended, Some(ErrorKind::UnexpectedEof));
        assert!(outgoing_files_removed(&scratch.paths).await);

        // Shared again, with a new code, and a download of it under way.
        let (_, code) = share_a_server(&scratch.paths, 4 * 1024 * 1024).await;
        let (mut tls, received, length) = ask_for_pack(port, &code).await;
        host.stop().await;
        let (received, ended) = read_rest(&mut tls, received).await;
        assert!(
            received < length,
            "all {length} bytes arrived from a listener stopped"
        );
        assert_eq!(ended, Some(ErrorKind::UnexpectedEof));
        assert!(
            outgoing_files_removed(&scratch.paths).await,
            "the pack file outlived its download"
        );
    }

    /// Over the network, with every download place taken: a player asking for
    /// the pack is told the server is busy, at
    /// once and in words their Geode shows them; a crowd of connections from
    /// the same address still does not keep a preview out; and the download
    /// that was there first runs to its end.
    #[tokio::test]
    async fn a_busy_server_says_so_and_still_answers_a_preview() {
        let scratch = Scratch::new("host-busy");
        let (_, code) = share_a_server(&scratch.paths, 4 * 1024 * 1024).await;
        let limits = Limits {
            downloads: 1,
            ..Limits::default()
        };
        let host = Host::start_with(scratch.paths.clone(), 0, limits, None)
            .await
            .unwrap();
        let port = host.local_addr.port();
        let pin = pin_of(&scratch.paths).await;

        let (mut first, received, length) = ask_for_pack(port, &code).await;

        let response = TrustedClient::new(Trust::Pinned(pin))
            .unwrap()
            .client
            .get(format!("https://127.0.0.1:{port}{PACK_PATH}"))
            .bearer_auth(code.raw())
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
        let said: serde_json::Value = response.json().await.unwrap();
        assert_eq!(said["error"], BUSY);

        let extra = 4;
        let mut idle: Vec<TcpStream> = crowd_of(MAX_CONNECTIONS + extra, port).await;
        assert!(
            closed_within(&mut idle[extra - 1], Duration::from_secs(3)).await,
            "the host never made room for the last connection"
        );
        let served = info("127.0.0.1", port, pin, &code).await;
        assert_eq!(
            served.map(|info| info.name).map_err(|e| format!("{e:?}")),
            Ok("Survival".to_string()),
            "a player's preview was locked out"
        );

        let (received, _) = read_rest(&mut first, received).await;
        assert_eq!(
            received, length,
            "the download under way was cut for a newcomer"
        );

        host.stop().await;
    }

    /// Over the network, with every place for waiting on a description taken:
    /// a player asking for one is told the server is busy answering others, at
    /// once and in words of its own — not the ones about sending a pack.
    #[tokio::test]
    async fn a_preview_past_the_ceiling_is_told_the_server_is_answering_others() {
        let scratch = Scratch::new("host-describing");
        let (_, code) = share_a_server(&scratch.paths, 0).await;
        let limits = Limits {
            previews: 0,
            ..Limits::default()
        };
        let host = Host::start_with(scratch.paths.clone(), 0, limits, None)
            .await
            .unwrap();
        let port = host.local_addr.port();
        let pin = pin_of(&scratch.paths).await;

        let response = TrustedClient::new(Trust::Pinned(pin))
            .unwrap()
            .client
            .get(format!("https://127.0.0.1:{port}{INFO_PATH}"))
            .bearer_auth(code.raw())
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .unwrap();
        assert_eq!(response.status(), reqwest::StatusCode::SERVICE_UNAVAILABLE);
        let said: serde_json::Value = response.json().await.unwrap();
        assert_eq!(said["error"], DESCRIBING);

        host.stop().await;
    }

    /// And the player whose answer the server already has, with the same place
    /// taken: the ceiling is on the queue behind the description being worked
    /// out, so one that is already worked out is handed over as ever rather
    /// than refused for a queue it would never join.
    #[tokio::test]
    async fn a_description_already_worked_out_is_answered_past_the_ceiling() {
        let scratch = Scratch::new("host-inhand");
        let (_, code) = share_a_server(&scratch.paths, 0).await;
        let limits = Limits {
            previews: 1,
            ..Limits::default()
        };
        let host = Host::start_with(scratch.paths.clone(), 0, limits, None)
            .await
            .unwrap();
        let port = host.local_addr.port();
        let pin = pin_of(&scratch.paths).await;

        // One player's preview works the description out, and it stays good
        // for a few seconds after that.
        assert!(info("127.0.0.1", port, pin, &code).await.is_ok());

        // Then somebody else takes the one place there is for waiting on one.
        let waiting = proven(&host.gate, v4(1));
        assert!(waiting.start_preview());

        let served = info("127.0.0.1", port, pin, &code).await;
        assert_eq!(
            served.map(|info| info.name).map_err(|e| format!("{e:?}")),
            Ok("Survival".to_string()),
            "a player was refused a description the server had in hand"
        );

        host.stop().await;
    }

    /// Links can carry an IPv6 address, so the listener has to answer on one —
    /// and on IPv4 still, from the same port.
    #[tokio::test]
    async fn players_are_served_over_ipv4_and_ipv6_alike() {
        let scratch = Scratch::new("host-dual");
        let (_, code) = share_a_server(&scratch.paths, 0).await;
        let host = Host::start(scratch.paths.clone(), 0, None).await.unwrap();
        let port = host.local_addr.port();
        assert_ne!(port, 0, "port 0 asks for any free port, and local_addr says which");
        let pin = pin_of(&scratch.paths).await;

        for address in ["127.0.0.1", "[::1]"] {
            let served = info(address, port, pin, &code).await;
            assert_eq!(
                served.map(|info| info.name).map_err(|e| format!("{e:?}")),
                Ok("Survival".to_string()),
                "over {address}"
            );
        }

        host.stop().await;
    }

}

