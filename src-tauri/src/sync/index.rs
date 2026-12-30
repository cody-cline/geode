//! What an instance is made of, in the form two computers compare.
//!
//! Every file the other computer should have, by its path in the instance's
//! folder, with a hash of the part of it that is not this computer's own. And
//! `instance.json` without the two fields that are: the folder it is in, and
//! what somebody set for this computer, such as its memory.

use std::collections::{BTreeMap, BTreeSet, HashSet};
use std::io::Read;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::instance::Instance;
use crate::paths::{is_safe_relative, Paths};
use crate::settings::kv::{self, Separator};

/// `instance.json`, less what is this computer's own.
pub type Record = serde_json::Map<String, Value>;

/// The fields of `instance.json` that never travel. `overrides` holds the
/// commands Geode runs outside the sandbox and the switch that turns it off, so
/// this is also what keeps one computer from setting those on another.
const OWN: [&str; 2] = ["id", "overrides"];

const GAME: &str = ".minecraft/";
const MEDIA: &str = "media/";
const SAVES: &str = ".minecraft/saves/";
pub const MODS: &str = ".minecraft/mods/";
const OPTIONS: &str = ".minecraft/options.txt";

/// What a file is called while it is being put in place.
pub const PARTIAL: &str = ".geode-sync";

/// How somebody set up the graphics on one computer. It arrives with an instance
/// and is each computer's own from then on.
const GRAPHICS: [&str; 12] = [
    "optionsof.txt",
    "optionsshaders.txt",
    "config/sodium-options.json",
    "config/sodium-extra-options.json",
    "config/sodium-mixins.properties",
    "config/rubidium-options.json",
    "config/embeddium-options.json",
    "config/embeddium-extra-options.json",
    "config/iris.properties",
    "config/oculus.properties",
    "config/DistantHorizons.toml",
    "config/voxy-config.json",
];

/// One file.
#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Entry {
    /// SHA-256 of it, or of [`what_matters`] in it.
    pub hash: String,
    pub size: u64,
    /// When it was last written, in milliseconds since 1970.
    pub at: i64,
}

/// An instance, as it is on one computer.
#[derive(Clone, Debug, Default, PartialEq, Serialize, Deserialize)]
pub struct Index {
    pub record: Record,
    /// When `instance.json` was last written.
    pub record_at: i64,
    pub files: BTreeMap<String, Entry>,
    /// What is there and cannot be read as a file or a folder, such as a link to
    /// a disk that is not plugged in. Not the same as it being gone, so nothing
    /// under it is touched on either computer.
    #[serde(default)]
    pub skipped: BTreeSet<String>,
}

impl Index {
    /// One value for all of it, to notice a change by. Only ever compared with
    /// an earlier one from the same computer.
    pub fn stamp(&self) -> String {
        let mut all = Sha256::new();
        for (path, entry) in &self.files {
            all.update(path.as_bytes());
            all.update([0]);
            all.update(entry.hash.as_bytes());
            all.update([0]);
        }
        all.update(serde_json::to_vec(&self.record).unwrap_or_default());
        hex::encode(all.finalize())
    }
}

/// The world a file belongs to, by its folder.
pub fn world_of(path: &str) -> Option<&str> {
    path.strip_prefix(SAVES)?.split_once('/').map(|(world, _)| world)
}

/// Whether this is a path another computer may name: inside the instance, and
/// one of the files that travel.
pub fn may_travel(path: &str) -> bool {
    let plain = !path.contains(['\0', '\\'])
        && is_safe_relative(Path::new(path))
        && path.split('/').all(|name| !matches!(name, "" | "." | ".."));
    plain && (path.starts_with(GAME) || path.starts_with(MEDIA)) && !stays(path)
}

/// What is left out: logs, and the file a game holds a world open with.
fn stays(path: &str) -> bool {
    let of_the_game = path.strip_prefix(GAME).is_some_and(|path| {
        let top = path.split('/').next().unwrap_or_default();
        matches!(top, "logs" | "crash-reports")
    });
    let lock = world_of(path).is_some() && path.ends_with("/session.lock");
    of_the_game || lock || path.ends_with(PARTIAL)
}

/// Whether Windows can hold a file of this name.
pub fn fits_windows(path: &str) -> bool {
    path.split('/').all(|name| {
        let stem = name.split('.').next().unwrap_or_default().to_ascii_lowercase();
        let device = matches!(stem.as_str(), "con" | "prn" | "aux" | "nul")
            || (stem.len() == 4
                && (stem.starts_with("com") || stem.starts_with("lpt"))
                && stem.ends_with(|c: char| c.is_ascii_digit()));
        !device
            && !name.ends_with(['.', ' '])
            && !name.contains(|c: char| c.is_control() || "<>:\"|?*\\".contains(c))
    })
}

/// Whether only part of this file is anybody else's business, which is when it
/// is put in place by [`joined`] and not whole.
pub fn is_partly_own(path: &str) -> bool {
    path == OPTIONS || is_graphics(path)
}

fn is_graphics(path: &str) -> bool {
    path.strip_prefix(GAME).is_some_and(|path| GRAPHICS.contains(&path))
}

/// A line of `options.txt` that is the player's, and not their screen's.
fn travels_in_options(key: &str) -> bool {
    key.starts_with("key_") || matches!(key, "resourcePacks" | "incompatibleResourcePacks")
}

/// The part of such a file that both computers should have the same of. Its name
/// too, or two of them with nothing in common would be taken for one file.
fn what_matters(path: &str, bytes: Vec<u8>) -> Vec<u8> {
    let mut both = path.as_bytes().to_vec();
    both.push(0);
    if is_graphics(path) {
        return both;
    }
    both.extend(match String::from_utf8(bytes) {
        Ok(text) => {
            let mut lines: Vec<String> = kv::values(&text, Separator::Colon)
                .into_iter()
                .filter(|(key, _)| travels_in_options(key))
                .map(|(key, value)| format!("{key}:{value}\n"))
                .collect();
            lines.sort();
            lines.concat().into_bytes()
        }
        Err(e) => e.into_bytes(),
    });
    both
}

/// `arrived`, put into the file this computer already has of that name.
pub fn joined(path: &str, own: &[u8], arrived: &[u8]) -> Vec<u8> {
    if is_graphics(path) {
        return own.to_vec();
    }
    let (Ok(own), Ok(arrived)) = (std::str::from_utf8(own), std::str::from_utf8(arrived)) else {
        return arrived.to_vec();
    };
    let shared = |text: &str| -> BTreeMap<String, String> {
        kv::values(text, Separator::Colon)
            .into_iter()
            .filter(|(key, _)| travels_in_options(key))
            .collect()
    };
    let (had, has) = (shared(own), shared(arrived));
    let gone = had.keys().filter(|key| !has.contains_key(*key)).map(|key| (key, None));
    let edits: Vec<kv::Edit> = has
        .iter()
        .map(|(key, value)| (key, Some(value.as_str())))
        .chain(gone)
        .map(|(key, value)| kv::Edit { key, value })
        .collect();
    kv::splice(own, Separator::Colon, &edits).into_bytes()
}

/// The hash a file is known by, of its bytes as they are on the disk.
pub fn hash_of(path: &str, file: &mut impl Read) -> std::io::Result<String> {
    let mut hash = Sha256::new();
    if is_partly_own(path) {
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        hash.update(what_matters(path, bytes));
    } else {
        std::io::copy(file, &mut hash)?;
    }
    Ok(hex::encode(hash.finalize()))
}

/// Whether this is such a hash, and so the name of a file and nothing else.
pub fn is_hash(said: &str) -> bool {
    said.len() == 64 && said.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// `instance.json` as it travels.
pub fn record_of(instance: &[u8]) -> Result<Record> {
    let mut record: Record =
        serde_json::from_slice(instance).map_err(|e| Error::json("instance.json", e))?;
    for own in OWN {
        record.remove(own);
    }
    Ok(record)
}

/// The instance a record describes, in the folder `id` with this computer's own
/// settings. An error when it does not describe one.
pub fn instance_of(record: &Record, id: &str, own: Option<&Instance>) -> Result<Instance> {
    let mut whole = record.clone();
    whole.insert("id".into(), id.into());
    let overrides = own.map(|own| own.overrides.clone()).unwrap_or_default();
    whole.insert("overrides".into(), serde_json::to_value(overrides)?);
    serde_json::from_value(Value::Object(whole)).map_err(|e| Error::json("the other computer's instance.json", e))
}

/// What was found out about a file the last time, and still holds while its
/// length and its time are the same.
type Seen = BTreeMap<String, (u64, u128, String)>;

/// Read the instance `id`. Blocking: see [`read`].
fn read_now(paths: &Paths, id: &str) -> Result<Index> {
    let root = paths.instance(id);
    let file = root.join("instance.json");
    let whole = std::fs::read(&file).map_err(|_| Error::NoSuchInstance(id.to_string()))?;
    let mut index = Index {
        record: record_of(&whole)?,
        record_at: millis(&std::fs::metadata(&file)?),
        ..Default::default()
    };

    let kept = paths.sync_seen(id);
    let seen: Seen = std::fs::read(&kept)
        .ok()
        .and_then(|bytes| serde_json::from_slice(&bytes).ok())
        .unwrap_or_default();
    let mut walk = Walk { seen, now: Seen::new(), been: HashSet::new(), index: &mut index };
    // Not having one is a disk that is not there, and never an empty instance.
    std::fs::read_dir(root.join(".minecraft")).map_err(|e| {
        Error::msg(format!("could not open this instance's game folder: {e}"))
    })?;
    walk.folder(&root.join(".minecraft"), ".minecraft")?;
    if root.join("media").is_dir() {
        walk.folder(&root.join("media"), "media")?;
    }
    if walk.now != walk.seen {
        // Only ever saves reading it all again.
        let _ = std::fs::create_dir_all(kept.parent().unwrap_or(&root));
        let _ = serde_json::to_vec(&walk.now).map(|bytes| std::fs::write(&kept, bytes));
    }
    Ok(index)
}

/// Read the instance `id`, hashing only what changed since the last time.
pub async fn read(paths: &Paths, id: &str) -> Result<Index> {
    let (paths, id) = (paths.clone(), id.to_string());
    tokio::task::spawn_blocking(move || read_now(&paths, &id))
        .await
        .map_err(|e| Error::msg(format!("reading the instance's files failed: {e}")))?
}

struct Walk<'a> {
    seen: Seen,
    now: Seen,
    /// The folders read so far, which a link can lead back to.
    been: HashSet<PathBuf>,
    index: &'a mut Index,
}

impl Walk<'_> {
    fn folder(&mut self, dir: &Path, name: &str) -> Result<()> {
        if !self.been.insert(dir.canonicalize()?) {
            self.index.skipped.insert(name.to_string());
            return Ok(());
        }
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            // The other computer never hears of one that is not text, so it is
            // not missed there either.
            let Some(part) = entry.file_name().to_str().map(str::to_string) else { continue };
            let child = format!("{name}/{part}");
            if stays(&child) {
                continue;
            }
            // What a link points at travels, as if it were in the folder.
            match std::fs::metadata(entry.path()) {
                // A disk is put in at an empty folder, and that is what is there
                // while it is not in.
                Ok(meta) if meta.is_dir() && entry.path().is_symlink() && is_empty(&entry.path()) => {
                    self.index.skipped.insert(child);
                }
                Ok(meta) if meta.is_dir() => self.folder(&entry.path(), &child)?,
                Ok(meta) if meta.is_file() => self.file(&entry.path(), child, &meta)?,
                // Removed since the folder was read, which something did that is
                // not done yet.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound && !entry.path().is_symlink() => {
                    return Err(changing(&child));
                }
                _ => {
                    self.index.skipped.insert(child);
                }
            }
        }
        Ok(())
    }

    fn file(&mut self, file: &Path, name: String, meta: &std::fs::Metadata) -> Result<()> {
        let written = meta.modified()?;
        let time = written.duration_since(UNIX_EPOCH).unwrap_or_default().as_nanos();
        let hash = match self.seen.get(&name) {
            Some((size, then, hash)) if (*size, *then) == (meta.len(), time) => hash.clone(),
            _ => {
                let mut open = std::fs::File::open(file)?;
                let hash = hash_of(&name, &mut open)?;
                let after = open.metadata()?;
                if (after.len(), after.modified()?) != (meta.len(), written) {
                    return Err(changing(&name));
                }
                hash
            }
        };
        // Written again within the same tick of the disk's clock it would look
        // the same, so one that is this new is read again the next time.
        let new = SystemTime::now().duration_since(written).is_ok_and(|age| age < Duration::from_secs(2));
        if !new {
            self.now.insert(name.clone(), (meta.len(), time, hash.clone()));
        }
        self.index.files.insert(name, Entry { hash, size: meta.len(), at: millis(meta) });
        Ok(())
    }
}

fn is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none())
}

fn changing(name: &str) -> Error {
    Error::msg(format!("{name} is still being written to"))
}

fn millis(meta: &std::fs::Metadata) -> i64 {
    let written = meta.modified().ok().and_then(|at| at.duration_since(UNIX_EPOCH).ok());
    written.map_or(0, |since| since.as_millis() as i64)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::Loader;
    use crate::paths::Scratch;

    async fn instance(paths: &Paths) -> Instance {
        crate::instance::create(paths, "Survival".into(), "1.21.1".into(), Loader::Fabric, "0.16.9".into())
            .await
            .unwrap()
    }

    fn write(paths: &Paths, rel: &str, text: &str) {
        let file = paths.instance("survival").join(rel);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }

    #[tokio::test]
    async fn an_instance_is_its_files_and_not_this_computers_own_settings() {
        let scratch = Scratch::new("sync-index");
        let paths = &scratch.paths;
        let mut made = instance(paths).await;
        made.overrides.memory_mb = Some(8192);
        made.overrides.pre_launch_command = Some("true".into());
        made.save(paths).await.unwrap();
        write(paths, ".minecraft/mods/a.jar", "a");
        write(paths, ".minecraft/saves/Home/level.dat", "level");
        write(paths, ".minecraft/saves/Home/session.lock", "x");
        write(paths, ".minecraft/logs/latest.log", "x");
        write(paths, ".minecraft/crash-reports/one.txt", "x");
        write(paths, "media/icon.png", "png");
        write(paths, "world-backups/Home/one.zip", "x");
        write(paths, "home/.cache/x", "x");

        let index = read(paths, "survival").await.unwrap();
        let files: Vec<&str> = index.files.keys().map(String::as_str).collect();
        assert_eq!(
            files,
            [".minecraft/mods/a.jar", ".minecraft/saves/Home/level.dat", "media/icon.png"]
        );
        assert!(files.iter().all(|file| may_travel(file)));
        assert_eq!(index.record["name"], "Survival");
        assert!(!index.record.contains_key("overrides") && !index.record.contains_key("id"));

        // Nothing changed, so nothing did. And then something does.
        let stamp = index.stamp();
        assert_eq!(read(paths, "survival").await.unwrap().stamp(), stamp);
        write(paths, ".minecraft/saves/Home/level.dat", "LEVEL");
        assert_ne!(read(paths, "survival").await.unwrap().stamp(), stamp);
    }

    /// What arrives is given this computer's own settings, whatever it says.
    #[tokio::test]
    async fn another_computer_cannot_set_what_is_this_ones_own() {
        let scratch = Scratch::new("sync-own");
        let mut own = instance(&scratch.paths).await;
        own.overrides.memory_mb = Some(8192);
        let mut record = record_of(&serde_json::to_vec(&own).unwrap()).unwrap();
        record.insert("name".into(), "Renamed".into());
        record.insert("id".into(), "../..".into());
        record.insert(
            "overrides".into(),
            serde_json::json!({ "preLaunchCommand": "rm", "allowUnsandboxed": true }),
        );

        let came = instance_of(&record, "survival", Some(&own)).unwrap();
        assert_eq!((came.id.as_str(), came.name.as_str()), ("survival", "Renamed"));
        assert_eq!(came.overrides.memory_mb, Some(8192));
        assert_eq!(came.overrides.pre_launch_command, None);
        assert!(!came.overrides.runs_free());
        assert!(!instance_of(&record, "survival", None).unwrap().overrides.runs_free());
        record.remove("mcVersion");
        assert!(instance_of(&record, "survival", None).is_err());
    }

    #[test]
    fn a_path_from_another_computer_stays_in_the_instance() {
        for fine in [".minecraft/a", ".minecraft/saves/My World/level.dat", "media/icon.png"] {
            assert!(may_travel(fine), "{fine}");
        }
        for not in [
            "instance.json",
            "home/x",
            "world-backups/a.zip",
            "/etc/passwd",
            ".minecraft/../instance.json",
            ".minecraft/./a",
            ".minecraft/..",
            ".minecraft\\..\\..\\x",
            ".minecraft/a\0b",
            ".minecraft/",
            ".minecraft/logs/latest.log",
            "media/../../accounts.json",
            "",
        ] {
            assert!(!may_travel(not), "{not:?}");
        }
    }

    #[test]
    fn a_name_windows_cannot_hold_is_known_for_one() {
        for fine in ["a/b.txt", "New World (1)/level.dat", "console.txt", "com.txt"] {
            assert!(fits_windows(fine), "{fine}");
        }
        for not in ["a:b", "con", "x/NUL.txt", "com1.json", "a./b", "a /b", "what?.txt"] {
            assert!(!fits_windows(not), "{not}");
        }
    }

    /// Each computer has a screen of its own, and the same hands on both.
    #[test]
    fn keybinds_travel_and_the_graphics_do_not() {
        let pc = "version:3955\nrenderDistance:32\nkey_key.jump:key.keyboard.space\n\
                  resourcePacks:[\"vanilla\",\"file/a.zip\"]\nkey_key.old:key.keyboard.o\n";
        let laptop = "version:3955\r\nrenderDistance:8\r\nkey_key.jump:key.keyboard.j\r\n";
        let hash = |text: &str| hash_of(OPTIONS, &mut text.as_bytes()).unwrap();
        assert_eq!(hash(pc), hash(&pc.replace(":32", ":12")));
        assert_ne!(hash(pc), hash(laptop));

        let after = String::from_utf8(joined(OPTIONS, laptop.as_bytes(), pc.as_bytes())).unwrap();
        assert!(after.contains("renderDistance:8\r\n"), "{after}");
        assert!(after.contains("key_key.jump:key.keyboard.space\r\n"), "{after}");
        assert_eq!(hash(&after), hash(pc));
        // And one that is gone there goes here.
        let back = String::from_utf8(joined(OPTIONS, pc.as_bytes(), laptop.as_bytes())).unwrap();
        assert!(back.contains("renderDistance:32") && !back.contains("key.old"), "{back}");
        assert_eq!(hash(&back), hash(laptop));

        let sodium = ".minecraft/config/sodium-options.json";
        assert_eq!(joined(sodium, b"mine", b"theirs"), b"mine");
        assert_eq!(
            hash_of(sodium, &mut &b"mine"[..]).unwrap(),
            hash_of(sodium, &mut &b"theirs"[..]).unwrap()
        );
        // Not the same as another of them, nor as a file with nothing in it.
        let of = |path: &str| hash_of(path, &mut &b""[..]).unwrap();
        let all = [sodium, ".minecraft/config/iris.properties", OPTIONS, ".minecraft/config/empty"];
        let hashes: BTreeSet<String> = all.into_iter().map(of).collect();
        assert_eq!(hashes.len(), all.len());
    }

    /// A disk that is not plugged in is not a world somebody deleted.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_link_to_nowhere_is_not_a_deleted_folder() {
        let scratch = Scratch::new("sync-link");
        let paths = &scratch.paths;
        instance(paths).await;
        let saves = paths.instance_saves("survival");
        std::fs::remove_dir(&saves).unwrap();
        std::os::unix::fs::symlink(paths.root.join("unplugged"), &saves).unwrap();
        let index = read(paths, "survival").await.unwrap();
        assert!(index.skipped.contains(".minecraft/saves"));

        // The folder it is put in at is there without it.
        std::fs::create_dir(paths.root.join("unplugged")).unwrap();
        assert!(read(paths, "survival").await.unwrap().skipped.contains(".minecraft/saves"));

        // Plugged in again, what is behind it is there.
        std::fs::create_dir_all(paths.root.join("unplugged/Home")).unwrap();
        std::fs::write(paths.root.join("unplugged/Home/level.dat"), "x").unwrap();
        let index = read(paths, "survival").await.unwrap();
        assert!(index.skipped.is_empty());
        assert!(index.files.contains_key(".minecraft/saves/Home/level.dat"));

        // And no folder at all is a reason to stop.
        std::fs::remove_dir_all(paths.game_dir("survival")).unwrap();
        assert!(read(paths, "survival").await.is_err());
    }
}
