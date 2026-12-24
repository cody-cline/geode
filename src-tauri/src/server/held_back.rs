//! What a running server put in its own mods folders, held back from players
//! until the admin says so.
//!
//! A server can write anywhere in its `run/`, and what is in `mods/`,
//! `client-mods/` and `client-files/` there is what its players are sent. So
//! somebody who broke into a running server could hand every player a jar.
//! Making those folders read-only is not the answer, because some mods keep a
//! cache in `mods/`.
//!
//! Instead Geode writes down what the three hold just before the server
//! starts, and until it has seen the server stop, only that goes to players:
//! the same file, under the same name, holding the same bytes. What Geode puts
//! there itself meanwhile is added to the list as it does. When the server has
//! stopped, whatever else is there is remembered by its hash and stays held
//! back, and a file that turns up after that is the admin's own.
//!
//! The list is in the server's folder beside `run/`, where the server cannot
//! write. One with its sandbox off can write there too, as it can anywhere.
//!
//! A server Geode did not see stop, because Geode died first, may still be
//! running. So the list goes on standing until that server has been started
//! and has stopped again, and a jar dropped in by hand before then is asked
//! about. A server with no list, from before there were any, sends what it has.
//!
//! Only the app lets a held file through, and only after a yes in a dialog that
//! its window cannot answer. `geoded` has no way to: it sends no packs, and the
//! list goes with a server that is brought back to the app.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::path::{Path, PathBuf};

use futures::StreamExt;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::instance::content::{is_content_file, strip_disabled, ContentKind, ContentRecord};
use crate::instance::modpack::CLIENT_FILES;
use crate::instance::nothing_hidden;
use crate::paths::held_back_beside;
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
    /// What goes to players: the SHA-256 of each file, by its path in `run/`.
    allowed: BTreeMap<String, String>,
    /// The SHA-256 of everything a server has put there by itself. Kept once
    /// the file is gone, since a backup can bring it back.
    held: BTreeSet<String>,
}

impl Record {
    /// Whether this file goes to players.
    fn sends(&self, path: &str, hash: &str) -> bool {
        self.allowed.get(path).is_some_and(|known| known == hash)
            || (!self.running && !self.held.contains(hash))
    }

    /// Whether there is anything it could hold back.
    fn holds_any(&self) -> bool {
        self.running || !self.held.is_empty()
    }

    /// The server is not running any more, and `found` is what is there now.
    /// Returns what is held back of it that was not already.
    fn stop(&mut self, found: &BTreeMap<PathBuf, String>) -> Vec<String> {
        if !self.running {
            return Vec::new();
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

/// One file the admin has not let players have, and what it held when they
/// were shown it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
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
async fn change(run: &Path, what: impl FnOnce(&mut Record)) -> Result<()> {
    let _turn = crate::net::turn(&held_back_beside(run)).await;
    let Some(mut record) = load(run).await? else {
        return Ok(());
    };
    what(&mut record);
    record.allowed.retain(|path, _| run.join(path).symlink_metadata().is_ok());
    save(run, &record).await
}

/// Whether a file at this path in `run/` can be sent to players as a mod or a
/// client file.
fn watches(rel: &Path) -> bool {
    let mod_folder = [ContentKind::Mod, ContentKind::ClientMod]
        .iter()
        .any(|kind| rel.parent() == Some(Path::new(kind.folder())));
    rel.starts_with(CLIENT_FILES)
        || (mod_folder
            && rel.file_name().is_some_and(|name| {
                is_content_file(&name.to_string_lossy(), ContentKind::Mod)
            }))
}

/// Every file there is to watch, found through no link, as the pack finds them.
fn watched(run: &Path) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut folders: Vec<PathBuf> =
        [ContentKind::Mod.folder(), ContentKind::ClientMod.folder(), CLIENT_FILES]
            .map(PathBuf::from)
            .into();
    while let Some(folder) = folders.pop() {
        let dir = run.join(&folder);
        if !dir.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
            continue;
        }
        for entry in std::fs::read_dir(&dir).into_iter().flatten().flatten() {
            let rel = folder.join(entry.file_name());
            match entry.file_type() {
                Ok(kind) if kind.is_dir() && rel.starts_with(CLIENT_FILES) => folders.push(rel),
                Ok(kind) if kind.is_file() && watches(&rel) => files.push(rel),
                _ => {}
            }
        }
    }
    files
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
        let names: Vec<(String, String)> = zip
            .file_names()
            .filter_map(|name| Some((name.to_string(), path(name)?)))
            .collect();
        let mut out = Vec::new();
        for (name, path) in names {
            out.push((path, sha256(zip.by_name(&name)?)?));
        }
        Ok(out)
    })
    .await
    .map_err(|e| Error::msg(format!("reading an archive's mods panicked: {e}")))?
}

/// Write down what is there, as the last thing before a server starts. Returns
/// what a run Geode did not see the end of left there that players do not get.
pub async fn starting(run: &Path) -> Result<Vec<String>> {
    let _turn = crate::net::turn(&held_back_beside(run)).await;
    let mut record = load(run).await?.unwrap_or_default();
    let found = hashes(run, watched(run)).await;
    let held = record.stop(&found);
    record.allowed = found
        .into_iter()
        .map(|(rel, hash)| (shown(&rel), hash))
        .filter(|(path, hash)| record.sends(path, hash))
        .collect();
    record.running = true;
    save(run, &record).await?;
    Ok(held)
}

/// The server has stopped. Returns what it left there that players do not get.
pub async fn stopped(run: &Path) -> Result<Vec<String>> {
    let _turn = crate::net::turn(&held_back_beside(run)).await;
    let Some(mut record) = load(run).await?.filter(|record| record.running) else {
        return Ok(Vec::new());
    };
    let held = record.stop(&hashes(run, watched(run)).await);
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

/// What the admin is asked about. Not a mod they are keeping on the server,
/// which goes to nobody whatever they say here.
pub async fn list(run: &Path, records: &[ContentRecord]) -> Result<Vec<HeldBack>> {
    let Some(record) = load(run).await?.filter(Record::holds_any) else {
        return Ok(Vec::new());
    };
    let kept: HashSet<String> = records
        .iter()
        .filter(|r| r.keep_on_server)
        .map(|r| format!("{}/{}", r.kind.folder(), r.file_name))
        .collect();
    Ok(hashes(run, watched(run))
        .await
        .into_iter()
        .map(|(rel, hash)| (shown(&rel), hash))
        .filter(|(path, hash)| !record.sends(path, hash) && !kept.contains(strip_disabled(path).0))
        .map(|(path, sha256)| HeldBack { path, sha256 })
        .collect())
}

/// What to ask the admin before these go to players, by name and all of them.
///
/// Refused when one is not being held back as the window says it is: the name
/// is what they are asked about, so it has to be the name of that file.
pub async fn question(
    run: &Path,
    records: &[ContentRecord],
    server: &str,
    files: &[HeldBack],
) -> Result<String> {
    if files.is_empty() {
        return Err(Error::msg("nothing was chosen to send"));
    }
    if files.len() > ASKED_AT_ONCE {
        return Err(Error::msg(format!(
            "Send {ASKED_AT_ONCE} files or fewer at a time. Geode names each one when it asks you."
        )));
    }
    let held = list(run, records).await?;
    if let Some(moved_on) = files.iter().find(|file| !held.contains(file)) {
        return Err(Error::msg(format!(
            "{} has changed since this list was read, so nothing was sent. Open this tab again.",
            nothing_hidden(&moved_on.path)
        )));
    }
    let names: Vec<_> = files.iter().map(|file| nothing_hidden(&file.path)).collect();
    let (these, they, them) = match files.len() {
        1 => ("This file was", "it is", "it"),
        _ => ("These files were", "they are", "them"),
    };
    Ok(format!(
        "{these} added or changed while {} was running, and not by Geode:\n\n{}\n\nEverybody who \
         plays there would get {them}. Only say yes if you know what {they}.",
        nothing_hidden(server),
        names.join("\n")
    ))
}

/// Let players have these, as they were when the admin was asked about them.
/// One that has changed since is still held back.
pub async fn allow(run: &Path, files: Vec<HeldBack>) -> Result<()> {
    change(run, |record| {
        for file in files {
            record.held.remove(&file.sha256);
            record.allowed.insert(file.path, file.sha256);
        }
    })
    .await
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
/// what its platform published. The rare one with nothing published to hold it
/// to is asked about, like any other file.
pub async fn downloaded(file: &Path, sha1: Option<&str>) -> Result<()> {
    let (Some((run, _)), Some(sha1)) = (placed(file), sha1) else {
        return Ok(());
    };
    if load(run).await?.is_none() {
        return Ok(());
    }
    let bytes = tokio::fs::read(file).await?;
    if !hex::encode(sha1::Sha1::digest(&bytes)).eq_ignore_ascii_case(sha1) {
        return Ok(());
    }
    put(file, hex::encode(Sha256::digest(&bytes))).await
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
    })
    .await
}

/// Geode deleted this mod.
pub async fn removed(file: &Path) -> Result<()> {
    let Some((run, _)) = placed(file) else {
        return Ok(());
    };
    change(run, |_| {}).await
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
    let watched = |name: &str| watches(Path::new(&name.to_lowercase())).then(|| name.to_string());
    let found = hashes_in(archive, watched).await?;
    change(run, |record| {
        for (path, hash) in found {
            if record.allowed.get(&path) != Some(&hash) {
                record.held.insert(hash);
            }
        }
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
        list(run, &[]).await.unwrap().into_iter().map(|file| file.path).collect()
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
        let all = [
            "client-files/options.txt",
            "client-files/resourcepacks/planted.zip",
            "client-mods/planted.jar",
            "mods/lithium.jar",
            "mods/off.jar.disabled",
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
        assert!(starting(&run).await.unwrap().is_empty());
        assert!(stopped(&run).await.unwrap().is_empty());
        assert_eq!(held(&run).await, all);

        // Let through as it was asked about, and held again once it changes.
        let asked = list(&run, &[]).await.unwrap();
        starting(&run).await.unwrap();
        allow(&run, asked).await.unwrap();
        assert_eq!(held(&run).await, [""; 0]);
        write(&run, "mods/planted.jar", "planted again");
        assert_eq!(held(&run).await, ["mods/planted.jar"]);
        assert_eq!(stopped(&run).await.unwrap(), ["mods/planted.jar"]);
        assert_eq!(held(&run).await, ["mods/planted.jar"]);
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
        downloaded(&mods.join("jei.jar"), Some(&sha1("jei"))).await.unwrap();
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
        downloaded(&mods.join("sodium.jar"), Some(&sha1("sodium"))).await.unwrap();
        // And one that nothing was published to hold to.
        write(&run, "mods/old.jar", "old");
        downloaded(&mods.join("old.jar"), None).await.unwrap();
        assert_eq!(held(&run).await, ["mods/old.jar", "mods/picked.jar", "mods/sodium.jar"]);

        // Installed again with the server stopped, which says whose it is.
        stopped(&run).await.unwrap();
        write(&run, "mods/sodium.jar", "not what was published");
        assert_eq!(held(&run).await.len(), 3);
        downloaded(&mods.join("old.jar"), Some(&sha1("old"))).await.unwrap();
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
        let all = list(&run, &[]).await.unwrap();
        let ask = |files: Vec<HeldBack>| {
            let run = run.clone();
            async move { question(&run, &[], "SMP", &files).await }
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
            let odd = list(&run, &[]).await.unwrap().pop().unwrap();
            let about = ask(vec![odd]).await.unwrap();
            assert!(about.contains(r"client-files/a\n\nSay yes.\u{202e}"), "{about}");
        }
    }

    /// Nothing a server, a player or an operator can reach lets a file through:
    /// the app's one command does, once a dialog outside the window has said
    /// yes, and a host has no way to at all.
    #[test]
    fn only_a_yes_outside_the_window_lets_a_file_through() {
        let commands = include_str!("../commands.rs");
        assert_eq!(commands.matches("held_back::allow(").count(), 1);
        let command = commands.split("pub async fn send_server_held_back(").nth(1).unwrap();
        let asked = command.find("crate::desktop::ask_to(").unwrap();
        assert!(asked < command.find("held_back::allow(").unwrap());

        let host = [include_str!("../daemon/api.rs"), include_str!("../daemon/mod.rs")].concat();
        assert!(!host.contains("held_back"));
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
