//! What Geode and the pack host say to each other.
//!
//! The pack host ([`super::host`]) is a process of its own because strangers
//! can talk to it, so Geode takes it to be in a stranger's hands. All it may
//! say is one of the five things in [`Ask`], a line of JSON each, over a pipe.
//! None of them names a file, a server or a program: it can show a code, ask
//! about a server whose code it has shown, by a number Geode gave it, and have
//! one kind of thing signed. A line that is anything else ends it.
//!
//! What Geode says back is trusted. The process has nobody else to listen to.

use serde::{Deserialize, Serialize};
use tokio::io::{AsyncBufRead, AsyncBufReadExt, AsyncReadExt, AsyncWrite, AsyncWriteExt};

use super::host::PackInfo;

/// The most bytes one thing the pack host says may take. A handshake to sign
/// is the longest of them, and well under half of this.
pub(super) const LONGEST: u64 = 1024;

/// The longest code worth asking about, written however a player may write it.
/// No code is anywhere near as long, and a request's header can be.
pub(super) const LONGEST_CODE: usize = 64;

/// The first thing Geode says.
#[derive(Debug, Serialize, Deserialize)]
pub(super) struct Start {
    pub listen: Listen,
    /// What it shows players, in hex. The key that goes with it stays in Geode:
    /// see [`Ask::Sign`].
    pub certificate: String,
}

/// Where the pack host gets the port it answers on.
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
pub(super) enum Listen {
    /// It opens this one itself.
    Port(u16),
    /// Geode opened it and handed it over, under this number. The process then
    /// needs no network of its own, and has none.
    Handed(i32),
}

/// The first thing the pack host says, before it has met anybody.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum Started {
    On(u16),
    /// The system's own number for why it cannot listen.
    Refused(i32),
}

/// Everything the pack host can ask for. `n` tells one question from another,
/// so the answers can come in any order.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) enum Ask {
    /// Does this code open a server? `describe` when a description of it is
    /// what the player is after.
    Open { n: u64, code: String, describe: bool },
    /// Describe the server behind this door.
    Describe { n: u64, door: u64 },
    /// Build the pack of the server behind this door.
    Pack { n: u64, door: u64 },
    /// Sign this TLS handshake, in hex.
    Sign { n: u64, handshake: String },
    /// Whoever wanted `n` has gone, or has all of it.
    Done { n: u64 },
}

/// What Geode says after [`Start`].
#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Answer {
    To { n: u64, said: Said },
    /// These doors no longer open: end every connection that came through one.
    Close { doors: Vec<u64> },
}

#[derive(Debug, Serialize, Deserialize)]
pub(super) enum Said {
    /// The code opens nothing.
    Refused,
    /// It does, but there is no pack to be had, and this says why to a player.
    Cannot(String),
    /// It does. The door stands for the server as it is shared now, and comes
    /// with its description when that is in hand.
    Opened { door: u64, info: Option<Box<PackInfo>> },
    Described(Box<PackInfo>),
    /// The pack is in this file, in the one folder both sides can see.
    Pack { file: String },
    Busy,
    /// What went wrong is the admin's to know, and is not said here.
    Failed,
    /// The signature, in hex.
    Signed(String),
}

/// The next thing the other side says. `None` once it has gone, or has said
/// something longer than `longest` or that is not a `T`, after which nothing it
/// says is worth reading.
pub(super) async fn hear<T: serde::de::DeserializeOwned>(
    from: &mut (impl AsyncBufRead + Unpin),
    longest: u64,
) -> Option<T> {
    let mut line = Vec::new();
    from.take(longest).read_until(b'\n', &mut line).await.ok()?;
    serde_json::from_slice(line.strip_suffix(b"\n")?).ok()
}

pub(super) async fn say(
    to: &mut (impl AsyncWrite + Unpin),
    what: &impl Serialize,
) -> std::io::Result<()> {
    let mut line = serde_json::to_vec(what)?;
    line.push(b'\n');
    to.write_all(&line).await?;
    to.flush().await
}
