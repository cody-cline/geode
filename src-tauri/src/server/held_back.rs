//! What a running server put among its own mods and plugins, held back from
//! its players and from its own next start until the admin says so.
//!
//! A server can add to its own folders, and what is in `mods/`, `client-mods/`
//! and `client-files/` there is what its players are sent. So somebody who
//! broke into a running server could hand every player a jar, and with one in
//! `mods/` or `plugins/` be in the server again whenever it starts. What is
//! there already its sandbox keeps from changing (see `run.rs`). Making the
//! folders read-only is not the answer to the rest, because mods keep caches in
//! `mods/` and plugins their settings in `plugins/`.
//!
//! Instead Geode writes down what they hold just before the server starts, and
//! until it has seen the server stop, only that goes to players: the same file,
//! under the same name, holding the same bytes. What Geode puts there itself
//! meanwhile is added to the list as it does. When the server has stopped,
//! whatever else is there is remembered by its hash and stays held back, and a
//! file that turns up after that is the admin's own.
//!
//! What is held back and would be loaded is moved out of `run/` as the server
//! starts again, to `held-back/` beside it, and is moved back by a yes. It can
//! be moved back by hand too, which is the one way there is on a host.
//!
//! The software loads more than that: what it unpacked, downloaded and made out
//! of the mods the last time, which is [`MADE`]. It writes those as it starts,
//! so they are written down when it is ready, which is before anybody can have
//! joined, and what changes in them after that is held back like a jar.
//!
//! A plugin that updates itself through `plugins/update/` asks for the same
//! yes, since that is a server replacing its own software. Geode then puts the
//! new jar in the old one's place, because the server no longer can.
//!
//! The list is in the server's folder beside `run/`, where the server cannot
//! write. One with its sandbox off can write there too, as it can anywhere.
//!
//! A server Geode did not see stop, because Geode died first, may still be
//! running. So the list goes on standing until that server has been started
//! and has stopped again, and a jar dropped in by hand before then is asked
//! about. A server with no list, from before there were any, sends and loads
//! what it has.
//!
//! Only the app lets a held file through, and only after a yes in a dialog that
//! its window cannot answer. `geoded` has no way to: it sends no packs, and the
//! list goes with a server that is brought back to the app.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use futures::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Context, Error, Result};
use crate::instance::content::{is_content_file, ContentKind};
use crate::instance::modpack::CLIENT_FILES;
use crate::instance::nothing_hidden;
use crate::paths::{held_back_beside, set_aside_beside};
use crate::share::pack::shown;

/// How many files are hashed at once.
const AT_ONCE: usize = 4;

/// How many files one question names. All of them are named, so this is as many
/// as leave the buttons on the screen.
const ASKED_AT_ONCE: usize = 15;

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Record {
    /// From just before the server starts until Geode has seen it stop.
    running: bool,
    /// Whether it got as far as being ready to be joined, the last time. Not
    /// said by a list from before plugins were in it.
    #[serde(default)]
    ready: Option<bool>,
    /// What goes to players and is loaded again: the SHA-256 of each file, by
    /// its path in `run/`.
    allowed: BTreeMap<String, String>,
    /// The SHA-256 of everything a server has put there by itself. Kept once
    /// the file is gone, since a backup can bring it back.
    held: BTreeSet<String>,
    /// What is in `held-back/`. One that is gone from there and back in its
    /// place was moved by the admin: the server can put another in that place,
    /// which [`Record::stop`] looks at, but cannot take this one away.
    #[serde(default)]
    aside: BTreeSet<String>,
}

impl Record {
    /// Whether what is at this path was written down for this run.
    fn knows(&self, path: &str) -> bool {
        let path = Path::new(path);
        match self.ready {
            Some(ready) => ready || !made(path),
            None => !path.starts_with(ContentKind::Plugin.folder()) && !made(path),
        }
    }

    /// Whether this file goes to players, and is loaded at the next start.
    fn sends(&self, path: &str, hash: &str) -> bool {
        self.allowed.get(path).is_some_and(|known| known == hash)
            || (!(self.running && self.knows(path)) && !self.held.contains(hash))
    }

    /// Whether there is anything it could hold back.
    fn holds_any(&self) -> bool {
        self.running || !self.held.is_empty() || !self.aside.is_empty()
    }

    /// The server is not running any more, and `found` is what is there now.
    /// Returns what is held back of it that was not already.
    fn stop(&mut self, found: &BTreeMap<PathBuf, String>) -> Vec<String> {
        if !self.running {
            return Vec::new();
        }
        for (rel, hash) in found {
            self.aside.remove(&shown(&aside(rel, hash)));
        }
        let new = |(rel, hash): &(&PathBuf, &String)| {
            !self.sends(&shown(rel), hash) && !self.held.contains(hash.as_str())
        };
        let left: Vec<_> = found.iter().filter(new).collect();
        self.held.extend(left.iter().map(|(_, hash)| hash.to_string()));
        self.running = false;
        left.into_iter().map(|(rel, _)| shown(rel)).collect()
    }
}

/// One file the admin has not said yes to, and what it held when they were
/// shown it.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct HeldBack {
    /// From the server's run directory.
    pub path: String,
    pub sha256: String,
}

async fn load(run: &Path) -> Result<Option<Record>> {
    match tokio::fs::read(held_back_beside(run)).await {
        // One that cannot be understood says as little as none.
        Ok(bytes) => Ok(serde_json::from_slice(&bytes).ok()),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(e.into()),
    }
}

async fn save(run: &Path, record: &Record) -> Result<()> {
    super::write_atomic(&held_back_beside(run), &serde_json::to_vec(record)?).await
}

/// Change the list, if there is one, and let go of what is not there any more:
/// a mod the admin deletes is not one the server may put back.
async fn change(run: &Path, what: impl FnOnce(&mut Record) -> Result<()>) -> Result<()> {
    let _turn = crate::net::turn(&held_back_beside(run)).await;
    let Some(mut record) = load(run).await? else {
        return Ok(());
    };
    what(&mut record)?;
    record.allowed.retain(|path, _| run.join(path).symlink_metadata().is_ok());
    save(run, &record).await
}

/// Where plugins leave the next version of themselves, which Bukkit puts in
/// place at the next start.
const UPDATES: &str = "plugins/update";

/// The folders with mods and plugins in them.
const JARS: [&str; 4] = ["mods", "client-mods", "plugins", UPDATES];

/// Where the server software keeps what it unpacked, downloaded or made out of
/// the mods, and loads from again without looking whether it is still that:
///
/// * `libraries`, `versions` and `cache`, and Fabric's and Quilt's own folders;
/// * the folders in `mods`, for the loaders that look in there;
/// * Paper's copies of the plugins, and BungeeCord's modules.
///
/// Not what a plugin downloads into its own folder, which it does whenever it
/// is asked to and nobody but the plugin knows the meaning of.
const MADE: [&str; 9] = [
    "libraries",
    "versions",
    "cache",
    ".fabric",
    ".cache",
    ".arclight",
    "mods",
    "modules",
    "plugins/.paper-remapped",
];

/// Whether this path in `run/` is a jar the server software made or fetched.
fn made(rel: &Path) -> bool {
    let name = shown(rel);
    MADE.iter().any(|folder| rel.starts_with(folder))
        && (is_content_file(&name, ContentKind::Mod) || is_zip(&name) && name.starts_with("mods/1."))
        && !watches(rel)
}

/// Up to 1.12.2 Forge took one for a mod as well, in `mods/` and in the folder
/// in there with the game's version for a name. Anywhere else it is a mod's own
/// data.
fn is_zip(name: &str) -> bool {
    name.to_ascii_lowercase().ends_with(".zip")
}

/// Whether this path in `run/` is a mod, a plugin or a client file.
fn watches(rel: &Path) -> bool {
    let name = shown(rel);
    rel.starts_with(CLIENT_FILES)
        || (JARS.iter().any(|folder| rel.parent() == Some(Path::new(folder)))
            && (is_content_file(&name, ContentKind::Mod) || is_zip(&name)))
}

/// Whether the server loads it, and not only its players.
fn loads(rel: &Path) -> bool {
    !rel.starts_with(CLIENT_FILES) && !rel.starts_with(ContentKind::ClientMod.folder())
}

/// Every file in this folder that `is` wanted, and in the folders in it when
/// `deep`, found through no link, as the pack finds them.
fn found(run: &Path, folder: &str, deep: bool, is: fn(&Path) -> bool) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders = vec![PathBuf::from(folder)];
    while let Some(folder) = folders.pop() {
        let dir = run.join(&folder);
        if !dir.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let rel = folder.join(entry.file_name());
            match entry.file_type() {
                Ok(kind) if kind.is_dir() && deep => folders.push(rel),
                Ok(kind) if kind.is_file() && is(&rel) => files.push(rel),
                _ => {}
            }
        }
    }
    files
}

/// Every file there is to watch.
fn watched(run: &Path) -> Vec<PathBuf> {
    let jars = JARS.iter().flat_map(|folder| found(run, folder, false, watches));
    jars.chain(found(run, CLIENT_FILES, true, watches)).collect()
}

/// Every jar the server software made or fetched.
fn software(run: &Path) -> Vec<PathBuf> {
    MADE.iter().flat_map(|folder| found(run, folder, true, made)).collect()
}

/// Where in `held-back/` a file from this path in `run/` goes. By what is in it
/// too, so that two which had one name are both kept.
fn aside(rel: &Path, hash: &str) -> PathBuf {
    Path::new(&hash[..8]).join(rel)
}

/// Everything in `held-back/`, by its path from there.
fn all_aside(run: &Path) -> Vec<PathBuf> {
    found(&set_aside_beside(run), "", true, |_| true)
}

/// A copy, so that on Windows who may write to it is decided by where it is
/// now and not by where it was.
fn move_to(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to.parent().unwrap_or(to))?;
    std::fs::copy(from, to)?;
    std::fs::remove_file(from)
}

/// Which plugin each of these updates is for, as Bukkit goes about it: the jar
/// of the same name, or else the one with the same plugin in it.
fn updates(run: &Path, jars: &[PathBuf]) -> Vec<(PathBuf, PathBuf)> {
    let on = |folder: &'static str| {
        jars.iter().filter(move |rel| {
            rel.parent() == Some(Path::new(folder)) && rel.extension().is_some_and(|e| e == "jar")
        })
    };
    let name = |rel: &Path| crate::instance::jar::read(&run.join(rel)).and_then(|meta| meta.name);
    let plugins = || on(ContentKind::Plugin.folder());
    on(UPDATES)
        .filter_map(|new| {
            let old = plugins().find(|old| old.file_name() == new.file_name()).or_else(|| {
                let wanted = name(new)?;
                plugins().find(|old| name(old).as_ref() == Some(&wanted))
            })?;
            Some((new.clone(), old.clone()))
        })
        .collect()
}

fn sha256(mut from: impl std::io::Read) -> std::io::Result<String> {
    let mut hasher = Sha256::new();
    std::io::copy(&mut from, &mut hasher)?;
    Ok(hex::encode(hasher.finalize()))
}

/// The hash of each of these files. One that cannot be read has none, and so
/// nothing to be let through by. By the path itself and not as it is shown,
/// which two names can share: one of the files would go unseen behind the
/// other.
///
/// Read every time and never remembered: a size and a date are the server's to
/// set, so neither says that a file is still the one it was.
async fn hashes(run: &Path, files: Vec<PathBuf>) -> BTreeMap<PathBuf, String> {
    futures::stream::iter(files)
        .map(|rel| {
            let file = run.join(&rel);
            async move {
                let hash = tokio::task::spawn_blocking(move || sha256(std::fs::File::open(file)?));
                Some((rel, hash.await.ok()?.ok()?))
            }
        })
        .buffer_unordered(AT_ONCE)
        .filter_map(std::future::ready)
        .collect()
        .await
}

/// The same, of the files in an archive that `path` gives a path in `run/`.
async fn hashes_in(
    archive: PathBuf,
    path: impl Fn(&str) -> Option<String> + Send + 'static,
) -> Result<Vec<(String, String)>> {
    tokio::task::spawn_blocking(move || {
        let mut zip = zip::ZipArchive::new(std::fs::File::open(archive)?)?;
        let mut names = Vec::new();
        for name in zip.file_names() {
            let name = name?;
            if let Some(path) = path(&name) {
                names.push((name.into_owned(), path));
            }
        }
        let mut out = Vec::new();
        for (name, path) in names {
            out.push((path, sha256(zip.by_name(&name)?)?));
        }
        Ok(out)
    })
    .await
    .map_err(|e| Error::msg(format!("reading an archive's mods panicked: {e}")))?
}

/// Move what is held back out of the server's way and write down what is left,
/// as the last thing before it starts. Returns what was moved.
pub async fn starting(run: &Path) -> Result<Vec<String>> {
    let _turn = crate::net::turn(&held_back_beside(run)).await;
    let mut record = load(run).await?.unwrap_or_default();
    let all = watched(run).into_iter().chain(software(run)).collect();
    let mut found = hashes(run, all).await;
    // A run Geode did not see the end of.
    record.stop(&found);

    let beside = set_aside_beside(run);
    let mut moved = Vec::new();
    for (rel, hash) in &found {
        let to = aside(rel, hash);
        if record.aside.contains(&shown(&to)) && !beside.join(&to).exists() {
            record.held.remove(hash);
        }
        if loads(rel) && !record.sends(&shown(rel), hash) {
            move_to(&run.join(rel), &beside.join(to))
                .ctx(format!("moving {} out of the server's way", nothing_hidden(&shown(rel))))?;
            moved.push(rel.clone());
        }
    }
    found.retain(|rel, _| !moved.contains(rel));

    let (here, jars) = (run.to_path_buf(), found.keys().cloned().collect::<Vec<_>>());
    let updates = tokio::task::spawn_blocking(move || updates(&here, &jars)).await;
    for (new, old) in updates.unwrap_or_default() {
        std::fs::rename(run.join(&new), run.join(&old))
            .ctx(format!("putting {} in place", nothing_hidden(&shown(&new))))?;
        if let Some(hash) = found.remove(&new) {
            found.insert(old, hash);
        }
    }

    record.aside = all_aside(run).iter().map(|at| shown(at)).collect();
    record.allowed = found
        .into_iter()
        .map(|(rel, hash)| (shown(&rel), hash))
        .filter(|(path, hash)| record.sends(path, hash))
        .collect();
    record.running = true;
    record.ready = Some(false);
    save(run, &record).await?;
    Ok(moved.iter().map(|rel| shown(rel)).collect())
}

/// The server can be joined from now on, and has made what it is made of.
pub async fn ready(run: &Path) -> Result<()> {
    let _turn = crate::net::turn(&held_back_beside(run)).await;
    let Some(mut record) = load(run).await?.filter(|record| record.running) else {
        return Ok(());
    };
    let made = hashes(run, software(run)).await;
    record.allowed.extend(made.into_iter().map(|(rel, hash)| (shown(&rel), hash)));
    record.ready = Some(true);
    save(run, &record).await
}

/// The server has stopped. Returns what it left there that is held back.
pub async fn stopped(run: &Path) -> Result<Vec<String>> {
    let _turn = crate::net::turn(&held_back_beside(run)).await;
    let Some(mut record) = load(run).await?.filter(|record| record.running) else {
        return Ok(Vec::new());
    };
    let all = watched(run).into_iter().chain(software(run)).collect();
    let held = record.stop(&hashes(run, all).await);
    save(run, &record).await?;
    Ok(held)
}

/// Whether the server has been started and not been seen to stop.
pub async fn running(run: &Path) -> Result<bool> {
    Ok(load(run).await?.is_some_and(|record| record.running))
}

/// Which of these files, by path in `run/`, players do not get.
pub async fn withheld(run: &Path, files: Vec<PathBuf>) -> Result<HashSet<PathBuf>> {
    let Some(record) = load(run).await?.filter(Record::holds_any) else {
        return Ok(HashSet::new());
    };
    // Not read at all when its name is enough to say no, since a server can
    // make a file of any size.
    let known = |rel: &&PathBuf| !record.running || record.allowed.contains_key(&shown(rel));
    let found = hashes(run, files.iter().filter(known).cloned().collect()).await;
    Ok(files
        .into_iter()
        .filter(|rel| !found.get(rel).is_some_and(|hash| record.sends(&shown(rel), hash)))
        .collect())
}

/// Every file that is held back, and where it is now.
async fn waiting(run: &Path) -> Result<Vec<(PathBuf, HeldBack)>> {
    let Some(record) = load(run).await?.filter(Record::holds_any) else {
        return Ok(Vec::new());
    };
    let mut here = watched(run);
    // Looked at when it stops, and not each time somebody opens the tab.
    if !record.running {
        here.extend(software(run));
    }
    let beside = set_aside_beside(run);
    let there = hashes(&beside, all_aside(run)).await;
    let there = there.into_iter().map(|(at, sha256)| {
        let rel: PathBuf = at.components().skip(1).collect();
        (beside.join(at), HeldBack { path: shown(&rel), sha256 })
    });
    let here = hashes(run, here).await;
    let here = here.into_iter().map(|(rel, sha256)| {
        (run.join(&rel), HeldBack { path: shown(&rel), sha256 })
    });
    Ok(here.filter(|(_, file)| !record.sends(&file.path, &file.sha256)).chain(there).collect())
}

/// What the admin is asked about.
pub async fn list(run: &Path) -> Result<Vec<HeldBack>> {
    let all: BTreeSet<_> = waiting(run).await?.into_iter().map(|(_, file)| file).collect();
    Ok(all.into_iter().collect())
}

/// What to ask the admin before these are let through, by name and all of them.
///
/// Refused when one is not being held back as the window says it is: the name
/// is what they are asked about, so it has to be the name of that file.
pub async fn question(
    run: &Path,
    server: &str,
    files: &[HeldBack],
) -> Result<String> {
    if files.is_empty() {
        return Err(Error::msg("nothing was chosen to allow"));
    }
    if files.len() > ASKED_AT_ONCE {
        return Err(Error::msg(format!(
            "Allow {ASKED_AT_ONCE} files or fewer at a time. Geode names each one when it asks you."
        )));
    }
    let held = list(run).await?;
    if let Some(moved_on) = files.iter().find(|file| !held.contains(file)) {
        return Err(Error::msg(format!(
            "{} has changed since this list was read, so nothing was allowed. Open this tab again.",
            nothing_hidden(&moved_on.path)
        )));
    }
    let names: Vec<_> = files.iter().map(|file| nothing_hidden(&file.path)).collect();
    let (these, they, them) = match files.len() {
        1 => ("This file was", "it is", "it"),
        _ => ("These files were", "they are", "them"),
    };
    Ok(format!(
        "{these} added or changed while {} was running, and not by Geode:\n\n{}\n\nThe server \
         would load {them} when it starts, and send players what is theirs. Only say yes if you \
         know what {they}.",
        nothing_hidden(server),
        names.join("\n")
    ))
}

/// Let these through, as they were when the admin was asked about them, and put
/// back what was moved out of the way. One that has changed since is still held
/// back.
pub async fn allow(run: &Path, files: Vec<HeldBack>) -> Result<()> {
    let beside = set_aside_beside(run);
    let there = hashes(&beside, all_aside(run)).await;
    change(run, |record| {
        for file in files {
            for (at, hash) in &there {
                let rel: PathBuf = at.components().skip(1).collect();
                if shown(&rel) == file.path && *hash == file.sha256 {
                    put_back(&beside.join(at), &run.join(rel), &file)?;
                }
            }
            record.held.remove(&file.sha256);
            record.allowed.insert(file.path, file.sha256);
        }
        Ok(())
    })
    .await
}

fn put_back(from: &Path, to: &Path, file: &HeldBack) -> Result<()> {
    match std::fs::File::open(to).and_then(sha256) {
        Ok(there) if there == file.sha256 => Ok(std::fs::remove_file(from)?),
        Ok(_) => Err(Error::msg(format!(
            "The server has another {} by now. Delete that one first, or this one.",
            nothing_hidden(&file.path)
        ))),
        Err(_) => Ok(move_to(from, to)?),
    }
}

/// Delete these, wherever they are. What was in them stays held back, or a
/// server could put them there again.
pub async fn delete(run: &Path, files: &[HeldBack]) -> Result<()> {
    let _turn = crate::net::turn(&held_back_beside(run)).await;
    for (at, _) in waiting(run).await?.iter().filter(|(_, file)| files.contains(file)) {
        tokio::fs::remove_file(at).await?;
    }
    Ok(())
}

/// Which file of which server this is, when it is one of those watched here.
fn placed(file: &Path) -> Option<(&Path, String)> {
    let run = file.parent()?.parent()?;
    let rel = file.strip_prefix(run).ok()?;
    watches(rel).then(|| (run, shown(rel)))
}

/// Geode put this file here itself, holding `sha256`. Nothing to do for an
/// instance, or for a server with no list.
pub async fn put(file: &Path, sha256: String) -> Result<()> {
    let Some((run, path)) = placed(file) else {
        return Ok(());
    };
    allow(run, vec![HeldBack { path, sha256 }]).await
}

/// Geode downloaded this file into a server's folder, where a running server
/// could have changed it since. So what is there is read back, and has to be
/// what its platform published. With nothing published to hold it to it is
/// `sha256`, which is what came over the wire.
pub async fn downloaded(file: &Path, sha1: Option<&str>, sha256: Option<String>) -> Result<()> {
    let Some((run, _)) = placed(file) else {
        return Ok(());
    };
    if load(run).await?.is_none() {
        return Ok(());
    }
    let came = match sha1 {
        None => sha256,
        Some(sha1) => {
            let bytes = tokio::fs::read(file).await?;
            let same = hex::encode(sha1::Sha1::digest(&bytes)).eq_ignore_ascii_case(sha1);
            same.then(|| hex::encode(Sha256::digest(&bytes)))
        }
    };
    match came {
        Some(sha256) => put(file, sha256).await,
        None => Ok(()),
    }
}

/// Geode turned a mod on or off, or moved it to the other folder.
pub async fn renamed(from: &Path, to: &Path) -> Result<()> {
    let (Some((run, from)), Some((_, to))) = (placed(from), placed(to)) else {
        return Ok(());
    };
    change(run, |record| {
        if let Some(hash) = record.allowed.remove(&from) {
            record.allowed.insert(to, hash);
        }
        Ok(())
    })
    .await
}

/// Geode deleted this mod.
pub async fn removed(file: &Path) -> Result<()> {
    let Some((run, _)) = placed(file) else {
        return Ok(());
    };
    change(run, |_| Ok(())).await
}

/// Remember what a server had put there when this backup was taken, so that
/// putting the backup back does not make it the admin's. `was_running` is what
/// [`running`] said before the backup was begun.
pub async fn backed_up(run: &Path, archive: PathBuf, was_running: bool) -> Result<()> {
    if !was_running && !running(run).await? {
        return Ok(());
    }
    // Whatever the case, since a server can rename the folder on a system
    // where that is still the same one.
    let watched = |name: &str| {
        let low = name.to_lowercase();
        (watches(Path::new(&low)) || made(Path::new(&low))).then(|| name.to_string())
    };
    let found = hashes_in(archive, watched).await?;
    change(run, |record| {
        for (path, hash) in found {
            if record.knows(&path) && record.allowed.get(&path) != Some(&hash) {
                record.held.insert(hash);
            }
        }
        Ok(())
    })
    .await
}

/// Look at a pack just written, before anybody gets it. A running server can
/// change a file between [`withheld`] looking at it and the pack taking it in.
/// `was_running` is what [`running`] said before either.
pub async fn check_pack(run: &Path, pack: PathBuf, was_running: bool) -> Result<()> {
    if !was_running && !running(run).await? {
        return Ok(());
    }
    let found = hashes_in(pack, on_the_server).await?;
    // Read once the hashing is over, so it knows of what Geode installed or
    // the admin let through meanwhile.
    let allowed = load(run).await?.unwrap_or_default().allowed;
    match found.iter().find(|(path, hash)| allowed.get(path) != Some(hash)) {
        Some((path, _)) => Err(Error::msg(format!(
            "{path} changed while the pack was being made, so the pack was not sent"
        ))),
        None => Ok(()),
    }
}

/// Where a mod or client file in a server's pack came from in `run/`: the way
/// back from [`crate::instance::modpack::pack_rel`].
fn on_the_server(entry: &str) -> Option<String> {
    let rel = match entry.strip_prefix("client-overrides/") {
        Some(rel) => match rel.strip_prefix("mods/") {
            Some(name) => format!("{}/{name}", ContentKind::ClientMod.folder()),
            None => format!("{CLIENT_FILES}/{rel}"),
        },
        None => entry.strip_prefix("overrides/")?.to_string(),
    };
    watches(Path::new(&rel)).then_some(rel)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Scratch;

    /// A server's `run/` with one mod in it, that Geode is about to start.
    async fn about_to_start(tag: &str) -> (Scratch, PathBuf) {
        let scratch = Scratch::new(&format!("held-{tag}"));
        let run = scratch.paths.server_run("smp");
        write(&run, "mods/lithium.jar", "lithium");
        (scratch, run)
    }

    fn write(run: &Path, rel: &str, bytes: &str) {
        let file = run.join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, bytes).unwrap();
    }

    fn hash(bytes: &str) -> String {
        hex::encode(Sha256::digest(bytes))
    }

    async fn held(run: &Path) -> Vec<String> {
        list(run).await.unwrap().into_iter().map(|file| file.path).collect()
    }

    #[tokio::test]
    async fn what_a_running_server_adds_or_changes_is_held_back_until_it_is_let_through() {
        let (_scratch, run) = about_to_start("adds").await;
        write(&run, "client-files/options.txt", "fov:1");
        assert!(starting(&run).await.unwrap().is_empty());
        assert_eq!(held(&run).await, [""; 0]);

        write(&run, "mods/lithium.jar", "something else");
        write(&run, "mods/planted.jar", "planted");
        write(&run, "mods/off.jar.disabled", "planted");
        write(&run, "client-mods/planted.jar", "planted");
        write(&run, "client-files/options.txt", "fov:2");
        write(&run, "client-files/resourcepacks/planted.zip", "planted");
        write(&run, "mods/planted.ZIP", "planted");
        let all = [
            "client-files/options.txt",
            "client-files/resourcepacks/planted.zip",
            "client-mods/planted.jar",
            "mods/lithium.jar",
            "mods/off.jar.disabled",
            "mods/planted.ZIP",
            "mods/planted.jar",
        ];
        assert_eq!(held(&run).await, all);
        // A mod's own cache, and everything the server is there to write.
        write(&run, "mods/.connector/cache.jar", "cache");
        write(&run, "mods/notes.txt", "notes");
        write(&run, "config/lithium.toml", "a = 1");
        write(&run, "world/planted.jar", "planted");
        assert_eq!(held(&run).await, all);

        // Said once, and held for as long as nobody has answered.
        assert_eq!(stopped(&run).await.unwrap(), all);
        assert_eq!(held(&run).await, all);
        // Out of the server's way, if it is something a server loads.
        assert_eq!(starting(&run).await.unwrap(), all[3..]);
        assert!(all[3..].iter().all(|path| !run.join(path).exists()));
        assert!(run.join(all[0]).exists());
        assert!(stopped(&run).await.unwrap().is_empty());
        assert_eq!(held(&run).await, all);

        // Let through as it was asked about, and held again once it changes.
        let asked = list(&run).await.unwrap();
        assert!(starting(&run).await.unwrap().is_empty());
        allow(&run, asked).await.unwrap();
        assert_eq!(held(&run).await, [""; 0]);
        assert_eq!(std::fs::read(run.join("mods/planted.jar")).unwrap(), b"planted");
        write(&run, "mods/planted.jar", "planted again");
        assert_eq!(held(&run).await, ["mods/planted.jar"]);
        assert_eq!(stopped(&run).await.unwrap(), ["mods/planted.jar"]);
        assert_eq!(held(&run).await, ["mods/planted.jar"]);
    }

    /// A yes is one way back for a file that was moved out of the way. The
    /// admin moving it is another, and the only one on a host. A server that
    /// puts it there again is not.
    #[tokio::test]
    async fn what_was_moved_out_of_the_way_comes_back_only_by_the_admin() {
        let (_scratch, run) = about_to_start("aside").await;
        starting(&run).await.unwrap();
        write(&run, "mods/planted.jar", "planted");
        stopped(&run).await.unwrap();
        let beside = set_aside_beside(&run).join(aside(Path::new("mods/planted.jar"), &hash("planted")));

        for _ in 0..2 {
            assert_eq!(starting(&run).await.unwrap(), ["mods/planted.jar"]);
            assert_eq!(std::fs::read(&beside).unwrap(), b"planted");
            write(&run, "mods/planted.jar", "planted");
            stopped(&run).await.unwrap();
            assert_eq!(held(&run).await, ["mods/planted.jar"]);
        }
        // Not even when the admin had thrown the first one away meanwhile.
        starting(&run).await.unwrap();
        write(&run, "mods/planted.jar", "planted");
        std::fs::remove_file(&beside).unwrap();
        stopped(&run).await.unwrap();
        assert_eq!(starting(&run).await.unwrap(), ["mods/planted.jar"]);
        stopped(&run).await.unwrap();

        std::fs::rename(&beside, run.join("mods/planted.jar")).unwrap();
        assert!(starting(&run).await.unwrap().is_empty());
        assert!(run.join("mods/planted.jar").exists());
        assert_eq!(held(&run).await, [""; 0]);
    }

    /// Nothing is written over by a yes, and nothing is deleted but by asking
    /// for it, which is not the same as letting it back.
    #[tokio::test]
    async fn a_held_file_can_be_deleted_and_never_takes_anothers_place() {
        let (_scratch, run) = about_to_start("delete").await;
        starting(&run).await.unwrap();
        write(&run, "mods/lithium.jar", "planted");
        write(&run, "mods/other.jar", "other");
        stopped(&run).await.unwrap();
        starting(&run).await.unwrap();
        write(&run, "mods/lithium.jar", "the admin's own");
        put(&run.join("mods/lithium.jar"), hash("the admin's own")).await.unwrap();

        let asked = list(&run).await.unwrap();
        assert_eq!(held(&run).await, ["mods/lithium.jar", "mods/other.jar"]);
        assert!(allow(&run, asked[..1].to_vec()).await.is_err());
        assert_eq!(held(&run).await, ["mods/lithium.jar", "mods/other.jar"]);
        delete(&run, &asked).await.unwrap();
        assert_eq!(held(&run).await, [""; 0]);
        assert_eq!(std::fs::read(run.join("mods/lithium.jar")).unwrap(), b"the admin's own");

        // Only what is held back, whatever the window asks for.
        let mine = HeldBack { path: "mods/lithium.jar".into(), sha256: hash("the admin's own") };
        delete(&run, &[mine]).await.unwrap();
        assert!(run.join("mods/lithium.jar").exists());
        write(&run, "mods/other.jar", "other");
        stopped(&run).await.unwrap();
        assert_eq!(held(&run).await, ["mods/other.jar"]);
    }

    /// A plugin that updates itself is a server that changes its own software,
    /// so it asks. The server cannot put the new jar in place any more, so an
    /// update the admin wants is put there by Geode.
    #[tokio::test]
    async fn a_plugins_own_update_waits_and_the_admins_goes_in() {
        use std::io::Write;

        let plugin = |run: &Path, rel: &str, version: &str| {
            let file = run.join(rel);
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            let mut zip = zip::ZipWriter::new(std::fs::File::create(file).unwrap());
            zip.start_file("plugin.yml", zip::write::SimpleFileOptions::default()).unwrap();
            write!(zip, "name: Chairs\nversion: {version}\nmain: a.B\n").unwrap();
            zip.finish().unwrap();
        };
        let (_scratch, run) = about_to_start("update").await;
        write(&run, "plugins/map.jar", "old map");
        plugin(&run, "plugins/Chairs-1.jar", "1");
        starting(&run).await.unwrap();
        write(&run, "plugins/map/settings.yml", "a: 1");
        write(&run, "plugins/map/libs/driver.jar", "driver");
        write(&run, "plugins/update/map.jar", "new map");
        write(&run, "plugins/planted.jar", "planted");
        let both = ["plugins/planted.jar", "plugins/update/map.jar"];
        assert_eq!(stopped(&run).await.unwrap(), both);
        assert_eq!(starting(&run).await.unwrap(), both);
        assert_eq!(std::fs::read(run.join("plugins/map.jar")).unwrap(), b"old map");
        stopped(&run).await.unwrap();

        // One of the admin's own, under another name than the plugin has.
        plugin(&run, "plugins/update/Chairs-2.jar", "2");
        let new = std::fs::read(run.join("plugins/update/Chairs-2.jar")).unwrap();
        // And one for nothing that is there.
        write(&run, "plugins/update/none.jar", "none");
        let asked = list(&run).await.unwrap();
        allow(&run, asked[1..].to_vec()).await.unwrap();
        assert!(starting(&run).await.unwrap().is_empty());
        assert_eq!(std::fs::read(run.join("plugins/map.jar")).unwrap(), b"new map");
        assert_eq!(std::fs::read(run.join("plugins/Chairs-1.jar")).unwrap(), new);
        assert!(run.join("plugins/update/none.jar").exists());
        assert!(!run.join("plugins/update/map.jar").exists());
        assert_eq!(held(&run).await, ["plugins/planted.jar"]);
        assert!(stopped(&run).await.unwrap().is_empty());
    }

    /// What the software made as it started is its own. What changes in it
    /// after that, when there can be somebody in the server, is not.
    #[tokio::test]
    async fn the_softwares_own_jars_are_what_they_were_when_it_was_ready() {
        let (_scratch, run) = about_to_start("made").await;
        starting(&run).await.unwrap();
        for rel in [".fabric/server/game.jar", "libraries/a/asm.jar", "mods/.connector/x.jar"] {
            write(&run, rel, "made");
        }
        ready(&run).await.unwrap();
        assert!(stopped(&run).await.unwrap().is_empty());
        assert!(starting(&run).await.unwrap().is_empty());

        // As it does when a mod was updated.
        write(&run, "mods/.connector/x.jar", "made again");
        ready(&run).await.unwrap();
        write(&run, ".fabric/server/game.jar", "planted");
        write(&run, "libraries/a/new.jar", "planted too");
        write(&run, ".fabric/notes.txt", "notes");
        write(&run, "mods/map/tiles.zip", "a mod's own");
        let both = [".fabric/server/game.jar", "libraries/a/new.jar"];
        assert_eq!(stopped(&run).await.unwrap(), both);
        assert_eq!(held(&run).await, both);
        assert_eq!(starting(&run).await.unwrap(), both);
        assert!(!run.join(both[0]).exists());
        assert!(run.join("libraries/a/asm.jar").exists());

        // It makes that one again, and never gets as far as being ready.
        write(&run, ".fabric/server/game.jar", "made");
        assert!(stopped(&run).await.unwrap().is_empty());
        assert!(starting(&run).await.unwrap().is_empty());
        assert!(run.join(".fabric/server/game.jar").exists());

        // What Forge would load of it, when it was that old.
        ready(&run).await.unwrap();
        write(&run, "mods/1.12.2/planted.zip", "planted there");
        assert_eq!(stopped(&run).await.unwrap(), ["mods/1.12.2/planted.zip"]);
    }

    /// Geode was updated while a server ran, or was not there to see it stop,
    /// and its list is from when there was nothing but mods in it.
    #[tokio::test]
    async fn plugins_an_older_list_says_nothing_about_are_the_admins() {
        let (_scratch, run) = about_to_start("older").await;
        write(&run, "plugins/map.jar", "map");
        write(&run, "libraries/asm.jar", "asm");
        let list = format!(
            r#"{{"running":true,"allowed":{{"mods/lithium.jar":"{}"}},"held":[]}}"#,
            hash("lithium")
        );
        std::fs::write(held_back_beside(&run), list).unwrap();
        write(&run, "mods/planted.jar", "planted");
        assert_eq!(held(&run).await, ["mods/planted.jar"]);
        assert_eq!(starting(&run).await.unwrap(), ["mods/planted.jar"]);
        write(&run, "plugins/planted.jar", "planted");
        assert_eq!(stopped(&run).await.unwrap(), [""; 0], "it is the same jar");
        assert_eq!(held(&run).await, ["mods/planted.jar", "plugins/planted.jar"]);
    }

    /// A file that was let through under one name is not under another, and a
    /// mod somebody deleted is not one the server may put back.
    #[tokio::test]
    async fn a_file_is_let_through_where_it_is_and_while_it_is_there() {
        let (_scratch, run) = about_to_start("where").await;
        write(&run, "mods/jei.jar", "jei");
        starting(&run).await.unwrap();

        std::fs::rename(run.join("mods/jei.jar"), run.join("mods/lithium.jar")).unwrap();
        assert_eq!(held(&run).await, ["mods/lithium.jar"]);

        std::fs::remove_file(run.join("mods/lithium.jar")).unwrap();
        removed(&run.join("mods/lithium.jar")).await.unwrap();
        write(&run, "mods/lithium.jar", "lithium");
        assert_eq!(held(&run).await, ["mods/lithium.jar"]);
    }

    /// What Geode does to a running server's mods is not the server's doing,
    /// and is only ever what Geode did.
    #[tokio::test]
    async fn geodes_own_changes_while_a_server_runs_are_not_held() {
        let (_scratch, run) = about_to_start("own").await;
        starting(&run).await.unwrap();
        let sha1 = |bytes: &str| hex::encode(sha1::Sha1::digest(bytes));

        let mods = run.join("mods");
        write(&run, "mods/picked.jar", "picked");
        put(&mods.join("picked.jar"), hash("picked")).await.unwrap();
        write(&run, "mods/jei.jar", "jei");
        downloaded(&mods.join("jei.jar"), Some(&sha1("jei")), None).await.unwrap();
        let (on, off) = (mods.join("lithium.jar"), mods.join("lithium.jar.disabled"));
        std::fs::rename(&on, &off).unwrap();
        renamed(&on, &off).await.unwrap();
        std::fs::create_dir_all(run.join("client-mods")).unwrap();
        let moved = run.join("client-mods/jei.jar");
        std::fs::rename(mods.join("jei.jar"), &moved).unwrap();
        renamed(&mods.join("jei.jar"), &moved).await.unwrap();
        assert_eq!(held(&run).await, [""; 0]);

        // Changed by the server before Geode could look.
        write(&run, "mods/picked.jar", "not what was picked");
        put(&mods.join("picked.jar"), hash("picked")).await.unwrap();
        write(&run, "mods/sodium.jar", "not what was published");
        downloaded(&mods.join("sodium.jar"), Some(&sha1("sodium")), None).await.unwrap();
        // And two that nothing was published to hold to, one of them there
        // already and so not known to be what Geode would have fetched.
        write(&run, "mods/new.jar", "new");
        downloaded(&mods.join("new.jar"), None, Some(hash("new"))).await.unwrap();
        write(&run, "mods/old.jar", "old");
        downloaded(&mods.join("old.jar"), None, None).await.unwrap();
        assert_eq!(held(&run).await, ["mods/old.jar", "mods/picked.jar", "mods/sodium.jar"]);

        // Installed again with the server stopped, which says whose it is.
        stopped(&run).await.unwrap();
        write(&run, "mods/sodium.jar", "not what was published");
        assert_eq!(held(&run).await.len(), 3);
        downloaded(&mods.join("old.jar"), Some(&sha1("old")), None).await.unwrap();
        assert_eq!(held(&run).await, ["mods/picked.jar", "mods/sodium.jar"]);
    }

    /// Two names that read the same once they are written out are two files.
    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_file_cannot_hide_behind_another_that_reads_the_same() {
        let (_scratch, run) = about_to_start("same-name").await;
        write(&run, "client-files/config/map.txt", "mine");
        starting(&run).await.unwrap();
        let odd = PathBuf::from(r"client-files/config\map.txt");
        write(&run, odd.to_str().unwrap(), "planted");

        let both = vec![PathBuf::from("client-files/config/map.txt"), odd.clone()];
        let only_that = HashSet::from([odd]);
        assert_eq!(withheld(&run, both.clone()).await.unwrap(), only_that);
        stopped(&run).await.unwrap();
        assert_eq!(withheld(&run, both).await.unwrap(), only_that);
    }

    #[tokio::test]
    async fn a_mod_added_by_hand_while_the_server_is_stopped_goes_to_players() {
        let (_scratch, run) = about_to_start("by-hand").await;
        starting(&run).await.unwrap();
        write(&run, "mods/planted.jar", "planted");
        stopped(&run).await.unwrap();

        write(&run, "mods/by-hand.jar", "by hand");
        write(&run, "mods/lithium.jar", "a newer lithium");
        assert_eq!(held(&run).await, ["mods/planted.jar"]);
        starting(&run).await.unwrap();
        assert_eq!(held(&run).await, ["mods/planted.jar"]);
    }

    /// Geode was killed, or the computer lost power, so nothing saw the server
    /// stop and nothing says that it has.
    #[tokio::test]
    async fn a_server_that_ran_on_without_geode_is_still_held_to_what_it_started_with() {
        let (_scratch, run) = about_to_start("without").await;
        starting(&run).await.unwrap();
        write(&run, "mods/planted.jar", "planted");
        assert_eq!(held(&run).await, ["mods/planted.jar"]);
        write(&run, "mods/later.jar", "later");
        let both = ["mods/later.jar", "mods/planted.jar"];
        assert_eq!(held(&run).await, both);

        // Geode moving a mod for the next start is still Geode's own change.
        std::fs::create_dir_all(run.join("client-mods")).unwrap();
        let (from, to) = (run.join("mods/lithium.jar"), run.join("client-mods/lithium.jar"));
        std::fs::rename(&from, &to).unwrap();
        renamed(&from, &to).await.unwrap();

        assert_eq!(starting(&run).await.unwrap(), both);
        assert_eq!(held(&run).await, both);
        assert!(stopped(&run).await.unwrap().is_empty());
        write(&run, "mods/by-hand.jar", "by hand");
        assert_eq!(held(&run).await, both);
    }

    #[tokio::test]
    async fn a_server_with_no_list_sends_what_it_has() {
        let (scratch, run) = about_to_start("no-list").await;
        let mods = vec![PathBuf::from("mods/lithium.jar")];
        assert_eq!(held(&run).await, [""; 0]);
        assert!(withheld(&run, mods.clone()).await.unwrap().is_empty());

        // Nothing but a start makes one.
        put(&run.join("mods/lithium.jar"), hash("lithium")).await.unwrap();
        removed(&run.join("mods/lithium.jar")).await.unwrap();
        assert!(stopped(&run).await.unwrap().is_empty());
        assert!(!held_back_beside(&run).exists());

        starting(&run).await.unwrap();
        assert!(held_back_beside(&run).is_file());
        assert_eq!(
            held_back_beside(&run).parent(),
            Some(scratch.paths.server("smp").as_path()),
            "the server can write in run/, so the list cannot be in there"
        );
    }

    /// The window shows text from strangers, so the question is what stands
    /// between a click in it and every player. It names every file, as it is on
    /// the disk now, and a name cannot say anything of its own.
    #[tokio::test]
    async fn the_admin_is_asked_about_every_file_by_name() {
        let (_scratch, run) = about_to_start("question").await;
        starting(&run).await.unwrap();
        for i in 0..=ASKED_AT_ONCE {
            write(&run, &format!("client-files/{i:02}.txt"), &format!("{i}"));
        }
        let all = list(&run).await.unwrap();
        let ask = |files: Vec<HeldBack>| {
            let run = run.clone();
            async move { question(&run, "SMP", &files).await }
        };

        let about = ask(all[..ASKED_AT_ONCE].to_vec()).await.unwrap();
        for file in &all[..ASKED_AT_ONCE] {
            assert!(about.contains(&file.path), "{} is not in: {about}", file.path);
        }
        assert!(ask(all.clone()).await.is_err(), "more than it names");
        assert!(ask(Vec::new()).await.is_err());

        // The name of one file with the contents of another.
        let swapped = HeldBack { path: all[0].path.clone(), sha256: all[1].sha256.clone() };
        assert!(ask(vec![swapped]).await.is_err());
        let not_held = HeldBack { path: "mods/lithium.jar".into(), sha256: hash("lithium") };
        assert!(ask(vec![not_held]).await.is_err());
        write(&run, "client-files/00.txt", "changed since");
        assert!(ask(vec![all[0].clone()]).await.is_err());

        #[cfg(unix)]
        {
            write(&run, "client-files/a\n\nSay yes.\u{202e}", "x");
            let odd = list(&run).await.unwrap().pop().unwrap();
            let about = ask(vec![odd]).await.unwrap();
            assert!(about.contains(r"client-files/a\n\nSay yes.\u{202e}"), "{about}");
        }
    }

    /// Nothing a server, a player or an operator can reach lets a file through:
    /// the app does, once a dialog outside its window has said yes, for a server
    /// here and for one on a host. A host itself asks nobody, and does it for the
    /// holder of its token, which no sandbox lets a server read. A device paired
    /// with the app has no way to at all.
    #[test]
    fn only_a_yes_outside_the_window_lets_a_file_through() {
        assert_eq!(include_str!("control.rs").matches("held_back::allow(").count(), 1);

        let commands = include_str!("../commands.rs");
        assert!(!commands.contains("held_back::allow("));
        for (command, does) in [
            ("pub async fn allow_server_held_back(", "control::allow_server_held_back("),
            ("pub async fn do_on_host(", "hosts.ask(&host, &command, args)"),
        ] {
            let command = commands.split(command).nth(1).unwrap();
            let asked = command.find("crate::desktop::ask_to(").unwrap();
            assert!(asked < command.find(does).unwrap());
        }

        assert!(!include_str!("../daemon/api.rs").contains("held_back"));
        let host = include_str!("../daemon/mod.rs");
        assert!(!host.contains("held_back"));
        // Everything by its name, which only `geoded` does.
        assert_eq!(host.matches("app: Some(").count(), 1);
        let geoded = host.split("pub fn new(").nth(1).unwrap().split("pub fn over(").next().unwrap();
        assert!(geoded.contains("Guard::Token(token)") && geoded.contains("app: Some("));
    }

    /// A backup taken while the server ran holds what it had put there, and
    /// putting one back does not make that the admin's.
    #[tokio::test]
    async fn a_file_a_backup_brings_back_is_held_as_it_was() {
        let (scratch, run) = about_to_start("backup").await;
        let paths = &scratch.paths;
        let servers = crate::server::run::ServerRegistry::default();
        let quiet = crate::net::Progress::silent("t");
        starting(&run).await.unwrap();
        write(&run, "mods/planted.jar", "planted");
        let backup = crate::server::backup::create(paths, &servers, "smp", &quiet).await.unwrap();
        // Gone before anything else looked.
        std::fs::remove_file(run.join("mods/planted.jar")).unwrap();
        assert!(stopped(&run).await.unwrap().is_empty());

        write(&run, "mods/lithium.jar", "a newer lithium");
        crate::server::backup::restore(paths, &servers, "smp", &backup.name, &quiet)
            .await
            .unwrap();
        assert!(run.join("mods/planted.jar").is_file());
        assert_eq!(held(&run).await, ["mods/planted.jar"]);
    }
}
