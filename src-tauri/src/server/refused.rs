//! What a server tried to reach on the home network and was kept from, so that
//! the admin can be asked about it. See `sandbox/home.rs`, which does the
//! keeping.
//!
//! All the game says of it is that it could not connect, and the line in the
//! console is gone by the time somebody wonders. So the last few are written
//! down beside `run/`, where the server cannot write, and stay behind when it
//! moves: they are addresses on this network.

use std::net::SocketAddr;
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::error::Result;
use crate::paths::Paths;

const KEPT: usize = 10;

/// Held from reading the list until it is written again.
static CHANGING: tokio::sync::Mutex<()> = tokio::sync::Mutex::const_new(());

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Refused {
    pub to: SocketAddr,
    /// The last time, in seconds since 1970.
    pub at: i64,
    /// Whether the admin has been asked about it, which is done once.
    pub seen: bool,
}

/// The last ones, newest first. One that is allowed by now is not among them.
pub async fn list(paths: &Paths, id: &str) -> Result<Vec<Refused>> {
    let allowed = super::load(paths, id).await?.settings.home_allowed;
    let mut all = read(paths, id).await;
    all.retain(|one| !allowed.contains(&one.to));
    Ok(all)
}

pub async fn note(paths: &Paths, id: &str, to: SocketAddr, now: i64) -> Result<()> {
    let _changing = CHANGING.lock().await;
    let mut all = read(paths, id).await;
    let seen = all.iter().any(|one| one.to == to && one.seen);
    all.retain(|one| one.to != to);
    all.insert(0, Refused { to, at: now, seen });
    all.truncate(KEPT);
    write(paths, id, &all).await
}

/// The admin has been asked about all of them.
pub async fn seen(paths: &Paths, id: &str) -> Result<()> {
    let _changing = CHANGING.lock().await;
    let mut all = read(paths, id).await;
    all.iter_mut().for_each(|one| one.seen = true);
    write(paths, id, &all).await
}

fn file(paths: &Paths, id: &str) -> PathBuf {
    paths.server(id).join("refused.json")
}

/// Only ever a help, so one that cannot be read is an empty one.
async fn read(paths: &Paths, id: &str) -> Vec<Refused> {
    let bytes = tokio::fs::read(file(paths, id)).await.unwrap_or_default();
    serde_json::from_slice(&bytes).unwrap_or_default()
}

async fn write(paths: &Paths, id: &str, all: &[Refused]) -> Result<()> {
    super::write_atomic(&file(paths, id), &serde_json::to_vec_pretty(all)?).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::server::{Server, ServerKind};

    #[tokio::test]
    async fn the_last_few_are_kept_and_asked_about_once() {
        let scratch = crate::paths::Scratch::new("refused");
        let paths = &scratch.paths;
        let mut server = Server::new("Survival".into(), ServerKind::Paper, "1.21.1".into());
        server.id = "survival".into();
        server.save(paths).await.unwrap();
        let at = |port: u16| SocketAddr::from(([192, 168, 1, 20], port));
        let ports = |all: Vec<Refused>| all.iter().map(|one| (one.to.port(), one.seen)).collect::<Vec<_>>();
        assert_eq!(list(paths, "survival").await.unwrap(), []);

        note(paths, "survival", at(1), 100).await.unwrap();
        note(paths, "survival", at(2), 200).await.unwrap();
        seen(paths, "survival").await.unwrap();
        note(paths, "survival", at(3), 300).await.unwrap();
        note(paths, "survival", at(1), 400).await.unwrap();
        let all = list(paths, "survival").await.unwrap();
        assert_eq!(all[0], Refused { to: at(1), at: 400, seen: true });
        assert_eq!(ports(all), [(1, true), (3, false), (2, true)]);

        server.settings.home_allowed = vec![at(1)];
        server.save(paths).await.unwrap();
        assert_eq!(ports(list(paths, "survival").await.unwrap()), [(3, false), (2, true)]);

        for port in 10..30 {
            note(paths, "survival", at(port), 500).await.unwrap();
        }
        let all = list(paths, "survival").await.unwrap();
        assert_eq!((all.len(), all[0].to.port()), (KEPT, 29));
    }
}
