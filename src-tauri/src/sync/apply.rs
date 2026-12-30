//! Putting what came from the other computer in place, all of it or nothing.
//!
//! What arrives is kept beside the instances, each file under its own hash,
//! until all of it is there: a connection that breaks costs nothing, and what
//! had come by then is still there for the next try. Only then is what to do
//! written down ([`JOB`]), and done. A computer that loses power halfway finds
//! that when Geode starts again and finishes it, before anybody can play what
//! would be half of one world and half of another.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

use super::index::{hash_of, instance_of, is_hash, is_partly_own, joined, may_travel, Entry, Index, PARTIAL};
use super::plan::Change;
use crate::error::{Context, Error, Result};
use crate::instance::Instance;
use crate::paths::Paths;
use crate::server::transfer::sync_dir;

/// What is being done to an instance, while it is.
const JOB: &str = "job.json";

/// How long an older version that was put aside is kept.
const KEPT_FOR: Duration = Duration::from_secs(30 * 24 * 60 * 60);

#[derive(Serialize, Deserialize)]
struct Job {
    change: Change,
    /// What `instance.json` is afterwards.
    instance: Instance,
    /// The folder older versions are put aside in.
    aside: String,
}

/// What has arrived for the instance `id`.
#[derive(Clone)]
pub struct Arrived {
    dir: PathBuf,
}

impl Arrived {
    pub fn of(paths: &Paths, id: &str) -> Self {
        Self { dir: paths.sync_arriving(id) }
    }

    fn file(&self, hash: &str) -> PathBuf {
        self.dir.join(hash)
    }

    pub fn has(&self, hash: &str) -> bool {
        self.file(hash).is_file()
    }

    /// Take one file off `from`, which is `entry.size` long. Refused when it is
    /// not what it should be, so nothing is ever here under a hash not its own.
    pub fn take(&self, path: &str, entry: &Entry, from: &mut impl Read) -> Result<()> {
        if !is_hash(&entry.hash) || !may_travel(path) {
            return Err(Error::msg(format!("'{path}' is not a file of an instance")));
        }
        std::fs::create_dir_all(&self.dir)?;
        let part = self.dir.join(format!("{}{PARTIAL}", uuid::Uuid::new_v4()));
        let taken = (|| {
            let mut file = std::fs::File::create(&part)?;
            let written = std::io::copy(&mut from.take(entry.size), &mut file)?;
            file.sync_all()?;
            drop(file);
            let hash = hash_of(path, &mut std::fs::File::open(&part)?)?;
            if written != entry.size || hash != entry.hash {
                return Err(Error::msg(format!(
                    "{path} did not arrive as it was sent. It may have been changed meanwhile"
                )));
            }
            Ok(std::fs::rename(&part, self.file(&entry.hash))?)
        })();
        if taken.is_err() {
            let _ = std::fs::remove_file(&part);
        }
        taken
    }

    /// Take from the instance itself what it already has under another name, such
    /// as every file of a world whose folder was renamed.
    fn find_at_home(&self, root: &Path, index: &Index, change: &Change) -> Result<()> {
        let missing: Vec<(&String, &Entry)> =
            change.put.iter().filter(|(_, entry)| !self.has(&entry.hash)).collect();
        if missing.is_empty() {
            return Ok(());
        }
        let own: HashMap<&str, &String> = index
            .files
            .iter()
            .filter(|(path, _)| !is_partly_own(path))
            .map(|(path, entry)| (entry.hash.as_str(), path))
            .collect();
        for (path, entry) in missing {
            let Some(own) = own.get(entry.hash.as_str()) else {
                return Err(Error::msg(format!("{path} has not arrived")));
            };
            let mut file = std::fs::File::open(root.join(own))?;
            let entry = Entry { size: file.metadata()?.len(), ..entry.clone() };
            self.take(path, &entry, &mut file)?;
        }
        Ok(())
    }
}

/// Of these hashes, the ones that are neither here nor in the instance already.
pub fn missing(paths: &Paths, id: &str, index: &Index, change: &Change) -> BTreeMap<String, Entry> {
    let arrived = Arrived::of(paths, id);
    let own: std::collections::HashSet<&str> = index
        .files
        .iter()
        .filter(|(path, _)| !is_partly_own(path))
        .map(|(_, entry)| entry.hash.as_str())
        .collect();
    let mut asked = std::collections::HashSet::new();
    change
        .put
        .iter()
        .filter(|(_, entry)| !own.contains(entry.hash.as_str()) && !arrived.has(&entry.hash))
        // One file in two places is sent once.
        .filter(|(_, entry)| asked.insert(entry.hash.clone()))
        .map(|(path, entry)| (path.clone(), entry.clone()))
        .collect()
}

/// How much a disk is left with whatever arrives, since a game on it has to be
/// able to save.
const LEFT_FREE: u64 = 1024 * 1024 * 1024;

/// Whether so much more fits on this computer, which is called `us`.
pub fn room_for(paths: &Paths, bytes: u64, us: &str) -> Result<()> {
    let free = crate::paths::free_space(&paths.root).unwrap_or(u64::MAX);
    if bytes.saturating_add(LEFT_FREE) <= free {
        return Ok(());
    }
    let gb = |bytes: u64| format!("{:.1} GB", bytes as f64 / 1e9);
    Err(Error::msg(format!(
        "{us} has no room for this. It needs {} and has {} free, and Geode leaves the last {} alone.",
        gb(bytes),
        gb(free),
        gb(LEFT_FREE)
    )))
}

/// Whether something is in the folder of an instance `id`.
pub fn is_taken(paths: &Paths, id: &str) -> bool {
    match std::fs::read_dir(paths.instance(id)) {
        Ok(mut entries) => entries.next().is_some(),
        Err(e) => e.kind() != std::io::ErrorKind::NotFound,
    }
}

/// Make the instance `id`, which is as `index` says, what `change` makes of it.
/// One that is not there yet is made, and somebody else's of that name is left
/// alone. Whoever calls this holds the instance.
pub async fn apply(paths: &Paths, id: &str, index: &Index, change: Change) -> Result<()> {
    crate::instance::one_name(id)?;
    if let Some(path) = change.put.keys().chain(&change.delete).find(|path| !may_travel(path)) {
        return Err(Error::msg(format!("'{path}' is not a file of an instance")));
    }
    if let Some(entry) = change.put.values().find(|entry| !is_hash(&entry.hash)) {
        return Err(Error::msg(format!("'{}' is not a hash", entry.hash)));
    }
    let own = crate::instance::load(paths, id).await.ok();
    let new = index.record.is_empty();
    let record = change.record.as_ref().unwrap_or(&index.record);
    let job = Job {
        instance: instance_of(record, id, own.as_ref())?,
        change,
        aside: chrono::Utc::now().format("%Y-%m-%dT%H-%M-%S").to_string(),
    };
    let (home, id, index) = (paths.clone(), id.to_string(), index.clone());
    let ready = {
        let (home, id) = (home.clone(), id.clone());
        move || {
            let arrived = Arrived::of(&home, &id);
            arrived.find_at_home(&home.instance(&id), &index, &job.change)?;
            std::fs::create_dir_all(&arrived.dir)?;
            let part = arrived.file(PARTIAL);
            let mut file = std::fs::File::create(&part)?;
            file.write_all(&serde_json::to_vec(&job)?)?;
            file.sync_all()?;
            drop(file);
            let root = home.instance(&id);
            // Made by whoever is first, which may be somebody at the screen.
            if new && std::fs::create_dir(&root).is_err() && is_taken(&home, &id) {
                return Err(Error::msg(format!("there is another instance in the folder '{id}'")));
            }
            std::fs::rename(&part, arrived.file(JOB))?;
            sync_dir(&arrived.dir)
        }
    };
    blocking(ready).await?;
    finish(&home, &id).await.map(drop)
}

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> Result<T> + Send + 'static) -> Result<T> {
    tokio::task::spawn_blocking(work)
        .await
        .map_err(|e| Error::msg(format!("putting an instance's files in place failed: {e}")))?
}

/// Whether something was begun with the instance `id` that is not done.
pub fn unfinished(paths: &Paths, id: &str) -> bool {
    paths.sync_arriving(id).join(JOB).is_file()
}

/// Do what was written down about the instance `id`, whatever of it is done
/// already. Whether there was anything.
pub async fn finish(paths: &Paths, id: &str) -> Result<bool> {
    let (paths, id) = (paths.clone(), id.to_string());
    let arrived = Arrived::of(&paths, &id);
    let bytes = match tokio::fs::read(arrived.file(JOB)).await {
        Ok(bytes) => bytes,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(e.into()),
    };
    let Job { change, instance, aside } =
        serde_json::from_slice(&bytes).map_err(|e| Error::json(JOB, e))?;
    let (root, dir) = (paths.instance(&id), arrived.clone());
    blocking(move || put_in_place(&root, &dir, &change, &aside))
        .await
        .ctx("putting what came from the other computer in place")?;
    instance.save(&paths).await?;
    // A power cut takes back what the disk was only told of. Then the old world
    // would be here again, and look like something new.
    sync_dir(&paths.instance(&id))?;
    sync_dir(&paths.instances())?;
    // Last, and what is left in there is of no more use.
    tokio::fs::remove_file(arrived.file(JOB)).await?;
    let _ = tokio::fs::remove_dir_all(&arrived.dir).await;
    Ok(true)
}

/// How long what has arrived is kept for a next try that never came.
const WAITS_FOR: Duration = Duration::from_secs(7 * 24 * 60 * 60);

/// Clear away what arrived long ago for an instance that got no further. As Geode
/// starts, when nothing is arriving.
pub fn sweep(paths: &Paths) {
    for folder in std::fs::read_dir(paths.sync_arriving_all()).into_iter().flatten().flatten() {
        if !folder.path().join(JOB).exists() {
            forget(&folder, WAITS_FOR);
        }
    }
}

/// Every instance something was begun with and not done.
pub fn all_unfinished(paths: &Paths) -> Vec<String> {
    let folders = std::fs::read_dir(paths.sync_arriving_all()).into_iter().flatten().flatten();
    folders
        .filter_map(|folder| folder.file_name().into_string().ok())
        .filter(|id| unfinished(paths, id))
        .collect()
}

/// Each step can be done again, and does nothing the second time.
fn put_in_place(root: &Path, arrived: &Arrived, change: &Change, aside: &str) -> Result<()> {
    let old = root.join("replaced");
    let mut folders = BTreeSet::from([root.to_path_buf()]);
    let put_aside = |path: &str| -> Result<()> {
        let (from, to) = (root.join(path), old.join(aside).join(path));
        // One that is there is the old one, and what is in its place is not.
        if change.keep.contains(path) && !to.exists() && from.is_file() {
            // Copied, because of one that is partly this computer's own that part
            // stays.
            match is_partly_own(path) {
                true => write_to(&to, &mut std::fs::File::open(&from)?, None)?,
                false => move_to(&from, &to)?,
            }
        }
        Ok(())
    };
    std::fs::create_dir_all(root.join(".minecraft"))?;
    // First, because what comes may be a folder where one of these is a file.
    for path in &change.delete {
        put_aside(path)?;
        let gone = root.join(path);
        // Not there, or a folder by now: this was done before.
        if gone.is_file() {
            may_be_written(&gone);
            std::fs::remove_file(&gone).ctx(format!("removing {path}"))?;
        }
        clear_empty(root, path);
        folders.extend(folders_of(root, path));
    }
    let mut uses: HashMap<&str, usize> = HashMap::new();
    for entry in change.put.values() {
        *uses.entry(&entry.hash).or_default() += 1;
    }
    for (path, entry) in &change.put {
        let left = uses.get_mut(entry.hash.as_str()).expect("counted above");
        *left -= 1;
        let (from, to) = (arrived.file(&entry.hash), root.join(path));
        // Used up, which is after its last place was filled.
        if !from.is_file() {
            continue;
        }
        put_aside(path)?;
        if is_partly_own(path) && to.is_file() {
            let text = joined(path, &std::fs::read(&to)?, &std::fs::read(&from)?);
            write_to(&to, &mut text.as_slice(), None)?;
        } else if *left > 0 {
            write_to(&to, &mut std::fs::File::open(&from)?, Some(entry.at))?;
        } else {
            dated(&from, entry.at);
            move_to(&from, &to)?;
        }
        folders.extend(folders_of(root, path));
    }
    for folder in folders.iter().filter(|folder| folder.is_dir()) {
        sync_dir(folder)?;
    }
    forget_old(&old);
    Ok(())
}

/// The folders `path` is in, up to the instance's own.
fn folders_of<'a>(root: &'a Path, path: &'a str) -> impl Iterator<Item = PathBuf> + 'a {
    Path::new(path).ancestors().skip(1).map(|folder| root.join(folder))
}

/// Windows neither replaces nor removes a file that is only to be read.
fn may_be_written(file: &Path) {
    #[cfg(windows)]
    if let Ok(meta) = std::fs::metadata(file) {
        let mut may = meta.permissions();
        if may.readonly() {
            #[allow(clippy::permissions_set_readonly_false)]
            may.set_readonly(false);
            let _ = std::fs::set_permissions(file, may);
        }
    }
    #[cfg(not(windows))]
    let _ = file;
}

/// The time the other computer wrote it, for a list that goes by it. Nothing is
/// lost where a disk does not take that.
fn dated(file: &Path, at: i64) {
    let at = UNIX_EPOCH + Duration::from_millis(at.max(0) as u64);
    let _ = std::fs::File::options().write(true).open(file).and_then(|file| file.set_modified(at));
}

/// Whole or not at all, wherever `to` is.
fn write_to(to: &Path, from: &mut impl Read, at: Option<i64>) -> Result<()> {
    let folder = to.parent().unwrap_or(to);
    std::fs::create_dir_all(folder).ctx(format!("making the folder {}", folder.display()))?;
    let mut name = to.as_os_str().to_owned();
    name.push(PARTIAL);
    let part = PathBuf::from(name);
    let mut file = std::fs::File::create(&part)?;
    std::io::copy(from, &mut file)?;
    file.sync_all()?;
    drop(file);
    if let Some(at) = at {
        dated(&part, at);
    }
    rename(&part, to).ctx(format!("replacing {}", to.display()))
}

/// Move a file, also to where a link leads to another disk.
fn move_to(from: &Path, to: &Path) -> Result<()> {
    let folder = to.parent().unwrap_or(to);
    std::fs::create_dir_all(folder).ctx(format!("making the folder {}", folder.display()))?;
    if rename(from, to).is_ok() {
        return Ok(());
    }
    let mut open = std::fs::File::open(from)?;
    write_to(to, &mut open, None)?;
    drop(open);
    Ok(std::fs::remove_file(from)?)
}

/// Windows says no while something has the file open, which a virus scanner
/// does for a moment to each new one.
fn rename(from: &Path, to: &Path) -> Result<()> {
    let mut tries = if cfg!(windows) { 20 } else { 1 };
    if to.is_dir() {
        // Empty by now, if it is what the file is there instead of.
        let _ = std::fs::remove_dir(to);
    }
    may_be_written(to);
    loop {
        match std::fs::rename(from, to) {
            Err(e) if tries > 1 && e.kind() == std::io::ErrorKind::PermissionDenied => {
                tries -= 1;
                std::thread::sleep(Duration::from_millis(100));
            }
            done => return Ok(done?),
        }
    }
}

/// The folders a file was the last thing in, but for the game's own.
fn clear_empty(root: &Path, path: &str) {
    let mut path = Path::new(path);
    while let Some(folder) = path.parent().filter(|folder| folder.components().count() > 2) {
        // Which fails when there is something in it.
        if std::fs::remove_dir(root.join(folder)).is_err() {
            return;
        }
        path = folder;
    }
}

fn forget_old(old: &Path) {
    for folder in std::fs::read_dir(old).into_iter().flatten().flatten() {
        forget(&folder, KEPT_FOR);
    }
}

fn forget(folder: &std::fs::DirEntry, after: Duration) {
    let age = folder.metadata().and_then(|meta| meta.modified()).ok().and_then(|at| at.elapsed().ok());
    if age.is_some_and(|age| age > after) {
        let _ = std::fs::remove_dir_all(folder.path());
    }
}

#[cfg(test)]
mod tests {
    use super::super::index::{read, record_of};
    use super::super::plan::{plan, Base, Known};
    use super::*;
    use crate::meta::Loader;
    use crate::paths::Scratch;

    /// Two computers.
    struct Two(Scratch, Scratch);

    fn write(paths: &Paths, rel: &str, text: &str) {
        let file = paths.instance("survival").join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    fn text(paths: &Paths, rel: &str) -> String {
        std::fs::read_to_string(paths.instance("survival").join(rel)).unwrap()
    }

    fn entry(path: &str, text: &str) -> Entry {
        Entry {
            hash: hash_of(path, &mut text.as_bytes()).unwrap(),
            size: text.len() as u64,
            at: 1_700_000_000_000,
        }
    }

    impl Two {
        async fn new(tag: &str) -> Self {
            let two = Self(Scratch::new(tag), Scratch::new(tag));
            let made = crate::instance::create(
                &two.0.paths,
                "Survival".into(),
                "1.21.1".into(),
                Loader::Fabric,
                "0.16.9".into(),
            );
            made.await.unwrap();
            two
        }

        /// Bring the second to what the first is, and answer with the change.
        async fn copy(&self, base: &Base) -> Change {
            let (Self(from, to), id) = (self, "survival");
            let there = read(&from.paths, id).await.unwrap();
            let here = read(&to.paths, id).await.unwrap_or_default();
            let plan = plan(&here, &there, Known::Since(base), 0, false);
            self.bring(&here, &plan.here);
            apply(&to.paths, id, &here, plan.here.clone()).await.unwrap();
            let now = read(&to.paths, id).await.unwrap();
            assert!(plan.here.explains(&here, &now));
            plan.here
        }

        fn bring(&self, here: &Index, change: &Change) {
            let arrived = Arrived::of(&self.1.paths, "survival");
            for (path, entry) in missing(&self.1.paths, "survival", here, change) {
                let from = self.0.paths.instance("survival").join(&path);
                arrived.take(&path, &entry, &mut std::fs::File::open(from).unwrap()).unwrap();
            }
        }
    }

    #[tokio::test]
    async fn an_instance_arrives_whole_and_as_it_was() {
        let two = Two::new("sync-whole").await;
        let (pc, laptop) = (&two.0.paths, &two.1.paths);
        write(pc, ".minecraft/saves/Home/level.dat", "level");
        // The same twice, and one that is empty.
        write(pc, ".minecraft/config/a.txt", "same");
        write(pc, ".minecraft/config/deep/b.txt", "same");
        write(pc, ".minecraft/config/empty", "");
        write(pc, ".minecraft/options.txt", "renderDistance:32\nkey_key.jump:key.keyboard.j\n");
        write(pc, "media/icon.png", "png");

        let change = two.copy(&Base::default()).await;
        assert_eq!(change.put.len(), 6);
        assert_eq!(text(laptop, ".minecraft/saves/Home/level.dat"), "level");
        assert_eq!(text(laptop, ".minecraft/config/deep/b.txt"), "same");
        assert_eq!(text(laptop, ".minecraft/config/a.txt"), "same");
        // The first time all of it, since there is nothing of its own yet.
        assert!(text(laptop, ".minecraft/options.txt").contains("renderDistance:32"));
        let (a, b) = (read(pc, "survival").await.unwrap(), read(laptop, "survival").await.unwrap());
        assert_eq!((a.files, a.record), (b.files, b.record), "the dates too");
        assert!(!laptop.sync_arriving("survival").exists());
        assert_eq!(crate::instance::list(laptop).await.unwrap().len(), 1);
    }

    #[tokio::test]
    async fn a_file_that_is_not_what_it_should_be_never_arrives() {
        let scratch = Scratch::new("sync-wrong");
        let arrived = Arrived::of(&scratch.paths, "survival");
        let path = ".minecraft/mods/a.jar";
        let right = entry(path, "right");
        for wrong in ["wrong", "rig", ""] {
            assert!(arrived.take(path, &right, &mut wrong.as_bytes()).is_err(), "{wrong}");
        }
        let mut climbs = right.clone();
        climbs.hash = "../../../accounts.json".into();
        assert!(arrived.take(path, &climbs, &mut &b"right"[..]).is_err());
        assert!(arrived.take("../accounts.json", &right, &mut &b"right"[..]).is_err());
        assert_eq!(std::fs::read_dir(&arrived.dir).unwrap().count(), 0, "something was left");
        arrived.take(path, &right, &mut &b"right"[..]).unwrap();
        assert!(arrived.has(&right.hash));
    }

    /// The case all of this is for. Stopped after every single step, what is
    /// found at the next start is finished and comes to the same.
    #[tokio::test]
    async fn a_computer_that_stops_halfway_finishes_when_it_starts_again() {
        let two = Two::new("sync-halfway").await;
        let (pc, laptop) = (&two.0.paths, &two.1.paths);
        write(pc, ".minecraft/saves/Home/level.dat", "1");
        write(pc, ".minecraft/saves/Home/region/r.0", "1");
        write(pc, ".minecraft/config/a", "1");
        write(pc, ".minecraft/config/gone", "1");
        two.copy(&Base::default()).await;
        let was = read(pc, "survival").await.unwrap();
        let base = Base {
            files: was.files.iter().map(|(path, entry)| (path.clone(), entry.hash.clone())).collect(),
            record: was.record,
        };

        write(pc, ".minecraft/saves/Home/level.dat", "22");
        write(pc, ".minecraft/saves/Home/region/r.0", "333");
        write(pc, ".minecraft/saves/Home/region/r.1", "333");
        write(pc, ".minecraft/config/a", "22");
        std::fs::remove_file(pc.game_dir("survival").join("config/gone")).unwrap();
        write(laptop, ".minecraft/config/a", "mine");
        let there = read(pc, "survival").await.unwrap();
        let here = read(laptop, "survival").await.unwrap();
        // An hour ahead, so theirs is the newer.
        let plan = plan(&here, &there, Known::Since(&base), -3_600_000, false);
        assert_eq!(plan.here.keep.len(), 1);

        let own = crate::instance::load(laptop, "survival").await.unwrap();
        let mut steps = 0;
        loop {
            // The same start every time, then cut off after so many steps.
            let scratch = Scratch::new("sync-halfway-cut");
            let cut = &scratch.paths;
            copy_all(&laptop.root, &cut.root);
            let two = Two(Scratch { paths: pc.clone() }, scratch);
            two.bring(&here, &plan.here);
            let arrived = Arrived::of(&two.1.paths, "survival");
            let job = Job { change: plan.here.clone(), instance: own.clone(), aside: "then".into() };
            std::fs::write(arrived.file(JOB), serde_json::to_vec(&job).unwrap()).unwrap();
            let root = two.1.paths.instance("survival");
            let whole = stop_after(steps, &root, &arrived, &plan.here);

            assert_eq!(all_unfinished(&two.1.paths), ["survival"]);
            assert!(finish(&two.1.paths, "survival").await.unwrap());
            let now = read(&two.1.paths, "survival").await.unwrap();
            assert!(plan.here.explains(&here, &now), "stopped after {steps}");
            assert_eq!(text(&two.1.paths, "replaced/then/.minecraft/config/a"), "mine");
            assert!(all_unfinished(&two.1.paths).is_empty());
            // The first of these is not ours to delete.
            std::mem::forget(two.0);
            if whole {
                break;
            }
            steps += 1;
        }
        assert_eq!(steps, 5, "four files and one that goes");
    }

    /// Do so many of the steps of [`put_in_place`], and whether that was all.
    fn stop_after(steps: usize, root: &Path, arrived: &Arrived, change: &Change) -> bool {
        let mut part = Change { keep: change.keep.clone(), ..Default::default() };
        part.delete = change.delete.iter().take(steps).cloned().collect();
        let left = steps - part.delete.len();
        for (n, (path, entry)) in change.put.iter().take(left).enumerate() {
            // Used again later, it is still there.
            let keep_it = change.put.values().skip(n + 1).any(|other| other.hash == entry.hash);
            let saved = keep_it.then(|| std::fs::read(arrived.file(&entry.hash)).unwrap());
            part.put = BTreeMap::from([(path.clone(), entry.clone())]);
            put_in_place(root, arrived, &part, "then").unwrap();
            if let Some(bytes) = saved {
                std::fs::write(arrived.file(&entry.hash), bytes).unwrap();
            }
        }
        part.put.clear();
        put_in_place(root, arrived, &part, "then").unwrap();
        steps == change.delete.len() + change.put.len()
    }

    fn copy_all(from: &Path, to: &Path) {
        std::fs::create_dir_all(to).unwrap();
        for entry in std::fs::read_dir(from).unwrap().flatten() {
            let to = to.join(entry.file_name());
            if entry.path().is_dir() {
                copy_all(&entry.path(), &to);
            } else {
                std::fs::copy(entry.path(), to).unwrap();
            }
        }
    }

    /// One was a file and is a folder now, and the other the other way round. Cut
    /// off after that and done again, it comes to the same.
    #[tokio::test]
    async fn a_file_can_become_a_folder_and_a_folder_a_file() {
        let two = Two::new("sync-swap").await;
        let (pc, laptop) = (&two.0.paths, &two.1.paths);
        write(pc, ".minecraft/a", "file");
        write(pc, ".minecraft/b/x", "folder");
        two.copy(&Base::default()).await;
        let was = read(pc, "survival").await.unwrap();
        let base = Base {
            files: was.files.iter().map(|(path, entry)| (path.clone(), entry.hash.clone())).collect(),
            record: was.record,
        };
        std::fs::remove_file(pc.game_dir("survival").join("a")).unwrap();
        std::fs::remove_dir_all(pc.game_dir("survival").join("b")).unwrap();
        write(pc, ".minecraft/a/x", "folder now");
        write(pc, ".minecraft/b", "file now");
        let change = two.copy(&base).await;
        let arrived = Arrived::of(laptop, "survival");
        put_in_place(&laptop.instance("survival"), &arrived, &change, "then").unwrap();
        assert_eq!(text(laptop, ".minecraft/a/x"), "folder now");
        assert_eq!(text(laptop, ".minecraft/b"), "file now");
    }

    /// The older version of it is put aside, and the screen stays as it was.
    #[tokio::test]
    async fn keybinds_changed_on_both_leave_the_graphics_alone() {
        let two = Two::new("sync-options").await;
        let (pc, laptop) = (&two.0.paths, &two.1.paths);
        write(pc, ".minecraft/options.txt", "renderDistance:32\nkey_key.jump:key.keyboard.a\n");
        two.copy(&Base::default()).await;
        let was = read(pc, "survival").await.unwrap();
        let base = Base {
            files: was.files.iter().map(|(path, entry)| (path.clone(), entry.hash.clone())).collect(),
            record: was.record,
        };
        write(laptop, ".minecraft/options.txt", "renderDistance:8\nkey_key.jump:key.keyboard.b\n");
        std::thread::sleep(Duration::from_millis(20));
        write(pc, ".minecraft/options.txt", "renderDistance:32\nkey_key.jump:key.keyboard.c\n");
        assert_eq!(two.copy(&base).await.keep.len(), 1);
        assert_eq!(text(laptop, ".minecraft/options.txt"), "renderDistance:8\nkey_key.jump:key.keyboard.c\n");
    }

    /// Nor is a folder somebody else's instance is in by now.
    #[tokio::test]
    async fn an_instance_never_arrives_on_top_of_another() {
        let two = Two::new("sync-on-top").await;
        let (pc, laptop) = (&two.0.paths, &two.1.paths);
        write(pc, ".minecraft/a", "theirs");
        let there = read(pc, "survival").await.unwrap();
        let plan = plan(&Index::default(), &there, Known::Since(&Base::default()), 0, false);
        two.bring(&Index::default(), &plan.here);
        write(laptop, ".minecraft/a", "mine");
        let refused = apply(laptop, "survival", &Index::default(), plan.here).await;
        assert!(refused.unwrap_err().to_string().contains("another instance"));
        assert_eq!(text(laptop, ".minecraft/a"), "mine");
        assert!(!unfinished(laptop, "survival"));

        assert!(room_for(laptop, 1, "Laptop").is_ok());
        let no = room_for(laptop, 1 << 60, "Laptop").unwrap_err().to_string();
        assert!(no.starts_with("Laptop has no room for this. It needs 1152921504.6 GB"), "{no}");
    }

    /// A world renamed on one computer is not sent again: it is all there.
    #[tokio::test]
    async fn what_is_there_under_another_name_is_not_sent() {
        let two = Two::new("sync-renamed").await;
        let (pc, laptop) = (&two.0.paths, &two.1.paths);
        write(pc, ".minecraft/saves/Home/level.dat", "level");
        write(pc, ".minecraft/saves/Home/r.0", "region");
        two.copy(&Base::default()).await;
        let was = read(pc, "survival").await.unwrap();
        let base = Base {
            files: was.files.iter().map(|(path, entry)| (path.clone(), entry.hash.clone())).collect(),
            record: was.record,
        };
        let saves = pc.instance_saves("survival");
        std::fs::rename(saves.join("Home"), saves.join("Away")).unwrap();

        let there = read(pc, "survival").await.unwrap();
        let here = read(laptop, "survival").await.unwrap();
        let plan = plan(&here, &there, Known::Since(&base), 0, false);
        assert!(missing(laptop, "survival", &here, &plan.here).is_empty());
        two.copy(&base).await;
        assert_eq!(text(laptop, ".minecraft/saves/Away/r.0"), "region");
        assert!(!laptop.instance_saves("survival").join("Home").exists(), "an empty folder stayed");
        assert!(laptop.instance_saves("survival").exists());
    }

    #[tokio::test]
    async fn what_another_computer_asks_for_stays_in_the_instance() {
        let two = Two::new("sync-inside").await;
        let paths = &two.0.paths;
        std::fs::write(paths.accounts_file(), "tokens").unwrap();
        let index = read(paths, "survival").await.unwrap();
        let mut change = Change::default();
        change.delete.insert(".minecraft/../../../accounts.json".into());
        assert!(apply(paths, "survival", &index, change).await.is_err());
        let mut change = Change::default();
        change.put.insert("instance.json".into(), entry(".minecraft/a", "x"));
        assert!(apply(paths, "survival", &index, change).await.is_err());
        assert!(apply(paths, "../x", &index, Change::default()).await.is_err());
        assert!(paths.accounts_file().exists());

        // A record that is no instance changes nothing.
        let nonsense = Change { record: Some(Default::default()), ..Default::default() };
        assert!(apply(paths, "survival", &index, nonsense).await.is_err());
        let still = std::fs::read(paths.instance("survival").join("instance.json")).unwrap();
        assert_eq!(record_of(&still).unwrap(), index.record);
    }
}
