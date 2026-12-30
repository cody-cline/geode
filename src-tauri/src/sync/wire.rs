//! What the two computers say to each other about instances, and how files
//! travel between them.
//!
//! The device asks and the hub answers, at the routes in
//! [`crate::daemon::sync`]. Files go either way as nothing but their bytes, one
//! after the other in an order both know, and each is checked against its hash
//! as it lands.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::time::Duration;

use chrono::{DateTime, Utc};
use futures::{Stream, StreamExt};
use hyper::body::Bytes;
use serde::{Deserialize, Serialize};
use tokio::sync::mpsc;

use super::apply::Arrived;
use super::index::Entry;
use super::plan::Change;
use crate::error::{Error, Result};
use crate::net::Progress;
use crate::server::transfer::{Chunks, Incoming};

/// How long the hub leaves a question about what is new open when nothing is.
/// Each one is also how it knows that the device is still there.
pub const WAITS: Duration = Duration::from_secs(if cfg!(test) { 1 } else { 20 });

/// How long after it was last heard from a device counts as there.
pub const IS_THERE: Duration = Duration::from_secs(if cfg!(test) { 5 } else { 45 });

/// How long a file may take to go on arriving.
const STALLED: Duration = Duration::from_secs(60);

/// The most a list of files is read into memory for.
pub const MAX_LIST: usize = 32 * 1024 * 1024;

const CHUNK: usize = 256 * 1024;

/// Every instance of the hub's.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct List {
    /// Asked for again with this, it is not answered until something is new.
    pub rev: u64,
    /// Which set of instances this is. Another one is a Geode that was set up
    /// anew, and what was agreed on with the last says nothing about it.
    pub store: String,
    /// By its clock, in milliseconds since 1970.
    pub now: i64,
    pub windows: bool,
    pub instances: Vec<Listed>,
    /// The ones somebody deleted there.
    pub deleted: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Listed {
    pub id: String,
    pub name: String,
    pub created_at: i64,
    pub joined_server_id: Option<String>,
    /// See [`super::index::Index::stamp`]. Nothing while its files are being
    /// changed, by a game for one.
    pub stamp: Option<String>,
    /// Why it cannot be read there.
    pub problem: Option<String>,
    /// Who is playing it, or played it and has not handed in what changed.
    pub playing: Option<Playing>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Playing {
    pub who: Who,
    pub name: String,
    pub since: DateTime<Utc>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Who {
    /// The device that is asking.
    You,
    /// The hub, or another device of its.
    Other,
}

/// To make an instance on the hub what `change` makes of it.
#[derive(Serialize, Deserialize)]
pub struct Apply {
    /// What it was when that was worked out, or nothing for one it has not got.
    pub from: Option<String>,
    pub change: Change,
}

/// What the hub did, and what it has now.
#[derive(Debug, Default, Serialize, Deserialize)]
pub struct Done {
    /// Of the instance. Nothing when something else happened to it as well.
    pub stamp: Option<String>,
    /// Of the first [`List`] that says so.
    pub rev: u64,
}

/// To say that the device is about to play, or is done and has handed
/// everything in.
#[derive(Serialize, Deserialize)]
pub struct Turn {
    pub take: bool,
    /// What the device has, which has to be the newest there is.
    pub stamp: String,
    /// Unless it was begun while the two could not talk. Then it is played
    /// already, and all that is left is to know that.
    #[serde(default)]
    pub begun: bool,
}

/// Whether trying again may be all it takes. What a disk says no to, it says no to
/// again.
pub fn may_pass(e: &Error) -> bool {
    !matches!(e, Error::Io(_))
}

/// What is wanted, or what is coming, in the order it is sent.
pub type Files = Vec<(String, Entry)>;

pub fn in_order(files: BTreeMap<String, Entry>) -> (Files, u64) {
    let size = files.values().map(|entry| entry.size).sum();
    (files.into_iter().collect(), size)
}

/// These files, as bytes to put on a socket. `list` is said first when the other
/// end does not know what is coming.
pub fn send(
    root: PathBuf,
    files: Files,
    list: bool,
    progress: Progress,
) -> impl Stream<Item = std::io::Result<Bytes>> + Send + 'static {
    let (tx, rx) = mpsc::channel::<std::io::Result<Bytes>>(4);
    let failed = tx.clone();
    tokio::task::spawn_blocking(move || {
        let mut out = std::io::BufWriter::with_capacity(CHUNK, Chunks { tx });
        let sent = (|| {
            if list {
                let said = serde_json::to_vec(&files)?;
                out.write_all(&(said.len() as u32).to_be_bytes())?;
                out.write_all(&said)?;
            }
            for (path, entry) in &files {
                let mut file = std::fs::File::open(root.join(path))?.take(entry.size);
                // Short, everything after it would be read as something else.
                if std::io::copy(&mut file, &mut out)? != entry.size {
                    return Err(std::io::Error::other(format!("{path} was changed meanwhile")));
                }
            }
            out.flush()
        })();
        if let Err(e) = sent {
            let _ = failed.blocking_send(Err(e));
        }
    });
    futures::stream::unfold((rx, progress), |(mut rx, progress)| async move {
        let chunk = rx.recv().await?;
        if let Ok(bytes) = &chunk {
            progress.advance(bytes.len() as u64, "").await;
        }
        Some((chunk, (rx, progress)))
    })
}

/// Take files off a socket as they come. Each that is whole stays, whatever
/// becomes of the next. `files` is nothing when the other end says it first.
pub async fn receive<S, E>(
    mut stream: S,
    arrived: Arrived,
    files: Option<Files>,
    progress: &Progress,
) -> Result<()>
where
    S: Stream<Item = std::result::Result<Bytes, E>> + Send + Unpin,
{
    let (tx, rx) = mpsc::channel::<Bytes>(4);
    let taking = tokio::task::spawn_blocking(move || -> Result<()> {
        let mut from = Incoming::new(rx);
        let files = match files {
            Some(files) => files,
            None => read_list(&mut from)?,
        };
        for (path, entry) in &files {
            arrived.take(path, entry, &mut from)?;
        }
        Ok(())
    });
    let fed = async {
        loop {
            let next = tokio::time::timeout(STALLED, stream.next()).await;
            let chunk = match next {
                Ok(None) => return Ok(()),
                Ok(Some(Ok(chunk))) => chunk,
                Ok(Some(Err(_))) | Err(_) => {
                    return Err(Error::msg("the connection was lost while files were being copied"))
                }
            };
            progress.advance(chunk.len() as u64, "").await;
            // It stopped, and its own error says why.
            if tx.send(chunk).await.is_err() {
                return Ok(());
            }
        }
    }
    .await;
    // Or it would wait for more for ever.
    drop(tx);
    let taken = taking
        .await
        .map_err(|e| Error::msg(format!("copying an instance's files failed: {e}")))?;
    fed.and(taken)
}

fn read_list(from: &mut impl Read) -> Result<Files> {
    let mut size = [0; 4];
    from.read_exact(&mut size)?;
    let size = u32::from_be_bytes(size) as usize;
    if size > MAX_LIST {
        return Err(Error::msg("that is more files than Geode copies at once"));
    }
    let mut said = Vec::new();
    from.take(size as u64).read_to_end(&mut said)?;
    serde_json::from_slice(&said).map_err(|e| Error::json("the list of files", e))
}
