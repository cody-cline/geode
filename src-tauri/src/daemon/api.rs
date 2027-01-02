//! The management API: what the app does to a server, over HTTP.
//!
//! ```text
//! GET    /health                                   no token; the healthcheck.
//!                                                  Only `geoded` has it
//! POST   /v1/pair                                  {code, password, name, kind}
//!                                                  Only the app has it: below
//!
//! GET    /v1/host                                  {name, version, addresses} and
//!                                                  whether it is in a sandbox
//! GET    /v1/servers                               every server here
//! POST   /v1/servers                               {name, kind, mcVersion} → 202
//! GET    /v1/servers/{id}
//! PATCH  /v1/servers/{id}                          {name?, notes?, settings?}
//!                                                  settings merge field by field
//! DELETE /v1/servers/{id}
//! POST   /v1/servers/{id}/install                  → 202; a retry after a failure
//! POST   /v1/servers/{id}/eula                     accept Mojang's EULA
//! POST   /v1/servers/{id}/start
//! POST   /v1/servers/{id}/stop                     asked to stop, so it saves
//! POST   /v1/servers/{id}/kill                     only when it will not
//! POST   /v1/servers/{id}/command                  {command}
//! GET    /v1/servers/{id}/properties               server.properties
//! PUT    /v1/servers/{id}/properties               [{key, value}]
//! GET    /v1/servers/{id}/content/{kind}           mods, plugins, datapacks…
//! GET    /v1/servers/{id}/tasks                    scheduled backups and commands
//! PUT    /v1/servers/{id}/tasks                    the whole list, edited as one
//! GET    /v1/servers/{id}/backups
//! POST   /v1/servers/{id}/backups                  → 202
//! DELETE /v1/servers/{id}/backups/{name}
//! POST   /v1/servers/{id}/backups/{name}/restore
//! GET    /v1/servers/{id}/console                  the WebSocket; see `console`
//! GET    /v1/servers/{id}/console/recent           {lines}: what it said last
//!
//! GET    /v1/servers/{id}/players                  {lists, online}; online is null
//!                                                  when it cannot be asked
//! PUT    /v1/servers/{id}/players/whitelist-on     {on}
//! POST   /v1/servers/{id}/players/kick             {name, reason?}
//! POST   /v1/servers/{id}/players/{list}           {target, reason?, level?}
//! POST   /v1/servers/{id}/players/{list}/remove    {target, uuid?}
//!                                                  list: whitelist, ops, bans or
//!                                                  ip-bans. All four of these
//!                                                  answer {via, said, lists}
//!
//! GET    /v1/servers/{id}/transfer/size            how big a transfer would be
//! GET    /v1/servers/{id}/transfer[?mode=move]     stream the whole server out
//! POST   /v1/servers/{id}/transfer                 a whole server arrives here
//!
//! /v1/sync/…                                       the app's instances: see
//!                                                  [`super::sync`]
//! ```
//!
//! # Two ways in
//!
//! `geoded` is asked with its token. The app, which answers with these same routes
//! when its owner manages it from another device, is asked by a device it was
//! paired with, known by the certificate it showed in the handshake: see
//! [`super::Guard`] and [`crate::manage`]. Each way in opens nothing at the other,
//! and past it the routes are the same, but for one thing. What the app's window
//! has to ask somebody at the computer about first, a device cannot turn on.
//!
//! A device on no list has one route, `POST /v1/pair`, and gets one answer on a
//! connection. It is only ever connected while somebody at the computer is adding
//! a device. Every way of missing is the same 401, after the same delay.
//!
//! # Nothing here reimplements a command
//!
//! Every route below is an envelope: it checks the token, parses what arrived,
//! and calls the function in `server::` that the matching Tauri command calls.
//! `server::run::start` is what both Start buttons press,
//! `server::backup::create` is what both Backup buttons press, and so on. A
//! second copy of any of that would be a second answer, and the two would
//! drift.
//!
//! # Facing a network
//!
//! Held to `share/host.rs`'s rules, which [`super::serve`] and this file split
//! between them:
//!
//! * **The token first.** Before the path is matched, before a body is read,
//!   before anything is read from disk. No route except `/health` answers
//!   without it, and a request without it cannot even learn whether any other
//!   route exists.
//! * **One refusal.** A missing token, a wrong token and a token for a route
//!   that does not exist are the same 401, the same body, after the same fixed
//!   delay. A route that does not exist and a route asked with the wrong
//!   method are the same 404.
//! * **A ceiling on anything a stranger can make this allocate.** A request
//!   body stops at [`MAX_BODY`]; connections, header deadlines and who gives
//!   way when every connection is taken are [`super::serve`]'s; console sockets
//!   and their messages are [`super::console`]'s.
//!
//! One thing is deliberately *not* uniform. Once a token has matched, an
//! operation that fails answers with the real reason — "this server has no jar
//! yet", "stop the server before restoring a backup" — because the holder of
//! the token administers this machine, and `Error`'s text is written for a
//! person to read. Hiding it from them would only mean reading container logs
//! to find out why a button did nothing.
//!
//! # The transfer routes
//!
//! [`crate::server::transfer`] holds the format and both halves of the work;
//! these two routes are the envelope, like every other. They are the only ones
//! that do not go through [`MAX_BODY`], because a server is as big as its
//! world — so what bounds them is stated rather than inherited:
//!
//! * **One at a time.** A staging directory is the largest thing the holder of
//!   this token can make the host take on *disk*, and [`Host::transfers`] is
//!   one permit. A second upload is refused outright rather than queued, so
//!   the ceiling below is the whole of what an upload can cost.
//! * **A ceiling, counted as it lands.**
//!   [`transfer::MAX_BUNDLE_BYTES`](crate::server::transfer::MAX_BUNDLE_BYTES),
//!   checked against the bytes actually written and not against what the
//!   sender said. [`transfer::DECLARED_BYTES`](crate::server::transfer::DECLARED_BYTES)
//!   is the sender saying so up front, which only buys a refusal in one round
//!   trip instead of after 64 GiB.
//! * **Almost nothing in memory.** The body is streamed to disk as it arrives
//!   and the archive is built as it is sent, so neither side holds more than a
//!   chunk of the server itself. Two things in a bundle are read whole — its
//!   list of files, and a path too long for a `tar` header — and each has a
//!   ceiling of its own in [`crate::server::transfer`]'s `unpack`, because
//!   `tar` would otherwise read an entry up to whatever length the *sender's*
//!   header declared. This bullet used to say "nothing", and an entry claiming
//!   60 GiB was 60 GiB of `String` — an OOM kill of this whole process
//!   namespace, which takes every server running beside it down mid-save.
//! * **Nowhere a half server can be mistaken for one.** It assembles in
//!   `transfers/<id>/`, and anything that goes wrong removes it. The list route
//!   reads `servers/` from disk every time, so a server that arrives needs no
//!   cache invalidated and one that did not arrive was never there.
//!
//! A server in use is refused on both routes, as a delete and a restore are: a
//! world being read while it is written arrives torn. One being sent is held
//! until the last of it has gone, so that it stays that way.

use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll};
use std::time::Duration;

use futures::{Stream, StreamExt, TryStreamExt};
use http_body_util::{combinators::BoxBody, BodyDataStream, BodyExt, Full, Limited, StreamBody};
use hyper::body::{Bytes, Frame, Incoming};
use hyper::header::{HeaderValue, AUTHORIZATION, CACHE_CONTROL, CONNECTION, CONTENT_TYPE};
use hyper::{Method, Request, Response, StatusCode};
use serde::{Deserialize, Serialize};

use crate::instance::content::ContentKind;
use crate::manage::door::{Asked, Door};
use crate::net::Progress;
use crate::server::players::{Manager, PlayerList};
use crate::server::transfer::{self, Mode};
use crate::server::{self, ServerKind};

use super::token::Token;
use super::whole;
use super::{console, serve, Guard, Host};

/// Boxed rather than [`Full`], because one route streams a whole server out and
/// cannot hold it in memory to do so. Everything else here is still one buffer
/// of JSON, wrapped by [`json`].
pub type Body = BoxBody<Bytes, std::io::Error>;

/// The most a request body may be.
///
/// Everything sent here is a handful of fields or a list of a few dozen
/// settings. Generous for all of it, and far too small to be worth sending as
/// a way of filling this machine's memory.
pub const MAX_BODY: usize = 64 * 1024;

/// How long a refusal takes, whatever was wrong with it.
///
/// The same reason `share/host.rs` waits: a token checked in constant time
/// still answers faster when there was no token to check at all, and a fixed
/// floor under every refusal removes that difference. It also makes guessing
/// slow, which is worth more here than the millisecond it costs an admin.
const REFUSAL_DELAY: std::time::Duration = std::time::Duration::from_millis(400);

/// The longest a server id may be.
///
/// Ids are made from a server's name by `instance::slugify`, so a real one is
/// a few words. The limit is here because the id arrives in a path from the
/// network and ends up in a file path.
const MAX_ID: usize = 80;

/// The longest a Minecraft version may be.
///
/// The longest Mojang has published is a snapshot name; this is generous for
/// every one of them and, like [`MAX_ID`], is here because the value arrives
/// over the network and ends up in a file name.
const MAX_VERSION: usize = 32;

/// A server, as the API describes it.
///
/// The stored record, plus the two things a caller cannot work out from it:
/// whether a process is attached right now, and whether its software is
/// actually in place — which is not the same as having a jar, since modern
/// Forge and NeoForge servers have none.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ServerState {
    #[serde(flatten)]
    server: server::Server,
    running: bool,
    installed: bool,
}

impl ServerState {
    fn of(server: server::Server, host: &Host) -> Self {
        Self {
            running: host.state.servers.is_running(&server.id),
            installed: server.is_installed(),
            server,
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct NewServer {
    name: String,
    kind: String,
    mc_version: String,
}

/// The same shape the app's `update_server` takes, minus the schedules, which
/// have a route of their own so there is only one way to set them.
///
/// `settings` is the raw fields rather than a [`server::ServerSettings`],
/// because which fields were *named* is the whole of what [`merged_settings`]
/// needs and a parsed struct has already thrown that away.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ServerPatch {
    name: Option<String>,
    notes: Option<String>,
    settings: Option<serde_json::Map<String, serde_json::Value>>,
}

#[derive(Deserialize)]
struct ConsoleCommand {
    command: String,
}

#[derive(Deserialize)]
struct OntoList {
    target: String,
    reason: Option<String>,
    level: Option<u8>,
}

#[derive(Deserialize)]
struct OffList {
    target: String,
    uuid: Option<String>,
}

#[derive(Deserialize)]
struct Kick {
    name: String,
    reason: Option<String>,
}

#[derive(Deserialize)]
struct WhitelistOn {
    on: bool,
}

/// A change to who may play.
enum PlayerChange {
    Add(PlayerList, OntoList),
    Remove(PlayerList, OffList),
    Kick(Kick),
    Whitelist(WhitelistOn),
}

/// Answer one request, on the connection that holds `place`.
pub(super) async fn respond(
    host: &Arc<Host>,
    place: &serve::Admitted,
    mut request: Request<Incoming>,
) -> Response<Body> {
    let method = request.method().clone();
    let path = request.uri().path().to_string();
    // The one thing any route takes from the query string: see [`Mode`].
    let moving = request.uri().query().is_some_and(|q| {
        q.split('&').any(|pair| pair == "mode=move")
    });

    match &host.guard {
        Guard::Token(token) => {
            // The one route with no token, because `docker-compose.yml`'s
            // healthcheck calls it with no credentials. Safe to leave open
            // because it reads nothing — not a file, not a server, not the
            // configuration — and says nothing but that the process is
            // answering. A stopped server is still a healthy host, which is why
            // counting processes would be wrong here.
            if method == Method::GET && path == "/health" {
                return json(StatusCode::OK, &serde_json::json!({ "ok": true }));
            }
            // Before the path is looked at and before a body is read.
            if !authorised(token, &request) {
                tokio::time::sleep(REFUSAL_DELAY).await;
                return unauthorised();
            }
        }
        Guard::Devices(door) => {
            // Always there: the handshake does not end without one.
            let Some(shown) = place.shown() else {
                return last(unauthorised());
            };
            if method == Method::POST && path == "/v1/pair" {
                return last(pair(door, shown, request).await);
            }
            // At every request, whatever the handshake said: the list may have
            // changed since.
            if !door.knows(shown) {
                tokio::time::sleep(REFUSAL_DELAY).await;
                return last(unauthorised());
            }
            place.is_here(door, shown).await;
        }
    }
    // From here on this connection is the admin's, and is not closed to make
    // room for anybody. If it already was, nothing may be started on it: it is
    // about to be dropped, and a delete or a restore dropped part way is worse
    // than one that never began.
    if !place.prove() {
        return message(
            StatusCode::SERVICE_UNAVAILABLE,
            "this host has too many connections open — try again",
        );
    }

    let segments: Vec<&str> = path.split('/').filter(|s| !s.is_empty()).collect();

    // Instances, for a computer that is to have the same. It checks for itself
    // what it is given, which is neither a server's id nor small.
    if let ["v1", "sync", rest @ ..] = segments.as_slice() {
        return super::sync::respond(host, place.shown(), &method, rest, request).await;
    }

    // Whatever stands where a server id goes is re-parsed once, here, so no
    // route below can forget to — the same reason `backup::resolve` is the one
    // place a backup name is checked. Something that could not be an id names
    // nothing, and is refused exactly as an unknown route is.
    let everything = host.app.as_ref().zip(whole::Route::of(&method, &segments));
    let id = match segments.get(2) {
        None => String::new(),
        // The name of what to do stands there instead.
        Some(_) if matches!(everything, Some((_, whole::Route::Do(_)))) => String::new(),
        Some(raw) => match server_id(raw) {
            Some(id) => id,
            None => return not_found(),
        },
    };

    if let Some((app, route)) = everything {
        return whole::respond(host, app, route, id, request).await;
    }

    // Answered before the body is taken, because this is the one route that
    // needs the connection itself rather than what was sent on it.
    if method == Method::GET && matches!(segments.as_slice(), ["v1", "servers", _, "console"]) {
        // The server is looked up first, so a stale or mistyped id is refused
        // in the same sentence every other route gives it. Without this the
        // handshake succeeded for a server that does not exist: the client
        // waited for ever on a console that could never produce a line, its
        // typed commands went nowhere, and it held one of the host's console
        // permits until it gave up.
        if let Err(e) = server::load(&host.state.paths, &id).await {
            return refused(e);
        }
        return console::open(host, Some(id), place.shown(), &mut request);
    }

    // Also before the body is taken, and for the opposite reason: a whole
    // server is far past [`MAX_BODY`] and is written to disk as it arrives
    // rather than collected. Its own ceilings are in the module header.
    if method == Method::POST && matches!(segments.as_slice(), ["v1", "servers", _, "transfer"]) {
        return arriving(host, id, mode(moving), request).await;
    }

    // Read once, under one ceiling, rather than per route — a route that
    // forgot to would be a route with no ceiling at all.
    let Ok(body) = body_of(request).await else {
        return too_large();
    };

    match (&method, segments.as_slice()) {
        // What keeps whoever breaks in from the rest of the machine, and why
        // not when nothing does.
        (&Method::GET, ["v1", "host"]) => json(
            StatusCode::OK,
            &serde_json::json!({
                "name": our_name(),
                "version": env!("CARGO_PKG_VERSION"),
                "addresses": match &host.guard {
                    Guard::Token(_) => Vec::new(),
                    Guard::Devices(door) => door.addresses(),
                },
                "unsandboxed": host.unlocked,
                "serversUnsandboxed": crate::sandbox::unavailable().await,
            }),
        ),
        (&Method::GET, ["v1", "servers"]) => list(host).await,
        (&Method::POST, ["v1", "servers"]) => create(host, &body).await,

        (&Method::GET, ["v1", "servers", _]) => get(host, &id).await,
        (&Method::PATCH, ["v1", "servers", _]) => patch(host, &id, &body).await,
        (&Method::DELETE, ["v1", "servers", _]) => delete(host, &id).await,

        (&Method::POST, ["v1", "servers", _, "install"]) => install(host, &id).await,
        (&Method::POST, ["v1", "servers", _, "eula"]) => eula(host, &id).await,
        (&Method::POST, ["v1", "servers", _, "start"]) => start(host, &id).await,
        (&Method::POST, ["v1", "servers", _, "stop"]) => stop(host, &id).await,
        (&Method::POST, ["v1", "servers", _, "kill"]) => kill(host, &id).await,
        (&Method::POST, ["v1", "servers", _, "command"]) => command(host, &id, &body).await,

        (&Method::GET, ["v1", "servers", _, "properties"]) => properties(host, &id).await,
        (&Method::PUT, ["v1", "servers", _, "properties"]) => {
            write_properties(host, &id, &body).await
        }

        (&Method::GET, ["v1", "servers", _, "content", kind]) => content(host, &id, kind).await,

        (&Method::GET, ["v1", "servers", _, "console", "recent"]) => recent(host, &id).await,

        (&Method::GET, ["v1", "servers", _, "players"]) => players(host, &id).await,
        (&Method::PUT, ["v1", "servers", _, "players", "whitelist-on"]) => {
            change_players(host, &id, parsed(&body).map(PlayerChange::Whitelist)).await
        }
        (&Method::POST, ["v1", "servers", _, "players", "kick"]) => {
            change_players(host, &id, parsed(&body).map(PlayerChange::Kick)).await
        }
        (&Method::POST, ["v1", "servers", _, "players", list]) => match PlayerList::parse(list) {
            Some(list) => {
                let change = parsed(&body).map(|named| PlayerChange::Add(list, named));
                change_players(host, &id, change).await
            }
            None => not_found(),
        },
        (&Method::POST, ["v1", "servers", _, "players", list, "remove"]) => {
            match PlayerList::parse(list) {
                Some(list) => {
                    let change = parsed(&body).map(|named| PlayerChange::Remove(list, named));
                    change_players(host, &id, change).await
                }
                None => not_found(),
            }
        }

        (&Method::GET, ["v1", "servers", _, "tasks"]) => tasks(host, &id).await,
        (&Method::PUT, ["v1", "servers", _, "tasks"]) => write_tasks(host, &id, &body).await,

        (&Method::GET, ["v1", "servers", _, "backups"]) => backups(host, &id).await,
        (&Method::POST, ["v1", "servers", _, "backups"]) => back_up(host, &id).await,
        // The name is not checked here: `backup::resolve` already refuses
        // anything that is not a plain `.zip` beside that server's others, and
        // one guard every caller goes through is worth more than a second one
        // here that could disagree with it.
        (&Method::DELETE, ["v1", "servers", _, "backups", name]) => {
            answer(server::backup::delete(&host.state.paths, &id, name).await)
        }
        (&Method::POST, ["v1", "servers", _, "backups", name, "restore"]) => {
            restore(host, &id, name).await
        }

        (&Method::GET, ["v1", "servers", _, "transfer", "size"]) => {
            transfer_size(host, &id, mode(moving)).await
        }
        (&Method::GET, ["v1", "servers", _, "transfer"]) => {
            leaving(host, &id, mode(moving)).await
        }

        // One refusal for everything else, so a route that never existed, one
        // that will exist tomorrow, and the right route asked with the wrong
        // method are impossible to tell apart.
        _ => not_found(),
    }
}

/// Whether the request carries this host's token.
///
/// Compared in constant time by [`super::token::Token`], over digests, so
/// neither how much of the token was right nor how long the real one is can be
/// read off how long this takes.
///
/// The *scheme* is matched without regard to case, because RFC 7235 makes it
/// case-insensitive: `bearer` and `BEARER` name the same scheme as `Bearer`,
/// and a client sending either is conforming. One did — a Windows HTTP stack
/// sent `bearer` and was refused while holding the right token. What follows
/// the scheme is not a scheme: it is compared byte for byte, so a token
/// differing in case, or pasted with a space around it, is not this host's
/// token. Case here is not a secret and needs no constant time; the token is,
/// and still gets it.
fn authorised(token: &Token, request: &Request<Incoming>) -> bool {
    let presented = request
        .headers()
        .get(AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| {
            let (scheme, token) = value.split_once(' ')?;
            scheme.eq_ignore_ascii_case("Bearer").then_some(token)
        })
        .unwrap_or_default();
    token.matches(presented)
}

/// Add the device that showed this certificate, for somebody who knows the code
/// and the password while a device can be added.
async fn pair(
    door: &Arc<Door>,
    shown: crate::share::link::Pin,
    request: Request<Incoming>,
) -> Response<Body> {
    let began = tokio::time::Instant::now();
    // What cannot be read is a miss like any other.
    let asked = match body_of(request).await {
        Ok(body) => parsed::<Asked>(&body).ok(),
        Err(()) => None,
    };
    match door.pair(shown, asked).await {
        Ok(Some(id)) => json(StatusCode::OK, &serde_json::json!({ "id": id, "name": our_name() })),
        Ok(None) => {
            // From when it began, because a password takes a while to check and a
            // wrong code does not.
            tokio::time::sleep_until(began + REFUSAL_DELAY).await;
            unauthorised()
        }
        Err(e) => refused(e),
    }
}

/// What this computer calls itself.
pub(crate) fn our_name() -> String {
    sysinfo::System::host_name().unwrap_or_else(|| "Computer".into())
}

/// The last answer on this connection.
fn last(mut answer: Response<Body>) -> Response<Body> {
    answer.headers_mut().insert(CONNECTION, HeaderValue::from_static("close"));
    answer
}

/// A server id, or nothing.
///
/// `server::load` joins what it is given straight onto `servers/`, which is
/// safe for the app — the id came from its own list — and is not safe for a
/// path off the network. So an id from a request is re-parsed here against
/// what `instance::slugify` can produce, which contains no `.` and no
/// separator and therefore cannot name anything outside one server's folder.
///
/// Also the rule [`crate::remote::servers`] holds a *host's* listing to, which
/// is the same question asked in the other direction: an id a host names is an
/// id this machine will join onto `transfers/` and `servers/` if somebody
/// picks that row. One definition, so the two cannot drift.
pub(crate) fn server_id(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > MAX_ID
        || !raw
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
    {
        return None;
    }
    Some(raw.to_string())
}

/// A Minecraft version, or nothing.
///
/// The other thing a create takes from the network that reaches the disk, and
/// so re-parsed for the same reason an id is. `server::meta` puts it both in
/// the URL it asks for a build and in the name of the file it writes into the
/// server's folder — `minecraft_server.{version}.jar`,
/// `purpur-{version}-{build}.jar` — and `install::install_jar` joins that name
/// onto the run directory. Nothing in the app sends anything but a version off
/// a published list; this is what stands in for that list here.
///
/// The shape is every version id Mojang has ever published: digits, letters,
/// dots, dashes and the underscore of `1.16_combat-6`. No separator of either
/// platform is in it, which is what makes a name built from it unable to leave
/// the folder, however the string is arranged.
fn mc_version(raw: &str) -> Option<String> {
    if raw.is_empty()
        || raw.len() > MAX_VERSION
        || !raw
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'-' | b'_'))
    {
        return None;
    }
    Some(raw.to_string())
}

// ---------------------------------------------------------------------------
// The routes
// ---------------------------------------------------------------------------

async fn list(host: &Arc<Host>) -> Response<Body> {
    match server::list(&host.state.paths).await {
        Ok(servers) => {
            let states: Vec<ServerState> = servers
                .into_iter()
                .map(|server| ServerState::of(server, host))
                .collect();
            json(StatusCode::OK, &states)
        }
        Err(e) => refused(e),
    }
}

async fn get(host: &Arc<Host>, id: &str) -> Response<Body> {
    match server::load(&host.state.paths, id).await {
        Ok(server) => json(StatusCode::OK, &ServerState::of(server, host)),
        Err(e) => refused(e),
    }
}

/// Create the record, then fetch its software on a task of its own.
///
/// Answered before the download because resolving and fetching a server's
/// software takes minutes — and for Spigot, compiles it from source. A reply
/// held open for that is a reply most clients give up on. What happens next is
/// on the console as `geode://progress` for `server:{id}`, which is where the
/// app watches an install too.
async fn create(host: &Arc<Host>, body: &Bytes) -> Response<Body> {
    let new: NewServer = match parsed(body) {
        Ok(new) => new,
        Err(why) => return message(StatusCode::BAD_REQUEST, &why),
    };
    let Some(kind) = ServerKind::parse(&new.kind) else {
        return message(
            StatusCode::BAD_REQUEST,
            &format!("unknown server type '{}'", new.kind),
        );
    };
    let Some(version) = mc_version(&new.mc_version) else {
        return message(
            StatusCode::BAD_REQUEST,
            &format!(
                "'{}' is not a Minecraft version — they look like 1.21.1 or 24w14a",
                new.mc_version
            ),
        );
    };

    match server::create(&host.state.paths, new.name, kind, version).await {
        Ok(server) => {
            // The id is made from the name, and it is how every other route
            // reaches this server — so one too long for [`MAX_ID`] would be a
            // server that lists but can never be started, stopped or deleted
            // from here. Taken back rather than left stranded on disk, and
            // checked on the id itself because it is what `unique_id` settled
            // on and not merely what the name slugifies to.
            if server_id(&server.id).is_none() {
                let _ = server::delete(&host.state.paths, &server.id).await;
                return message(
                    StatusCode::BAD_REQUEST,
                    &format!(
                        "that name is too long: it makes an id of {} characters and this host handles at most {MAX_ID}",
                        server.id.len()
                    ),
                );
            }
            // A new server has no install to be in the way of — unless one of
            // the same name was deleted while its software was still arriving,
            // and that install is writing to this folder. A server of that name
            // on its way from another machine holds the place as well.
            if !installing(host, server.id.clone()) {
                let _ = server::delete(&host.state.paths, &server.id).await;
                return message(
                    StatusCode::CONFLICT,
                    "something is still being put under that name here: software for a server \
                     that was deleted, or a server being transferred — wait for that to finish, \
                     or use another name",
                );
            }
            json(StatusCode::ACCEPTED, &ServerState::of(server, host))
        }
        Err(e) => refused(e),
    }
}

/// Fetch a server's software again, for one whose first attempt failed.
async fn install(host: &Arc<Host>, id: &str) -> Response<Body> {
    // Read before the task starts, so an id for no server is refused here
    // rather than only appearing as a failure on the console.
    match server::load(&host.state.paths, id).await {
        Ok(_) if installing(host, id.to_string()) => accepted(),
        // Refused rather than queued, as a second transfer is: the one under
        // way fetches the same files into the same folder.
        Ok(_) => message(
            StatusCode::CONFLICT,
            "this server's software is already being installed — wait for it to finish",
        ),
        Err(e) => refused(e),
    }
}

/// The install itself, on a task, reporting as the app's does. False, with
/// nothing started, when this server already has one under way: see
/// [`super::Jobs`].
fn installing(host: &Arc<Host>, id: String) -> bool {
    let name = format!("server:{id}");
    let Some(job) = host.state.jobs.claim(&name) else {
        return false;
    };
    let host = host.clone();
    tokio::spawn(async move {
        let _job = job;
        let progress = Progress::new(host.sink.clone(), name);
        let mut server = match server::load(&host.state.paths, &id).await {
            Ok(server) => server,
            Err(e) => {
                progress.fail(&e.to_string()).await;
                return;
            }
        };
        match server::install::install_jar(
            &host.state.http,
            &host.state.paths,
            &mut server,
            &progress,
        )
        .await
        {
            // The folder stays on failure, as it does in the app: a server
            // with no software is something to retry, and deleting it would
            // throw away the name and settings somebody chose.
            Ok(()) => progress.finish().await,
            Err(e) => progress.fail(&e.to_string()).await,
        }
    });
    true
}

/// Change the fields a caller named and no others.
///
/// Nothing is written until every part of the body has been read, so a body
/// with one bad field leaves the server exactly as it was rather than
/// half-applied.
async fn patch(host: &Arc<Host>, id: &str, body: &Bytes) -> Response<Body> {
    let patch: ServerPatch = match parsed(body) {
        Ok(patch) => patch,
        Err(why) => return message(StatusCode::BAD_REQUEST, &why),
    };
    let mut server = match server::load(&host.state.paths, id).await {
        Ok(server) => server,
        Err(e) => return refused(e),
    };
    if let Some(name) = patch.name {
        let name = name.trim().to_string();
        if name.is_empty() {
            return message(StatusCode::BAD_REQUEST, "the server needs a name");
        }
        server.name = name;
    }
    if let Some(notes) = patch.notes {
        server.notes = notes;
    }
    if let Some(named) = patch.settings {
        match merged_settings(&server.settings, named) {
            // The app asks about these in a dialog of the system's own, which
            // not even its own window can answer. So nor can a device, or
            // whoever has the phone.
            Ok(settings)
                if matches!(host.guard, Guard::Devices(_))
                    && server.settings.needs_a_yes(&settings).is_some() =>
            {
                return message(
                    StatusCode::BAD_REQUEST,
                    "Change this one on the computer the server is on. It lets the server reach \
                     more of that computer or of the network it is in, so somebody there has to \
                     say yes.",
                );
            }
            Ok(settings) => server.settings = settings,
            Err(why) => return message(StatusCode::BAD_REQUEST, &why),
        }
    }
    match server.save(&host.state.paths).await {
        Ok(()) => json(StatusCode::OK, &ServerState::of(server, host)),
        Err(e) => refused(e),
    }
}

/// The stored settings with the named ones laid over them.
///
/// `PATCH` is partial, and `settings` has to be partial the same way the two
/// fields beside it are. Deserialising the body straight into
/// [`server::ServerSettings`] is not: that struct carries
/// `#[serde(default)]`, which is right for reading a `server.json` written by
/// an older Geode and wrong for reading a request, because a field the caller
/// left out arrives as the *default* rather than as what is on disk. So
/// `{"memoryMb":2048}` answered 200 having also put `keepBackups` back to 10
/// and `readCommands` back on. The app never met this — it sends the whole
/// object every time — and an admin changing one setting with curl lost the
/// other seven without a word.
///
/// Done over JSON, against the record that is on disk, for two reasons. It is
/// the only place both halves exist as the same kind of thing, so what the
/// caller named can win key by key; and nothing is listed here field by
/// field, so a setting added to `ServerSettings` tomorrow merges without a
/// line of this changing. A whole object still lands as one, which is what
/// keeps a client that read `GET` and sent it all back working.
///
/// `null` is a value, not an absence: `{"keepBackups":null}` is how an admin
/// says to keep every backup ever made, and it has to reach the field rather
/// than read as a key nobody named.
///
/// A key that names no setting is refused rather than ignored. Ignoring it
/// would be the same silence this function exists to remove — somebody who
/// typed `keepBackup` would read a 200 as "saved".
fn merged_settings(
    stored: &server::ServerSettings,
    named: serde_json::Map<String, serde_json::Value>,
) -> std::result::Result<server::ServerSettings, String> {
    let mut merged = match serde_json::to_value(stored) {
        Ok(serde_json::Value::Object(fields)) => fields,
        // A struct of plain fields, so it is an object or it is nothing.
        _ => unreachable!("ServerSettings serialises to a JSON object"),
    };
    for (key, value) in named {
        // Against the stored record's own keys, so this knows the settings
        // without being told them.
        if !merged.contains_key(&key) {
            return Err(format!("'{key}' is not a server setting"));
        }
        merged.insert(key, value);
    }
    serde_json::from_value(serde_json::Value::Object(merged))
        .map_err(|e| format!("that is not a value one of those settings takes: {e}"))
}

/// Do something to a server and wait for it, on a task of its own.
///
/// A request is dropped the moment its client gives up, and what it was doing
/// is dropped with it wherever that had got to. Anything long enough for a
/// client to give up on is done here instead, so that it finishes, and holds on
/// to the server until it has: a thread writing or removing files cannot be
/// dropped along with the request that began it, and used to go on with the
/// server let go of and free to be started.
pub(super) async fn to_the_end<T: Send + 'static>(
    work: impl std::future::Future<Output = crate::error::Result<T>> + Send + 'static,
) -> crate::error::Result<T> {
    tokio::spawn(work).await.unwrap_or_else(|e| {
        Err(crate::error::Error::msg(format!("this stopped part-way through: {e}")))
    })
}

async fn delete(host: &Arc<Host>, id: &str) -> Response<Body> {
    let (host, id) = (host.clone(), id.to_string());
    answer(
        to_the_end(async move {
            let hold = host.state.servers.hold(&id, "stop the server before deleting it")?;
            let deleted = server::delete(&host.state.paths, &id).await;
            drop(hold);
            host.console.forget(&id);
            // As the app's own Delete button does: if that was the last server
            // shared, what players reach is to stop and the router's port to go.
            // Not waited for, because the router can take seconds.
            if let Some(share) = host.share.clone() {
                tokio::spawn(async move {
                    if let Ok(config) = crate::config::Config::load(&host.state.paths).await {
                        let sink = Some(host.sink.clone());
                        share.reconcile_with(&host.state.paths, &config.share, sink).await;
                    }
                });
            }
            deleted
        })
        .await,
    )
}

async fn eula(host: &Arc<Host>, id: &str) -> Response<Body> {
    let mut server = match server::load(&host.state.paths, id).await {
        Ok(server) => server,
        Err(e) => return refused(e),
    };
    match server::accept_eula(&host.state.paths, &mut server).await {
        Ok(()) => json(StatusCode::OK, &ServerState::of(server, host)),
        Err(e) => refused(e),
    }
}

/// The same function the app's Start button calls, with this host's heap
/// ceiling applied to it. Waited for, so that why it could not start is the
/// answer, though it may have a Java runtime to fetch first.
async fn start(host: &Arc<Host>, id: &str) -> Response<Body> {
    let (host, id) = (host.clone(), id.to_string());
    let start = async move {
        let state = &host.state;
        let (paths, servers) = (&state.paths, &state.servers);
        server::run::start(&host.sink, paths, &state.http, servers, &id, host.max_heap_mb).await
    };
    match to_the_end(start).await {
        Ok(started) => json(StatusCode::OK, &started),
        Err(e) => refused(e),
    }
}

/// Ask the server to stop the way an operator would, so it saves first.
async fn stop(host: &Arc<Host>, id: &str) -> Response<Body> {
    let stopping = host.state.servers.stop(id);
    json(StatusCode::OK, &serde_json::json!({ "stopping": stopping }))
}

async fn kill(host: &Arc<Host>, id: &str) -> Response<Body> {
    let killed = host.state.servers.kill(id);
    json(StatusCode::OK, &serde_json::json!({ "killed": killed }))
}

async fn command(host: &Arc<Host>, id: &str, body: &Bytes) -> Response<Body> {
    let sent: ConsoleCommand = match parsed(body) {
        Ok(sent) => sent,
        Err(why) => return message(StatusCode::BAD_REQUEST, &why),
    };
    let delivered = host.state.servers.send(id, sent.command.trim());
    json(StatusCode::OK, &serde_json::json!({ "sent": delivered }))
}

async fn properties(host: &Arc<Host>, id: &str) -> Response<Body> {
    match server::properties::read(&host.state.paths, id).await {
        Ok(properties) => json(StatusCode::OK, &properties),
        Err(e) => refused(e),
    }
}

async fn write_properties(host: &Arc<Host>, id: &str, body: &Bytes) -> Response<Body> {
    let changes: Vec<server::properties::Property> = match parsed(body) {
        Ok(changes) => changes,
        Err(why) => return message(StatusCode::BAD_REQUEST, &why),
    };
    // The server is looked up first, as `tasks` and `content` do, because
    // `properties::write` makes the folder it writes into. For an id that
    // names no server that left `servers/<id>/run/server.properties` behind —
    // a folder with no `server.json`, so the list route passes over it and
    // nothing in the app or on the host will ever mention it again, while the
    // name is taken for good: `transfer::receive` refuses an id whose folder
    // is there, and a create of a server by that name is given the next free
    // one instead. So a server that was moved away and is being moved back
    // cannot come back under its own name.
    if let Err(e) = server::load(&host.state.paths, id).await {
        return refused(e);
    }
    answer(server::properties::write(&host.state.paths, id, &changes).await)
}

async fn content(host: &Arc<Host>, id: &str, kind: &str) -> Response<Body> {
    let Some(kind) = ContentKind::parse(kind) else {
        return message(
            StatusCode::BAD_REQUEST,
            &format!("unknown content type '{kind}'"),
        );
    };
    let server = match server::load(&host.state.paths, id).await {
        Ok(server) => server,
        Err(e) => return refused(e),
    };
    let dir = match server::content_dir(&host.state.paths, id, kind).await {
        Ok(dir) => dir,
        Err(e) => return refused(e),
    };
    match crate::instance::content::list_in(&dir, &server.content, kind, &host.state.jars).await {
        Ok(items) => json(StatusCode::OK, &items),
        Err(e) => refused(e),
    }
}

/// What the server said last, for a console that has just been opened.
async fn recent(host: &Arc<Host>, id: &str) -> Response<Body> {
    match server::load(&host.state.paths, id).await {
        Ok(_) => json(StatusCode::OK, &serde_json::json!({ "lines": host.console.lines_of(id) })),
        Err(e) => refused(e),
    }
}

fn manager(host: &Host) -> Manager<'_> {
    Manager {
        paths: &host.state.paths,
        servers: &host.state.servers,
        http: &host.state.http,
    }
}

/// The four lists, and who is on. A server that cannot say who is on still has
/// lists, so why it could not is left out: the lists say what it can be asked.
async fn players(host: &Arc<Host>, id: &str) -> Response<Body> {
    // Looked up first, as `write_properties` does: an id for no server reads as
    // one with nobody on any list.
    if let Err(e) = server::load(&host.state.paths, id).await {
        return refused(e);
    }
    let lists = match manager(host).lists(id).await {
        Ok(lists) => lists,
        Err(e) => return refused(e),
    };
    let online = match lists.running {
        true => manager(host).online(id).await.ok(),
        false => None,
    };
    json(StatusCode::OK, &serde_json::json!({ "lists": lists, "online": online }))
}

/// Change who may play, and answer with how that went and the lists after it.
/// To the end, because turning the whitelist on is a command and then a file.
async fn change_players(
    host: &Arc<Host>,
    id: &str,
    change: std::result::Result<PlayerChange, String>,
) -> Response<Body> {
    let change = match change {
        Ok(change) => change,
        Err(why) => return message(StatusCode::BAD_REQUEST, &why),
    };
    let (host, id) = (host.clone(), id.to_string());
    let work = async move {
        server::load(&host.state.paths, &id).await?;
        let players = manager(&host);
        match change {
            PlayerChange::Add(list, OntoList { target, reason, level }) => {
                players.add(&id, list, &target, reason.as_deref(), level).await
            }
            PlayerChange::Remove(list, OffList { target, uuid }) => {
                players.remove(&id, list, &target, uuid.as_deref()).await
            }
            PlayerChange::Kick(Kick { name, reason }) => {
                players.kick(&id, &name, reason.as_deref()).await
            }
            PlayerChange::Whitelist(WhitelistOn { on }) => players.set_whitelist(&id, on).await,
        }
    };
    match to_the_end(work).await {
        Ok(changed) => json(StatusCode::OK, &changed),
        Err(e) => refused(e),
    }
}

async fn tasks(host: &Arc<Host>, id: &str) -> Response<Body> {
    match server::load(&host.state.paths, id).await {
        Ok(server) => json(StatusCode::OK, &server.schedules),
        Err(e) => refused(e),
    }
}

/// The whole list, edited as a unit — there are only ever a handful.
async fn write_tasks(host: &Arc<Host>, id: &str, body: &Bytes) -> Response<Body> {
    let mut schedules: Vec<server::schedule::Schedule> = match parsed(body) {
        Ok(schedules) => schedules,
        Err(why) => return message(StatusCode::BAD_REQUEST, &why),
    };
    let mut server = match server::load(&host.state.paths, id).await {
        Ok(server) => server,
        Err(e) => return refused(e),
    };
    // A new task is stamped as if it had just run, so adding one does not
    // immediately fire it. The same thing `update_server` does, for the same
    // reason.
    let now = chrono::Utc::now().timestamp();
    for schedule in &mut schedules {
        if schedule.last_run.is_none() {
            schedule.last_run = Some(now);
        }
    }
    server.schedules = schedules;
    match server.save(&host.state.paths).await {
        Ok(()) => json(StatusCode::OK, &server.schedules),
        Err(e) => refused(e),
    }
}

async fn backups(host: &Arc<Host>, id: &str) -> Response<Body> {
    match server::backup::list(&host.state.paths, id).await {
        Ok(backups) => json(StatusCode::OK, &backups),
        Err(e) => refused(e),
    }
}

/// Take a backup on a task of its own.
///
/// Answered before the archive exists, for the same reason an install is:
/// zipping a world is minutes of work, and the progress is on the console.
///
/// One at a time for each server, and refused rather than queued: a second
/// archive of a world still being archived holds nothing the first does not,
/// and is another whole world on the disk this host runs servers from.
async fn back_up(host: &Arc<Host>, id: &str) -> Response<Body> {
    let server = match server::load(&host.state.paths, id).await {
        Ok(server) => server,
        Err(e) => return refused(e),
    };
    let name = format!("server-backup:{}", server.id);
    let Some(job) = host.state.jobs.claim(&name) else {
        return message(
            StatusCode::CONFLICT,
            "this server is already being backed up — wait for that to finish",
        );
    };
    let host = host.clone();
    tokio::spawn(async move {
        let _job = job;
        let progress = Progress::new(host.sink.clone(), name);
        match server::backup::create(
            &host.state.paths,
            &host.state.servers,
            &server.id,
            &progress,
        )
        .await
        {
            Ok(_) => {
                progress.finish().await;
                // Retention is the point of the setting; applying it when a
                // new backup lands keeps the folder bounded without a sweeper.
                if let Some(keep) = server.settings.keep_backups {
                    let _ =
                        server::backup::prune(&host.state.paths, &server.id, keep as usize).await;
                }
            }
            Err(e) => progress.fail(&e.to_string()).await,
        }
    });
    accepted()
}

/// Unpack a backup over the server's files. When that is refused is
/// [`server::backup::restore`]'s to say.
///
/// Waited for, so a refusal is the answer. See [`to_the_end`].
async fn restore(host: &Arc<Host>, id: &str, name: &str) -> Response<Body> {
    let (host, id, name) = (host.clone(), id.to_string(), name.to_string());
    let restore = async move {
        let progress = Progress::new(host.sink.clone(), format!("server-restore:{id}"));
        let (paths, servers) = (&host.state.paths, &host.state.servers);
        let done = server::backup::restore(paths, servers, &id, &name, &progress).await;
        progress.settle(&done).await;
        done
    };
    answer(to_the_end(restore).await)
}

/// Which of the two a caller asked for.
///
/// The mode is the *sender's* business and decides one thing: whether the
/// server's sharing travels with it. What happens to the original afterwards is
/// not this host's to do — the side that asked for the move deletes it, once
/// this side has said the arrival is complete.
fn mode(moving: bool) -> Mode {
    if moving {
        Mode::Move
    } else {
        Mode::Copy
    }
}

/// How big a transfer of this server would be, asked before one starts.
async fn transfer_size(host: &Arc<Host>, id: &str, mode: Mode) -> Response<Body> {
    if let Err(e) = server::load(&host.state.paths, id).await {
        return refused(e);
    }
    match transfer::measure(&host.state.paths, id, mode).await {
        Ok(measure) => json(StatusCode::OK, &measure),
        Err(e) => refused(e),
    }
}

/// Stream the whole server out, for somebody taking it away.
///
/// Refused while anything is using its files, like a backup restore and for the
/// same reason, and nothing may start using them until it has gone: a world
/// read while it is being written arrives torn. Nothing here deletes
/// anything — a move's delete is a `DELETE /v1/servers/{id}` the mover sends
/// once it has verified what arrived, which is the only order that cannot lose
/// a world.
async fn leaving(host: &Arc<Host>, id: &str, mode: Mode) -> Response<Body> {
    let hold = match host.state.servers.hold(id, transfer::STOP_FIRST) {
        Ok(hold) => hold,
        Err(e) => return refused(e),
    };
    if let Err(e) = server::load(&host.state.paths, id).await {
        return refused(e);
    }

    // The admin watching this host sees the same progress the other end does.
    let progress = Progress::new(host.sink.clone(), format!("server-transfer:{id}"));
    let measured = transfer::measure(&host.state.paths, id, mode)
        .await
        .map(|m| m.bytes)
        .unwrap_or(0);
    progress.stage("Sending the server", measured).await;

    // Held by the stream, so for as long as there is anybody reading it.
    let bundle = transfer::bundle(&host.state.paths, id, mode, progress).map_ok(move |bytes| {
        let _hold = &hold;
        Frame::data(bytes)
    });
    Response::builder()
        .status(StatusCode::OK)
        .header(CONTENT_TYPE, "application/x-tar")
        .header(CACHE_CONTROL, "no-store")
        .header(transfer::DECLARED_BYTES, measured.to_string())
        .body(BodyExt::boxed(StreamBody::new(bundle)))
        .expect("a response built from fixed, valid parts")
}

/// Take a whole server that is arriving here.
///
/// The ceilings are the module header's. The id is the one in the path, which
/// has already been re-parsed, and what arrives must agree with it:
/// [`transfer::receive`] refuses a bundle made for another server.
///
/// The mode is the uploader's `?mode=move`, and it decides one thing on this
/// side: whether the server's sharing may travel with it. A sender that does
/// not say is taken to be copying, which is the shape that carries less, and a
/// bundle that then holds the sharing anyway is refused rather than unpacked —
/// so a Geode old enough to send a move without saying so cannot move a server
/// here, and is told why by the sentence naming the file it sent.
async fn arriving(
    host: &Arc<Host>,
    id: String,
    mode: Mode,
    request: Request<Incoming>,
) -> Response<Body> {
    let (asked, body) = request.into_parts();
    let body = Sent(Some(body.into_data_stream()));
    // One at a time, so the ceiling on one transfer is the ceiling on all of
    // them. Refused rather than queued: a client waiting behind a 10 GB upload
    // for an hour is a client that has timed out anyway, and holding the
    // connection costs the host the very thing it is protecting.
    let Ok(_place) = host.transfers.clone().try_acquire_owned() else {
        return message(
            StatusCode::CONFLICT,
            "another server is already being transferred onto this host — wait for it to finish",
        );
    };
    // The place an install of this id takes, and for the reason `create` takes
    // it: one still going for a server since deleted writes to the folder by id.
    let Some(_job) = host.state.jobs.claim(&format!("server:{id}")) else {
        return message(
            StatusCode::CONFLICT,
            &format!("software for a server called '{id}' is still being installed here — wait for that to finish"),
        );
    };
    // A clash that is running. `receive` refuses any clash; this says the more
    // useful thing when the server in the way cannot even be deleted yet.
    if host.state.servers.is_running(&id) {
        return message(
            StatusCode::BAD_REQUEST,
            &format!("a server called '{id}' is already running here — stop it and delete it first"),
        );
    }

    let declared = asked
        .headers
        .get(transfer::DECLARED_BYTES)
        .and_then(|value| value.to_str().ok())
        .and_then(|value| value.parse::<u64>().ok())
        .unwrap_or(0);
    if declared > transfer::MAX_BUNDLE_BYTES {
        return too_large();
    }

    let progress = Progress::new(host.sink.clone(), format!("server-transfer:{id}"));
    match transfer::receive(&host.state.paths, &id, mode, body, declared, &progress).await {
        Ok(arrived) => {
            progress.finish().await;
            json(StatusCode::CREATED, &arrived)
        }
        Err(e) => {
            progress.fail(&e.to_string()).await;
            refused(e)
        }
    }
}

/// How long to go on reading from somebody who has their answer. The app stops
/// sending when it hears one.
const HEAR_OUT: Duration = Duration::from_secs(10);

/// A server on its way here. Done with before all of it has come, the rest is
/// read and thrown away for a while: hanging up on somebody still sending can
/// take the answer along, on Windows above all, and then all they are told is
/// that this host could not be reached.
pub(super) struct Sent(pub(super) Option<BodyDataStream<Incoming>>);

impl Stream for Sent {
    type Item = hyper::Result<Bytes>;

    fn poll_next(mut self: Pin<&mut Self>, cx: &mut Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.as_mut().map_or(Poll::Ready(None), |body| body.poll_next_unpin(cx))
    }
}

impl Drop for Sent {
    fn drop(&mut self) {
        let Some(mut rest) = self.0.take() else { return };
        tokio::spawn(tokio::time::timeout(HEAR_OUT, async move {
            while let Some(Ok(_)) = rest.next().await {}
        }));
    }
}

// ---------------------------------------------------------------------------
// Answers
// ---------------------------------------------------------------------------

async fn body_of(request: Request<Incoming>) -> std::result::Result<Bytes, ()> {
    Limited::new(request.into_body(), MAX_BODY)
        .collect()
        .await
        .map(|collected| collected.to_bytes())
        .map_err(|_| ())
}

/// Returns why rather than a built refusal, so neither this nor its callers
/// carry a whole HTTP response around in an `Err`.
fn parsed<T: serde::de::DeserializeOwned>(body: &Bytes) -> std::result::Result<T, String> {
    serde_json::from_slice(body)
        .map_err(|e| format!("that is not what this route expects: {e}"))
}

/// An operation the host would not do, said in the words `Error` already has
/// for it — those are written for a person, and the person here holds the
/// token.
pub(super) fn refused(e: crate::error::Error) -> Response<Body> {
    let why = e.to_string();
    crate::ownlog::failed(None, &why);
    message(StatusCode::BAD_REQUEST, &why)
}

fn answer(result: crate::error::Result<()>) -> Response<Body> {
    match result {
        Ok(()) => json(StatusCode::OK, &serde_json::json!({ "ok": true })),
        Err(e) => refused(e),
    }
}

fn accepted() -> Response<Body> {
    json(StatusCode::ACCEPTED, &serde_json::json!({ "started": true }))
}

fn unauthorised() -> Response<Body> {
    message(StatusCode::UNAUTHORIZED, "unauthorised")
}

pub(super) fn not_found() -> Response<Body> {
    message(StatusCode::NOT_FOUND, "not found")
}

pub(super) fn too_large() -> Response<Body> {
    message(StatusCode::PAYLOAD_TOO_LARGE, "that request is too large")
}

pub fn json<T: Serialize>(status: StatusCode, value: &T) -> Response<Body> {
    let bytes = serde_json::to_vec(value).unwrap_or_default();
    Response::builder()
        .status(status)
        .header(CONTENT_TYPE, "application/json")
        .header(CACHE_CONTROL, "no-store")
        .body(whole(bytes))
        .expect("a response built from fixed, valid parts")
}

/// One buffer of bytes, as the boxed body everything here returns.
pub(super) fn whole(bytes: Vec<u8>) -> Body {
    Full::new(Bytes::from(bytes))
        .map_err(|never| match never {})
        .boxed()
}

pub fn message(status: StatusCode, text: &str) -> Response<Body> {
    json(status, &serde_json::json!({ "error": text }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A command that fails in the app is written down as it reaches the
    /// window. This is the only place a host's callers pass through.
    #[test]
    fn what_a_caller_is_refused_with_is_in_the_hosts_log() {
        refused(crate::error::Error::msg("no room on disk"));
        assert_eq!(crate::ownlog::heard(), ["failed: no room on disk"]);
    }

    /// What a real id looks like, and the shapes that would reach outside one
    /// server's folder if `server::load` were handed them.
    #[test]
    fn an_id_from_the_network_cannot_name_anything_but_a_server() {
        for real in ["survival", "sky-block-2", "s", "server-10"] {
            assert_eq!(server_id(real).as_deref(), Some(real));
        }
        for refused in [
            "",
            "..",
            "../config",
            "../../.ssh/id_rsa",
            "sur/vival",
            "survival/../../config",
            "survival.json",
            "Survival",          // slugify only ever produces lowercase
            "survival\\config",  // a separator on the other platform
            "survival\0",
            "sur vival",
            &"s".repeat(MAX_ID + 1),
        ] {
            assert!(server_id(refused).is_none(), "{refused:?} is not an id");
        }
    }

    /// Every shape Mojang has published, and the shapes that would put a jar
    /// somewhere other than the server's folder if `install_jar` were handed
    /// them.
    #[test]
    fn a_version_from_the_network_cannot_name_a_path() {
        for real in [
            "1.21.1",
            "1.21.1-pre1",
            "24w14a",
            "b1.7.3",
            "rd-132211",
            "1.16_combat-6",
            "1.RV-Pre1",
        ] {
            assert_eq!(mc_version(real).as_deref(), Some(real));
        }
        for refused in [
            "",
            "../../../tmp/evil",
            "/etc/cron.d/x",
            "1.21.1/../../x",
            "..\\windows",
            "1.21.1 ",
            "1.21.1\0",
            &"1".repeat(MAX_VERSION + 1),
        ] {
            assert!(mc_version(refused).is_none(), "{refused:?} is not a version");
        }
    }

    // -----------------------------------------------------------------------
    // Over a real socket, against a scratch directory. Nothing below reaches
    // the network or starts a Minecraft server.
    // -----------------------------------------------------------------------

    use crate::paths::Scratch;
    use crate::server::ServerKind;
    use std::collections::HashSet;

    use super::super::serve::tests::{body_of, get, host, signed, started, started_over, TOKEN};
    use crate::share::identity::Identity;

    /// One route of each shape, including the ones that would change or delete
    /// something. Written out rather than derived from the router, because the
    /// point is to notice a route added without a guard — and a list generated
    /// from the router would grow a hole in step with it.
    const EVERY_ROUTE: &[(&str, &str)] = &[
        ("GET", "/v1/host"),
        ("GET", "/v1/servers"),
        ("POST", "/v1/servers"),
        ("GET", "/v1/servers/survival"),
        ("PATCH", "/v1/servers/survival"),
        ("DELETE", "/v1/servers/survival"),
        ("POST", "/v1/servers/survival/install"),
        ("POST", "/v1/servers/survival/eula"),
        ("POST", "/v1/servers/survival/start"),
        ("POST", "/v1/servers/survival/stop"),
        ("POST", "/v1/servers/survival/kill"),
        ("POST", "/v1/servers/survival/command"),
        ("GET", "/v1/servers/survival/properties"),
        ("PUT", "/v1/servers/survival/properties"),
        ("GET", "/v1/servers/survival/content/mod"),
        ("GET", "/v1/servers/survival/tasks"),
        ("PUT", "/v1/servers/survival/tasks"),
        ("GET", "/v1/servers/survival/backups"),
        ("POST", "/v1/servers/survival/backups"),
        ("DELETE", "/v1/servers/survival/backups/old.zip"),
        ("POST", "/v1/servers/survival/backups/old.zip/restore"),
        ("GET", "/v1/servers/survival/console"),
        ("GET", "/v1/servers/survival/transfer/size"),
        ("GET", "/v1/servers/survival/transfer"),
        ("POST", "/v1/servers/survival/transfer"),
    ];

    /// A server on disk, so a refusal has something it could have reached.
    async fn with_a_server(scratch: &Scratch) -> crate::server::Server {
        crate::server::create(
            &scratch.paths,
            "Survival".into(),
            ServerKind::Paper,
            "1.21.1".into(),
        )
        .await
        .expect("a scratch directory to write into")
    }

    fn unsigned(addr: std::net::SocketAddr, method: &str, path: &str) -> String {
        super::super::serve::tests::ask(
            addr,
            &format!(
                "{method} {path} HTTP/1.1\r\nHost: localhost\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ),
        )
    }

    fn wrongly_signed(addr: std::net::SocketAddr, method: &str, path: &str) -> String {
        super::super::serve::tests::ask(
            addr,
            &format!(
                "{method} {path} HTTP/1.1\r\nHost: localhost\r\nAuthorization: Bearer \
                 0000000000000000000000\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            ),
        )
    }

    /// One request whose `Authorization` header is written out whole, so what
    /// is asserted is the header a client really sends rather than what
    /// [`signed`] chooses to send.
    fn authorised_with(addr: std::net::SocketAddr, header: &str) -> String {
        super::super::serve::tests::ask(
            addr,
            &format!(
                "GET /v1/servers HTTP/1.1\r\nHost: localhost\r\nAuthorization: {header}\r\n\
                 Content-Length: 0\r\nConnection: close\r\n\r\n"
            ),
        )
    }

    /// The whole point of the token. Every route, with none and with a wrong
    /// one, and an unknown route besides — all the same refusal, so a stranger
    /// cannot even learn which routes exist. And the server is still there
    /// afterwards, because the `DELETE` in that list was refused before
    /// anything was read from disk, let alone removed.
    ///
    /// "Every route" is every route but `/health`, which answers
    /// unauthenticated on purpose — the container healthcheck carries no
    /// credentials — and is held open by
    /// [`health_is_the_only_route_that_needs_no_token`]. The exception is
    /// written out here too, because this test's name is read elsewhere as
    /// the rule itself.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn no_route_does_anything_without_the_token() {
        let scratch = Scratch::new("daemon-auth");
        let server = with_a_server(&scratch).await;
        let listening = started(host(&scratch)).await;
        let addr = listening.local_addr;

        let mut refusals = Vec::new();
        for (method, path) in EVERY_ROUTE {
            refusals.push((*method, *path, unsigned(addr, method, path)));
            refusals.push((*method, *path, wrongly_signed(addr, method, path)));
        }
        // A route that does not exist, so "wrong token" and "no such route"
        // are not told apart either.
        refusals.push(("GET", "/v1/nothing", unsigned(addr, "GET", "/v1/nothing")));

        for (method, path, answer) in &refusals {
            assert!(
                answer.starts_with("HTTP/1.1 401 "),
                "{method} {path} answered {answer}"
            );
        }
        let bodies: HashSet<&str> = refusals
            .iter()
            .map(|(_, _, answer)| body_of(answer))
            .collect();
        assert_eq!(bodies.len(), 1, "every refusal must read alike: {bodies:?}");

        assert!(
            crate::server::load(&scratch.paths, &server.id).await.is_ok(),
            "the refused DELETE must not have touched the server"
        );
        listening.stop().await;
    }

    /// Past the token, a route that never existed, a route that will exist
    /// tomorrow, and the right route asked the wrong way are still the same
    /// answer — including an id that could only be an attempt to read
    /// something else.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_unknown_route_is_the_same_refusal_however_it_is_unknown() {
        let scratch = Scratch::new("daemon-routes");
        let listening = started(host(&scratch)).await;
        let addr = listening.local_addr;

        let refusals = [
            signed(addr, "GET", "/", None),
            signed(addr, "GET", "/v1", None),
            signed(addr, "GET", "/v1/instances", None),
            // The right route, the wrong method.
            signed(addr, "DELETE", "/v1/servers", None),
            signed(addr, "GET", "/v1/servers/survival/start", None),
            // Ids that would name something outside one server's folder if
            // they were taken at face value.
            signed(addr, "GET", "/v1/servers/..", None),
            signed(addr, "GET", "/v1/servers/../../config.json", None),
            signed(addr, "GET", "/v1/servers/..%2f..%2fconfig.json", None),
            signed(addr, "GET", "/v1/servers/Survival/properties", None),
        ];

        for answer in &refusals {
            assert!(answer.starts_with("HTTP/1.1 404 "), "{answer}");
        }
        let bodies: HashSet<&str> = refusals.iter().map(|a| body_of(a)).collect();
        assert_eq!(bodies.len(), 1, "every refusal must read alike: {bodies:?}");
        listening.stop().await;
    }

    /// `/health` is the one open route, and it must stay open because the
    /// container healthcheck calls it with no credentials at all.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn health_is_the_only_route_that_needs_no_token() {
        let scratch = Scratch::new("daemon-open");
        let listening = started(host(&scratch)).await;
        let answer = get(listening.local_addr, "/health");
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        listening.stop().await;
    }

    /// The scheme is case-insensitive and the token is not, and nothing else
    /// in this file would notice if that were the other way round: every
    /// signed request here goes through [`signed`], which writes one spelling.
    ///
    /// A Windows HTTP stack sent `bearer` with the right token and was
    /// refused. RFC 7235 makes the auth scheme case-insensitive, so that
    /// client was conforming and this host was wrong. The other half matters
    /// just as much: what follows the scheme is the secret, so a token in the
    /// wrong case, under a scheme this host does not speak, or with no scheme
    /// at all, is refused exactly as a wrong token is.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_scheme_is_case_insensitive_and_the_token_is_not() {
        let scratch = Scratch::new("daemon-scheme");
        let listening = started(host(&scratch)).await;
        let addr = listening.local_addr;

        for scheme in ["Bearer", "bearer", "BEARER", "BeArEr"] {
            let answer = authorised_with(addr, &format!("{scheme} {TOKEN}"));
            assert!(
                answer.starts_with("HTTP/1.1 200 "),
                "`{scheme}` is the same scheme as `Bearer`, got {answer}"
            );
        }

        for refused in [
            // The token itself, which is not a scheme.
            format!("Bearer {}", TOKEN.to_uppercase()),
            // A scheme this host does not speak, carrying the real token.
            format!("Basic {TOKEN}"),
            // No scheme at all, which is not a bearer credential.
            TOKEN.to_string(),
        ] {
            let answer = authorised_with(addr, &refused);
            assert!(
                answer.starts_with("HTTP/1.1 401 "),
                "{refused:?} answered {answer}"
            );
        }
        listening.stop().await;
    }

    /// A body is the one thing a caller chooses the size of, so it has a
    /// ceiling. Refused rather than collected, and the server is unchanged.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_body_past_the_ceiling_is_refused_rather_than_held() {
        let scratch = Scratch::new("daemon-body");
        let server = with_a_server(&scratch).await;
        let listening = started(host(&scratch)).await;

        let huge = format!(
            r#"{{"name":"{}","notes":""}}"#,
            "n".repeat(MAX_BODY + 1024)
        );
        let answer = signed(
            listening.local_addr,
            "PATCH",
            &format!("/v1/servers/{}", server.id),
            Some(&huge),
        );
        assert!(answer.starts_with("HTTP/1.1 413 "), "{answer}");

        let unchanged = crate::server::load(&scratch.paths, &server.id).await.unwrap();
        assert_eq!(unchanged.name, "Survival");
        listening.stop().await;
    }

    /// The list, and an edit, against the same files the app reads — so this
    /// proves the routes reach `server::` and not a copy of it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_api_lists_and_edits_the_servers_on_this_host() {
        let scratch = Scratch::new("daemon-crud");
        let server = with_a_server(&scratch).await;
        let listening = started(host(&scratch)).await;
        let addr = listening.local_addr;

        let listed = signed(addr, "GET", "/v1/servers", None);
        assert!(listed.starts_with("HTTP/1.1 200 "), "{listed}");
        let listed: serde_json::Value = serde_json::from_str(body_of(&listed)).unwrap();
        assert_eq!(listed[0]["id"], server.id.as_str());
        assert_eq!(listed[0]["name"], "Survival");
        // Nothing is running, and a server whose jar was never fetched is not
        // installed — both facts a caller cannot work out from the record.
        assert_eq!(listed[0]["running"], false);
        assert_eq!(listed[0]["installed"], false);

        let renamed = signed(
            addr,
            "PATCH",
            &format!("/v1/servers/{}", server.id),
            Some(r#"{"name":"Survival Two","notes":"moved here"}"#),
        );
        assert!(renamed.starts_with("HTTP/1.1 200 "), "{renamed}");
        let reloaded = crate::server::load(&scratch.paths, &server.id).await.unwrap();
        assert_eq!(reloaded.name, "Survival Two");
        assert_eq!(reloaded.notes, "moved here");

        listening.stop().await;
    }

    /// One setting's own key taken out, so what is left is every setting the
    /// caller did not name.
    fn without(key: &str, settings: &serde_json::Value) -> serde_json::Value {
        let mut settings = settings.clone();
        settings
            .as_object_mut()
            .expect("settings are an object")
            .remove(key);
        settings
    }

    /// A `PATCH` naming one setting changes one setting.
    ///
    /// What was measured: `keepBackups` stored as 3, then
    /// `{"settings":{"memoryMb":2048}}`, and the answer came back saying
    /// `keepBackups` was 10 — the serde default, not the stored 3. Seven
    /// settings nobody had mentioned went back to their defaults, on disk and
    /// in the reply. The app never met it because it sends the whole object
    /// every time, which is also why nothing here noticed: the only test of
    /// this route sent `name` and `notes`.
    ///
    /// The comparison is deliberately not a list of fields. It serialises the
    /// record before and after, drops the one key that was named, and asserts
    /// the rest is identical — so a setting added to `ServerSettings` next
    /// year is covered by this without anybody remembering to come back here.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_partial_settings_patch_changes_only_what_it_names() {
        let scratch = Scratch::new("daemon-settings-merge");
        let server = with_a_server(&scratch).await;
        let listening = started(host(&scratch)).await;
        let addr = listening.local_addr;
        let path = format!("/v1/servers/{}", server.id);

        // The whole object first, as a client that read `GET` and sent it all
        // back does. That has to keep landing as one.
        let whole = server::ServerSettings {
            memory_mb: 1024,
            keep_backups: Some(3),
            auto_restart: true,
            ..Default::default()
        };
        let answer = signed(
            addr,
            "PATCH",
            &path,
            Some(&serde_json::json!({ "settings": whole }).to_string()),
        );
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        let stored = crate::server::load(&scratch.paths, &server.id).await.unwrap();
        assert_eq!(stored.settings.memory_mb, 1024);
        assert_eq!(stored.settings.keep_backups, Some(3));
        assert!(stored.settings.auto_restart);
        let before = serde_json::to_value(&stored.settings).unwrap();

        // And now one setting, named on its own.
        let answer = signed(
            addr,
            "PATCH",
            &path,
            Some(r#"{"settings":{"memoryMb":2048}}"#),
        );
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        let stored = crate::server::load(&scratch.paths, &server.id).await.unwrap();
        assert_eq!(stored.settings.memory_mb, 2048);
        let after = serde_json::to_value(&stored.settings).unwrap();
        assert_eq!(
            without("memoryMb", &after),
            without("memoryMb", &before),
            "a setting the caller never named was changed"
        );

        // The reply says what is on disk, since that is what an admin reads to
        // check the change took — and it was the reply that said 10.
        let replied: serde_json::Value = serde_json::from_str(body_of(&answer)).unwrap();
        assert_eq!(replied["settings"], after);

        // `null` is a value, not an absence: it is how an admin says to keep
        // every backup ever made, so it has to reach the field rather than
        // read as a key nobody named.
        let answer = signed(
            addr,
            "PATCH",
            &path,
            Some(r#"{"settings":{"keepBackups":null}}"#),
        );
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        let stored = crate::server::load(&scratch.paths, &server.id).await.unwrap();
        assert_eq!(stored.settings.keep_backups, None);
        assert_eq!(stored.settings.memory_mb, 2048, "and nothing else moved");

        listening.stop().await;
    }

    /// A key that names no setting, and a value a setting cannot take, are
    /// both refused — and refused before anything is written, including the
    /// `name` sent in the same body.
    ///
    /// Ignoring the key would be the same silence the merge exists to remove:
    /// `keepBackup` is not `keepBackups`, and a 200 would read as "saved".
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_settings_key_that_names_nothing_is_refused() {
        let scratch = Scratch::new("daemon-settings-typo");
        let server = with_a_server(&scratch).await;
        let listening = started(host(&scratch)).await;
        let addr = listening.local_addr;
        let path = format!("/v1/servers/{}", server.id);

        let answer = signed(
            addr,
            "PATCH",
            &path,
            Some(r#"{"name":"Renamed","settings":{"keepBackup":3}}"#),
        );
        assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
        assert!(
            body_of(&answer).contains("'keepBackup' is not a server setting"),
            "it should name the key: {}",
            body_of(&answer)
        );

        let answer = signed(
            addr,
            "PATCH",
            &path,
            Some(r#"{"name":"Renamed","settings":{"memoryMb":"lots"}}"#),
        );
        assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
        assert!(
            body_of(&answer).contains("not a value"),
            "it should say the value is wrong: {}",
            body_of(&answer)
        );

        let stored = crate::server::load(&scratch.paths, &server.id).await.unwrap();
        assert_eq!(
            stored.settings.keep_backups,
            server::ServerSettings::default().keep_backups,
            "a refused patch must leave the settings alone"
        );
        assert_eq!(
            stored.name, "Survival",
            "a body with one bad field writes none of it"
        );

        listening.stop().await;
    }

    /// A name long enough to outgrow [`MAX_ID`] must not leave a server on
    /// disk that this API will not touch: it would list, and every route for
    /// it would answer the same 404 as a route that does not exist.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_name_too_long_to_address_makes_no_server_at_all() {
        let scratch = Scratch::new("daemon-long-name");
        let listening = started(host(&scratch)).await;
        let addr = listening.local_addr;

        // Over [`MAX_ID`] and well inside the 255 bytes a filename may be, so
        // what refuses this is the guard and not the filesystem.
        let name = "survival ".repeat(13);
        assert!(crate::instance::slugify(&name).len() > MAX_ID);
        let answer = signed(
            addr,
            "POST",
            "/v1/servers",
            Some(&format!(
                r#"{{"name":"{name}","kind":"paper","mcVersion":"1.21.1"}}"#
            )),
        );
        assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
        assert!(body_of(&answer).contains("too long"), "{}", body_of(&answer));

        let listed = signed(addr, "GET", "/v1/servers", None);
        let listed: serde_json::Value = serde_json::from_str(body_of(&listed)).unwrap();
        assert_eq!(
            listed.as_array().map(Vec::len),
            Some(0),
            "a server nothing here can reach was left behind: {listed}"
        );

        // And a name that does fit is still made, so the guard is on the
        // length and not on the route.
        let fine = signed(
            addr,
            "POST",
            "/v1/servers",
            Some(r#"{"name":"Survival","kind":"paper","mcVersion":"1.21.1"}"#),
        );
        assert!(fine.starts_with("HTTP/1.1 202 "), "{fine}");
        listening.stop().await;
    }

    /// And the route turns one away rather than storing it and finding out
    /// when the install writes the jar.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_version_that_is_a_path_makes_no_server_at_all() {
        let scratch = Scratch::new("daemon-version");
        let listening = started(host(&scratch)).await;
        let addr = listening.local_addr;

        let answer = signed(
            addr,
            "POST",
            "/v1/servers",
            Some(r#"{"name":"Survival","kind":"paper","mcVersion":"../../../../tmp/x"}"#),
        );
        assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
        assert!(
            body_of(&answer).contains("not a Minecraft version"),
            "{}",
            body_of(&answer)
        );

        let listed = signed(addr, "GET", "/v1/servers", None);
        let listed: serde_json::Value = serde_json::from_str(body_of(&listed)).unwrap();
        assert_eq!(listed.as_array().map(Vec::len), Some(0), "{listed}");
        listening.stop().await;
    }

    /// `server.properties` through the API is the same file the app edits.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn properties_written_through_the_api_are_read_back_from_the_file() {
        let scratch = Scratch::new("daemon-props");
        let server = with_a_server(&scratch).await;
        let listening = started(host(&scratch)).await;
        let path = format!("/v1/servers/{}/properties", server.id);

        let written = signed(
            listening.local_addr,
            "PUT",
            &path,
            Some(r#"[{"key":"motd","value":"Geode host"},{"key":"max-players","value":"12"}]"#),
        );
        assert!(written.starts_with("HTTP/1.1 200 "), "{written}");

        let read = signed(listening.local_addr, "GET", &path, None);
        let read: Vec<crate::server::properties::Property> =
            serde_json::from_str(body_of(&read)).unwrap();
        let motd = read.iter().find(|p| p.key == "motd").expect("motd was set");
        assert_eq!(motd.value, "Geode host");
        // Written through `properties::write`, so it is on disk and not only
        // in an answer.
        let on_disk = crate::server::properties::read(&scratch.paths, &server.id)
            .await
            .unwrap();
        assert!(on_disk.iter().any(|p| p.key == "max-players" && p.value == "12"));

        listening.stop().await;
    }

    /// A `PUT` of properties for an id that names no server writes nothing.
    ///
    /// `properties::write` makes the folder it writes into, so this route left
    /// `servers/<id>/run/server.properties` behind for any id at all: a folder
    /// with no `server.json`, which the list route passes over and nothing
    /// here ever mentions again, while the name is taken for good — a transfer
    /// of a server by that name is refused by the clash it causes, and a
    /// create is given the next free name instead. One `PUT` with a typo in
    /// the id was enough to stop that server ever being moved back here.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn writing_properties_for_a_server_that_is_not_here_reserves_no_name() {
        let scratch = Scratch::new("daemon-props-ghost");
        let listening = started(host(&scratch)).await;

        let answer = signed(
            listening.local_addr,
            "PUT",
            "/v1/servers/survival/properties",
            Some(r#"[{"key":"motd","value":"Geode host"}]"#),
        );
        assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
        assert!(
            body_of(&answer).contains("was not found"),
            "it should say the server is not here: {}",
            body_of(&answer)
        );
        assert!(
            !scratch.paths.server("survival").exists(),
            "a write for a server that is not here took its name"
        );

        listening.stop().await;
    }

    /// What the console is told next. Long enough for a busy machine to ask
    /// every Java it has which version it is, which a start does before it says
    /// anything.
    async fn next(
        console: &mut tokio::sync::broadcast::Receiver<Arc<console::Event>>,
    ) -> serde_json::Value {
        let event = tokio::time::timeout(std::time::Duration::from_secs(60), console.recv());
        event.await.expect("the console heard nothing more").unwrap().payload.clone()
    }

    /// A client that hangs up on a restore has not stopped it, so the server
    /// stays held until the last file is back, and the console is told when.
    ///
    /// A pipe standing where `level.dat` goes keeps the unpacking open for as
    /// long as nothing reads the other end.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_client_that_hangs_up_does_not_let_go_of_a_restore() {
        use std::io::Write;
        use std::time::Duration;

        let scratch = Scratch::new("daemon-restore-hangup");
        let id = with_a_server(&scratch).await.id;
        let level = scratch.paths.server_run(&id).join("level.dat");
        std::fs::create_dir_all(level.parent().unwrap()).unwrap();
        std::fs::write(&level, b"LEVEL").unwrap();
        let host = host(&scratch);
        let servers = host.state.servers.clone();
        let taken = server::backup::create(&scratch.paths, &servers, &id, &Progress::silent("test"))
            .await
            .unwrap();
        std::fs::remove_file(&level).unwrap();
        crate::paths::pipe(&level);
        let mut console = host.console.subscribe();
        let listening = started(host).await;

        let mut client = std::net::TcpStream::connect(listening.local_addr).unwrap();
        write!(
            client,
            "POST /v1/servers/{id}/backups/{}/restore HTTP/1.1\r\nHost: localhost\r\n\
             Authorization: Bearer {TOKEN}\r\nContent-Length: 0\r\n\r\n",
            taken.name
        )
        .unwrap();
        assert_eq!(next(&mut console).await["stage"], "Restoring a backup");
        drop(client);
        // Long enough for the listener to have noticed. Were it not, this
        // could only pass when it should not, never the other way round.
        tokio::time::sleep(Duration::from_millis(300)).await;
        let held = servers.is_restoring(&id);

        // Before anything is asserted, or a failure would hang on the pipe.
        let _reader = std::fs::OpenOptions::new().read(true).write(true).open(&level).unwrap();
        assert!(held, "let go of with the backup still going back");
        let mut last = next(&mut console).await;
        while last["done"] != true {
            last = next(&mut console).await;
        }
        assert_eq!(last["error"], serde_json::Value::Null);
        assert!(!servers.is_restoring(&id));
        listening.stop().await;
    }

    /// A process is only the last thing that can be using a server's files.
    /// Asked about nothing else, a delete took the folder away from under a
    /// backup still going back over it, and a move sent half of each away and
    /// then had it deleted.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_server_in_use_is_neither_deleted_nor_sent_away() {
        let scratch = Scratch::new("daemon-in-use");
        let id = with_a_server(&scratch).await.id;
        let host = host(&scratch);
        let servers = host.state.servers.clone();
        let listening = started(host).await;
        let refused = |saying: &str| {
            for (method, path) in [
                ("DELETE", format!("/v1/servers/{id}")),
                ("GET", format!("/v1/servers/{id}/transfer?mode=move")),
            ] {
                let answer = signed(listening.local_addr, method, &path, None);
                assert!(answer.starts_with("HTTP/1.1 400 "), "{method}: {answer}");
                assert!(body_of(&answer).contains(saying), "{method}: {answer}");
            }
            assert!(scratch.paths.server(&id).join("server.json").exists());
        };

        let restoring = servers.claim_restore(&id).unwrap();
        refused("Wait for the backup to finish being restored");
        drop(restoring);
        let archiving = servers.claim_backup(&id).unwrap();
        refused("Wait for the backup being taken");
        drop(archiving);
        let starting = servers.claim_start(&id).unwrap();
        refused("Wait for the server to finish starting");
        let _console = servers.fake_start(&id, ServerKind::Paper);
        drop(starting);
        refused("stop the server before");
        servers.remove(&id);

        let answer = signed(listening.local_addr, "DELETE", &format!("/v1/servers/{id}"), None);
        assert!(answer.starts_with("HTTP/1.1 200 "), "nothing is using it now: {answer}");
        listening.stop().await;
    }

    /// A start can be a Java runtime to fetch first, which is longer than most
    /// clients wait. One that hung up took the start with it, half-way through
    /// whatever it was doing, and the console was never told it was over.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_client_that_hangs_up_does_not_stop_a_start() {
        use std::io::Write;
        use std::time::Duration;

        let scratch = Scratch::new("daemon-start-hangup");
        let mut server = with_a_server(&scratch).await;
        server.jar = "server.jar".into();
        // One this machine does not have, so it has to be asked for.
        server.java_major = Some(9999);
        server.save(&scratch.paths).await.unwrap();
        let run = scratch.paths.server_run(&server.id);
        std::fs::write(run.join("server.jar"), b"").unwrap();
        std::fs::write(run.join("server.properties"), "server-port=0\n").unwrap();
        let (host, upstream) = host_asking_nobody(&scratch);
        let servers = host.state.servers.clone();
        let mut console = host.console.subscribe();
        let listening = started(host).await;

        let mut client = std::net::TcpStream::connect(listening.local_addr).unwrap();
        write!(
            client,
            "POST /v1/servers/{}/start HTTP/1.1\r\nHost: localhost\r\n\
             Authorization: Bearer {TOKEN}\r\nContent-Length: 0\r\n\r\n",
            server.id
        )
        .unwrap();
        assert_eq!(next(&mut console).await["stage"], "Finding Java 9999");
        drop(client);
        // Long enough for the listener to have noticed, as with a restore.
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert_eq!(servers.starting_count(), 1, "the start went with the client");

        drop(upstream);
        let mut last = next(&mut console).await;
        while last["done"] != true {
            last = next(&mut console).await;
        }
        assert_ne!(last["error"], serde_json::Value::Null, "there was no Java to be had");
        listening.stop().await;
    }

    /// A folder is removed a file at a time by a thread that knows nothing of
    /// the request that asked, so a client that hangs up has not stopped it.
    /// The server stays held until the last file has gone: let go of before
    /// that, it could be started on what was left of its world.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_client_that_hangs_up_does_not_let_go_of_a_delete() {
        use std::io::Write;
        use std::time::Duration;

        let scratch = Scratch::new("daemon-delete-hangup");
        let id = with_a_server(&scratch).await.id;
        // Enough of them that removing them outlasts noticing the hang-up.
        let world = scratch.paths.server_run(&id).join("world");
        std::fs::create_dir_all(&world).unwrap();
        for i in 0..20_000 {
            std::fs::File::create(world.join(i.to_string())).unwrap();
        }
        let folder = scratch.paths.server(&id);
        let host = host(&scratch);
        let servers = host.state.servers.clone();
        let listening = started(host).await;

        let mut client = std::net::TcpStream::connect(listening.local_addr).unwrap();
        write!(
            client,
            "DELETE /v1/servers/{id} HTTP/1.1\r\nHost: localhost\r\n\
             Authorization: Bearer {TOKEN}\r\nContent-Length: 0\r\n\r\n"
        )
        .unwrap();
        while !servers.is_held(&id) && folder.exists() {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        drop(client);
        while servers.is_held(&id) {
            tokio::time::sleep(Duration::from_millis(1)).await;
        }
        assert!(!folder.exists(), "let go of with the server half deleted");
        listening.stop().await;
    }

    /// Whether it is running was asked once, before a transfer that lasts as
    /// long as the world is big. Started half-way through, the server is sent
    /// as it was in places and as it is in others, and then a move deletes it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_server_is_not_started_or_deleted_while_it_is_being_sent() {
        use std::io::{Read, Write};

        let scratch = Scratch::new("daemon-sending");
        let id = with_a_server(&scratch).await.id;
        // More than the sockets between the two will hold, so the sending waits
        // for a client that has stopped reading.
        let world = std::fs::File::create(scratch.paths.server_run(&id).join("r.0.0.mca")).unwrap();
        world.set_len(256 * 1024 * 1024).unwrap();
        let listening = started(host(&scratch)).await;
        let addr = listening.local_addr;
        let start = || signed(addr, "POST", &format!("/v1/servers/{id}/start"), None);

        let mut client = std::net::TcpStream::connect(addr).unwrap();
        write!(
            client,
            "GET /v1/servers/{id}/transfer?mode=move HTTP/1.1\r\nHost: localhost\r\n\
             Authorization: Bearer {TOKEN}\r\n\r\n"
        )
        .unwrap();
        client.read_exact(&mut [0; 64 * 1024]).unwrap();

        let answer = start();
        assert!(body_of(&answer).contains("Wait for Geode to finish with this server"), "{answer}");
        let answer = signed(addr, "DELETE", &format!("/v1/servers/{id}"), None);
        assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
        assert!(scratch.paths.server(&id).join("server.json").exists());

        // Given up on, the server is let go, and gets as far as one with no
        // software ever does.
        drop(client);
        for _ in 0..200 {
            if !body_of(&start()).contains("Wait for Geode") {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        let answer = start();
        assert!(body_of(&answer).contains("install one before starting it"), "{answer}");
        listening.stop().await;
    }

    /// A refused operation says why, in the words `Error` already has for it:
    /// the holder of the token administers this machine, and "400" on its own
    /// would send them to the container logs to find out what went wrong.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn starting_a_server_with_no_software_says_so() {
        let scratch = Scratch::new("daemon-start");
        let server = with_a_server(&scratch).await;
        let listening = started(host(&scratch)).await;

        let answer = signed(
            listening.local_addr,
            "POST",
            &format!("/v1/servers/{}/start", server.id),
            None,
        );
        assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
        assert!(
            body_of(&answer).contains("install one before starting it"),
            "it should say what to do: {}",
            body_of(&answer)
        );
        assert!(
            !crate::server::run::ServerRegistry::default().is_running(&server.id),
            "nothing should have started"
        );
        listening.stop().await;
    }

    /// Scheduled work is the reason a host is worth having, and a task added
    /// through the API must behave like one added in the app: stamped as if it
    /// had just run, so saving the list does not immediately fire everything
    /// in it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_task_added_through_the_api_does_not_fire_the_moment_it_is_saved() {
        let scratch = Scratch::new("daemon-tasks");
        let server = with_a_server(&scratch).await;
        let listening = started(host(&scratch)).await;
        let path = format!("/v1/servers/{}/tasks", server.id);

        let saved = signed(
            listening.local_addr,
            "PUT",
            &path,
            Some(
                r#"[{"id":"nightly","action":{"kind":"backup"},"everyMinutes":1440,"enabled":true}]"#,
            ),
        );
        assert!(saved.starts_with("HTTP/1.1 200 "), "{saved}");

        let stored = crate::server::load(&scratch.paths, &server.id).await.unwrap();
        let task = stored.schedules.first().expect("the task was saved");
        assert_eq!(task.id, "nightly");
        assert!(task.last_run.is_some(), "an unstamped task runs at once");
        assert!(
            !crate::server::schedule::is_due(task, chrono::Utc::now().timestamp()),
            "a task just added is not already due"
        );

        let read = signed(listening.local_addr, "GET", &path, None);
        assert!(read.contains("nightly"), "{read}");
        listening.stop().await;
    }

    /// The console route is a WebSocket. A plain `GET` of it says so rather
    /// than reading as a route that is not there, which is the one case where
    /// being specific helps: the token has already matched.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn the_console_route_says_it_is_a_websocket() {
        let scratch = Scratch::new("daemon-console");
        let server = with_a_server(&scratch).await;
        let listening = started(host(&scratch)).await;

        let answer = signed(
            listening.local_addr,
            "GET",
            &format!("/v1/servers/{}/console", server.id),
            None,
        );
        assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
        assert!(body_of(&answer).contains("WebSocket"), "{answer}");
        listening.stop().await;
    }

    /// And it upgrades when asked properly — the handshake, over a real
    /// socket, so what is asserted is what a client would receive.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_console_request_with_the_token_is_handed_the_socket() {
        let scratch = Scratch::new("daemon-upgrade");
        let server = with_a_server(&scratch).await;
        let listening = started(host(&scratch)).await;

        let answer = super::super::serve::tests::ask(
            listening.local_addr,
            &format!(
                "GET /v1/servers/{}/console HTTP/1.1\r\nHost: localhost\r\n\
                 Authorization: Bearer {TOKEN}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
                 Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n",
                server.id
            ),
        );
        assert!(answer.starts_with("HTTP/1.1 101 "), "{answer}");
        assert!(
            answer.contains("sec-websocket-accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo="),
            "{answer}"
        );
        listening.stop().await;
    }

    /// A console asked for by an id nothing answers to is refused, not
    /// upgraded.
    ///
    /// The handshake used to succeed for any id at all: the client got its
    /// 101, then waited for ever on a console that could never produce a
    /// line, its typed commands went nowhere, and the socket held one of this
    /// host's console permits until somebody noticed. A stale id in a saved
    /// tab is enough to reach it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_console_for_a_server_that_is_not_there_is_refused() {
        let scratch = Scratch::new("daemon-console-ghost");
        let _server = with_a_server(&scratch).await;
        let listening = started(host(&scratch)).await;

        let answer = super::super::serve::tests::ask(
            listening.local_addr,
            "GET /v1/servers/not-a-server/console HTTP/1.1\r\nHost: localhost\r\n\
             Authorization: Bearer {TOKEN}\r\nUpgrade: websocket\r\nConnection: Upgrade\r\n\
             Sec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\nSec-WebSocket-Version: 13\r\n\r\n"
                .replace("{TOKEN}", TOKEN)
                .as_str(),
        );
        assert!(
            !answer.starts_with("HTTP/1.1 101 "),
            "a server that does not exist was handed a console: {answer}"
        );
        assert!(answer.starts_with("HTTP/1.1 400 "), "{answer}");
        listening.stop().await;
    }

    /// The whole feature, over a real socket and TLS: a server pushed from one machine
    /// to a host, and then brought back onto a third that has never seen it.
    ///
    /// Here rather than beside `remote`'s own tests because this is the only
    /// place both halves exist — these routes are this module's, and the
    /// listener the test needs is `serve`'s.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_server_pushed_to_a_host_arrives_whole_and_can_be_brought_back() {
        let here = Scratch::new("daemon-push-from");
        let there = Scratch::new("daemon-push-to");
        let back = Scratch::new("daemon-push-back");

        let server = with_a_server(&here).await;
        tokio::fs::write(
            here.paths.server_run(&server.id).join("world.dat"),
            b"a world",
        )
        .await
        .unwrap();

        let (_, listening, cupboard) = encrypted(&there).await;

        let arrived = crate::remote::push(
            &here.paths,
            &cupboard,
            &server.id,
            Mode::Copy,
            &Progress::silent("t"),
        )
        .await
        .expect("the host takes it");
        assert!(arrived.files >= 2, "server.json and the world at least");
        assert_eq!(
            tokio::fs::read(there.paths.server_run(&server.id).join("world.dat")).await.unwrap(),
            b"a world"
        );
        // Listed with nothing told to invalidate a cache: the list route reads
        // `servers/` from disk every time, which is why a server can arrive at
        // all.
        let listed = crate::remote::servers(&cupboard).await.unwrap();
        assert!(listed.iter().any(|one| one.id == server.id), "{listed:?}");

        // And off it again, onto a machine that has never seen it.
        crate::remote::pull(
            &back.paths,
            &cupboard,
            &server.id,
            Mode::Copy,
            &Progress::silent("t"),
        )
        .await
        .expect("the host sends it back");
        assert_eq!(
            tokio::fs::read(back.paths.server_run(&server.id).join("world.dat")).await.unwrap(),
            b"a world"
        );

        // A second push of the same server is refused by name rather than
        // unpacked over the top of the first.
        let refused = crate::remote::push(
            &here.paths,
            &cupboard,
            &server.id,
            Mode::Copy,
            &Progress::silent("t"),
        )
        .await
        .expect_err("the host already has it");
        assert!(refused.to_string().contains("already there"), "{refused}");
        assert_eq!(
            tokio::fs::read(there.paths.server_run(&server.id).join("world.dat")).await.unwrap(),
            b"a world",
            "the refused transfer must not have touched what was there"
        );

        listening.stop().await;
    }

    /// How big it would be, asked before anybody commits an uplink to it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_host_says_how_big_a_transfer_would_be_before_it_starts() {
        let scratch = Scratch::new("daemon-transfer-size");
        let server = with_a_server(&scratch).await;
        tokio::fs::create_dir_all(scratch.paths.server_backups(&server.id)).await.unwrap();
        tokio::fs::write(
            scratch.paths.server_backups(&server.id).join("old.zip"),
            vec![3u8; 1024],
        )
        .await
        .unwrap();

        let listening = started(host(&scratch)).await;
        let measured = crate::remote::measure(&a_host(listening.local_addr), &server.id, Mode::Copy)
            .await
            .expect("the size route answers");
        assert_eq!(measured.backup_files, 1);
        assert_eq!(measured.backup_bytes, 1024);
        assert!(measured.bytes > 1024, "the total is more than the backups");
        listening.stop().await;
    }

    /// Neither direction while a process has the world open. Said rather than
    /// done, because the alternative is a world copied while it is being
    /// written — which arrives looking fine.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_running_server_is_not_transferred_either_way() {
        let scratch = Scratch::new("daemon-transfer-running");
        let server = with_a_server(&scratch).await;
        let host = host(&scratch);
        let (_typed, _console) = host
            .state
            .servers
            .fake_start(&server.id, crate::server::ServerKind::Paper);
        let listening = started(host.clone()).await;
        let addr = listening.local_addr;

        let out = signed(addr, "GET", &format!("/v1/servers/{}/transfer", server.id), None);
        assert!(out.starts_with("HTTP/1.1 400 "), "{out}");
        assert!(body_of(&out).contains("stop the server"), "{out}");

        let in_ = signed(addr, "POST", &format!("/v1/servers/{}/transfer", server.id), Some(""));
        assert!(in_.starts_with("HTTP/1.1 400 "), "{in_}");
        assert!(body_of(&in_).contains("already running"), "{in_}");

        listening.stop().await;
    }

    /// One at a time. A staging directory is the largest thing the holder of
    /// the token can make this host allocate, so the ceiling on one transfer
    /// is only a ceiling if there is one of them.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn only_one_server_is_taken_at_a_time() {
        let scratch = Scratch::new("daemon-transfer-one");
        let host = host(&scratch);
        // Held as a transfer in flight would hold it.
        let held = host.transfers.clone().try_acquire_owned().expect("the only place");
        let listening = started(host.clone()).await;
        let addr = listening.local_addr;

        let refused = signed(addr, "POST", "/v1/servers/other/transfer", Some(""));
        assert!(refused.starts_with("HTTP/1.1 409 "), "{refused}");
        assert!(
            body_of(&refused).contains("already being transferred"),
            "the refusal should say to wait: {refused}"
        );

        // And the next one is taken, once the place is free.
        drop(held);
        let after = signed(addr, "POST", "/v1/servers/other/transfer", Some(""));
        assert!(
            !after.starts_with("HTTP/1.1 409 "),
            "the cap is on transfers at once, not transfers ever: {after}"
        );

        listening.stop().await;
    }

    /// A host whose every question for the internet goes to the listener beside
    /// it, which takes the connection and never answers: a download that is
    /// under way for as long as the test wants it to be, off the network, and
    /// that fails once the listener is dropped.
    fn host_asking_nobody(scratch: &Scratch) -> (Arc<Host>, std::net::TcpListener) {
        let upstream = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let silence = format!("http://{}", upstream.local_addr().unwrap());
        let mut state = crate::state::AppState::new(
            scratch.paths.clone(),
            crate::config::Config::default(),
        );
        state.http = reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(&silence).unwrap())
            .build()
            .unwrap();
        let token = super::super::token::Token::new(TOKEN);
        (Arc::new(Host::new(Arc::new(state), token, None)), upstream)
    }

    /// Ask for a job until this host will take it, which is until the one
    /// before it is over.
    fn until_accepted(addr: std::net::SocketAddr, path: &str) {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(30);
        loop {
            let answer = signed(addr, "POST", path, None);
            if answer.starts_with("HTTP/1.1 202 ") {
                return;
            }
            assert!(
                answer.starts_with("HTTP/1.1 409 ") && std::time::Instant::now() < deadline,
                "the place a finished job held was never given back: {answer}"
            );
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
    }

    /// A backup answers 202 and carries on without the connection, so a client
    /// stuck retrying had one whole archive of the same world started for
    /// every request it sent.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_server_is_backed_up_once_at_a_time() {
        let scratch = Scratch::new("daemon-backup-one");
        let host = host(&scratch);
        let paths = &scratch.paths;
        for name in ["Survival", "Creative"] {
            let server = server::create(paths, name.into(), ServerKind::Paper, "1.21.1".into())
                .await
                .unwrap();
            let run = paths.server_run(&server.id);
            tokio::fs::create_dir_all(&run).await.unwrap();
            tokio::fs::write(run.join("level.dat"), b"a world").await.unwrap();
        }
        // Running, so the backup waits for the world to be written down before
        // it starts — which is what holds the first one open while the second
        // is asked for.
        let _survival = host.state.servers.fake_start("survival", ServerKind::Paper);
        let listening = started(host.clone()).await;
        let addr = listening.local_addr;

        let first = signed(addr, "POST", "/v1/servers/survival/backups", None);
        assert!(first.starts_with("HTTP/1.1 202 "), "{first}");
        let second = signed(addr, "POST", "/v1/servers/survival/backups", None);
        assert!(second.starts_with("HTTP/1.1 409 "), "{second}");
        assert!(
            body_of(&second).contains("already being backed up"),
            "the refusal should say what to wait for: {second}"
        );

        // One server's backup is no reason to refuse another's.
        let other = signed(addr, "POST", "/v1/servers/creative/backups", None);
        assert!(other.starts_with("HTTP/1.1 202 "), "{other}");

        // And it is at a time, not ever.
        until_accepted(addr, "/v1/servers/survival/backups");
        assert_eq!(
            server::backup::list(paths, "survival").await.unwrap().len(),
            1,
            "the refused request took a backup anyway"
        );

        listening.stop().await;
    }

    /// The same for an install, which fetches tens of megabytes into one
    /// folder — or compiles Spigot — for every request that starts one.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_servers_software_is_fetched_once_at_a_time() {
        let scratch = Scratch::new("daemon-install-one");
        let (host, upstream) = host_asking_nobody(&scratch);
        with_a_server(&scratch).await;
        let listening = started(host).await;
        let addr = listening.local_addr;

        let first = signed(addr, "POST", "/v1/servers/survival/install", None);
        assert!(first.starts_with("HTTP/1.1 202 "), "{first}");
        let second = signed(addr, "POST", "/v1/servers/survival/install", None);
        assert!(second.starts_with("HTTP/1.1 409 "), "{second}");
        assert!(
            body_of(&second).contains("already being installed"),
            "the refusal should say what to wait for: {second}"
        );

        // The upstream goes, so the install fails, and a failed one is exactly
        // what this route is for retrying.
        drop(upstream);
        until_accepted(addr, "/v1/servers/survival/install");

        listening.stop().await;
    }

    /// A server's name can be used again while the install it was deleted
    /// under is still going, and that install writes to the folder by id.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_name_still_being_installed_under_makes_no_server_at_all() {
        let scratch = Scratch::new("daemon-create-taken");
        let host = host(&scratch);
        let _install = host.state.jobs.claim("server:survival").expect("nothing is under way");
        let listening = started(host).await;

        let refused = signed(
            listening.local_addr,
            "POST",
            "/v1/servers",
            Some(r#"{"name":"Survival","kind":"paper","mcVersion":"1.21.1"}"#),
        );
        assert!(refused.starts_with("HTTP/1.1 409 "), "{refused}");
        assert!(
            server::list(&scratch.paths).await.unwrap().is_empty(),
            "the refused server was left behind"
        );

        listening.stop().await;
    }

    /// The same name, arriving from another machine instead of being made here.
    /// The install writes to the folder by id, so it would put one server's
    /// software in another's.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_server_does_not_arrive_where_an_old_install_is_still_going() {
        let here = Scratch::new("daemon-arrive-from");
        let there = Scratch::new("daemon-arrive-taken");
        let id = with_a_server(&here).await.id;
        let host = host(&there);
        let install = host.state.jobs.claim("server:survival").expect("nothing is under way");
        let listening = started(host.clone()).await;
        let cupboard = a_host(listening.local_addr);
        let quiet = Progress::silent("t");
        let push = || crate::remote::push(&here.paths, &cupboard, &id, Mode::Copy, &quiet);

        let refused = push().await.expect_err("an install is writing there").to_string();
        assert!(refused.contains("still being installed"), "{refused}");
        assert!(!there.paths.server(&id).exists(), "the refused server arrived anyway");

        drop(install);
        push().await.expect("nothing is in the way now");
        assert!(host.state.jobs.claim("server:survival").is_some(), "the transfer kept its place");
        listening.stop().await;
    }

    /// Hanging up on somebody still sending can take the answer along, and what
    /// they are told then is that the host could not be reached.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_refusal_waits_for_what_is_still_being_sent() {
        use std::io::{Read, Write};
        let scratch = Scratch::new("daemon-arrive-unread");
        let host = host(&scratch);
        let _install = host.state.jobs.claim("server:survival").expect("nothing is under way");
        let listening = started(host).await;
        let addr = listening.local_addr;

        let heard = tokio::task::spawn_blocking(move || {
            let bundle = vec![0; 16 << 20];
            let mut to = std::net::TcpStream::connect(addr).unwrap();
            write!(
                to,
                "POST /v1/servers/survival/transfer HTTP/1.1\r\nhost: x\r\nconnection: close\r\n\
                 authorization: Bearer {TOKEN}\r\ncontent-length: {}\r\n\r\n",
                bundle.len()
            )
            .unwrap();
            to.write_all(&bundle).expect("it hung up on what was still coming");
            let mut heard = String::new();
            to.read_to_string(&mut heard).map(|_| heard)
        });
        let heard = heard.await.unwrap().unwrap();
        assert!(heard.starts_with("HTTP/1.1 409 "), "{heard}");
        assert!(heard.contains("still being installed"), "{heard}");
        listening.stop().await;
    }

    /// A host told to serve plain HTTP, reached past the proxy that was to
    /// encrypt it. Not a port that is shut, which is what it was reported as.
    ///
    /// Here rather than beside `remote`'s own tests because what it turns on
    /// is what this listener really says to a TLS handshake.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn an_https_address_for_the_hosts_own_port_is_told_what_it_reached() {
        let scratch = Scratch::new("daemon-https");
        let listening = started(host(&scratch)).await;
        let mut cupboard = a_host(listening.local_addr);
        cupboard.address = cupboard.address.replace("http://", "https://");

        let refused = crate::remote::servers(&cupboard).await.expect_err("not TLS").to_string();
        assert!(refused.contains("without encryption"), "{refused}");
        assert!(!refused.contains("port is open"), "{refused}");

        listening.stop().await;
    }

    /// A host, as the app would hold one, pointed at a listener in this test.
    fn a_host(addr: std::net::SocketAddr) -> crate::remote::Host {
        crate::remote::Host {
            id: "cupboard".into(),
            name: "the cupboard".into(),
            address: format!("http://{addr}"),
            token: TOKEN.into(),
            pin: None,
        }
    }

    /// A host over TLS as `geoded` serves it, and as the app would hold it.
    async fn encrypted(scratch: &Scratch) -> (Arc<Host>, serve::Listener, crate::remote::Host) {
        let identity = Identity::for_host(&scratch.paths).await.unwrap();
        let host = host(scratch);
        let listening = started_over(host.clone(), Some(identity.server_config().unwrap())).await;
        let held = crate::remote::Host {
            address: format!("https://{}", listening.local_addr),
            pin: Some(identity.pin()),
            ..a_host(listening.local_addr)
        };
        (host, listening, held)
    }

    /// The console goes over the same TLS as the rest, both ways and past the
    /// handover from HTTP.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_console_is_watched_over_tls() {
        use futures::StreamExt;
        use hyper::header::*;
        use tokio_tungstenite::tungstenite::protocol::Role;

        let scratch = Scratch::new("daemon-tls-console");
        let server = with_a_server(&scratch).await;
        let (host, listening, cupboard) = encrypted(&scratch).await;

        let answer = crate::remote::client(&cupboard)
            .unwrap()
            .get(format!("{}/v1/servers/{}/console", cupboard.address, server.id))
            .bearer_auth(TOKEN)
            .header(CONNECTION, "Upgrade")
            .header(UPGRADE, "websocket")
            .header(SEC_WEBSOCKET_KEY, "dGhlIHNhbXBsZSBub25jZQ==")
            .header(SEC_WEBSOCKET_VERSION, "13")
            .send()
            .await
            .expect("the certificate it was added with");
        assert_eq!(answer.status(), StatusCode::SWITCHING_PROTOCOLS);
        let socket = answer.upgrade().await.unwrap();
        let mut console =
            tokio_tungstenite::WebSocketStream::from_raw_socket(socket, Role::Client, None).await;

        // Said until it is heard, since the socket starts to listen a moment
        // after it is handed over.
        let heard = tokio::time::timeout(std::time::Duration::from_secs(10), async {
            loop {
                let line = serde_json::json!({ "serverId": server.id, "line": "Done (8.2s)" });
                host.sink.emit("geode://server-log", line);
                let wait = std::time::Duration::from_millis(50);
                if let Ok(message) = tokio::time::timeout(wait, console.next()).await {
                    return message.expect("still open").expect("a line");
                }
            }
        })
        .await
        .expect("nothing was heard");
        assert!(heard.to_text().unwrap().contains("Done (8.2s)"), "{heard:?}");

        listening.stop().await;
    }

    /// `GEODE_PLAIN_HTTP`, and somebody's own proxy with a certificate of its
    /// own in front of it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_host_behind_somebodys_own_proxy_is_added_and_asked() {
        let there = Scratch::new("daemon-proxied");
        let proxys = Scratch::new("daemon-proxy");
        let here = Scratch::new("daemon-proxied-from");
        let server = with_a_server(&there).await;
        let listening = started(host(&there)).await;
        let behind = listening.local_addr;

        let identity = Identity::for_host(&proxys.paths).await.unwrap();
        let tls = tokio_rustls::TlsAcceptor::from(identity.server_config().unwrap());
        let proxy = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let address = proxy.local_addr().unwrap();
        tokio::spawn(async move {
            while let Ok((client, _)) = proxy.accept().await {
                let Ok(mut client) = tls.accept(client).await else { continue };
                let mut host = tokio::net::TcpStream::connect(behind).await.unwrap();
                tokio::spawn(async move {
                    let _ = tokio::io::copy_bidirectional(&mut client, &mut host).await;
                });
            }
        });

        let said = format!("{address} {}", identity.pin().to_hex());
        crate::remote::add(&here.paths, "the cupboard".into(), said, TOKEN.into())
            .await
            .expect("the proxy's own certificate");
        let hosts = crate::remote::Hosts::load(&here.paths).await.unwrap();
        let listed = crate::remote::servers(&hosts.hosts[0]).await.unwrap();
        assert_eq!(listed[0].id, server.id);

        listening.stop().await;
    }

    /// Who may play, on a server that is stopped, so that what is asserted is in
    /// Minecraft's own files. One with authentication off, whose players nobody
    /// has to be asked about.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn who_may_play_is_read_and_changed_through_the_api() {
        let scratch = Scratch::new("daemon-players");
        let server = with_a_server(&scratch).await;
        let run = scratch.paths.server_run(&server.id);
        tokio::fs::create_dir_all(&run).await.unwrap();
        tokio::fs::write(run.join("server.properties"), "online-mode=false\n").await.unwrap();
        let listening = started(host(&scratch)).await;
        let ask = |method: &str, rest: &str, body: Option<serde_json::Value>| {
            let body = body.map(|body| body.to_string());
            let path = format!("/v1/servers/survival/players{rest}");
            signed(listening.local_addr, method, &path, body.as_deref())
        };
        let read = |answer: &str| -> serde_json::Value {
            assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
            serde_json::from_str(body_of(answer)).unwrap()
        };

        let before = read(&ask("GET", "", None));
        assert!(before["online"].is_null() && before["lists"]["running"] == false, "{before}");
        assert_eq!(before["lists"]["whitelist"], serde_json::json!([]));

        let said = serde_json::json!({ "target": "Steve", "reason": "griefing" });
        let banned = read(&ask("POST", "/bans", Some(said)));
        assert_eq!(banned["via"], "file");
        assert_eq!(banned["lists"]["bans"][0]["name"], "Steve");
        assert_eq!(banned["lists"]["bans"][0]["reason"], "griefing");
        assert!(run.join("banned-players.json").exists());
        // An address, which is why taking somebody off is not a DELETE.
        let address = serde_json::json!({ "target": "203.0.113.7" });
        let banned = read(&ask("POST", "/ip-bans", Some(address.clone())));
        assert_eq!(banned["lists"]["ipBans"][0]["ip"], "203.0.113.7");
        let pardoned = read(&ask("POST", "/ip-bans/remove", Some(address)));
        assert_eq!(pardoned["lists"]["ipBans"], serde_json::json!([]));
        let on = read(&ask("PUT", "/whitelist-on", Some(serde_json::json!({ "on": true }))));
        assert_eq!(on["lists"]["whitelistOn"], true);
        assert_eq!(read(&ask("GET", "", None))["lists"], on["lists"]);

        let kick = ask("POST", "/kick", Some(serde_json::json!({ "name": "Steve" })));
        assert!(kick.starts_with("HTTP/1.1 400 ") && kick.contains("not running"), "{kick}");
        let nameless = ask("POST", "/ops", Some(serde_json::json!({})));
        assert!(nameless.starts_with("HTTP/1.1 400 "), "{nameless}");
        let unknown = ask("POST", "/friends", Some(serde_json::json!({ "target": "Steve" })));
        assert!(unknown.starts_with("HTTP/1.1 404 "), "{unknown}");
        for (method, path) in [("GET", "/v1/servers/gone/players"), ("PUT", "/v1/servers/gone/players/whitelist-on")] {
            let gone = signed(listening.local_addr, method, path, Some(r#"{"on":true}"#));
            assert!(gone.starts_with("HTTP/1.1 400 "), "{gone}");
        }
        assert!(!scratch.paths.server("gone").exists());
        listening.stop().await;
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_console_opened_late_is_told_what_was_said_before() {
        let scratch = Scratch::new("daemon-recent");
        with_a_server(&scratch).await;
        let host = host(&scratch);
        let listening = started(host.clone()).await;
        let say = |id: &str, line: String| {
            let line = serde_json::json!({ "serverId": id, "line": line, "stream": "out" });
            host.sink.emit("geode://server-log", line);
        };
        for n in 0..501 {
            say("survival", format!("line {n}"));
        }
        say("creative", "somebody else's".into());

        let recent = || {
            let answer = signed(listening.local_addr, "GET", "/v1/servers/survival/console/recent", None);
            assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
            serde_json::from_str::<serde_json::Value>(body_of(&answer)).unwrap()["lines"].clone()
        };
        let lines = recent();
        let lines = lines.as_array().unwrap();
        assert_eq!((lines.len(), &lines[0]["line"], &lines[499]["line"]), (500, &"line 1".into(), &"line 500".into()));
        assert_eq!(lines[0]["serverId"], "survival");
        assert_eq!(lines[0]["stream"], "out");

        // The next server of that name does not open on what this one said.
        assert!(signed(listening.local_addr, "DELETE", "/v1/servers/survival", None).starts_with("HTTP/1.1 200 "));
        with_a_server(&scratch).await;
        assert_eq!(recent(), serde_json::json!([]));
        listening.stop().await;
    }

    /// What the app answers a paired device otherwise than `geoded` answers its
    /// token, past the door itself.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_device_does_what_the_window_can_and_not_what_only_a_person_there_can() {
        let mut computer = crate::manage::door::tests::managed("daemon-device").await;
        let window = Arc::new(crate::events::Recorder::default());
        let door = match &computer.host.guard {
            Guard::Devices(door) => door.clone(),
            Guard::Token(_) => unreachable!(),
        };
        let console = computer.host.console.clone();
        let mut host = Host::over(computer.host.state.clone(), Guard::Devices(door), window.clone(), console);
        host.share = Some(Default::default());
        let identity = crate::share::identity::Identity::for_managing(&computer.scratch.paths).await.unwrap();
        let tls = computer.door.server_config(&identity).unwrap();
        computer.listener = serve::tests::started_over(Arc::new(host), Some(tls)).await;
        with_a_server(&computer.scratch).await;
        let (at, device) = (computer.at(), crate::manage::door::tests::paired(&computer));
        let patch = |settings: serde_json::Value| {
            let body = serde_json::json!({ "settings": settings }).to_string();
            device.ask(at, "PATCH", "/v1/servers/survival", &body).unwrap()
        };

        assert!(patch(serde_json::json!({ "memoryMb": 2048 })).starts_with("HTTP/1.1 200 "));
        for (only_there, to) in [
            ("allowUnsandboxed", serde_json::json!(true)),
            ("allowHomeNetwork", serde_json::json!(true)),
            ("homeAllowed", serde_json::json!(["192.168.1.1:80"])),
        ] {
            let answer = patch(serde_json::json!({ "memoryMb": 1024, only_there: to }));
            assert!(answer.starts_with("HTTP/1.1 400 ") && answer.contains("say yes"), "{answer}");
        }
        let kept = crate::server::load(&computer.scratch.paths, "survival").await.unwrap().settings;
        assert_eq!((kept.memory_mb, kept.allow_unsandboxed, kept.allow_home_network), (2048, false, false));

        // Nor is there a way round that: everything by its name is `geoded`'s.
        let args = r#"{"id":"survival","patch":{"settings":{"allowUnsandboxed":true}}}"#;
        for (method, path) in [("POST", "/v1/do/update_server"), ("GET", "/v1/events")] {
            let answer = device.ask(at, method, path, args).unwrap();
            assert!(answer.starts_with("HTTP/1.1 404 "), "{answer}");
        }

        // Sharing has to hear of a server that is gone.
        let gone = device.ask(at, "DELETE", "/v1/servers/survival", "").unwrap();
        assert!(gone.starts_with("HTTP/1.1 200 "), "{gone}");
        for _ in 0..100 {
            if window.topics().iter().any(|topic| topic == crate::share::service::STATUS_EVENT) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("sharing was not looked at again: {:?}", window.topics());
    }
}
