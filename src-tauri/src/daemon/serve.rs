//! The management listener: the socket, and the ceilings on it.
//!
//! One listener on one port, over TLS with the host's own certificate:
//! [`Identity::for_host`](crate::share::identity::Identity::for_host), which
//! nobody but this host holds the key to and the app knows by its fingerprint.
//! So the token crosses no network in the clear, with nothing for anybody to
//! set up. An admin whose own proxy does the encrypting turns that off with
//! `GEODE_PLAIN_HTTP`, and this is then plain HTTP and says so at start.
//! [`DEFAULT_LISTEN`](super::settings::DEFAULT_LISTEN) is loopback either way:
//! reaching the network is asked for, never assumed.
//!
//! The app listens with this too, for its owner's other devices
//! ([`crate::manage`]), and there it faces the internet. Nobody has a token
//! there: a device shows a certificate of its own in the handshake, and one that
//! is on no list is hung up on before a request of its has been read. Such a
//! connection is the owner's from the handshake on, and is cut the moment the
//! device is taken off the list.
//!
//! What it serves is [`super::api`]'s. This file is the part below that: the
//! accept loop, and the ceilings on anything a stranger can make it allocate.
//! Those are three of `share/host.rs`'s: a cap on connections being served,
//! checked before anything is spent on one; a deadline on the handshake and on
//! reading request headers, so an opened socket that says nothing holds a place for only so
//! long; and, when every place is held, room made for a newcomer by closing a
//! connection that has not shown the token, so holding them all keeps nobody
//! out. Two kinds of its ceilings are not here: the ones that need a server's
//! share code to mean anything, and its cap on what one address may hold,
//! which [`Gate::admit`] says why this port goes without.

use std::cmp::Reverse;
use std::net::{IpAddr, SocketAddr};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock};
use std::time::Duration;

use hyper_util::rt::{TokioIo, TokioTimer};
use socket2::{Domain, Protocol, SockRef, Socket, TcpKeepalive, Type};
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::net::{TcpListener, TcpStream};
use tokio::sync::{watch, Notify};
use tokio_rustls::TlsAcceptor;

use crate::error::{Error, Result};
use crate::manage::door::{self, Here};
use crate::share::host::source_of;
use crate::share::link::Pin;

use super::{api, Guard, Host};

/// How many connections are served at once.
///
/// A management API has one client, or a handful. The ceiling is not a capacity
/// plan — it is the number past which somebody opening sockets is doing it on
/// purpose. Reaching it does not shut anybody out: see [`Gate::admit`].
const MAX_CONNECTIONS: usize = 64;

/// How long a connection has to finish its TLS handshake, and then to send its
/// request headers.
///
/// Also the idle limit between requests on a kept-alive connection, which is
/// what stops an opened socket holding one of the places above for as long as
/// it likes. A console socket is past the headers by the time this would
/// apply, so watching a quiet server is not idling.
const HEADER_TIMEOUT: Duration = Duration::from_secs(15);

/// How long somebody turned away in the handshake is still listened to. What they
/// had already sent has to be read, or closing the connection loses them the
/// alert that says why.
const TURNED_AWAY: Duration = Duration::from_secs(1);

/// How long a device may say nothing at all before the system asks whether it is
/// still there, and how often it asks again.
const STILL_THERE: Duration = Duration::from_secs(30);
const ASK_AGAIN: Duration = Duration::from_secs(10);

/// The connections being served, oldest first. At most [`MAX_CONNECTIONS`], so
/// a scan of them is cheap.
#[derive(Default)]
struct Gate {
    places: Mutex<Vec<Place>>,
}

struct Place {
    source: IpAddr,
    /// Whether a request on this connection carried the host's token, or it is a
    /// paired device's. One that did is the admin's, and is never closed to make
    /// room for anybody.
    proven: bool,
    /// Told when the place is given to a newcomer. Also what tells one place
    /// from another.
    cut: Arc<Notify>,
}

impl Gate {
    fn lock(&self) -> MutexGuard<'_, Vec<Place>> {
        self.places.lock().unwrap_or_else(|p| p.into_inner())
    }

    /// Let a connection from `peer` in, making room for it when every place is
    /// held.
    ///
    /// What goes is the oldest connection without the token, from whichever
    /// source holds the most of those. So somebody opening sockets and saying
    /// nothing closes their own, and an admin on a slow link — whose request
    /// is still on its way — holds one against that source's many. Nothing
    /// that has shown the token is taken, however long it runs: a server being
    /// moved here is one request for an hour. When the token's holder has
    /// filled every place themselves there is nobody to take from, and the
    /// newcomer is closed unread.
    ///
    /// `share::host` also refuses a source its ninth connection, and that half
    /// is left out on purpose rather than overlooked. Through a published
    /// container port, a tunnel or a reverse proxy the admin and everybody
    /// else arrive as *one* address, so a share small enough to stop a
    /// stranger would be the admin's share too. `share::host` gets around that
    /// by exempting loopback and the local network, which is where most of
    /// what reaches this port comes from: with the same exemption here the cap
    /// would seldom apply to anybody.
    fn admit(self: &Arc<Self>, peer: IpAddr) -> Option<Admitted> {
        let mut places = self.lock();
        if places.len() >= MAX_CONNECTIONS {
            let unproven = || places.iter().enumerate().filter(|(_, place)| !place.proven);
            let (oldest_from_busiest, _) = unproven().max_by_key(|(i, place)| {
                let held = unproven().filter(|(_, p)| p.source == place.source).count();
                (held, Reverse(*i))
            })?;
            places.remove(oldest_from_busiest).cut.notify_one();
        }
        let cut = Arc::new(Notify::new());
        places.push(Place {
            source: source_of(peer),
            proven: false,
            cut: cut.clone(),
        });
        drop(places);
        Some(Admitted {
            gate: self.clone(),
            cut,
            shown: OnceLock::new(),
            here: OnceLock::new(),
        })
    }
}

/// A connection's place at the [`Gate`], given back when it is dropped.
pub(super) struct Admitted {
    gate: Arc<Gate>,
    cut: Arc<Notify>,
    /// The certificate shown in the handshake, where one is asked for.
    shown: OnceLock<Pin>,
    /// Kept from a device's first request on, so that one which only looked
    /// whether this computer answers does not count as here.
    here: OnceLock<Here>,
}

impl Admitted {
    pub(super) fn shown(&self) -> Option<Pin> {
        self.shown.get().copied()
    }

    /// Count this connection as a device being here.
    pub(super) async fn is_here(&self, door: &Arc<door::Door>, shown: Pin) {
        if self.here.get().is_none() {
            let _ = self.here.set(door.here(shown).await);
        }
    }

    /// A request on this connection carried the host's token, or it is a paired
    /// device's.
    ///
    /// False when its place has already gone to a newcomer, and then the
    /// request must not be acted on: this connection is about to be cut, which
    /// would drop whatever it had started part way through.
    pub(super) fn prove(&self) -> bool {
        let mut places = self.gate.lock();
        let place = places.iter_mut().find(|p| Arc::ptr_eq(&p.cut, &self.cut));
        place.map(|place| place.proven = true).is_some()
    }
}

impl Drop for Admitted {
    fn drop(&mut self) {
        // Not there if it was given to a newcomer.
        self.gate.lock().retain(|p| !Arc::ptr_eq(&p.cut, &self.cut));
    }
}

/// A running management listener.
pub struct Listener {
    /// Where it actually bound. Port 0 asks the OS to choose, which is what
    /// tests do, and this is then the port it chose.
    pub local_addr: SocketAddr,
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl Listener {
    /// `tls` is `None` for plain HTTP, behind something that encrypts.
    pub async fn start(
        addr: SocketAddr,
        host: Arc<Host>,
        tls: Option<Arc<rustls::ServerConfig>>,
    ) -> Result<Self> {
        let listener = bind(addr).map_err(|e| {
            Error::msg(format!(
                "could not listen on {addr}: {e} — another program may be using that port"
            ))
        })?;
        Self::over(listener, host, tls)
    }

    /// The same on a socket that is listening already, and does not block.
    pub fn over(
        listener: std::net::TcpListener,
        host: Arc<Host>,
        tls: Option<Arc<rustls::ServerConfig>>,
    ) -> Result<Self> {
        let listener = TcpListener::from_std(listener)?;
        let local_addr = listener.local_addr()?;
        let tls = tls.map(TlsAcceptor::from);

        let (stop, mut stopped) = watch::channel(false);
        let gate = Arc::new(Gate::default());
        let cut = stop.subscribe();

        let task = tokio::spawn(async move {
            loop {
                let (tcp, peer) = tokio::select! {
                    _ = stopped.changed() => break,
                    accepted = listener.accept() => match accepted {
                        Ok(accepted) => accepted,
                        // Out of file descriptors and the like. Pause rather
                        // than spin on an error that repeats immediately.
                        Err(_) => {
                            tokio::time::sleep(Duration::from_millis(100)).await;
                            continue;
                        }
                    },
                };
                // Over the ceiling with nobody to take a place from: closed
                // unread, before anything is spent on it. Dropping the socket
                // is the refusal — an answer would cost the very thing being
                // protected.
                let Some(admitted) = gate.admit(peer.ip()) else {
                    continue;
                };
                let admitted = Arc::new(admitted);
                let mut cut = cut.clone();
                let host = host.clone();
                let tls = tls.clone();
                tokio::spawn(async move {
                    let place = admitted.clone();
                    let answering = host.clone();
                    let service = hyper::service::service_fn(move |request| {
                        let (host, place) = (answering.clone(), place.clone());
                        async move {
                            Ok::<_, std::convert::Infallible>(
                                api::respond(&host, &place, request).await,
                            )
                        }
                    });
                    let mut http = hyper::server::conn::http1::Builder::new();
                    http.timer(TokioTimer::new()).header_read_timeout(HEADER_TIMEOUT);
                    // `with_upgrades`, because the console route hands its
                    // connection over to a WebSocket; without it the 101 goes
                    // out and the upgrade never completes.
                    let served = async {
                        let Some(tls) = tls else {
                            let _ = http
                                .serve_connection(TokioIo::new(tcp), service)
                                .with_upgrades()
                                .await;
                            return;
                        };
                        let door = match &host.guard {
                            Guard::Token(_) => None,
                            Guard::Devices(door) => Some(door),
                        };
                        if door.is_some() {
                            noticed_when_gone(&tcp);
                        }
                        let shaking = tls.accept(tcp).into_fallible();
                        let tls = match tokio::time::timeout(HEADER_TIMEOUT, shaking).await {
                            Ok(Ok(tls)) => tls,
                            Ok(Err((_, tcp))) if door.is_some() => return hear_out(tcp).await,
                            _ => return,
                        };
                        let shown = tls.get_ref().1.peer_certificates().and_then(<[_]>::first);
                        let shown = shown.map(door::fingerprint);
                        if let Some(shown) = shown {
                            let _ = admitted.shown.set(shown);
                        }
                        let http = http.serve_connection(TokioIo::new(tls), service).with_upgrades();
                        match door.zip(shown) {
                            // Somebody new, there to be paired and nothing else,
                            // is not one of these. They get one answer.
                            Some((door, shown)) if door.knows(shown) => {
                                if !admitted.prove() {
                                    return;
                                }
                                tokio::select! {
                                    biased;
                                    () = door.gone(shown) => {}
                                    _ = http => {}
                                }
                            }
                            _ => {
                                let _ = http.await;
                            }
                        }
                    };
                    // Cut when the host is stopping. Not for the port's sake —
                    // that is freed by the accept loop above ending, which
                    // drops the listening socket — but because without it a
                    // connection sitting between requests is held while the
                    // servers below are being shut down. A client cut this way
                    // reconnects; one left hanging waits on a host that has
                    // gone.
                    //
                    // A console socket is not among them, and that is right
                    // rather than overlooked: `with_upgrades` hands the
                    // connection over and *finishes*, so this future is
                    // already done by the time the cut arrives, and the socket
                    // lives on in the task `console::open` spawned. Which is
                    // what an admin wants — the shutdown below is the part
                    // worth watching, and they see every chunk saved and every
                    // exit, until the process itself goes.
                    tokio::select! {
                        () = served => {}
                        _ = cut.changed() => {}
                        // Its place was given to a newcomer.
                        _ = admitted.cut.notified() => {}
                    }
                });
            }
        });

        Ok(Self {
            local_addr,
            stop,
            task,
        })
    }

    /// Stop accepting and cut what is being served. The port is free, and no
    /// request is still in flight, once this returns. Console sockets are the
    /// exception, and deliberately: see the cut above.
    pub async fn stop(self) {
        let _ = self.stop.send(true);
        let _ = self.task.await;
    }
}

/// Have the system notice a device that went without saying so, as a phone does
/// each time it changes networks. What it had open would go on taking a console's
/// place, and be shown as connected, for hours.
fn noticed_when_gone(tcp: &TcpStream) {
    let asked = TcpKeepalive::new().with_time(STILL_THERE).with_interval(ASK_AGAIN);
    let _ = SockRef::from(tcp).set_tcp_keepalive(&asked);
}

/// Let somebody turned away in the handshake hear it: see [`TURNED_AWAY`].
async fn hear_out(mut tcp: TcpStream) {
    let _ = tcp.shutdown().await;
    let _ = tokio::time::timeout(TURNED_AWAY, async {
        let mut said = [0u8; 1024];
        while matches!(tcp.read(&mut said).await, Ok(read) if read > 0) {}
    })
    .await;
}

/// The listening socket, reachable over IPv4 when the address is an IPv6 one.
///
/// `IPV6_V6ONLY` is cleared by hand, and that is the only reason this is not
/// `TcpListener::bind`: Linux leaves that flag off, Windows turns it on. So
/// `GEODE_LISTEN=[::]:25570` on Windows came up answering `[::1]` and refusing
/// `127.0.0.1` and the machine's own LAN address — measured on a laptop, both
/// refused outright, which is a host nothing on IPv4 can reach. Worse than a
/// surprise, because [`settings`](super::settings) *recommends* that address
/// "to listen over IPv6 as well"; this is what makes that advice true. The
/// shipped defaults are both IPv4 (`127.0.0.1:8765`, and `0.0.0.0:8765` in the
/// container), so it is only the documented escape hatch this was breaking.
///
/// The same clearing, for the same reason, as `share::host::listen`. Those two
/// are the only listeners this codebase binds, and they are a pair: change one
/// and read the other.
///
/// Cleared for every IPv6 address rather than only the wildcard. The wildcard
/// is the one it decides anything for, and on an address with no IPv4 traffic
/// to refuse it costs a no-op. A failure to clear it is reported rather than
/// shrugged off, which is where this parts company with `share::host`: that
/// one may fall back to IPv4 alone because any reachable port will do for
/// sharing, while this listener was told exactly where to be, and coming up
/// where half of its clients cannot reach it is the defect itself.
fn bind(addr: SocketAddr) -> std::io::Result<std::net::TcpListener> {
    let socket = Socket::new(Domain::for_address(addr), Type::STREAM, Some(Protocol::TCP))?;
    if addr.is_ipv6() {
        socket.set_only_v6(false)?;
    }
    // The rest is what `TcpListener::bind` was doing, and what
    // `share::host::bound` does: a port given up a moment ago, its last
    // connections still waiting out TIME_WAIT, can be listened on again. Not
    // on Windows, where the same option lets a second program take a port that
    // is in use.
    #[cfg(not(windows))]
    socket.set_reuse_address(true)?;
    socket.bind(&addr.into())?;
    socket.listen(1024)?;
    // Required before tokio will take it: `TcpListener::from_std` expects a
    // socket that is already non-blocking.
    socket.set_nonblocking(true)?;
    Ok(socket.into())
}

#[cfg(test)]
pub(crate) mod tests {
    //! Against a listener on a port the OS chose, spoken to over a real
    //! socket, with its data in a scratch directory. Nothing here reaches the
    //! network or starts a Minecraft server: every listener is on loopback,
    //! bar the one `#[ignore]`d test that exists to measure a wildcard bind
    //! and says so.

    use std::io::{Read, Write};
    use std::net::{Ipv4Addr, Ipv6Addr, TcpStream};

    use crate::paths::Scratch;

    use super::super::token::Token;
    use super::*;

    /// A token no test should be able to guess by accident.
    pub const TOKEN: &str = "f3a9c1d7e5b204860000";

    /// A host over `scratch`, with nothing in it.
    pub fn host(scratch: &Scratch) -> Arc<Host> {
        Arc::new(Host::new(
            Arc::new(crate::state::AppState::new(
                scratch.paths.clone(),
                crate::config::Config::default(),
            )),
            Token::new(TOKEN),
            None,
        ))
    }

    /// Plain HTTP, so that what is asserted is what a plain socket reads. What
    /// TLS adds is tested where the app is on the other end: see `api`.
    pub async fn started(host: Arc<Host>) -> Listener {
        started_over(host, None).await
    }

    pub async fn started_over(
        host: Arc<Host>,
        tls: Option<Arc<rustls::ServerConfig>>,
    ) -> Listener {
        Listener::start(SocketAddr::from(([127, 0, 0, 1], 0)), host, tls)
            .await
            .expect("loopback, port chosen by the OS")
    }

    /// One request, one answer, over a plain socket — so what is asserted is
    /// what went over the wire and not what a client library made of it.
    pub fn ask(addr: SocketAddr, request: &str) -> String {
        let mut socket = TcpStream::connect(addr).expect("the listener is up");
        socket
            .set_read_timeout(Some(Duration::from_secs(10)))
            .unwrap();
        socket.write_all(request.as_bytes()).unwrap();
        let mut answer = String::new();
        let _ = socket.read_to_string(&mut answer);
        answer
    }

    /// A request carrying the host's token.
    pub fn signed(addr: SocketAddr, method: &str, path: &str, body: Option<&str>) -> String {
        let body = body.unwrap_or_default();
        ask(
            addr,
            &format!(
                "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {TOKEN}\r\n\
                 Content-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            ),
        )
    }

    pub fn get(addr: SocketAddr, path: &str) -> String {
        ask(
            addr,
            &format!("GET {path} HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n"),
        )
    }

    pub fn body_of(answer: &str) -> &str {
        answer.split("\r\n\r\n").nth(1).unwrap_or_default()
    }

    /// What the container healthcheck does, with no credentials of any kind.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn health_answers_with_no_token() {
        let scratch = Scratch::new("daemon-health");
        let listening = started(host(&scratch)).await;
        let answer = get(listening.local_addr, "/health");
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        assert!(answer.contains(r#"{"ok":true}"#), "{answer}");
        listening.stop().await;
    }

    /// An IPv6 listener answers an IPv4 client, because `GEODE_LISTEN=[::]`
    /// is what [`super::super::settings`] tells an admin to write "to listen
    /// over IPv6 as well" — and a listener that refused half of them would
    /// make that sentence a lie.
    ///
    /// It did refuse them on Windows, where `IPV6_V6ONLY` is on unless
    /// cleared: `[::1]:25570` answered while `127.0.0.1:25570` and the LAN
    /// address were both refused on the same machine. This is that
    /// measurement — it fails without [`bind`]'s `set_only_v6(false)` there,
    /// and passes either way on Linux, which leaves the flag off to begin
    /// with. Which is exactly how this shipped.
    ///
    /// **`#[ignore]`d, and the only test in this module that is.** The flag is
    /// observable on a wildcard bind and nowhere else — a loopback listener
    /// has no second family to refuse — so measuring it means opening a port
    /// on every interface of whatever machine runs the suite, answering
    /// `/health` to anyone on the LAN who finds it first, and raising the
    /// firewall prompt on Windows. That is not something a `cargo test --lib`
    /// should do on somebody's laptop, and the module above says nothing here
    /// reaches the network. Run it on purpose:
    ///
    /// ```text
    /// cargo test --lib an_ipv6_listener -- --ignored --nocapture
    /// ```
    ///
    /// What that costs is real and worth naming: this was the one thing in the
    /// suite that *measured* the flag on the Windows runner, and no CI job
    /// runs it now. `daemon::tests::both_listeners_clear_the_windows_ipv6_only_flag`
    /// keeps the call in both listeners, which is a check on the source and
    /// not on a socket. So if the flag is ever touched again, this is the test
    /// to run by hand on Windows before believing it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    #[ignore = "binds the IPv6 wildcard, so it opens a port on every interface"]
    async fn an_ipv6_listener_answers_an_ipv4_client_too() {
        let scratch = Scratch::new("daemon-dual");
        let listening = Listener::start(
            SocketAddr::from((Ipv6Addr::UNSPECIFIED, 0)),
            host(&scratch),
            None,
        )
        .await
        .expect("the IPv6 wildcard, port chosen by the OS");
        let port = listening.local_addr.port();

        for client in [
            SocketAddr::from((Ipv4Addr::LOCALHOST, port)),
            SocketAddr::from((Ipv6Addr::LOCALHOST, port)),
        ] {
            // The connection on its own, before the request: a refusal here is
            // the measured symptom, and asserting it in the shared `ask`
            // helper below would report it as that helper's `expect` instead.
            let reached = TcpStream::connect(client);
            assert!(
                reached.is_ok(),
                "a listener on [::]:{port} refused a client at {client} \
                 ({:?}), so nothing on IPv4 can reach this host",
                reached.err()
            );
            let answer = get(client, "/health");
            assert!(
                answer.starts_with("HTTP/1.1 200 "),
                "a client at {client} connected and was not answered: {answer:?}"
            );
        }

        listening.stop().await;
    }

    /// A connection that never says anything. Its read timeout is set while it
    /// is certainly open, because macOS refuses the option on one that has been
    /// reset.
    fn silent(addr: SocketAddr) -> TcpStream {
        let socket = TcpStream::connect(addr).expect("the listener is up");
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        socket
    }

    /// Whether the far end has let go of `socket`, by either of the two ways a
    /// socket goes: a clean close, or a reset. Waiting out the read timeout is
    /// the other answer, and is a connection still held.
    fn let_go(socket: &mut TcpStream) -> bool {
        !matches!(
            socket.read(&mut [0u8; 16]),
            Err(e) if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            )
        )
    }

    /// Filling every place with sockets that say nothing keeps nobody out.
    ///
    /// It used to: the connection over the ceiling was the one refused, so
    /// sixty-four silent sockets, opened again every [`HEADER_TIMEOUT`], took
    /// every route there is — `/health` with them, so the container went
    /// unhealthy with every world still running. That needs no token, and this
    /// is the whole of it from the outside.
    ///
    /// The second half is that the ceiling is still one. Room was made by
    /// closing the oldest of them, not by serving one more than there is
    /// room for.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_listener_full_of_silence_still_answers() {
        let scratch = Scratch::new("daemon-ceiling");
        let listening = started(host(&scratch)).await;

        let mut held = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            held.push(silent(listening.local_addr));
        }

        let over = get(listening.local_addr, "/health");
        assert!(
            over.starts_with("HTTP/1.1 200 "),
            "sockets that say nothing kept a client out, which got {over:?}"
        );

        assert!(
            let_go(&mut held[0]),
            "nothing was closed to make room, so there is no ceiling"
        );
        // The next to go, had one more gone.
        held[1]
            .set_read_timeout(Some(Duration::from_millis(300)))
            .unwrap();
        assert!(
            !let_go(&mut held[1]),
            "one newcomer cost more than one connection"
        );

        listening.stop().await;
    }

    /// Who gives way, where a socket test cannot say it: every connection a
    /// test can open here comes from one address.
    #[test]
    fn room_is_made_by_whoever_holds_the_most_and_never_by_the_token() {
        let gate = Arc::new(Gate::default());
        let from = |last: u8| IpAddr::from([203, 0, 113, last]);
        let gone = |admitted: &Admitted| !admitted.prove();

        // An admin whose request is still on its way, there before the crowd.
        // Oldest of all, so by age alone it is the one that would go.
        let slow = gate.admit(from(1)).expect("room");
        let crowd: Vec<Admitted> = (1..MAX_CONNECTIONS)
            .map(|_| gate.admit(from(2)).expect("room"))
            .collect();
        let newcomer = gate.admit(from(3)).expect("room is made for it");
        assert_eq!(gate.lock().len(), MAX_CONNECTIONS, "one in, one out");
        assert!(gone(&crowd[0]), "the crowd's oldest is what should have gone");
        assert!(!gone(&slow), "a lone connection went before a crowd's");

        // Every place shown the token — which `gone` has just done for two of
        // them, being how it asks. Now there is nobody to take one from, and
        // the ceiling is a ceiling.
        assert!(!gone(&newcomer));
        for one in &crowd[1..] {
            assert!(!gone(one), "one newcomer cost more than one connection");
        }
        assert!(gate.admit(from(4)).is_none(), "past the ceiling");
        drop(newcomer);
        assert!(gate.admit(from(4)).is_some(), "a place given back is a place");
    }

    /// One IPv6 home can connect from more addresses than there are places here,
    /// each of them once — which counted by address is a crowd of strangers
    /// with nothing between them and the oldest connection there is.
    #[test]
    fn a_home_connecting_from_many_ipv6_addresses_is_one_crowd() {
        let gate = Arc::new(Gate::default());
        let home = |n: u16| IpAddr::from([0x2001, 0xdb8, 2, n, 0, 0, 0, 1]);

        let slow = gate.admit(IpAddr::from([203, 0, 113, 1])).expect("room");
        let crowd: Vec<Admitted> = (1..MAX_CONNECTIONS)
            .map(|n| gate.admit(home(n as u16)).expect("room"))
            .collect();
        let _newcomer = gate.admit(home(0)).expect("room is made for it");
        assert!(slow.prove(), "a lone connection went before a home's sixty-three");
        assert!(!crowd[0].prove(), "the home's oldest is what should have gone");
    }

    /// A connection can lose its place in the instant before its token is
    /// read, and is about to be dropped by then — so nothing may be started on
    /// it. Served here without the cut, because over a real socket which of the
    /// two comes first is a race.
    #[tokio::test]
    async fn a_request_whose_place_has_gone_starts_nothing() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let scratch = Scratch::new("daemon-place-gone");
        crate::server::create(
            &scratch.paths,
            "Survival".into(),
            crate::server::ServerKind::Paper,
            "1.21.1".into(),
        )
        .await
        .expect("a scratch directory to write into");
        let host = host(&scratch);

        let gate = Arc::new(Gate::default());
        let peer = IpAddr::from([203, 0, 113, 1]);
        let place = Arc::new(gate.admit(peer).expect("room"));
        let _crowd: Vec<Admitted> = (0..MAX_CONNECTIONS)
            .map(|_| gate.admit(peer).expect("room is made for it"))
            .collect();

        let (mut client, served) = tokio::io::duplex(4096);
        let service = hyper::service::service_fn(move |request| {
            let (host, place) = (host.clone(), place.clone());
            async move {
                Ok::<_, std::convert::Infallible>(api::respond(&host, &place, request).await)
            }
        });
        tokio::spawn(
            hyper::server::conn::http1::Builder::new()
                .serve_connection(TokioIo::new(served), service),
        );
        client
            .write_all(
                format!(
                    "DELETE /v1/servers/survival HTTP/1.1\r\nHost: localhost\r\n\
                     Authorization: Bearer {TOKEN}\r\nConnection: close\r\n\r\n"
                )
                .as_bytes(),
            )
            .await
            .unwrap();
        let mut answer = String::new();
        client.read_to_string(&mut answer).await.unwrap();

        assert!(answer.starts_with("HTTP/1.1 503 "), "{answer}");
        assert_eq!(
            crate::server::list(&scratch.paths).await.unwrap().len(),
            1,
            "a server was deleted on a connection that had lost its place"
        );
    }

    /// The admin's own connection is never the one closed to make room.
    ///
    /// Their app keeps a connection open between requests, and a server on its
    /// way here is one request that lasts an hour. Both are the *oldest*
    /// connection by the time somebody starts opening sockets, which without
    /// the token counting for something is exactly the one that would go.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_connection_that_showed_the_token_is_not_closed_to_make_room() {
        let scratch = Scratch::new("daemon-proven");
        let listening = started(host(&scratch)).await;
        let request = format!(
            "GET /v1/servers HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer {TOKEN}\r\n\r\n"
        );
        let ask_again = |socket: &mut TcpStream| {
            let _ = socket.write_all(request.as_bytes());
            let mut answer = Vec::new();
            let mut byte = [0u8; 1];
            // An empty list ends the answer, on a connection that stays open.
            while !answer.ends_with(b"\r\n\r\n[]") && matches!(socket.read(&mut byte), Ok(1)) {
                answer.push(byte[0]);
            }
            String::from_utf8_lossy(&answer).to_string()
        };

        let mut admin = silent(listening.local_addr);
        let first = ask_again(&mut admin);
        assert!(first.starts_with("HTTP/1.1 200 "), "{first}");

        // One more than fills it, so somebody has to go.
        let mut crowd = Vec::new();
        for _ in 0..MAX_CONNECTIONS {
            crowd.push(silent(listening.local_addr));
        }
        assert!(let_go(&mut crowd[0]), "the listener was never full");

        let after = ask_again(&mut admin);
        assert!(
            after.starts_with("HTTP/1.1 200 "),
            "the admin's connection was closed to make room for a stranger's: {after:?}"
        );

        listening.stop().await;
    }

    /// And a console socket is deliberately *not* among what the stop cuts, so
    /// the admin watching a server sees it save and exit rather than losing
    /// the connection the moment the shutdown starts.
    ///
    /// The mirror of the test below it, and here rather than beside the
    /// console's own tests because what it pins is this file's cut: an upgrade
    /// finishes the connection future, so the cut is already over by the time
    /// it fires, and anything added here that reached an upgraded socket would
    /// break this.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_console_socket_keeps_watching_while_the_servers_are_stopped() {
        let scratch = Scratch::new("daemon-console-cut");
        // A real server, because the route now refuses a console for an id
        // nothing answers to — the handshake used to succeed for any id at
        // all, which is what this test was unwittingly leaning on.
        let server = crate::server::create(
            &scratch.paths,
            "Survival".into(),
            crate::server::ServerKind::Paper,
            "1.21.1".into(),
        )
        .await
        .expect("a scratch directory to write into");
        assert_eq!(server.id, "survival");
        let listening = started(host(&scratch)).await;

        let mut socket = TcpStream::connect(listening.local_addr).expect("the listener is up");
        socket
            .write_all(
                b"GET /v1/servers/survival/console HTTP/1.1\r\nHost: localhost\r\n\
                  Authorization: Bearer f3a9c1d7e5b204860000\r\nUpgrade: websocket\r\n\
                  Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                  Sec-WebSocket-Version: 13\r\n\r\n",
            )
            .unwrap();
        let mut answer = [0u8; 512];
        let read = socket.read(&mut answer).expect("the handshake reply");
        assert!(
            String::from_utf8_lossy(&answer[..read]).starts_with("HTTP/1.1 101 "),
            "{:?}",
            String::from_utf8_lossy(&answer[..read])
        );

        listening.stop().await;

        socket
            .set_read_timeout(Some(Duration::from_secs(2)))
            .unwrap();
        let after = socket.read(&mut answer);
        assert!(
            matches!(&after, Err(e) if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            )),
            "the console should still be open and quiet, got {after:?}"
        );
    }

    /// A container stop has to let go of a client that opened a connection and
    /// then said nothing — the state an accepted-but-unread socket sits in.
    ///
    /// This used to assert the port itself by connecting to it again and
    /// requiring a refusal, and it lost a race it could not win: the moment
    /// the accept loop ends the OS puts that ephemeral port back in the pool,
    /// and any of the other tests in this binary asking for one can be handed
    /// it and answer. It failed roughly two runs in three once two more tests
    /// started taking ephemeral ports. Nothing about the port needed asserting
    /// anyway — [`Listener::stop`] awaits the accept task, so by the time it
    /// returns the listening socket has been dropped, and the thing worth
    /// pinning is what happens to a connection that was already open.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_client_that_said_nothing_is_let_go_when_the_host_stops() {
        let scratch = Scratch::new("daemon-port");
        let listening = started(host(&scratch)).await;
        let mut idle = TcpStream::connect(listening.local_addr)
            .expect("a client that never says anything");
        // Set while the connection is still up. macOS refuses a socket option
        // on one that has already been reset — `EINVAL`, where Linux takes it
        // — so setting this after the stop failed on exactly the platform
        // where the stop had done its job most promptly.
        idle.set_read_timeout(Some(Duration::from_secs(5))).unwrap();

        listening.stop().await;

        // Gone rather than left waiting, by either of the two ways a socket
        // goes: a clean close when the accept loop had already taken this
        // connection and the shutdown cut it, or a reset when it was still in
        // the kernel's backlog and the listening socket was dropped out from
        // under it. Which of the two happens is a race with the accept loop
        // and is not this test's business — what matters is that neither is a
        // client sitting there until `HEADER_TIMEOUT` runs out, which is the
        // one outcome a read timeout tells apart from the others.
        let mut buf = [0u8; 16];
        let outcome = idle.read(&mut buf);
        let waiting = matches!(
            &outcome,
            Err(e) if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            )
        );
        assert!(
            !waiting && !matches!(outcome, Ok(n) if n > 0),
            "a client holding an unused connection was left waiting on a host \
             that had gone: {outcome:?}"
        );
    }

    /// And a client holding a connection open between requests is cut, rather
    /// than left waiting on a host that has gone.
    ///
    /// A separate test from the one above, because that one does not reliably
    /// notice: the port is freed by the accept loop ending, so whether a
    /// rebind succeeds says little about what happened to a connection
    /// already being served. This is the half that does. Asserted as
    /// end-of-stream well inside [`HEADER_TIMEOUT`], because a connection
    /// merely left alone closes when that runs out, and a test that waited
    /// that long could not tell the two apart.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_connection_held_open_between_requests_is_cut_when_the_host_stops() {
        let scratch = Scratch::new("daemon-cut");
        let listening = started(host(&scratch)).await;

        // One request answered, then kept alive — so the connection is being
        // served and is idle, which is the state the cut is for.
        let mut socket = TcpStream::connect(listening.local_addr).expect("the listener is up");
        socket
            .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: keep-alive\r\n\r\n")
            .unwrap();
        let mut answer = [0u8; 256];
        let read = socket.read(&mut answer).expect("the health answer");
        assert!(
            String::from_utf8_lossy(&answer[..read]).starts_with("HTTP/1.1 200 "),
            "{:?}",
            String::from_utf8_lossy(&answer[..read])
        );

        let waited = std::time::Instant::now();
        listening.stop().await;

        // Generous enough not to be flaky, far short of the idle timeout that
        // would close this connection on its own.
        socket
            .set_read_timeout(Some(Duration::from_secs(5)))
            .unwrap();
        let after = socket.read(&mut answer);
        assert!(
            matches!(after, Ok(0)),
            "the connection should have been closed, got {after:?}"
        );
        assert!(
            waited.elapsed() < HEADER_TIMEOUT,
            "it closed after {:?}, which is the idle timeout expiring rather than the host cutting it",
            waited.elapsed()
        );
    }
}
