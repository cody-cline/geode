//! This device's end: the computers whose servers it runs, and how it talks to
//! them. The desktop app and the phone app in `mobile/` both use this file.
//!
//! # Who it is talking to
//!
//! A computer is known by the one certificate its link named, and is told
//! nothing, not even who this device is, before it has shown that certificate
//! and signed with its key ([`device_tls`]). Every address is tried that way,
//! so one that belongs to somebody else by now learns that somebody knocked.
//!
//! # Where it is
//!
//! At home a computer has one address and from outside it has another, and
//! either can change. So every address is kept, all of them are tried at almost
//! the same time, home first, and the first that shows the right certificate is
//! used until it stops answering ([`race`]). Each time a computer is found it
//! is asked where else it can be reached, which is how a new address outside is
//! learnt while the device is at home.
//!
//! # The hosts
//!
//! A `geoded` host answers the same routes, so its servers are run from the
//! same screens, and it is in [`Computers::list`] with the rest. Only how it is
//! reached is another matter, and [`crate::remote`]'s: one address, a token
//! instead of this device's certificate, and no pairing.

use std::collections::HashMap;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use base64::Engine;
use futures::stream::FuturesUnordered;
use futures::{SinkExt, StreamExt};
use reqwest::header::{CONNECTION, SEC_WEBSOCKET_KEY, SEC_WEBSOCKET_VERSION, UPGRADE};
use reqwest::{Method, StatusCode};
use rustls::pki_types::ServerName;
use serde::{Deserialize, Serialize};
use serde_json::{json, Value};
use tokio_tungstenite::tungstenite::protocol::{Message, Role, WebSocketConfig};

use crate::error::{Error, Result};
use crate::events::{emit, EventSink};
use crate::paths::Paths;
use crate::remote::{self, Host, Hosts};
use crate::share::identity::Identity;
use crate::share::link::Pin;
use crate::share::trust::device_tls;

use super::link::{self, PairLink};

/// What a console's messages are passed on as.
pub const CONSOLE: &str = "geode://computer-console";

/// The one message in them that is this file's own: `{open, problem}`, when a
/// console is reached and when it is lost. Lines said in between are not sent
/// again, so `open` is when to ask for the recent ones.
const CONSOLE_STATE: &str = "geode://console-state";

/// How far behind the address before it each one is tried.
const HEAD_START: Duration = Duration::from_millis(300);

/// How long an address has to show its certificate.
const FIND_WITHIN: Duration = Duration::from_secs(8);

/// How long something that is only read may take. All of it is quick.
const READ_WITHIN: Duration = Duration::from_secs(30);

/// And something that is done, which answers when it is finished: putting a
/// large world back takes minutes. A computer that has gone is noticed long
/// before this, by TCP.
const DO_WITHIN: Duration = Duration::from_secs(30 * 60);

/// The most of one answer that is held in memory, as in [`crate::remote`].
const MAX_ANSWER: usize = 32 * 1024 * 1024;

/// The most one console message may be. A line, with a little around it.
const MAX_MESSAGE: usize = 4 * 1024 * 1024;

/// The most of another computer's own words that reaches the screen.
const MAX_SAID: usize = 500;

/// How many addresses are kept for one computer: all it has, and a few it had.
const MAX_ADDRESSES: usize = 8;

/// How often a console is asked whether it is still there. It has until the
/// next time to say so.
const PING_EVERY: Duration = Duration::from_secs(20);

/// Between tries at a console that was lost, doubling from one to the other.
const FIRST_WAIT: Duration = Duration::from_secs(1);
const LONGEST_WAIT: Duration = Duration::from_secs(30);

const KIND: &str = if cfg!(any(target_os = "android", target_os = "ios")) {
    "phone"
} else {
    "computer"
};

/// A computer, as `computers.json` holds it.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Computer {
    id: String,
    /// What it calls itself.
    name: String,
    /// `host:port`, in the order to try them.
    addresses: Vec<String>,
    pin: Pin,
    /// It has taken this device off its list.
    #[serde(default)]
    removed: bool,
}

/// A computer, as the screens see it.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ComputerView {
    pub id: String,
    pub name: String,
    pub removed: bool,
    /// A `geoded` host, which has a token and is not paired with.
    pub host: bool,
}

impl Computer {
    fn view(&self) -> ComputerView {
        ComputerView {
            id: self.id.clone(),
            name: self.name.clone(),
            removed: self.removed,
            host: false,
        }
    }
}

#[derive(Default, Serialize, Deserialize)]
struct Known {
    computers: Vec<Computer>,
}

/// Why a computer did not do something.
#[derive(Debug, Clone)]
struct Trouble {
    said: String,
    /// Asking again will not help.
    lasting: bool,
}

impl Trouble {
    fn passing(said: impl Into<String>) -> Self {
        Self {
            said: said.into(),
            lasting: false,
        }
    }

    fn lasting(said: impl Into<String>) -> Self {
        Self {
            said: said.into(),
            lasting: true,
        }
    }
}

/// What [`Computers::send`] says.
pub(crate) enum Said {
    Nothing,
    Bytes(hyper::body::Bytes),
    /// Something too big to be held, and so said once.
    Stream(reqwest::Body),
}

/// Why [`Computers::send`] came to nothing.
#[derive(Debug)]
pub(crate) enum Refused {
    /// It was not reached, does not know this device, or stopped answering.
    Away,
    /// It answered, with this status and why.
    Said(u16, String),
}

impl From<Trouble> for Error {
    fn from(trouble: Trouble) -> Self {
        Error::msg(trouble.said)
    }
}

impl From<Error> for Trouble {
    fn from(e: Error) -> Self {
        Self::lasting(e.to_string())
    }
}

/// How one computer is reached.
struct Line {
    tls: Arc<rustls::ClientConfig>,
    http: reqwest::Client,
    way: tokio::sync::Mutex<Way>,
}

#[derive(Default)]
struct Way {
    /// The address that last showed the right certificate.
    address: Option<String>,
    /// When looking for one last failed, for whoever was waiting meanwhile.
    failed: Option<(Instant, Trouble)>,
}

impl Line {
    fn new(pin: Pin, device: &Identity) -> Result<Self> {
        let tls = device_tls(pin, device)?;
        let http = reqwest::Client::builder()
            .use_preconfigured_tls(tls.clone())
            .https_only(true)
            // An address is a machine's own, so nothing stands between.
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .user_agent(crate::net::USER_AGENT)
            .connect_timeout(FIND_WITHIN)
            // So that what is counted is what arrived.
            .no_gzip()
            .no_brotli()
            .no_deflate()
            .no_zstd()
            // A laptop that is carried out of the house keeps a connection to
            // an address that is gone. These are what notices.
            .tcp_keepalive(Duration::from_secs(15))
            .tcp_keepalive_interval(Duration::from_secs(5))
            .tcp_keepalive_retries(3)
            // Before the computer hangs up on one nobody uses, which a request
            // that is sent at the same moment would be lost with.
            .pool_idle_timeout(Duration::from_secs(10));
        #[cfg(any(target_os = "linux", target_os = "android"))]
        let http = http.tcp_user_timeout(Duration::from_secs(20));
        Ok(Self {
            tls: Arc::new(tls),
            http: http.build()?,
            way: Default::default(),
        })
    }

    /// `address` did not do. Look for one again the next time.
    async fn lost(&self, address: &str) {
        let mut way = self.way.lock().await;
        if way.address.as_deref() == Some(address) {
            way.address = None;
        }
    }
}

/// The computers this device manages. One of these for the whole app: what it
/// has found out about where they are is kept in it, and their consoles.
#[derive(Clone)]
pub struct Computers(Arc<Inner>);

struct Inner {
    paths: Paths,
    events: Option<EventSink>,
    /// Held from reading `computers.json` until it is written back.
    file: tokio::sync::Mutex<()>,
    lines: Mutex<HashMap<String, Arc<Line>>>,
    consoles: Mutex<HashMap<(String, String), Watching>>,
}

/// A console being followed, until this is dropped.
struct Watching(crate::rt::JoinHandle<()>);

impl Drop for Watching {
    fn drop(&mut self) {
        self.0.abort();
    }
}

impl Computers {
    pub fn new(paths: Paths, events: Option<EventSink>) -> Self {
        Self(Arc::new(Inner {
            paths,
            events,
            file: Default::default(),
            lines: Default::default(),
            consoles: Default::default(),
        }))
    }

    /// Every machine whose servers are run from here.
    pub async fn list(&self) -> Result<Vec<ComputerView>> {
        let mut all = self.paired().await?;
        let hosts = Hosts::load(&self.0.paths).await?.hosts;
        all.extend(hosts.into_iter().map(|host| ComputerView {
            id: host.id,
            name: host.name,
            removed: false,
            host: true,
        }));
        Ok(all)
    }

    /// The ones with Geode open on them, which is what instances are kept the
    /// same with.
    pub async fn paired(&self) -> Result<Vec<ComputerView>> {
        Ok(self.known().await?.computers.iter().map(Computer::view).collect())
    }

    async fn host(&self, id: &str) -> Result<Option<Host>> {
        let hosts = Hosts::load(&self.0.paths).await?.hosts;
        Ok(hosts.into_iter().find(|host| host.id == id))
    }

    /// Pair with the computer a link is for. `name` is what it will call this
    /// device.
    pub async fn add(&self, link: &str, password: &str, name: &str) -> Result<ComputerView> {
        const THERE: &str = "That computer";
        let link = PairLink::parse(link)?;
        let name = name.trim();
        if name.is_empty() {
            return Err(Error::msg("Give this device a name, so you know it in the list over there."));
        }
        let line = Line::new(link.pin, &Identity::for_device(&self.0.paths).await?)?;
        let address = race(&link.addresses, &line.tls)
            .await
            .map_err(|other| Error::msg(out_of_reach(THERE, &link.addresses, other)))?;
        let sent = line
            .http
            .post(format!("https://{address}/v1/pair"))
            .timeout(READ_WITHIN)
            .json(&json!({
                "code": link.code.to_hex(),
                "password": password,
                "name": name,
                "kind": KIND,
            }))
            .send()
            .await
            // It showed the right certificate a moment ago, so what it does not
            // want is this device.
            .map_err(|_| {
                Error::msg(
                    "That link has run out or was used already. Press Pair a device on that \
                     computer again and use the new one.",
                )
            })?;
        if sent.status() == StatusCode::UNAUTHORIZED {
            return Err(Error::msg(
                "That computer did not accept this. Check the password, and that this is its \
                 newest link. After five wrong tries it needs a new one.",
            ));
        }
        #[derive(Deserialize)]
        struct Paired {
            name: String,
        }
        let paired: Paired = serde_json::from_value(answered(THERE, sent).await?)
            .map_err(|_| Error::msg("That computer answered with something Geode cannot read."))?;

        let _held = self.0.file.lock().await;
        let mut known = self.known().await?;
        let at = known.computers.iter().position(|computer| computer.pin == link.pin);
        let computer = Computer {
            id: match at {
                Some(at) => known.computers[at].id.clone(),
                None => uuid::Uuid::new_v4().to_string(),
            },
            name: a_line_of(&paired.name),
            addresses: link.addresses,
            pin: link.pin,
            removed: false,
        };
        let view = computer.view();
        match at {
            Some(at) => known.computers[at] = computer,
            None => known.computers.push(computer),
        }
        self.save(&known).await?;
        // Whatever was found out before was about the last time they paired.
        self.lines().remove(&view.id);
        Ok(view)
    }

    /// Forget a computer. Its servers are untouched, and it still lists this
    /// device until somebody removes it there.
    pub async fn forget(&self, id: &str) -> Result<()> {
        if self.host(id).await?.is_some() {
            remote::forget(&self.0.paths, id).await?;
        } else {
            let _held = self.0.file.lock().await;
            let mut known = self.known().await?;
            known.computers.retain(|computer| computer.id != id);
            self.save(&known).await?;
            self.lines().remove(id);
        }
        self.consoles().retain(|(computer, _), _| computer != id);
        Ok(())
    }

    /// Ask a computer one of the things in [`crate::daemon::api`]. `Null` for
    /// an answer with nothing in it.
    pub async fn ask(&self, id: &str, method: &str, path: &str, body: Option<Value>) -> Result<Value> {
        let method = [Method::GET, Method::POST, Method::PUT, Method::PATCH, Method::DELETE]
            .into_iter()
            .find(|known| known.as_str() == method)
            .ok_or_else(|| Error::msg(format!("'{method}' is not a way to ask a computer something")))?;
        let path = route(path)?;
        let (reading, mut once_more) = (method == Method::GET, true);
        if let Some(host) = self.host(id).await? {
            let mut request = remote::patient_client(&host)?
                .request(method, format!("{}{path}", host.address))
                .timeout(if reading { READ_WITHIN } else { DO_WITHIN });
            if let Some(body) = &body {
                request = request.json(body);
            }
            return Ok(answered(&host.name, remote::send(&host, request).await?).await?);
        }
        let (computer, line) = self.line(id).await?;
        loop {
            let address = self.reach(&computer, &line).await?;
            let mut request = line
                .http
                .request(method.clone(), format!("https://{address}{path}"))
                .timeout(if reading { READ_WITHIN } else { DO_WITHIN });
            if let Some(body) = &body {
                request = request.json(body);
            }
            let e = match request.send().await {
                Ok(answer) => return Ok(self.answer(&computer, answer).await?),
                Err(e) => e,
            };
            line.lost(&address).await;
            if e.is_timeout() && !e.is_connect() {
                return Err(Error::msg(format!("{} is taking too long to answer.", computer.name)));
            }
            // It never heard this, or hearing it twice does no harm.
            if once_more && (reading || e.is_connect()) {
                once_more = false;
                continue;
            }
            // Which says why, when it is that this device is not let in.
            self.reach(&computer, &line).await?;
            return Err(Error::msg(format!(
                "The connection to {} was lost before it answered. Check whether it did this \
                 before you try again.",
                computer.name
            )));
        }
    }

    /// Ask a computer something, and have the answer as it comes: see
    /// [`crate::sync`]. `within` is how long the whole of it may take.
    pub(crate) async fn send(
        &self,
        id: &str,
        method: &str,
        path: &str,
        body: Said,
        within: Option<Duration>,
    ) -> Result<reqwest::Response, Refused> {
        let method = Method::from_bytes(method.as_bytes())
            .map_err(|_| Refused::Away)?;
        let path = route(path).map_err(|_| Refused::Away)?;
        let (computer, line) = self.line(id).await.map_err(|_| Refused::Away)?;
        let (mut body, mut once_more) = (body, true);
        loop {
            let address = self.reach(&computer, &line).await.map_err(|_| Refused::Away)?;
            let mut request = line.http.request(method.clone(), format!("https://{address}{path}"));
            if let Some(within) = within {
                request = request.timeout(within);
            }
            // What can be said twice is kept for when it was not heard.
            let again = match body {
                Said::Nothing => Some(Said::Nothing),
                Said::Bytes(bytes) => {
                    request = request.body(bytes.clone());
                    Some(Said::Bytes(bytes))
                }
                Said::Stream(stream) => {
                    request = request.body(stream);
                    None
                }
            };
            let answer = match request.send().await {
                Ok(answer) if answer.status().is_success() => return Ok(answer),
                Ok(answer) => answer,
                Err(e) => {
                    line.lost(&address).await;
                    match again.filter(|_| once_more && !e.is_timeout()) {
                        Some(again) => {
                            (body, once_more) = (again, false);
                            continue;
                        }
                        None => return Err(Refused::Away),
                    }
                }
            };
            let status = answer.status().as_u16();
            return Err(match self.answer(&computer, answer).await {
                Err(trouble) => Refused::Said(status, trouble.said),
                Ok(_) => Refused::Said(status, format!("{} answered with nothing.", computer.name)),
            });
        }
    }

    /// Follow a server's console, as [`CONSOLE`] events, until it is closed.
    /// It is found again by itself when the connection is lost.
    pub fn open_console(&self, id: &str, server: &str) -> Result<()> {
        let server = crate::daemon::api::server_id(server)
            .ok_or_else(|| Error::msg("that is not the name of a server"))?;
        let watching = crate::rt::spawn(self.clone().watch(id.to_string(), server.clone()));
        // One already open is dropped by this, and so ends.
        self.consoles().insert((id.to_string(), server), Watching(watching));
        Ok(())
    }

    pub fn close_console(&self, id: &str, server: &str) {
        self.consoles().remove(&(id.to_string(), server.to_string()));
    }

    async fn watch(self, id: String, server: String) {
        let mut wait = FIRST_WAIT;
        loop {
            let trouble = self.listen(&id, &server, &mut wait).await;
            self.pass_on(
                &id,
                &server,
                CONSOLE_STATE,
                json!({ "open": false, "problem": trouble.said }),
            );
            if trouble.lasting {
                return;
            }
            tokio::time::sleep(wait).await;
            wait = (wait * 2).min(LONGEST_WAIT);
        }
    }

    /// Pass a console on until it ends, and say why it did.
    async fn listen(&self, id: &str, server: &str, wait: &mut Duration) -> Trouble {
        let (name, mut socket) = match self.console(id, server).await {
            Ok(open) => open,
            Err(trouble) => return trouble,
        };
        *wait = FIRST_WAIT;
        self.pass_on(id, server, CONSOLE_STATE, json!({ "open": true, "problem": null }));

        #[derive(Deserialize)]
        struct Said {
            topic: String,
            payload: Value,
        }
        let lost = || Trouble::passing(format!("The connection to {name} was lost."));
        let mut ping = tokio::time::interval(PING_EVERY);
        ping.tick().await;
        let mut heard = true;
        loop {
            tokio::select! {
                message = socket.next() => {
                    heard = true;
                    match message {
                        Some(Ok(Message::Text(text))) => {
                            if let Ok(said) = serde_json::from_str::<Said>(&text) {
                                self.pass_on(id, server, &said.topic, said.payload);
                            }
                        }
                        Some(Ok(Message::Close(_)) | Err(_)) | None => return lost(),
                        Some(Ok(_)) => {}
                    }
                }
                _ = ping.tick() => {
                    if !heard || socket.send(Message::Ping(Default::default())).await.is_err() {
                        return lost();
                    }
                    heard = false;
                }
            }
        }
    }

    async fn console(
        &self,
        id: &str,
        server: &str,
    ) -> Result<(String, tokio_tungstenite::WebSocketStream<reqwest::Upgraded>), Trouble> {
        let path = format!("/v1/servers/{server}/console");
        let (name, answer) = if let Some(host) = self.host(id).await? {
            let request = remote::patient_client(&host)?.get(format!("{}{path}", host.address));
            let answer = remote::send(&host, as_a_socket(request))
                .await
                .map_err(|e| Trouble::passing(e.to_string()))?;
            (host.name, answer)
        } else {
            let (computer, line) = self.line(id).await?;
            let address = self.reach(&computer, &line).await?;
            let request = line.http.get(format!("https://{address}{path}"));
            let Ok(answer) = as_a_socket(request).send().await else {
                // The next try finds it again, or finds out why not.
                line.lost(&address).await;
                return Err(Trouble::passing(format!("{} did not answer.", computer.name)));
            };
            if answer.status() == StatusCode::UNAUTHORIZED {
                self.learn(&computer.id, |computer| computer.removed = true).await;
            }
            (computer.name, answer)
        };
        if answer.status() != StatusCode::SWITCHING_PROTOCOLS {
            // A server that is gone stays gone. The rest can pass.
            let lasting =
                answer.status().is_client_error() && answer.status() != StatusCode::UNAUTHORIZED;
            return Err(match answered(&name, answer).await {
                Ok(_) => Trouble::lasting(format!("{name} has no console there.")),
                Err(trouble) => Trouble { lasting, ..trouble },
            });
        }
        let upgraded = answer
            .upgrade()
            .await
            .map_err(|_| Trouble::passing(format!("{name} did not answer.")))?;
        let limits = WebSocketConfig::default()
            .max_message_size(Some(MAX_MESSAGE))
            .max_frame_size(Some(MAX_MESSAGE));
        let socket =
            tokio_tungstenite::WebSocketStream::from_raw_socket(upgraded, Role::Client, Some(limits))
                .await;
        Ok((name, socket))
    }

    fn pass_on(&self, id: &str, server: &str, topic: &str, payload: Value) {
        emit(
            &self.0.events,
            CONSOLE,
            &json!({ "computerId": id, "serverId": server, "topic": topic, "payload": payload }),
        );
    }

    /// [`answered`], with a note of it when this device turns out to be off
    /// that computer's list.
    async fn answer(&self, computer: &Computer, answer: reqwest::Response) -> Result<Value, Trouble> {
        if answer.status() == StatusCode::UNAUTHORIZED {
            self.learn(&computer.id, |computer| computer.removed = true).await;
        }
        answered(&computer.name, answer).await
    }

    async fn line(&self, id: &str) -> Result<(Computer, Arc<Line>)> {
        let computer = self
            .known()
            .await?
            .computers
            .into_iter()
            .find(|computer| computer.id == id)
            .ok_or_else(|| Error::msg("That computer is no longer in your list. Add it again."))?;
        if let Some(line) = self.lines().get(id) {
            return Ok((computer, line.clone()));
        }
        let line = Line::new(computer.pin, &Identity::for_device(&self.0.paths).await?)?;
        let line = self.lines().entry(id.to_string()).or_insert(Arc::new(line)).clone();
        Ok((computer, line))
    }

    /// Where a computer is, looking for it only when that is not known. Whoever
    /// asks while somebody else is looking gets the same answer.
    async fn reach(&self, computer: &Computer, line: &Line) -> Result<String, Trouble> {
        let asked = Instant::now();
        let mut way = line.way.lock().await;
        if let Some(address) = &way.address {
            return Ok(address.clone());
        }
        if let Some((_, trouble)) = way.failed.as_ref().filter(|(when, _)| *when >= asked) {
            return Err(trouble.clone());
        }
        let found = self.find(computer, line).await;
        match &found {
            Ok(address) => way.address = Some(address.clone()),
            Err(trouble) => way.failed = Some((Instant::now(), trouble.clone())),
        }
        found
    }

    async fn find(&self, computer: &Computer, line: &Line) -> Result<String, Trouble> {
        let name = &computer.name;
        // Twice, because an answer can be cut short by nothing in particular.
        for _ in 0..2 {
            let address = race(&computer.addresses, &line.tls)
                .await
                .map_err(|other| Trouble::passing(out_of_reach(name, &computer.addresses, other)))?;
            let hello = line
                .http
                .get(format!("https://{address}/v1/host"))
                .timeout(READ_WITHIN)
                .send()
                .await;
            let answer = match hello {
                Ok(answer) => answer,
                Err(e) if e.is_timeout() => {
                    return Err(Trouble::passing(format!("{name} is taking too long to answer.")))
                }
                Err(_) => continue,
            };
            if answer.status() == StatusCode::UNAUTHORIZED {
                break;
            }
            let host = answered(name, answer).await.unwrap_or_default();
            self.learn(&computer.id, |computer| update(computer, &host)).await;
            return Ok(address);
        }
        // It proved who it is and then would not answer, which is what being
        // off its list looks like from here.
        self.learn(&computer.id, |computer| computer.removed = true).await;
        Err(not_let_in(name))
    }

    /// Change what is written down about a computer, if that is a change.
    async fn learn(&self, id: &str, change: impl FnOnce(&mut Computer)) {
        let _held = self.0.file.lock().await;
        let saved = async {
            let mut known = self.known().await?;
            let Some(computer) = known.computers.iter_mut().find(|computer| computer.id == id) else {
                return Ok(());
            };
            let before = computer.clone();
            change(computer);
            if (&before.name, &before.addresses, before.removed)
                == (&computer.name, &computer.addresses, computer.removed)
            {
                return Ok(());
            }
            self.save(&known).await
        };
        // What was asked for can still be done without it.
        if let Err(e) = saved.await {
            crate::ownlog::say(format!("could not write down where a computer is: {e}"));
        }
    }

    async fn known(&self) -> Result<Known> {
        match tokio::fs::read(self.0.paths.computers_file()).await {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| Error::json("computers.json", e)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Known::default()),
            Err(e) => Err(e.into()),
        }
    }

    async fn save(&self, known: &Known) -> Result<()> {
        tokio::fs::create_dir_all(self.0.paths.computers_dir()).await?;
        crate::auth::store::write_private(
            &self.0.paths.computers_file(),
            &serde_json::to_vec_pretty(known)?,
        )
        .await
    }

    fn lines(&self) -> std::sync::MutexGuard<'_, HashMap<String, Arc<Line>>> {
        self.0.lines.lock().unwrap_or_else(|p| p.into_inner())
    }

    fn consoles(&self) -> std::sync::MutexGuard<'_, HashMap<(String, String), Watching>> {
        self.0.consoles.lock().unwrap_or_else(|p| p.into_inner())
    }
}

/// A request that asks for the connection to be a WebSocket from then on.
fn as_a_socket(request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    let mut key = [0u8; 16];
    getrandom::fill(&mut key).expect("the OS always has randomness");
    request
        .header(CONNECTION, "upgrade")
        .header(UPGRADE, "websocket")
        .header(SEC_WEBSOCKET_VERSION, "13")
        .header(SEC_WEBSOCKET_KEY, base64::engine::general_purpose::STANDARD.encode(key))
        .timeout(READ_WITHIN)
}

/// The first of `addresses` to show the right certificate, or one where
/// something else answered, if that is all there was.
async fn race(addresses: &[String], tls: &Arc<rustls::ClientConfig>) -> Result<String, Option<String>> {
    let mut tries: FuturesUnordered<_> = addresses
        .iter()
        .zip(0u32..)
        .map(|(address, place)| async move {
            tokio::time::sleep(HEAD_START * place).await;
            (address, tokio::time::timeout(FIND_WITHIN, knock(address, tls)).await)
        })
        .collect();
    let mut other = None;
    while let Some((address, tried)) = tries.next().await {
        match tried {
            Ok(Ok(())) => return Ok(address.clone()),
            Ok(Err(e)) if e.get_ref().is_some_and(|e| e.is::<rustls::Error>()) => {
                other = Some(address.clone());
            }
            _ => {}
        }
    }
    Err(other)
}

/// Meet whatever is at `address`, as far as knowing it is who it should be.
async fn knock(address: &str, tls: &Arc<rustls::ClientConfig>) -> std::io::Result<()> {
    let tcp = tokio::net::TcpStream::connect(address).await?;
    // By number, which unlike a name is not said out loud. Nothing checks it.
    let name = ServerName::from(tcp.peer_addr()?.ip());
    let mut met = tokio_rustls::TlsConnector::from(tls.clone()).connect(name, tcp).await?;
    let _ = tokio::io::AsyncWriteExt::shutdown(&mut met).await;
    Ok(())
}

/// What `GET /v1/host` says, where it says it as a Geode does. An address it
/// had before stays, after the ones it has now: it does not always know the one
/// it has outside.
fn update(computer: &mut Computer, host: &Value) {
    computer.removed = false;
    if let Some(name) = host["name"].as_str().map(a_line_of).filter(|name| !name.is_empty()) {
        computer.name = name;
    }
    let now = host["addresses"].as_array().into_iter().flatten();
    let mut addresses: Vec<String> = now
        .filter_map(|address| link::address(address.as_str()?).ok())
        .chain(computer.addresses.drain(..))
        .collect();
    let mut seen = std::collections::HashSet::new();
    addresses.retain(|address| seen.insert(address.clone()));
    addresses.truncate(MAX_ADDRESSES);
    computer.addresses = addresses;
}

/// A path of the API, and nothing that would turn into another one on its way.
fn route(path: &str) -> Result<&str> {
    let plain = path.starts_with("/v1/")
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"/-._~%!*'()".contains(&b));
    // `..` and what else an address is tidied of.
    let stays = || url::Url::parse(&format!("https://a{path}")).is_ok_and(|url| url.path() == path);
    if plain && stays() {
        Ok(path)
    } else {
        Err(Error::msg("that is not something a computer can be asked"))
    }
}

/// What a computer answered, or its reason for refusing, which is written for
/// the person who runs it. That is who is reading.
async fn answered(name: &str, answer: reqwest::Response) -> Result<Value, Trouble> {
    let status = answer.status();
    if status == StatusCode::UNAUTHORIZED {
        return Err(not_let_in(name));
    }
    let held = held(answer)
        .await
        .map_err(|why| Trouble::passing(format!("{name} did not finish answering: {why}")))?;
    if status.is_success() && held.is_empty() {
        return Ok(Value::Null);
    }
    let said = serde_json::from_slice::<Value>(&held);
    let error = match said {
        Ok(said) if status.is_success() => return Ok(said),
        Ok(said) => said["error"].as_str().map(a_line_of).filter(|error| !error.is_empty()),
        Err(_) => None,
    };
    Err(Trouble::passing(match error {
        // What it says of a route it has never heard of.
        Some(error) if status == StatusCode::NOT_FOUND && error == "not found" => {
            format!("{name} has an older Geode that cannot do this. Update Geode there.")
        }
        Some(error) => error,
        None => format!("{name} answered with something Geode cannot read ({status})."),
    }))
}

async fn held(mut answer: reqwest::Response) -> Result<Vec<u8>, String> {
    let mut held = Vec::new();
    while let Some(chunk) = answer.chunk().await.map_err(|_| "the connection was lost".to_string())? {
        if held.len() + chunk.len() > MAX_ANSWER {
            return Err(format!("it is longer than {} MB", MAX_ANSWER / (1024 * 1024)));
        }
        held.extend_from_slice(&chunk);
    }
    Ok(held)
}

fn a_line_of(said: &str) -> String {
    let line = said.trim().lines().next().unwrap_or_default();
    line.chars().take(MAX_SAID).collect()
}

/// Not for good: it looks the same while somebody turns this off over there and
/// on again, and it ends when the two are paired again.
fn not_let_in(name: &str) -> Trouble {
    Trouble::passing(format!(
        "This device was removed on {name}. Pair it again there to get back in."
    ))
}

fn out_of_reach(name: &str, addresses: &[String], other: Option<String>) -> String {
    let at_home = |address: &String| {
        address.parse::<std::net::SocketAddrV4>().is_ok_and(|address| address.ip().is_private())
    };
    match other {
        Some(other) => format!(
            "{name} did not answer. Something else did, at {other}, and was told nothing. If Geode \
             was set up again on it, pair the two again."
        ),
        None if addresses.iter().all(at_home) => format!(
            "{name} did not answer, and this device only knows its address at home. It has to be \
             on, with Geode open."
        ),
        None => format!("{name} did not answer. It has to be on, with Geode open."),
    }
}


#[cfg(test)]
mod tests {
    //! All on loopback, with their data in scratch directories.

    use std::convert::Infallible;
    use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

    use http_body_util::{BodyExt, Full};
    use hyper::body::Bytes;
    use hyper::service::service_fn;
    use hyper_util::rt::TokioIo;
    use rustls::pki_types::{CertificateDer, UnixTime};
    use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
    use rustls::{CertificateError, DigitallySignedStruct, DistinguishedName, SignatureScheme};
    use tokio::net::TcpListener;

    use crate::events::Recorder;
    use crate::manage::door::Change;
    use crate::manage::door::tests::{managed, Managed, PASSWORD};
    use crate::manage::PAIRING_LASTS;
    use crate::paths::Scratch;

    use super::*;

    const NAME: &str = "Cody's PC";

    /// Asks for a certificate, and takes any while the door is open.
    #[derive(Debug, Default)]
    struct Door {
        shut: AtomicBool,
        /// How many devices have said who they are.
        met: AtomicUsize,
    }

    impl ClientCertVerifier for Door {
        fn root_hint_subjects(&self) -> &[DistinguishedName] {
            &[]
        }

        fn verify_client_cert(
            &self,
            _: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: UnixTime,
        ) -> Result<ClientCertVerified, rustls::Error> {
            self.met.fetch_add(1, Ordering::SeqCst);
            if self.shut.load(Ordering::SeqCst) {
                return Err(CertificateError::ApplicationVerificationFailure.into());
            }
            Ok(ClientCertVerified::assertion())
        }

        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            unreachable!("only TLS 1.3 is spoken")
        }

        fn verify_tls13_signature(
            &self,
            message: &[u8],
            cert: &CertificateDer<'_>,
            dss: &DigitallySignedStruct,
        ) -> Result<rustls::client::danger::HandshakeSignatureValid, rustls::Error> {
            let algs = rustls::crypto::ring::default_provider().signature_verification_algorithms;
            rustls::crypto::verify_tls13_signature(message, cert, dss, &algs)
        }

        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            rustls::crypto::ring::default_provider()
                .signature_verification_algorithms
                .supported_schemes()
        }
    }

    /// Something that listens like a computer does and answers what it is told.
    struct Fake {
        address: String,
        pin: Pin,
        door: Arc<Door>,
        /// Every request, as `METHOD path body`.
        heard: Arc<Mutex<Vec<String>>>,
        _keys: Scratch,
    }

    impl Fake {
        fn heard(&self) -> Vec<String> {
            self.heard.lock().unwrap().clone()
        }
    }

    async fn fake(answers: fn(&str) -> (u16, String)) -> Fake {
        let keys = Scratch::new("manage-fake");
        let identity = Identity::load_or_create(&keys.paths).await.unwrap();
        let door = Arc::new(Door::default());
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let tls = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .unwrap()
            .with_client_cert_verifier(door.clone())
            .with_single_cert(
                vec![CertificateDer::from(identity.cert_der.clone())],
                rustls::pki_types::PrivateKeyDer::Pkcs8(identity.key_der.clone().into()),
            )
            .unwrap();
        let tls = tokio_rustls::TlsAcceptor::from(Arc::new(tls));
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let heard: Arc<Mutex<Vec<String>>> = Default::default();
        let hearing = heard.clone();
        tokio::spawn(async move {
            while let Ok((tcp, _)) = listener.accept().await {
                let (tls, hearing) = (tls.clone(), hearing.clone());
                tokio::spawn(async move {
                    let Ok(met) = tls.accept(tcp).await else { return };
                    let service = service_fn(move |request: hyper::Request<hyper::body::Incoming>| {
                        let hearing = hearing.clone();
                        async move {
                            let asked = format!("{} {}", request.method(), request.uri().path());
                            let (status, said) = answers(&asked);
                            let body = request.into_body().collect().await.unwrap().to_bytes();
                            let body = String::from_utf8_lossy(&body);
                            hearing.lock().unwrap().push(format!("{asked} {body}").trim().to_string());
                            let mut answer = hyper::Response::new(Full::new(Bytes::from(said)));
                            *answer.status_mut() = hyper::StatusCode::from_u16(status).unwrap();
                            Ok::<_, Infallible>(answer)
                        }
                    });
                    let _ = hyper::server::conn::http1::Builder::new()
                        .serve_connection(TokioIo::new(met), service)
                        .await;
                });
            }
        });
        Fake {
            address,
            pin: identity.pin(),
            door,
            heard,
            _keys: keys,
        }
    }

    fn plain(asked: &str) -> (u16, String) {
        match asked {
            "GET /v1/host" => (
                200,
                json!({ "name": NAME, "version": "9", "addresses": ["192.168.1.20:25591", "nonsense"] })
                    .to_string(),
            ),
            "GET /v1/servers" => (200, "[]".into()),
            "POST /v1/pair" => (200, json!({ "id": "x", "name": NAME }).to_string()),
            "POST /v1/servers/a/start" => (400, json!({ "error": "this server has no jar yet" }).to_string()),
            "GET /v1/servers/a/players" => (200, "x".repeat(MAX_ANSWER + 1)),
            _ => (404, json!({ "error": "not found" }).to_string()),
        }
    }

    /// A device that knows one computer, at `addresses`.
    async fn knowing(scratch: &Scratch, pin: Pin, addresses: &[&str]) -> Computers {
        let computers = Computers::new(scratch.paths.clone(), None);
        let known = Known {
            computers: vec![Computer {
                id: "pc".into(),
                name: NAME.into(),
                addresses: addresses.iter().map(|address| address.to_string()).collect(),
                pin,
                removed: false,
            }],
        };
        computers.save(&known).await.unwrap();
        computers
    }

    async fn refusal(computers: &Computers, method: &str, path: &str) -> String {
        computers.ask("pc", method, path, None).await.unwrap_err().to_string()
    }

    #[tokio::test]
    async fn a_computer_with_the_wrong_certificate_is_told_nothing() {
        let (scratch, impostor) = (Scratch::new("manage-client"), fake(plain).await);
        let computers = knowing(&scratch, Pin([7; 32]), &[&impostor.address]).await;

        let said = refusal(&computers, "GET", "/v1/servers").await;
        assert!(said.contains(&impostor.address) && said.contains("told nothing"), "{said}");
        assert!(impostor.heard().is_empty());
        assert_eq!(impostor.door.met.load(Ordering::SeqCst), 0, "it was shown who this device is");

        let link = PairLink {
            addresses: vec![impostor.address.clone()],
            pin: Pin([7; 32]),
            code: link::PairCode::generate(),
        };
        computers.add(&link.to_url(), "a password", "Laptop").await.unwrap_err();
        assert!(impostor.heard().is_empty());
    }

    #[tokio::test]
    async fn an_address_that_is_dead_or_silent_is_passed_over_and_new_ones_are_learnt() {
        let (scratch, pc) = (Scratch::new("manage-client"), fake(plain).await);
        // Nobody listens at one, and one lets a caller in and says nothing.
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap().local_addr().unwrap().to_string();
        let silent = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let silent_at = silent.local_addr().unwrap().to_string();
        let computers = knowing(&scratch, pc.pin, &[&dead, &silent_at, &pc.address]).await;

        let began = Instant::now();
        assert_eq!(computers.ask("pc", "GET", "/v1/servers", None).await.unwrap(), json!([]));
        assert!(began.elapsed() < FIND_WITHIN, "it waited for the silent one");
        // Found once, and asked where else it is once.
        computers.ask("pc", "GET", "/v1/servers", None).await.unwrap();
        assert_eq!(pc.heard(), ["GET /v1/host", "GET /v1/servers", "GET /v1/servers"]);
        assert_eq!(
            computers.known().await.unwrap().computers[0].addresses,
            ["192.168.1.20:25591", &dead, &silent_at, &pc.address]
        );
    }

    #[tokio::test]
    async fn a_removed_device_is_told_so_and_can_come_back() {
        let (scratch, pc) = (Scratch::new("manage-client"), fake(plain).await);
        let computers = knowing(&scratch, pc.pin, &[&pc.address]).await;
        let removed = || async { computers.list().await.unwrap()[0].removed };

        pc.door.shut.store(true, Ordering::SeqCst);
        for method in ["GET", "POST"] {
            let said = refusal(&computers, method, "/v1/servers").await;
            assert!(said.contains("removed on Cody's PC"), "{said}");
        }
        assert!(removed().await);
        assert!(pc.heard().is_empty());

        pc.door.shut.store(false, Ordering::SeqCst);
        computers.ask("pc", "GET", "/v1/servers", None).await.unwrap();
        assert!(!removed().await);
    }

    #[tokio::test]
    async fn an_answer_is_bounded_and_a_refusal_is_passed_on() {
        let (scratch, pc) = (Scratch::new("manage-client"), fake(plain).await);
        let computers = knowing(&scratch, pc.pin, &[&pc.address]).await;

        let said = refusal(&computers, "GET", "/v1/servers/a/players").await;
        assert!(said.contains("longer than 32 MB"), "{said}");
        let said = refusal(&computers, "POST", "/v1/servers/a/start").await;
        assert_eq!(said, "this server has no jar yet");
        let said = refusal(&computers, "GET", "/v1/something-newer").await;
        assert!(said.contains("Cody's PC has an older Geode"), "{said}");
    }

    #[test]
    fn only_a_route_of_the_api_can_be_asked() {
        for good in ["/v1/host", "/v1/servers/a-b/backups/2026-12-28%20a.zip/restore"] {
            assert_eq!(route(good).unwrap(), good);
        }
        for bad in [
            "",
            "/health",
            "v1/host",
            "https://example.com/v1/host",
            "/v1/../health",
            "/v1/servers/%2e%2e/host",
            "/v1/servers?a=b",
            "/v1/servers#a",
            "/v1/servers\r\nx: y",
            "/v1/servers/a b",
        ] {
            assert!(route(bad).is_err(), "took {bad:?}");
        }
    }

    #[tokio::test]
    async fn pairing_keeps_the_computer_and_not_the_password() {
        let (scratch, pc) = (Scratch::new("manage-client"), fake(plain).await);
        let computers = Computers::new(scratch.paths.clone(), None);
        let link = PairLink {
            addresses: vec![pc.address.clone()],
            pin: pc.pin,
            code: link::PairCode::generate(),
        };
        let added = computers.add(&link.to_url(), "a long password", " Laptop ").await.unwrap();
        assert_eq!((added.name.as_str(), added.removed), (NAME, false));
        let heard = pc.heard().remove(0);
        let sent: Value = serde_json::from_str(heard.strip_prefix("POST /v1/pair ").unwrap()).unwrap();
        assert_eq!(
            sent,
            json!({
                "code": link.code.to_hex(),
                "password": "a long password",
                "name": "Laptop",
                "kind": "computer",
            })
        );

        // The same computer again is the same row.
        assert_eq!(computers.add(&link.to_url(), "a long password", "Laptop").await.unwrap().id, added.id);
        assert_eq!(computers.list().await.unwrap(), std::slice::from_ref(&added));
        let file = scratch.paths.computers_file();
        let written = std::fs::read_to_string(&file).unwrap();
        assert!(!written.contains("a long password") && !written.contains(&link.code.to_hex()));
        #[cfg(unix)]
        for private in [file, scratch.paths.computers_dir().join("identity.key")] {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&private).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600, "{}", private.display());
        }

        computers.forget(&added.id).await.unwrap();
        assert!(computers.list().await.unwrap().is_empty());
    }

    // And against the real other end: a listener with a door in it.

    async fn link_to(pc: &Managed) -> PairLink {
        PairLink {
            addresses: vec![pc.at().to_string()],
            pin: Identity::for_managing(&pc.scratch.paths).await.unwrap().pin(),
            code: pc.door.open_window(PAIRING_LASTS),
        }
    }

    /// The console messages passed on so far: their topic and what was in them.
    fn passed_on(events: &Recorder) -> Vec<(String, Value)> {
        let mut passed = Vec::new();
        for (topic, event) in events.events() {
            assert_eq!(topic, CONSOLE);
            passed.push((event["topic"].as_str().unwrap().to_string(), event["payload"].clone()));
        }
        passed
    }

    async fn until(events: &Recorder, what: &str, seen: impl Fn(&[(String, Value)]) -> bool) {
        for _ in 0..1000 {
            if seen(&passed_on(events)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("never saw {what}: {:?}", passed_on(events));
    }

    /// How often the console was reached.
    fn opened(passed: &[(String, Value)]) -> usize {
        passed.iter().filter(|(topic, state)| topic == CONSOLE_STATE && state["open"] == true).count()
    }

    fn heard(line: &'static str) -> impl Fn(&[(String, Value)]) -> bool {
        move |passed| {
            passed.iter().any(|(topic, said)| topic == "geode://server-log" && said["line"] == line)
        }
    }

    fn say(pc: &Managed, server: &str, line: &str) {
        let line = json!({ "serverId": server, "line": line, "stderr": false });
        pc.host.sink.emit("geode://server-log", line);
    }

    async fn with_servers(pc: &Managed, names: &[&str]) {
        for name in names {
            crate::server::create(
                &pc.scratch.paths,
                name.to_string(),
                crate::server::ServerKind::Paper,
                "1.21.1".into(),
            )
            .await
            .unwrap();
        }
    }

    #[tokio::test]
    async fn a_device_pairs_with_a_real_computer_and_runs_its_servers() {
        let (scratch, pc) = (Scratch::new("manage-client"), managed("manage-client-pc").await);
        let computers = Computers::new(scratch.paths.clone(), None);

        let link = link_to(&pc).await.to_url();
        let said = computers.add(&link, "not the password", "Laptop").await.unwrap_err().to_string();
        assert!(said.contains("Check the password"), "{said}");
        pc.door.close_window();
        let said = computers.add(&link, PASSWORD, "Laptop").await.unwrap_err().to_string();
        assert!(said.contains("run out"), "{said}");
        assert!(computers.list().await.unwrap().is_empty());

        let added = computers.add(&link_to(&pc).await.to_url(), PASSWORD, "Laptop").await.unwrap();
        let ask = |method: &'static str, path: &'static str, body| {
            let (computers, id) = (&computers, added.id.as_str());
            async move { computers.ask(id, method, path, body).await }
        };
        // Learnt on the way to the first answer.
        pc.door.reached_at(vec!["10.0.0.5:25591".into(), pc.at().to_string()]);
        let new = json!({ "name": "Survival", "kind": "paper", "mcVersion": "nonsense/" });
        let said = ask("POST", "/v1/servers", Some(new)).await.unwrap_err().to_string();
        assert!(said.contains("is not a Minecraft version"), "{said}");
        assert_eq!(
            computers.known().await.unwrap().computers[0].addresses,
            ["10.0.0.5:25591", &pc.at().to_string()]
        );

        with_servers(&pc, &["Survival"]).await;
        let servers = ask("GET", "/v1/servers", None).await.unwrap();
        assert_eq!(servers[0]["id"], "survival");
        let motd = json!({ "key": "motd", "value": "Hello" });
        ask("PUT", "/v1/servers/survival/properties", Some(json!([motd]))).await.unwrap();
        let read = ask("GET", "/v1/servers/survival/properties", None).await.unwrap();
        assert!(read.as_array().unwrap().contains(&motd), "{read}");

        // Forgotten here and still on the list there, it can pair again.
        computers.forget(&added.id).await.unwrap();
        computers.add(&link_to(&pc).await.to_url(), PASSWORD, "Laptop").await.unwrap();
        assert_eq!(pc.door.kept().devices.len(), 1);
    }

    #[tokio::test]
    async fn a_console_is_followed_and_found_again() {
        let (scratch, pc) = (Scratch::new("manage-client"), managed("manage-client-pc").await);
        let events = Arc::new(Recorder::default());
        let computers = Computers::new(scratch.paths.clone(), Some(events.clone()));
        let added = computers.add(&link_to(&pc).await.to_url(), PASSWORD, "Laptop").await.unwrap();
        with_servers(&pc, &["Survival", "Other"]).await;

        computers.open_console(&added.id, "survival").unwrap();
        until(&events, "it open", |passed| opened(passed) == 1).await;
        say(&pc, "other", "not for this console");
        say(&pc, "survival", "Done!");
        until(&events, "the line", heard("Done!")).await;
        assert!(!heard("not for this console")(&passed_on(&events)));

        // Somebody turns it off over there, and on again.
        let turned = |on| pc.door.set(Change { enabled: Some(on), ..Default::default() });
        turned(false).await.unwrap();
        until(&events, "it lost", |passed| {
            passed.iter().any(|(topic, state)| topic == CONSOLE_STATE && state["open"] == false)
        })
        .await;
        turned(true).await.unwrap();
        until(&events, "it open again", |passed| opened(passed) == 2).await;
        assert!(!computers.list().await.unwrap()[0].removed);
        say(&pc, "survival", "Back!");
        until(&events, "the line after", heard("Back!")).await;

        computers.close_console(&added.id, "survival");
        tokio::time::sleep(Duration::from_millis(50)).await;
        say(&pc, "survival", "to nobody");
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(!heard("to nobody")(&passed_on(&events)));
    }

    #[tokio::test]
    async fn a_removed_device_loses_its_console_and_is_told_why_until_it_pairs_again() {
        let (scratch, pc) = (Scratch::new("manage-client"), managed("manage-client-pc").await);
        let events = Arc::new(Recorder::default());
        let computers = Computers::new(scratch.paths.clone(), Some(events.clone()));
        let added = computers.add(&link_to(&pc).await.to_url(), PASSWORD, "Laptop").await.unwrap();
        with_servers(&pc, &["Survival"]).await;
        computers.open_console(&added.id, "survival").unwrap();
        until(&events, "it open", |passed| opened(passed) == 1).await;

        let device = pc.door.kept().devices[0].id.clone();
        pc.door.remove(&device).await.unwrap();
        until(&events, "why it ended", |passed| {
            passed.last().unwrap().1["problem"].as_str().is_some_and(|why| why.contains("removed on"))
        })
        .await;
        assert!(computers.list().await.unwrap()[0].removed);
        let stop = computers.ask(&added.id, "POST", "/v1/servers/survival/stop", None).await;
        assert!(stop.unwrap_err().to_string().contains("removed on"));
        // Also while somebody is adding another device, when it is let in as
        // far as the 401.
        let link = link_to(&pc).await.to_url();
        let list = computers.ask(&added.id, "GET", "/v1/servers", None).await;
        assert!(list.unwrap_err().to_string().contains("removed on"));

        let again = computers.add(&link, PASSWORD, "Laptop").await.unwrap();
        assert_eq!((&again.id, again.removed), (&added.id, false));
        computers.ask(&added.id, "GET", "/v1/servers", None).await.unwrap();
        until(&events, "it open again", |passed| opened(passed) == 2).await;

        // A server that is not there is not looked for twice.
        computers.open_console(&added.id, "gone").unwrap();
        until(&events, "why not", |passed| {
            passed.last().unwrap().1["problem"].as_str().is_some_and(|why| why.contains("gone"))
        })
        .await;
        let so_far = passed_on(&events).len();
        tokio::time::sleep(FIRST_WAIT * 2).await;
        assert_eq!(passed_on(&events).len(), so_far);
    }

    /// A `geoded` host is run from here the way a paired computer is, with its
    /// token and nothing else.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_hosts_servers_are_run_like_a_paired_computers() {
        use crate::daemon::serve::tests::{host, started_over, TOKEN};

        let (scratch, there) = (Scratch::new("manage-client"), Scratch::new("manage-client-host"));
        let identity = Identity::for_host(&there.paths).await.unwrap();
        let geoded = host(&there);
        let listening = started_over(geoded.clone(), Some(identity.server_config().unwrap())).await;
        let address = format!("{} {}", listening.local_addr, identity.pin().to_hex());
        let add = |token: String| {
            remote::add(&scratch.paths, "The cupboard".into(), address.clone(), token)
        };
        add(TOKEN.into()).await.unwrap();

        let events = Arc::new(Recorder::default());
        let computers = Computers::new(scratch.paths.clone(), Some(events.clone()));
        let listed = computers.list().await.unwrap();
        assert_eq!((listed[0].name.as_str(), listed[0].host), ("The cupboard", true));
        // Instances are kept the same with a Geode somebody plays in.
        assert!(computers.paired().await.unwrap().is_empty());

        let id = listed[0].id.as_str();
        let ask = |method: &'static str, path: &'static str, body| computers.ask(id, method, path, body);
        crate::server::create(
            &there.paths,
            "Survival".into(),
            crate::server::ServerKind::Paper,
            "1.21.1".into(),
        )
        .await
        .unwrap();
        let servers = ask("GET", "/v1/servers", None).await.unwrap();
        assert_eq!((&servers[0]["id"], &servers[0]["needsEula"]), (&json!("survival"), &json!(true)));
        let more = json!({ "settings": { "memoryMb": 3072, "startWithHost": true } });
        let after = ask("PATCH", "/v1/servers/survival", Some(more)).await.unwrap();
        assert_eq!(after["settings"]["memoryMb"], 3072);
        // Why not, in the host's own words.
        let said = ask("POST", "/v1/servers/survival/start", None).await.unwrap_err().to_string();
        assert!(said.contains("no jar yet"), "{said}");

        computers.open_console(id, "survival").unwrap();
        until(&events, "it open", |passed| opened(passed) == 1).await;
        let line = json!({ "serverId": "survival", "line": "Done!", "stderr": false });
        geoded.sink.emit("geode://server-log", line);
        until(&events, "the line", heard("Done!")).await;

        // The token was changed over there.
        add(format!("{TOKEN}-not")).await.unwrap();
        let said = ask("GET", "/v1/servers", None).await.unwrap_err().to_string();
        assert!(said.contains("did not accept the token"), "{said}");

        computers.forget(id).await.unwrap();
        assert!(computers.list().await.unwrap().is_empty());
        assert!(Hosts::load(&scratch.paths).await.unwrap().hosts.is_empty());
        listening.stop().await;
    }
}
