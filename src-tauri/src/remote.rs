//! The `geoded` hosts this copy of Geode can reach, and how it talks to them.
//!
//! Not to be confused with [`crate::share::host`], which is the listener
//! *players* reach to download a server's pack. This is the other direction and
//! the other audience: the admin's own machine in a cupboard or on a rented
//! box, running [`crate::daemon`], reached over its management port with the
//! token that machine was given. One token per host, held by whoever
//! administers it, which is the whole of its access control — `daemon/token.rs`
//! says why that is the shape.
//!
//! # The address, and what crosses it
//!
//! Everything goes over TLS, so an address typed here without a scheme is
//! `https://`, and who is on the other end is settled when a host is added,
//! before it has been sent anything ([`add`]):
//!
//! * A public certificate authority vouches for it, by the list of them built
//!   into Geode. That is a proxy with a certificate of its own, which it
//!   renews, so what is held to from then on is the authority and not the one
//!   certificate.
//! * Otherwise it is `geoded` itself, with a certificate it made. The person
//!   compares its fingerprint with the one the host printed when it started,
//!   or pastes that after the address and Geode compares it. From then on that
//!   certificate is the only one accepted, by the same check a shared pack's
//!   link gets ([`crate::share::trust`]).
//!
//! `http://` is for this same computer only, which is what the near end of an
//! SSH tunnel looks like. To anywhere else it would carry the token in the
//! clear, so [`base`] refuses it.
//!
//! # The token
//!
//! Kept in `hosts.json` beside `accounts.json`, written
//! through the same owner-only helper, and never sent across the IPC boundary:
//! [`HostView`] has no token field at all, which is what every command here
//! returns. Whoever holds a host's token can do everything on that host,
//! which is `daemon/token.rs`'s decision rather than this module's, and the
//! panel says so rather than implying otherwise.

use futures::TryStreamExt;
use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::net::Progress;
use crate::paths::Paths;
use crate::server::transfer::{self, Arrived, Measure, Mode};
use crate::server::ServerKind;
use crate::share::link::Pin;
use crate::share::trust::{Trust, TrustedClient};

/// How long a management request may take to reach a host, and how long it may
/// go quiet mid-answer before Geode gives up on it.
///
/// There is deliberately no deadline on a request as a whole: a 10 GB world up
/// a domestic uplink takes as long as it takes, and the person watching can
/// cancel it at any point. What a stalled socket is caught by is the read
/// timeout, which is about a connection that has stopped saying anything rather
/// than about one that is merely slow.
const CONNECT_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(15);
const READ_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(120);

/// The most of one answer Geode will hold in memory.
///
/// A listing carries every server's whole record, so each mod on each of them
/// is a few hundred bytes of it: this is room for a hundred servers of five
/// hundred mods. It is here because nothing else bounds an answer. There is no
/// deadline on one, for the reason above, and what arrives may be compressed,
/// so a few megabytes from a host could be gigabytes by the time they were
/// read.
///
/// A server on its way here is not held to this, because it is not held at
/// all: it goes to the disk as it lands, against
/// [`transfer::MAX_BUNDLE_BYTES`].
const MAX_ANSWER: usize = 32 * 1024 * 1024;

/// The most of a host's own words that reaches the screen.
const MAX_SAID: usize = 500;

/// A host, as `hosts.json` holds it.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Host {
    pub id: String,
    /// What the admin calls it. Nothing is derived from it.
    pub name: String,
    /// Normalised by [`base`] when it was added, so everything here can join
    /// a path onto it without thinking about it again.
    pub address: String,
    pub token: String,
    /// The one certificate accepted from it. `None` when public certificate
    /// authorities vouch for whatever it shows, or for this same computer over
    /// `http://`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pin: Option<Pin>,
}

/// A host as the frontend sees it: everything but the token.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostView {
    pub id: String,
    pub name: String,
    pub address: String,
}

impl Host {
    fn view(&self) -> HostView {
        HostView {
            id: self.id.clone(),
            name: self.name.clone(),
            address: self.address.clone(),
        }
    }
}

/// What `hosts.json` holds.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Hosts {
    pub hosts: Vec<Host>,
}

impl Hosts {
    pub async fn load(paths: &Paths) -> Result<Self> {
        match tokio::fs::read(paths.hosts_file()).await {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| Error::json("hosts.json", e)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    async fn save(&self, paths: &Paths) -> Result<()> {
        tokio::fs::create_dir_all(&paths.root).await?;
        crate::auth::store::write_private(
            &paths.hosts_file(),
            &serde_json::to_vec_pretty(self)?,
        )
        .await
    }

    pub fn views(&self) -> Vec<HostView> {
        self.hosts.iter().map(Host::view).collect()
    }

    pub fn get(&self, id: &str) -> Result<&Host> {
        self.hosts
            .iter()
            .find(|host| host.id == id)
            .ok_or_else(|| Error::msg("that host is no longer in your list — add it again"))
    }
}

/// What came of adding a host.
#[derive(Debug, Serialize)]
#[serde(tag = "kind", rename_all = "camelCase")]
pub enum Added {
    Saved { hosts: Vec<HostView> },
    /// Nothing was saved. Nobody vouches for the certificate it showed, so the
    /// person has to say it is the right one, which they do by adding the host
    /// again with this after its address.
    Unproven { fingerprint: Pin },
}

/// Remember a host, with the token it answers to.
///
/// It has to answer now, so that who it is can be settled first. The token is
/// not part of that, and is not sent.
pub async fn add(paths: &Paths, name: String, address: String, token: String) -> Result<Added> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(Error::msg("give the host a name, so you can tell it apart later"));
    }
    let (address, pasted) = split_fingerprint(&address)?;
    let address = base(address)?;
    let token = token.trim().to_string();
    // The same floor the host itself holds its token to. Checked here as well
    // so a typo is caught where it can be corrected, rather than as a uniform
    // 401 from a host that will not say what was wrong.
    if token.len() < crate::daemon::token::MIN_LENGTH {
        return Err(Error::msg(format!(
            "that token is too short — a host's token is at least {} characters, the one \
             its compose file was given",
            crate::daemon::token::MIN_LENGTH
        )));
    }

    let mut hosts = Hosts::load(paths).await?;
    let existing = hosts.hosts.iter().position(|host| host.address == address);
    let mut host = Host {
        id: match existing {
            Some(at) => hosts.hosts[at].id.clone(),
            None => uuid::Uuid::new_v4().to_string(),
        },
        name,
        address,
        token,
        pin: existing.and_then(|at| hosts.hosts[at].pin),
    };
    host.pin = match meet(&host, pasted).await? {
        Met::Known(pin) => pin,
        Met::Unproven(fingerprint) => return Ok(Added::Unproven { fingerprint }),
    };
    match existing {
        // The same machine, said again. Replacing it is what somebody pasting
        // a rotated token means, and a second row for one host would leave
        // them guessing which of the two to pick.
        Some(at) => hosts.hosts[at] = host,
        None => hosts.hosts.push(host),
    }
    hosts.save(paths).await?;
    Ok(Added::Saved { hosts: hosts.views() })
}

/// Who a host turned out to be.
enum Met {
    /// And what to hold it to from now on: see [`Host::pin`].
    Known(Option<Pin>),
    Unproven(Pin),
}

/// Meet a host for the first time, or again if it has a pin already, without
/// sending it the token.
async fn meet(host: &Host, pasted: Option<Pin>) -> Result<Met> {
    let hello = |client: reqwest::Client| async move {
        client.get(format!("{}/health", host.address)).send().await
    };
    if host.address.starts_with("http://") {
        if pasted.is_some() {
            return Err(Error::msg(
                "Leave out http:// or the fingerprint. Over http:// there is no certificate to \
                 check it against.",
            ));
        }
        hello(client(host)?).await.map_err(|e| unreachable(host, e))?;
        return Ok(Met::Known(None));
    }

    let anybody = TrustedClient::over(builder(), Trust::FirstUse)?;
    hello(anybody.client.clone()).await.map_err(|e| unreachable(host, e))?;
    let shown = anybody
        .seen_pin()
        .ok_or_else(|| Error::msg(format!("{} showed no certificate", host.address)))?;
    // The person has said this is the right one, now or the last time.
    if pasted.or(host.pin) == Some(shown) {
        return Ok(Met::Known(Some(shown)));
    }
    if pasted.is_some() {
        return Err(Error::msg(format!(
            "Check the fingerprint against what the host printed when it last started. {} shows \
             a certificate with a different one, so it was not sent the token. If what you \
             pasted is right, another machine may be answering in its place.",
            host.address
        )));
    }
    let vouched = TrustedClient::over(builder(), Trust::Domain)?;
    match hello(vouched.client).await {
        Ok(_) => Ok(Met::Known(None)),
        Err(e) => match cause(&e) {
            Some(rustls::Error::InvalidCertificate(why)) if refused_because(why).is_none() => {
                Ok(Met::Unproven(shown))
            }
            _ => Err(unreachable(host, e)),
        },
    }
}

/// Forget a host. The servers on it are untouched; this is only this machine's
/// note of how to reach it.
pub async fn forget(paths: &Paths, id: &str) -> Result<Vec<HostView>> {
    let mut hosts = Hosts::load(paths).await?;
    hosts.hosts.retain(|host| host.id != id);
    hosts.save(paths).await?;
    Ok(hosts.views())
}

/// The address, and the fingerprint if one was pasted after it.
fn split_fingerprint(typed: &str) -> Result<(&str, Option<Pin>)> {
    let Some((address, last)) = typed.trim().rsplit_once(char::is_whitespace) else {
        return Ok((typed, None));
    };
    match Pin::from_hex(last) {
        Some(pin) => Ok((address, Some(pin))),
        None => Err(Error::msg(format!(
            "'{last}' is not a fingerprint — it is the 64 letters and digits the host prints when \
             it starts"
        ))),
    }
}

/// What the admin typed, as something a path can be joined onto.
///
/// A bare `box.example:9090` is `https://box.example:9090`, because that is what
/// `geoded` serves. `http://` is refused unless it names this same computer:
/// anywhere else, the token would cross the network for anybody on the way to
/// read. Anything with a path, a query or credentials in it is
/// refused rather than quietly trimmed: a host is an origin, and an address
/// that looked like it pointed somewhere specific but did not would be a
/// confusing thing to have accepted.
pub fn base(address: &str) -> Result<String> {
    let typed = address.trim().trim_end_matches('/');
    if typed.is_empty() {
        return Err(Error::msg("give the host's address, like box.example:9090"));
    }
    let with_scheme = if typed.contains("://") {
        typed.to_string()
    } else {
        format!("https://{typed}")
    };
    let url = url::Url::parse(&with_scheme)
        .map_err(|_| unreachable_address(address))?;
    if !matches!(url.scheme(), "http" | "https") {
        return Err(Error::msg(format!(
            "'{address}' is not an address Geode can reach — a host is https://"
        )));
    }
    let Some(host) = url.host_str() else {
        return Err(unreachable_address(address));
    };
    if !url.path().is_empty() && url.path() != "/" {
        return Err(Error::msg(format!(
            "give the host's address only, without a path — '{}' rather than '{address}'",
            format_args!("{}://{host}", url.scheme())
        )));
    }
    if url.query().is_some() || !url.username().is_empty() {
        return Err(unreachable_address(address));
    }
    let this_computer = match url.host() {
        Some(url::Host::Domain(name)) => name == "localhost",
        Some(url::Host::Ipv4(ip)) => ip.is_loopback(),
        Some(url::Host::Ipv6(ip)) => ip.is_loopback(),
        None => false,
    };
    if url.scheme() == "http" && !this_computer {
        return Err(Error::msg(
            "Leave out http://. The token would cross the network where others could read it, so \
             Geode only uses that to reach this same computer.",
        ));
    }
    match url.port() {
        Some(port) => Ok(format!("{}://{host}:{port}", url.scheme())),
        None => Ok(format!("{}://{host}", url.scheme())),
    }
}

fn unreachable_address(address: &str) -> Error {
    Error::msg(format!(
        "'{address}' is not an address Geode can reach — it looks like box.example:9090"
    ))
}

/// What every client that talks to a host has in common.
///
/// A request is not followed off the address the host was added under.
/// `reqwest` takes the token off one sent on to another host or port, so all
/// that waited there was a refusal that read as a wrong token, and whatever
/// went wrong there was reported against the address here. [`refusal_or`] says
/// where it was being sent instead.
fn builder() -> reqwest::ClientBuilder {
    reqwest::Client::builder()
        .user_agent(crate::net::USER_AGENT)
        .connect_timeout(CONNECT_TIMEOUT)
        .read_timeout(READ_TIMEOUT)
        .redirect(reqwest::redirect::Policy::custom(|attempt| {
            let from = attempt.previous().last().map(url::Url::origin);
            if from == Some(attempt.url().origin()) {
                reqwest::redirect::Policy::default().redirect(attempt)
            } else {
                attempt.stop()
            }
        }))
}

/// The client for one host, and the only kind its token is sent with: one that
/// ends the connection before a request goes out unless the host is still who
/// it was when it was added.
pub(crate) fn client(host: &Host) -> Result<reqwest::Client> {
    over(host, builder())
}

/// [`client`], for a host that may say nothing for as long as something takes:
/// putting a large world back is answered when it is done. One that has gone is
/// noticed long before, by TCP.
pub(crate) fn patient_client(host: &Host) -> Result<reqwest::Client> {
    let seconds = std::time::Duration::from_secs;
    let builder = builder()
        .read_timeout(seconds(30 * 60))
        .tcp_keepalive(seconds(15))
        .tcp_keepalive_interval(seconds(5))
        .tcp_keepalive_retries(3);
    over(host, builder)
}

fn over(host: &Host, builder: reqwest::ClientBuilder) -> Result<reqwest::Client> {
    // Asked again, because `hosts.json` is a file somebody can edit.
    if base(&host.address)?.starts_with("http://") {
        // A proxy this computer is set to use is another computer.
        return Ok(builder.no_proxy().build()?);
    }
    let trust = host.pin.map_or(Trust::Domain, Trust::Pinned);
    Ok(TrustedClient::over(builder, trust)?.client)
}

/// A server on a host, as the app lists it.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RemoteServer {
    pub id: String,
    pub name: String,
    pub kind_name: String,
    pub mc_version: String,
    pub running: bool,
    pub installed: bool,
}

/// What a host's list route answers with. Only the fields the app shows; serde
/// ignores the rest, so a host a version ahead still lists.
///
/// `kind` is the word the host used rather than a [`ServerKind`], for the same
/// reason: that enum is closed, so one server of a kind added since this copy
/// was built would refuse the whole list and not its own row.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Listed {
    id: String,
    name: String,
    kind: String,
    mc_version: String,
    #[serde(default)]
    running: bool,
    #[serde(default)]
    installed: bool,
}

/// Every server on a host.
///
/// Each id is held to the shape a server id has, because this list is where
/// the ids a host supplies enter the app: a row the person picks hands its id
/// to [`pull`] and on to `transfer::receive`, which joins it onto `transfers/`
/// and `servers/`. The row shows the *name*, so nothing about an ordinary
/// looking one says what the id behind it is. Refused for the whole listing
/// rather than dropped from it: a host answering with something that cannot be
/// a server id is a host this copy of Geode cannot act on, and a row quietly
/// missing from the picker would be a server the admin could not reach and
/// could not be told why.
pub async fn servers(host: &Host) -> Result<Vec<RemoteServer>> {
    let listed: Vec<Listed> = answered(asked(host, client(host)?.get(route(host, ""))).await?)
        .await
        .map_err(|e| Error::msg(format!("{} did not answer with a list of servers: {e}", host.name)))?;
    rows(&host.name, listed)
}

/// The rows the picker shows, with every id held to the shape an id has.
///
/// Apart from the request so the check can be tested without one.
fn rows(host: &str, listed: Vec<Listed>) -> Result<Vec<RemoteServer>> {
    listed
        .into_iter()
        .map(|server| {
            if crate::daemon::api::server_id(&server.id).is_none() {
                return Err(Error::msg(format!(
                    "{host} listed a server called '{}' under a name Geode cannot use ('{}')",
                    a_line_of(&server.name),
                    a_line_of(&server.id)
                )));
            }
            Ok(RemoteServer {
                id: server.id,
                name: server.name,
                // The host's own word for a kind this copy does not know, so
                // the row is there and says what it is. [`pull`] is where it
                // stops.
                kind_name: match ServerKind::parse(&server.kind) {
                    Some(kind) => kind.display_name().to_string(),
                    None => server.kind,
                },
                mc_version: server.mc_version,
                running: server.running,
                installed: server.installed,
            })
        })
        .collect()
}

/// How big bringing one of a host's servers here would be.
pub async fn measure(host: &Host, id: &str, mode: Mode) -> Result<Measure> {
    let path = format!("{id}/transfer/size{}", query(mode));
    answered(asked(host, client(host)?.get(route(host, &path))).await?)
        .await
        .map_err(|e| Error::msg(format!("{} did not say how big {id} is: {e}", host.name)))
}

/// Send one of this machine's servers to a host.
///
/// The bundle is streamed as it is built — nothing is staged here and nothing
/// is held in memory. The host verifies every file before it answers, so a 201
/// means the server is in place there, which is the only thing that makes a
/// move's delete safe to do afterwards.
pub async fn push(
    paths: &Paths,
    host: &Host,
    id: &str,
    mode: Mode,
    progress: &Progress,
) -> Result<Arrived> {
    let measured = transfer::measure(paths, id, mode).await?;
    if measured.bytes > transfer::MAX_BUNDLE_BYTES {
        return Err(Error::msg(
            "that server is larger than a transfer may be — move its backups off it first",
        ));
    }
    progress.stage("Sending the server", measured.bytes).await;

    // What the bundle refused with, if it refuses.
    //
    // A push can fail from the inside: the bundle is the request body, and
    // `transfer::write_bundle` turning something down — a file whose length
    // moved while it was being read, a file it cannot open — reaches the
    // socket as an error in that stream. `reqwest` then fails the call in
    // words of its own about sending a request, keeping ours as the innermost
    // of four causes, and `unreachable` below prints only the outermost. So
    // the sentence is taken here, where it is still the only thing in hand,
    // and reported in place of the plumbing: it is the one part that tells the
    // person what still has the world open.
    let refused = std::sync::Arc::new(std::sync::Mutex::new(None::<String>));
    let bundle = {
        let refused = refused.clone();
        transfer::bundle(paths, id, mode, progress.clone()).inspect_err(move |e| {
            if let Ok(mut refused) = refused.lock() {
                *refused = Some(e.to_string());
            }
        })
    };
    let sent = client(host)?
        // The mode is in the query for the host's sake, not for the route's: a
        // bundle says nothing about which it is, and the receiving side has to
        // know to hold a copy to "no sharing at all" rather than take the
        // sender's word for it. See `transfer::carried`.
        .post(route(host, &format!("{id}/transfer{}", query(mode))))
        .header(reqwest::header::AUTHORIZATION, format!("Bearer {}", host.token))
        .header(reqwest::header::CONTENT_TYPE, "application/x-tar")
        .header(transfer::DECLARED_BYTES, measured.bytes.to_string())
        .body(reqwest::Body::wrap_stream(bundle))
        .send();

    let sent = crate::share::join::unless_cancelled(progress, sent).await?;
    let answer = match refusal_or(host, sent).await {
        Ok(answer) => answer,
        Err(e) => {
            let refused = refused.lock().ok().and_then(|reason| reason.clone());
            return Err(refused.map_or(e, Error::msg));
        }
    };
    answered(answer)
        .await
        .map_err(|e| Error::msg(format!("{} did not say what arrived: {e}", host.name)))
}

/// Bring one of a host's servers here.
///
/// Verified on this side by [`transfer::receive`] before anything is put in
/// place, so a failure leaves nothing here and the host's copy untouched.
pub async fn pull(
    paths: &Paths,
    host: &Host,
    id: &str,
    mode: Mode,
    progress: &Progress,
) -> Result<Arrived> {
    progress.stage("Asking the host for the server", 0).await;
    // The record in a transfer is read last, once every file has landed and
    // been verified, so a server of a kind this copy cannot run would be
    // refused after the whole world had crossed the network. Asked for first,
    // it is refused now.
    let theirs: Listed = answered(asked(host, client(host)?.get(route(host, id))).await?)
        .await
        .map_err(|e| Error::msg(format!("{} did not say what {id} is: {e}", host.name)))?;
    if ServerKind::parse(&theirs.kind).is_none() {
        return Err(Error::msg(format!(
            "Update Geode before bringing {id} here. It is a '{}' server, and this version \
             does not know how to run one.",
            a_line_of(&theirs.kind)
        )));
    }

    let path = format!("{id}/transfer{}", query(mode));
    let answer = asked(host, client(host)?.get(route(host, &path))).await?;

    // What the host said it was about to send, which is what the progress bar
    // is measured against. Counted as it lands all the same.
    let declared = answer
        .headers()
        .get(transfer::DECLARED_BYTES)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);

    let body = answer.bytes_stream();
    transfer::receive(paths, id, mode, Box::pin(body), declared, progress).await
}

/// Delete a server on a host — the second half of a move, sent only once what
/// arrived here has been verified.
pub async fn delete_server(host: &Host, id: &str) -> Result<()> {
    asked(host, client(host)?.delete(route(host, id))).await?;
    Ok(())
}

/// `{address}/v1/servers/{rest}`.
fn route(host: &Host, rest: &str) -> String {
    format!("{}/v1/servers/{}", host.address, rest.trim_start_matches('/'))
}

fn query(mode: Mode) -> &'static str {
    match mode {
        Mode::Copy => "",
        Mode::Move => "?mode=move",
    }
}

/// Send a request with the host's token, and turn anything but success into
/// something a person can read.
async fn asked(host: &Host, request: reqwest::RequestBuilder) -> Result<reqwest::Response> {
    let sent = with_token(host, request).send().await;
    refusal_or(host, sent).await
}

/// Send a request with the host's token. What comes back is the host's own
/// answer, which can still be that it refuses.
pub(crate) async fn send(
    host: &Host,
    request: reqwest::RequestBuilder,
) -> Result<reqwest::Response> {
    let_in(host, with_token(host, request).send().await)
}

fn with_token(host: &Host, request: reqwest::RequestBuilder) -> reqwest::RequestBuilder {
    request.header(reqwest::header::AUTHORIZATION, format!("Bearer {}", host.token))
}

/// Read a host's answer whole, up to [`MAX_ANSWER`], and make sense of it.
///
/// Returns why not as words rather than an [`Error`], because every caller has
/// its own sentence to put them in. Those words can quote what arrived, so
/// they are cut to a line like anything else a host says.
async fn answered<T: serde::de::DeserializeOwned>(
    mut answer: reqwest::Response,
) -> std::result::Result<T, String> {
    let mut held = Vec::new();
    // Counted as it is read, which is after it was decompressed. A length the
    // host declared would say nothing about either.
    while let Some(chunk) = answer.chunk().await.map_err(|e| e.to_string())? {
        if held.len() + chunk.len() > MAX_ANSWER {
            return Err(format!(
                "what it sent is longer than {} MB",
                MAX_ANSWER / (1024 * 1024)
            ));
        }
        held.extend_from_slice(&chunk);
    }
    serde_json::from_slice(&held).map_err(|e| a_line_of(&e.to_string()))
}

/// What a host said, as much of it as is one sentence: the first line, bounded.
///
/// Every sentence a real host answers with fits, so this only ever cuts
/// something that was not written to be read.
fn a_line_of(said: &str) -> String {
    let line = said.trim().lines().next().unwrap_or_default();
    line.chars().take(MAX_SAID).collect()
}

/// An answer from a host that took the token.
fn let_in(
    host: &Host,
    sent: std::result::Result<reqwest::Response, reqwest::Error>,
) -> Result<reqwest::Response> {
    let answer = sent.map_err(|e| unreachable(host, e))?;
    let status = answer.status();
    // A host says nothing at all about why a token was refused, by design, so
    // this is the one case where the status has to be translated rather than
    // relayed.
    if status == reqwest::StatusCode::UNAUTHORIZED {
        return Err(Error::msg(format!(
            "{} did not accept the token — paste the current one in Settings → Server hosts",
            host.name
        )));
    }
    // Off the address this host was added under, which [`client`] does not
    // follow. Not simply "use that one": a proxy with a sign-in page of its own
    // answers this way too, and that page is not the host.
    let elsewhere = answer
        .headers()
        .get(reqwest::header::LOCATION)
        .filter(|_| status.is_redirection())
        .and_then(|to| answer.url().join(to.to_str().ok()?).ok())
        .map(|to| to.origin().ascii_serialization())
        .filter(|to| *to != host.address);
    if let Some(elsewhere) = elsewhere {
        return Err(Error::msg(format!(
            "{} sends Geode on to {}, and a host's token only goes to the address it was added \
             with — if that is where the host is, add it again under that address",
            host.name,
            a_line_of(&elsewhere)
        )));
    }
    Ok(answer)
}

/// One place where a host's answer becomes this app's error.
///
/// A host's own refusals are written for the person holding its token, so they
/// are passed through rather than replaced — but said to be the host's, because
/// "stop the server before transferring it" means a different machine here than
/// it does there.
async fn refusal_or(
    host: &Host,
    sent: std::result::Result<reqwest::Response, reqwest::Error>,
) -> Result<reqwest::Response> {
    let answer = let_in(host, sent)?;
    if answer.status().is_success() {
        return Ok(answer);
    }
    let status = answer.status();
    #[derive(Deserialize)]
    struct Refusal {
        error: String,
    }
    let said = answered::<Refusal>(answer)
        .await
        .map(|refusal| a_line_of(&refusal.error))
        .ok()
        .filter(|said| !said.is_empty())
        .unwrap_or_else(|| format!("it answered {status}"));
    Err(Error::msg(format!("{}: {said}", host.name)))
}

fn unreachable(host: &Host, e: reqwest::Error) -> Error {
    // Before the question of whether anything answered, because something did:
    // `reqwest` calls a failed handshake a failure to connect, and an admin
    // told to check a port when the certificate was refused goes looking in the
    // wrong place.
    let (name, address) = (&host.name, &host.address);
    match cause(&e) {
        Some(rustls::Error::InvalidCertificate(why)) => {
            let why = refused_because(why).unwrap_or(
                "could not be traced to a public authority, as it could when you added it. If \
                 you changed it, add the host again and check its fingerprint. If you did not, \
                 the proxy in front of it may not be sending its full chain, or another machine \
                 may be answering in its place.",
            );
            return Error::msg(format!(
                "{name} answered at {address} but was not sent the token: its certificate {why}"
            ));
        }
        // The first bytes back were not TLS at all.
        Some(rustls::Error::InvalidMessage(_)) => {
            return Error::msg(format!(
                "{name} answered at {address}, but without encryption, so it was not sent the \
                 token. If GEODE_PLAIN_HTTP is on there, give the address of the proxy in front \
                 of it, or turn that off."
            ))
        }
        Some(other) => {
            return Error::msg(format!(
                "{name} answered at {address} but would not agree a secure connection: {other}"
            ))
        }
        None => {}
    }
    // And the other way round: TLS came back for plain HTTP.
    if cause(&e).is_some_and(hyper::Error::is_parse) && address.starts_with("http://") {
        return Error::msg(format!(
            "Leave out http://. {name} answered at {address}, but it encrypts, as a host does \
             unless it is told not to."
        ));
    }
    if e.is_connect() || e.is_timeout() {
        return Error::msg(format!(
            "could not reach {} at {} — check it is running, and that the port is open to this machine",
            host.name, host.address
        ));
    }
    Error::msg(format!("could not talk to {}: {e}", host.name))
}

/// What is wrong with a certificate, and what to do about it. `None` when it is
/// only that nobody Geode knows vouches for it, which is so of any that a host
/// made for itself.
///
/// In words of our own, because `rustls` has none for most of these: it prints
/// the name of the error, and the dates in the rest as seconds since 1970.
fn refused_because(why: &rustls::CertificateError) -> Option<&'static str> {
    use rustls::CertificateError::*;
    match why {
        // Not the one that was accepted, or a copy of it shown by somebody
        // without its key.
        ApplicationVerificationFailure | BadSignature => Some(
            "is not the one you accepted when you added it. If you set the host up again, add it \
             again in Settings → Server hosts and check its new fingerprint. If you did not, \
             another machine may be answering in its place.",
        ),
        Expired | ExpiredContext { .. } => Some("has expired — renew it where it is served from"),
        NotValidYet | NotValidYetContext { .. } => {
            Some("is not valid yet — check the clock on this machine")
        }
        NotValidForName | NotValidForNameContext { .. } => {
            Some("is for a different address — add the host again under the one it names")
        }
        // Several faults nothing here can tell apart. A certificate the host or
        // its admin made, a private authority's, and a public one served
        // without its intermediate each lead to nobody Geode knows; and what
        // `openssl req -x509` makes is refused for being an authority's own, by
        // an error `rustls` does not name.
        _ => None,
    }
}

/// What ended a request, if it was an error of this kind: `rustls`'s for a
/// handshake, `hyper`'s for an answer that was not HTTP.
///
/// It arrives wrapped in an `io::Error`, sometimes inside another, and
/// `io::Error::source` answers with what is *behind* the error it wraps — so
/// those are opened by hand or the one being looked for is stepped over.
fn cause<E: std::error::Error + 'static>(e: &reqwest::Error) -> Option<&E> {
    let mut next: Option<&(dyn std::error::Error + 'static)> = Some(e);
    while let Some(e) = next {
        if let Some(found) = e.downcast_ref() {
            return Some(found);
        }
        next = match e.downcast_ref::<std::io::Error>() {
            Some(io) => io.get_ref().map(|inner| inner as _),
            None => e.source(),
        };
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Scratch;
    use crate::share::identity::Identity;

    #[test]
    fn an_address_is_an_origin_and_nothing_else() {
        // What somebody actually types.
        assert_eq!(base("box.example:9090").unwrap(), "https://box.example:9090");
        assert_eq!(base(" box.example:9090/ ").unwrap(), "https://box.example:9090");
        assert_eq!(base("10.0.0.4:9090").unwrap(), "https://10.0.0.4:9090");
        assert_eq!(base("https://geode.example").unwrap(), "https://geode.example");

        for refused in [
            "",
            "   ",
            // A path would look like it pointed somewhere specific.
            "box.example:9090/v1/servers",
            "ftp://box.example",
            "box.example:9090?token=hunter2",
        ] {
            assert!(base(refused).is_err(), "{refused:?} should not be accepted");
        }
    }

    /// The token in the clear is only for a wire that does not leave this
    /// computer, whichever way the address got there.
    #[tokio::test]
    async fn plain_http_is_for_this_same_computer_and_nowhere_else() {
        for near in ["http://localhost:8765", "http://127.0.0.1:8765", "http://[::1]:8765"] {
            assert_eq!(base(near).unwrap(), near);
        }
        for far in [
            "http://10.0.0.4:8765",
            "http://box.example:8765",
            "HTTP://box.example:8765",
            "http://localhost.example:8765",
            "http://127.0.0.1.example",
            "http://0.0.0.0:8765",
            "http://[2001:db8::1]:8765",
        ] {
            let refused = base(far).expect_err(far).to_string();
            assert!(refused.contains("Leave out http://"), "{refused}");
            // In `hosts.json` already, where nothing checked it going in.
            let host = Host { address: far.into(), ..held("", None) };
            let refused = servers(&host).await.expect_err(far).to_string();
            assert!(refused.contains("Leave out http://"), "{refused}");
        }
    }

    /// A host's listing is where the ids a *stranger* chooses enter the app.
    ///
    /// The row shows the name, never the id, so an ordinary looking server is
    /// enough to get an id of any shape in front of the person who picks it —
    /// and picking it hands that id to `transfer::receive`, which joins it
    /// onto `transfers/` and `servers/`. Checked here as well as there,
    /// because a name Geode cannot use should never have been offered.
    #[test]
    fn a_hosts_listing_cannot_name_a_server_geode_could_not_keep() {
        let listed = |id: &str| Listed {
            id: id.to_string(),
            name: "Survival".into(),
            kind: "paper".into(),
            mc_version: "1.21.1".into(),
            running: false,
            installed: true,
        };

        let ok = rows("Cupboard", vec![listed("survival"), listed("sky-block-2")]).unwrap();
        assert_eq!(ok.len(), 2);
        assert_eq!(ok[0].id, "survival");

        for id in [
            "..",
            "../../x",
            "../servers/survival/x/..",
            "/etc/cron.d/evil",
            "survival/../../config",
            "",
        ] {
            let refused = rows("Cupboard", vec![listed("survival"), listed(id)])
                .expect_err("a host naming something that cannot be a server id");
            assert!(
                refused.to_string().contains("Geode cannot use"),
                "{id}: {refused}"
            );
            // And it says which host and which server, since the name is all
            // the person has seen of it.
            assert!(refused.to_string().contains("Cupboard"), "{refused}");
            assert!(refused.to_string().contains("Survival"), "{refused}");
        }
    }

    const TOKEN: &str = "f3a9c1d7e5b204860000";

    /// A host as `hosts.json` holds one.
    fn held(address: &str, pin: Option<Pin>) -> Host {
        Host {
            id: "cupboard".into(),
            name: "the cupboard".into(),
            address: address.into(),
            token: TOKEN.into(),
            pin,
        }
    }

    /// A machine that shows a certificate it made itself and answers everything
    /// with an empty list: its address, its fingerprint, and all it was sent.
    async fn encrypting(tag: &str) -> (String, Pin, std::sync::Arc<std::sync::Mutex<String>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let made = Scratch::new(tag);
        let identity = Identity::for_host(&made.paths).await.unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(identity.server_config().unwrap());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = listener.local_addr().unwrap().to_string();
        let received = std::sync::Arc::new(std::sync::Mutex::new(String::new()));
        let heard = received.clone();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let Ok(mut socket) = acceptor.accept(socket).await else { continue };
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    match socket.read_u8().await {
                        Ok(byte) => head.push(byte),
                        Err(_) => break,
                    }
                }
                heard.lock().unwrap().push_str(&String::from_utf8_lossy(&head));
                let _ = socket.write_all(&reply("200 OK", "", b"[]")).await;
                let _ = socket.shutdown().await;
            }
        });
        (address, identity.pin(), received)
    }

    /// What adding a host came to, when it was saved.
    fn saved(added: Added) -> Vec<HostView> {
        match added {
            Added::Saved { hosts } => hosts,
            Added::Unproven { .. } => panic!("it asked about a certificate it should know"),
        }
    }

    fn asked_about(added: Added) -> Pin {
        match added {
            Added::Unproven { fingerprint } => fingerprint,
            Added::Saved { .. } => panic!("it took a certificate nobody had vouched for"),
        }
    }

    #[tokio::test]
    async fn a_host_is_remembered_without_its_token_crossing_the_boundary() {
        let scratch = Scratch::new("remote-hosts");
        let paths = &scratch.paths;
        let (address, pin, received) = encrypting("remote-hosts-there").await;
        let add = |address: String| add(paths, "Cupboard".into(), address, TOKEN.into());

        // Nobody vouches for it, so it is asked about and nothing is kept.
        assert_eq!(asked_about(add(address.clone()).await.unwrap()), pin);
        assert!(Hosts::load(paths).await.unwrap().hosts.is_empty());

        // Which is answered by saying it with its fingerprint.
        let views = saved(add(format!("{address} {}", pin.to_hex())).await.unwrap());
        assert_eq!(views.len(), 1);
        assert_eq!(views[0].address, format!("https://{address}"));
        assert!(
            !received.lock().unwrap().contains(TOKEN),
            "adding a host is no reason to send it the token"
        );

        // What the frontend is handed cannot be made to say the token, whatever
        // it does with it.
        let json = serde_json::to_string(&views).unwrap();
        assert!(!json.contains(TOKEN), "the token reached the frontend: {json}");

        // And it is on disk for the next launch.
        let hosts = Hosts::load(paths).await.unwrap();
        let host = hosts.get(&views[0].id).unwrap();
        assert_eq!((host.token.as_str(), host.pin), (TOKEN, Some(pin)));
        assert!(servers(host).await.expect("the host that was accepted").is_empty());

        let empty = forget(paths, &views[0].id).await.unwrap();
        assert!(empty.is_empty());
        assert!(Hosts::load(paths).await.unwrap().hosts.is_empty());
    }

    #[tokio::test]
    async fn the_same_host_said_twice_is_one_host_with_the_newer_token() {
        let scratch = Scratch::new("remote-again");
        let paths = &scratch.paths;
        let (address, pin, _) = encrypting("remote-again-there").await;
        let first = format!("{address}  {}\n", pin.to_hex().to_uppercase());
        add(paths, "Cupboard".into(), first, TOKEN.into()).await.unwrap();
        // Without its fingerprint: it is still the one that was accepted.
        let views = saved(
            add(
                paths,
                "The cupboard".into(),
                format!("https://{address}/"),
                "0000f3a9c1d7e5b20486".into(),
            )
            .await
            .unwrap(),
        );

        assert_eq!(views.len(), 1, "one machine, one row");
        assert_eq!(views[0].name, "The cupboard");
        let hosts = Hosts::load(paths).await.unwrap();
        assert_eq!(hosts.hosts[0].token, "0000f3a9c1d7e5b20486");
        assert_eq!(hosts.hosts[0].pin, Some(pin));
    }

    /// Every way the token leaves this machine, to a host that is not showing
    /// the certificate it was added with.
    #[tokio::test]
    async fn a_changed_certificate_is_refused_before_the_token_goes_out() {
        let here = Scratch::new("remote-changed");
        let paths = &here.paths;
        let server = crate::server::create(
            paths,
            "Survival".into(),
            ServerKind::Paper,
            "1.21.1".into(),
        )
        .await
        .unwrap();
        let (address, now, received) = encrypting("remote-changed-now").await;
        let (_, before, _) = encrypting("remote-changed-before").await;
        let host = held(&format!("https://{address}"), Some(before));
        let quiet = Progress::silent("t");

        let refusals = [
            servers(&host).await.map(drop),
            measure(&host, "survival", Mode::Copy).await.map(drop),
            push(paths, &host, &server.id, Mode::Copy, &quiet).await.map(drop),
            pull(paths, &host, "elsewhere", Mode::Copy, &quiet).await.map(drop),
            delete_server(&host, "survival").await,
        ];
        for refused in refusals {
            let refused = refused.expect_err("another certificate").to_string();
            assert!(refused.contains("not the one you accepted"), "{refused}");
            assert!(refused.contains("not sent the token"), "{refused}");
        }
        assert_eq!(*received.lock().unwrap(), "", "it was sent something");

        // Adding it again asks, rather than taking the new one for the old.
        Hosts { hosts: vec![host.clone()] }.save(paths).await.unwrap();
        let again = |address: String| add(paths, "Cupboard".into(), address, TOKEN.into());
        assert_eq!(asked_about(again(address.clone()).await.unwrap()), now);
        // And a fingerprint that is not the one it shows is not asked about.
        let wrong = again(format!("{address} {}", before.to_hex())).await;
        let wrong = wrong.expect_err("not its fingerprint").to_string();
        assert!(wrong.contains("Check the fingerprint"), "{wrong}");
        assert_eq!(Hosts::load(paths).await.unwrap().hosts[0].pin, Some(before));
        assert!(!received.lock().unwrap().contains(TOKEN));

        // The same machine, had it been the one that was accepted. Or nothing
        // above would show that this one hears what it is sent.
        servers(&Host { pin: Some(now), ..host }).await.expect("the right one");
        assert!(received.lock().unwrap().contains(TOKEN));
    }

    /// The near end of an SSH tunnel, to a host that encrypts and to one that
    /// leaves it to something else.
    #[tokio::test]
    async fn a_host_on_this_same_computer_may_be_added_over_plain_http() {
        let scratch = Scratch::new("remote-near");
        let add = |address: String| {
            add(&scratch.paths, "Cupboard".into(), address, TOKEN.into())
        };
        let (plain, _) = answering(|_| reply("200 OK", "", b"[]")).await;
        let views = saved(add(plain.address.clone()).await.expect("nothing to ask about"));
        assert_eq!(views[0].address, plain.address);

        let (address, pin, _) = encrypting("remote-near-there").await;
        let refused = add(format!("http://{address}")).await.expect_err("TLS").to_string();
        assert!(refused.contains("Leave out http://"), "{refused}");
        let both = add(format!("http://{address} {}", pin.to_hex())).await;
        assert!(both.expect_err("nothing to compare").to_string().contains("no certificate"));

        // And what is after an address is a fingerprint or a mistake.
        let mistake = add(format!("{address} hunter2")).await.expect_err("not one").to_string();
        assert!(mistake.contains("not a fingerprint"), "{mistake}");
    }

    /// A host that gives `answer` for whatever path it is asked, and a record
    /// of every path it was asked for.
    async fn answering(
        answer: impl Fn(&str) -> Vec<u8> + Send + Sync + 'static,
    ) -> (Host, std::sync::Arc<std::sync::Mutex<Vec<String>>>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let asked = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let seen = asked.clone();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    match socket.read_u8().await {
                        Ok(byte) => head.push(byte),
                        Err(_) => break,
                    }
                }
                let head = String::from_utf8_lossy(&head).to_string();
                let path = head.split(' ').nth(1).unwrap_or_default().to_string();
                let reply = answer(&path);
                seen.lock().unwrap().push(path);
                let _ = socket.write_all(&reply).await;
                let _ = socket.shutdown().await;
            }
        });
        (held(&format!("http://{addr}"), None), asked)
    }

    /// One whole HTTP answer, with `headers` beside the ones every answer has.
    fn reply(status: &str, headers: &str, body: &[u8]) -> Vec<u8> {
        let mut out = format!(
            "HTTP/1.1 {status}\r\nContent-Length: {}\r\nConnection: close\r\n{headers}\r\n",
            body.len()
        )
        .into_bytes();
        out.extend_from_slice(body);
        out
    }

    /// A host is updated on its own schedule, so one running ahead of the app
    /// is the ordinary case — and the first server of a kind this build has
    /// never heard of used to cost the whole list, behind a sentence that read
    /// like a broken host.
    #[tokio::test]
    async fn a_server_of_a_kind_this_copy_does_not_know_still_lists() {
        let (host, _) = answering(|_| {
            reply(
                "200 OK",
                "",
                br#"[
                    {"id":"survival","name":"Survival","kind":"paper","mcVersion":"1.21.1"},
                    {"id":"sky","name":"Sky","kind":"tomorrow","mcVersion":"1.21.1"}
                ]"#,
            )
        })
        .await;

        let listed = servers(&host).await.expect("one unknown kind is one row");
        let kinds: Vec<&str> = listed.iter().map(|row| row.kind_name.as_str()).collect();
        assert_eq!(kinds, ["Paper", "tomorrow"]);
    }

    /// And bringing it here is refused before the world crosses the network.
    ///
    /// The record inside a transfer is read last, when every file has landed
    /// and been verified, so a kind nothing here can run would otherwise be
    /// found out an hour and ten gigabytes too late.
    #[tokio::test]
    async fn a_server_this_copy_could_not_run_is_refused_before_it_is_fetched() {
        let here = Scratch::new("remote-unknown-kind");
        let (host, asked) = answering(|_| {
            reply(
                "200 OK",
                "",
                br#"{"id":"sky","name":"Sky","kind":"tomorrow","mcVersion":"1.21.1"}"#,
            )
        })
        .await;

        let refused = pull(&here.paths, &host, "sky", Mode::Move, &Progress::silent("t"))
            .await
            .expect_err("nothing here can run it")
            .to_string();
        assert!(
            refused.contains("Update Geode") && refused.contains("tomorrow"),
            "it should say what to do and why: {refused}"
        );
        assert_eq!(*asked.lock().unwrap(), ["/v1/servers/sky"], "the server itself was asked for");
    }

    /// What a host sends is held to a size before it is held in memory.
    ///
    /// Compressed, because that is the cheap way to do it: this is a couple
    /// of hundred kilobytes on the wire. It parses, too — so without a ceiling
    /// this is an empty list and forty megabytes nobody meant to allocate, and
    /// with a longer one it is the launcher killed for its memory.
    #[tokio::test]
    async fn an_answer_that_inflates_without_end_is_not_held() {
        use std::io::Write;

        let mut packed =
            flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let blank = vec![b' '; 1024 * 1024];
        for _ in 0..40 {
            packed.write_all(&blank).unwrap();
        }
        packed.write_all(b"[]").unwrap();
        let packed = packed.finish().unwrap();
        assert!(packed.len() < 1024 * 1024, "{} bytes sent", packed.len());
        let (host, _) =
            answering(move |_| reply("200 OK", "Content-Encoding: gzip\r\n", &packed)).await;

        let refused = servers(&host).await.expect_err("far past any real listing");
        assert!(refused.to_string().contains("longer than"), "{refused}");
    }

    /// A host's own words are shown, and only as much of them as is a
    /// sentence. A proxy's error page is not one, and neither is a megabyte.
    #[tokio::test]
    async fn a_hosts_refusal_is_a_sentence_however_much_of_it_there_is() {
        let said = |error: String| async move {
            let body = serde_json::to_vec(&serde_json::json!({ "error": error })).unwrap();
            let (host, _) = answering(move |_| reply("400 Bad Request", "", &body)).await;
            servers(&host).await.expect_err("a 400").to_string()
        };

        // The ordinary case, untouched.
        assert_eq!(
            said("stop the server before transferring it".into()).await,
            "the cupboard: stop the server before transferring it"
        );
        let long = said("no ".repeat(100_000)).await;
        assert!(long.len() < 1_000, "{} characters reached the screen", long.len());
        let lines = said("stop the server first\nand then\neverything else".into()).await;
        assert_eq!(lines, "the cupboard: stop the server first");
        // Nothing said is not a sentence either.
        assert!(said("  ".into()).await.contains("400"));

        // And an answer that is not what was asked for is quoted by the error
        // from reading it, however long it is.
        let (host, _) =
            answering(|_| reply("200 OK", "", format!("{:?}", "no ".repeat(100_000)).as_bytes()))
                .await;
        let unread = servers(&host).await.expect_err("not a list").to_string();
        assert!(unread.contains("did not answer with a list"), "{unread}");
        assert!(unread.len() < 1_000, "{} characters reached the screen", unread.len());
    }

    /// The same for the name on a row Geode will not take, which is the host's
    /// to choose and goes into the sentence refusing it.
    #[tokio::test]
    async fn a_listing_cannot_put_a_page_of_text_into_its_own_refusal() {
        let body = serde_json::to_vec(&serde_json::json!([{
            "id": "../x".repeat(50_000),
            "name": "Survival ".repeat(50_000),
            "kind": "paper",
            "mcVersion": "1.21.1",
        }]))
        .unwrap();
        let (host, _) = answering(move |_| reply("200 OK", "", &body)).await;
        let refused = servers(&host).await.expect_err("that is not an id").to_string();
        assert!(refused.contains("Geode cannot use"), "{refused}");
        assert!(refused.len() < 2_000, "{} characters reached the screen", refused.len());
    }

    /// A listener that answers every handshake with one self-signed certificate
    /// for `localhost`, and the port it is on. `adjust` is what is wrong with it.
    async fn showing(adjust: impl FnOnce(&mut rcgen::CertificateParams)) -> u16 {
        let mut params = rcgen::CertificateParams::new(vec!["localhost".to_string()]).unwrap();
        adjust(&mut params);
        let key = rcgen::KeyPair::generate().unwrap();
        let cert = params.self_signed(&key).unwrap();
        let provider = std::sync::Arc::new(rustls::crypto::ring::default_provider());
        let config = rustls::ServerConfig::builder_with_provider(provider)
            .with_safe_default_protocol_versions()
            .unwrap()
            .with_no_client_auth()
            .with_single_cert(
                vec![cert.der().clone()],
                rustls::pki_types::PrivateKeyDer::Pkcs8(key.serialize_der().into()),
            )
            .unwrap();
        let acceptor = tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(config));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                let _ = acceptor.accept(socket).await;
            }
        });
        port
    }

    /// What asking a host at `https://localhost:{port}` for its servers says.
    async fn refused_at(port: u16) -> String {
        let host = held(&format!("https://localhost:{port}"), None);
        servers(&host).await.expect_err("nothing there to trust").to_string()
    }

    /// A certificate Geode will not accept is not a port that is shut.
    ///
    /// Both fail while connecting, and both used to be reported as the second:
    /// an admin whose proxy had a certificate of its own was sent to check a
    /// firewall.
    #[tokio::test]
    async fn a_certificate_geode_does_not_trust_is_not_reported_as_a_closed_port() {
        let plain = showing(|_| {}).await;
        // What `openssl req -x509` makes, which is how most people sign one
        // themselves. `rustls` refuses it for being an authority's own, in an
        // error it has no words for.
        let authority = showing(|params| {
            params.is_ca = rcgen::IsCa::Ca(rcgen::BasicConstraints::Unconstrained);
        })
        .await;
        for port in [plain, authority] {
            let refused = refused_at(port).await;
            assert!(refused.contains("could not be traced to a public authority"), "{refused}");
            // A public certificate served without its intermediate fails in
            // exactly the same way, and its admin has no authority to blame.
            assert!(refused.contains("full chain"), "{refused}");
            assert!(!refused.contains("port is open"), "{refused}");
            assert!(!refused.contains("CaUsedAsEndEntity"), "{refused}");
        }

        let lapsed = refused_at(
            showing(|params| {
                params.not_before = rcgen::date_time_ymd(2020, 1, 1);
                params.not_after = rcgen::date_time_ymd(2021, 1, 1);
            })
            .await,
        )
        .await;
        assert!(lapsed.contains("expired"), "{lapsed}");
        assert!(!lapsed.contains("UNIX"), "{lapsed}");

        // And a port that really is shut is still reported as one.
        let shut = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let nobody = shut.local_addr().unwrap().port();
        drop(shut);
        let refused = refused_at(nobody).await;
        assert!(refused.contains("port is open"), "{refused}");
    }

    /// The two a test cannot serve, since getting as far as the name takes a
    /// certificate a public authority really signed.
    #[test]
    fn a_certificate_is_refused_in_words_rather_than_in_rustls_names() {
        use rustls::CertificateError as Why;

        let name = refused_because(&Why::NotValidForNameContext {
            expected: rustls::pki_types::ServerName::try_from("box.example").unwrap(),
            presented: vec!["DnsName(\"geode.example\")".into()],
        });
        assert!(name.unwrap().contains("different address"), "{name:?}");
        assert_eq!(name, refused_because(&Why::NotValidForName));
        assert!(refused_because(&Why::NotValidYet).unwrap().contains("clock"));
    }

    /// A proxy sends on what it does not serve itself.
    ///
    /// Followed there, the request arrived with no token, because `reqwest`
    /// takes it off one sent to another host or port: a good token was
    /// reported as refused. And a certificate that failed there was reported
    /// as the first address's, in a sentence saying the token had not been
    /// sent, when it had just crossed the network in the clear.
    #[tokio::test]
    async fn a_host_that_sends_geode_elsewhere_is_said_to() {
        let (other, asked) = answering(|_| reply("401 Unauthorized", "", b"")).await;
        let secure = format!("https://localhost:{}", showing(|_| {}).await);
        for elsewhere in [other.address, secure] {
            let sent_on = format!("Location: {elsewhere}/v1/servers/\r\n");
            let (host, _) =
                answering(move |_| reply("308 Permanent Redirect", &sent_on, b"")).await;
            let refused = servers(&host).await.expect_err("not where it is").to_string();
            assert!(refused.contains(&elsewhere), "it should say where: {refused}");
            assert!(!refused.contains("did not accept the token"), "{refused}");
            assert!(!refused.contains("not sent the token"), "{refused}");
        }
        assert!(asked.lock().unwrap().is_empty(), "the other address was asked anyway");

        // The same address by another path is still the host.
        let (host, _) = answering(|path| match path {
            "/v1/servers" => reply("200 OK", "", b"[]"),
            _ => reply("301 Moved Permanently", "Location: /v1/servers\r\n", b""),
        })
        .await;
        assert!(servers(&host).await.expect("the same host").is_empty());
    }

    /// A push can fail from the inside: the bundle is the request body, and
    /// `transfer::write_bundle` turning something down fails the request with
    /// the sentence written for the person four causes deep inside
    /// `reqwest`'s own words about sending a request. That sentence is the one
    /// thing telling them what still has the world open, so it is what the
    /// dialog has to show.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_refusal_from_the_bundle_reaches_the_person_rather_than_the_plumbing() {
        use std::os::unix::fs::PermissionsExt;

        let here = Scratch::new("remote-push-refused");
        let mut server = crate::server::Server::new(
            "Survival".into(),
            crate::server::ServerKind::Paper,
            "1.21.1".into(),
        );
        server.id = "survival".into();
        tokio::fs::create_dir_all(here.paths.server_run("survival")).await.unwrap();
        let world = here.paths.server_run("survival").join("level.dat");
        tokio::fs::write(&world, b"a world").await.unwrap();
        server.save(&here.paths).await.unwrap();

        // A file the plan can measure and the bundle cannot read, which is
        // what makes this refusal happen with the request already on the wire.
        std::fs::set_permissions(&world, std::fs::Permissions::from_mode(0o000)).unwrap();
        if std::fs::read(&world).is_ok() {
            // Running as root, which ignores the mode — and then there is
            // nothing here to refuse.
            return;
        }

        // Something listening, so this is a request that failed while it was
        // being sent rather than one that never connected.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((mut socket, _)) = listener.accept().await {
                let mut read = Vec::new();
                let _ = tokio::io::AsyncReadExt::read_to_end(&mut socket, &mut read).await;
            }
        });
        let host = held(&format!("http://{addr}"), None);

        let reported = push(&here.paths, &host, "survival", Mode::Copy, &Progress::silent("t"))
            .await
            .expect_err("the bundle could not read the world");
        assert!(
            reported.to_string().contains("level.dat"),
            "the reason the transfer stopped never reached the person: {reported}"
        );
        assert!(
            reported.to_string().contains("could not read"),
            "it should say what went wrong with it: {reported}"
        );
    }

    #[tokio::test]
    async fn a_token_too_short_to_be_a_token_is_refused_here_rather_than_there() {
        let scratch = Scratch::new("remote-token");
        let refused = add(
            &scratch.paths,
            "Cupboard".into(),
            "box.example:9090".into(),
            "changeme".into(),
        )
        .await
        .expect_err("a host would answer 401 and say nothing about why");
        assert!(refused.to_string().contains("too short"), "{refused}");
    }
}
