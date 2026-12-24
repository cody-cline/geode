//! Opening somebody else's pack as it really happens: in a process of its own,
//! started from one of Geode's own programs.
//!
//! The tests in `instance` run the same code on a thread, because a unit test is
//! not a program that can be started again. So this is where the process itself
//! is proved: that every kind of pack comes out of it whole, that it can reach
//! nothing but the pack, and that an import it does not live to finish leaves
//! nothing behind.
//!
//! Offline, and part of a normal `cargo test`.

use std::collections::BTreeMap;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};

use geode_lib::error::{Error, Result};
use geode_lib::instance::modpack::{import_into_at, preview, Landing, Overrides};
use geode_lib::instance::Instance;
use geode_lib::meta::Loader;
use geode_lib::net::Progress;
use geode_lib::paths::Paths;
use serde_json::json;

/// A `GEODE_HOME` that goes when the test does.
struct Scratch(Paths);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0.root);
    }
}

fn a_home(tag: &str) -> Scratch {
    // The process is `geoded`, because this one is a test.
    geode_lib::share::answers::start_as(env!("CARGO_BIN_EXE_geoded"));
    let root = std::env::temp_dir().join(format!("geode-reader-{tag}-{}", uuid::Uuid::new_v4()));
    std::fs::create_dir_all(&root).unwrap();
    Scratch(Paths { root })
}

fn pack(home: &Scratch, name: &str, files: &[(&str, &[u8])]) -> PathBuf {
    let path = home.0.root.join(name);
    let mut zip = zip::ZipWriter::new(std::fs::File::create(&path).unwrap());
    for (name, bytes) in files {
        zip.start_file(*name, zip::write::SimpleFileOptions::default()).unwrap();
        zip.write_all(bytes).unwrap();
    }
    zip.finish().unwrap();
    path
}

/// A client that can reach nothing. An import that has worked asks Modrinth
/// what the jars in it are, and goes on without an answer.
fn offline() -> reqwest::Client {
    let nowhere = reqwest::Proxy::all("http://127.0.0.1:9").unwrap();
    reqwest::Client::builder().proxy(nowhere).build().unwrap()
}

fn an_instance() -> Instance {
    Instance::new("Mine".into(), "1.21.1".into(), Loader::Fabric, "0.16.9".into())
}

/// Every file under `folder`, and what is in it.
fn tree(folder: &Path) -> BTreeMap<String, Vec<u8>> {
    let mut found = BTreeMap::new();
    let mut folders = vec![folder.to_path_buf()];
    while let Some(at) = folders.pop() {
        for entry in std::fs::read_dir(&at).into_iter().flatten().flatten() {
            let path = entry.path();
            if path.is_dir() {
                folders.push(path);
            } else {
                let name = path.strip_prefix(folder).unwrap().to_str().unwrap().replace('\\', "/");
                found.insert(name, std::fs::read(&path).unwrap());
            }
        }
    }
    found
}

fn holding(files: &[(&str, &[u8])]) -> BTreeMap<String, Vec<u8>> {
    files.iter().map(|(name, bytes)| (name.to_string(), bytes.to_vec())).collect()
}

/// More than any pipe holds, and nothing a zip can make smaller.
fn big() -> Vec<u8> {
    let mut bytes = vec![0; 8 << 20];
    getrandom::fill(&mut bytes).unwrap();
    bytes
}

fn modrinth_index() -> Vec<u8> {
    json!({
        "formatVersion": 1, "game": "minecraft", "versionId": "2.0", "name": "A pack",
        "summary": "of things", "files": [],
        "dependencies": { "minecraft": "1.21.1", "fabric-loader": "0.16.9" },
    })
    .to_string()
    .into_bytes()
}

/// Import `archive` the way a pack is that somebody chose, and say what came of
/// it.
async fn import(home: &Scratch, archive: &Path, instance: &mut Instance) -> Vec<String> {
    let progress = Progress::silent("test");
    // Never asked anything: no pack here names a file to download.
    let key = Some("not a key");
    geode_lib::share::pack::import(&offline(), &home.0, instance, archive, key, &progress)
        .await
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_modrinth_pack_lands_whole() {
    let home = a_home("mrpack");
    let big = big();
    let archive = pack(
        &home,
        "a.mrpack",
        &[
            ("modrinth.index.json", &modrinth_index()),
            ("overrides/", b""),
            ("overrides/config/both.toml", b"for anybody"),
            ("overrides/config/empty.toml", b""),
            ("overrides/resourcepacks/big.zip", &big),
            ("overrides\\config\\windows.toml", b"zipped on Windows"),
            ("server-overrides/config/both.toml", b"for a server"),
            ("client-overrides/config/both.toml", b"for a player"),
            ("overrides/../../../climbed.txt", b"out"),
            ("readme.txt", b"not part of the instance"),
        ],
    );
    let said = preview(archive.clone()).await.unwrap();
    assert_eq!((said.name.as_str(), said.version.as_str()), ("A pack", "2.0"));
    assert_eq!((said.format.as_str(), said.summary.as_deref()), ("mrpack", Some("of things")));

    let mut instance = an_instance();
    assert_eq!(import(&home, &archive, &mut instance).await, Vec::<String>::new());
    let expected = holding(&[
        ("config/both.toml", b"for a player"),
        ("config/empty.toml", b""),
        ("config/windows.toml", b"zipped on Windows"),
        ("resourcepacks/big.zip", &big),
    ]);
    assert!(tree(&home.0.game_dir(&instance.id)) == expected, "not the files in the pack");
    assert!(!tree(&home.0.root).keys().any(|name| name.ends_with("climbed.txt")));
    assert_eq!(instance.pack.unwrap().name, "A pack");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_geode_pack_brings_its_settings_and_its_pictures() {
    let home = a_home("geodepack");
    let archive = pack(
        &home,
        "a.geodepack",
        &[
            ("modrinth.index.json", &modrinth_index()),
            ("overrides/options.txt", b"fov:1.0"),
            (
                "geode/manifest.json",
                json!({
                    "geodeFormat": 1, "kind": "instance", "files": [],
                    "icon": "geode/media/icon.png", "banner": "geode/media/not-there.png",
                    "profile": { "name": "A pack", "notes": "read me", "memoryMb": 3000 },
                })
                .to_string()
                .as_bytes(),
            ),
            ("geode/media/icon.png", b"a picture"),
        ],
    );
    let mut instance = an_instance();
    assert_eq!(import(&home, &archive, &mut instance).await, Vec::<String>::new());

    assert_eq!(tree(&home.0.game_dir(&instance.id)), holding(&[("options.txt", b"fov:1.0")]));
    assert_eq!((instance.notes.as_str(), instance.overrides.memory_mb), ("read me", Some(3000)));
    let icon = home.0.instance(&instance.id).join("media").join(instance.icon.unwrap());
    assert_eq!(std::fs::read(icon).unwrap(), b"a picture");
    assert_eq!(instance.banner, None);
}

/// One with mods to fetch is `tests/curseforge_fingerprints.rs`, which goes
/// through the same process.
#[tokio::test(flavor = "multi_thread")]
async fn a_curseforge_pack_lands_from_the_folder_it_names() {
    let home = a_home("curseforge");
    let archive = pack(
        &home,
        "a.zip",
        &[
            (
                "manifest.json",
                json!({
                    "manifestType": "minecraftModpack", "manifestVersion": 1, "name": "A pack",
                    "version": "3", "overrides": "theirs", "files": [],
                    "minecraft": {
                        "version": "1.21.1", "modLoaders": [{ "id": "fabric-0.16.9", "primary": true }],
                    },
                })
                .to_string()
                .as_bytes(),
            ),
            ("theirs/config/a.toml", b"a"),
            ("overrides/config/b.toml", b"b"),
        ],
    );
    assert_eq!(preview(archive.clone()).await.unwrap().format, "curseforge");
    let mut instance = an_instance();
    assert_eq!(import(&home, &archive, &mut instance).await, Vec::<String>::new());
    assert_eq!(tree(&home.0.game_dir(&instance.id)), holding(&[("config/a.toml", b"a")]));
    assert_eq!(instance.pack.unwrap().name, "A pack");
}

#[tokio::test(flavor = "multi_thread")]
async fn a_prism_instance_lands_with_its_settings() {
    let home = a_home("prism");
    let archive = pack(
        &home,
        "Theirs.zip",
        &[
            (
                "Theirs/instance.cfg",
                b"[General]\nInstanceType=OneSix\nnotes=two\\nlines\nOverrideMemory=true\nMaxMemAlloc=5000\nOverrideCommands=true\nWrapperCommand=theirs\n",
            ),
            (
                "Theirs/mmc-pack.json",
                json!({
                    "formatVersion": 1,
                    "components": [
                        { "uid": "net.minecraft", "version": "1.21.1" },
                        { "uid": "net.fabricmc.fabric-loader", "version": "0.16.9" },
                    ],
                })
                .to_string()
                .as_bytes(),
            ),
            ("Theirs/minecraft/options.txt", b"fov:1.0"),
            ("Theirs/minecraft/saves/World/level.dat", b"a world"),
            ("Theirs/patches/other.json", b"{}"),
        ],
    );
    // It does not say what it is called, so it goes by the folder it is in.
    let said = preview(archive.clone()).await.unwrap();
    assert_eq!((said.name.as_str(), said.file_count), ("Theirs", 2));

    let mut instance = an_instance();
    assert_eq!(import(&home, &archive, &mut instance).await, Vec::<String>::new());
    assert_eq!(
        tree(&home.0.game_dir(&instance.id)),
        holding(&[("options.txt", b"fov:1.0"), ("saves/World/level.dat", b"a world")])
    );
    assert_eq!((instance.notes.as_str(), instance.overrides.memory_mb), ("two\nlines", Some(5000)));
    // The game would be run through it, sandbox or none.
    assert_eq!(instance.overrides.wrapper_command, None, "a file named a program to run");
}

/// A USB stick does not keep who may open what, so nothing on it can be opened up
/// to a sandbox, and the pack is read from a copy that is gone afterwards.
#[cfg(windows)]
#[tokio::test(flavor = "multi_thread")]
async fn a_pack_on_a_drive_with_no_permissions_is_read_all_the_same() {
    use windows_sys::Win32::Security::Authorization::{SetNamedSecurityInfoW, SE_FILE_OBJECT};
    use windows_sys::Win32::Security::DACL_SECURITY_INFORMATION;

    let home = a_home("usb");
    let archive = pack(&home, "usb.mrpack", &[("modrinth.index.json", &modrinth_index())]);
    let name: Vec<u16> = archive.to_str().unwrap().encode_utf16().chain([0]).collect();
    let null = std::ptr::null_mut();
    // SAFETY: a string that ends in a NUL, and no list, which is what such a
    // drive answers with for everything on it.
    let done = unsafe {
        SetNamedSecurityInfoW(name.as_ptr(), SE_FILE_OBJECT, DACL_SECURITY_INFORMATION, null, null, null.cast(), null.cast())
    };
    assert_eq!(done, 0);
    assert!(!geode_lib::sandbox::could_read(&archive), "the file still keeps who may open it");

    preview(archive).await.unwrap();
    let left = std::fs::read_dir(std::env::temp_dir()).unwrap().flatten();
    let left: Vec<_> = left.filter(|one| one.file_name().to_string_lossy().starts_with("geode-pack-")).collect();
    assert!(left.is_empty(), "{left:?}");
}

/// The words for a file that is not a pack are the ones they always were.
#[tokio::test(flavor = "multi_thread")]
async fn a_file_that_is_no_pack_is_refused_in_the_same_words() {
    let home = a_home("no-pack");
    let text = home.0.root.join("notes.zip");
    std::fs::write(&text, "only text").unwrap();
    let why = preview(text.clone()).await.unwrap_err().to_string();
    let zip = zip::ZipArchive::new(std::fs::File::open(&text).unwrap()).err().unwrap();
    assert_eq!(why, Error::from(zip).to_string());

    let other = pack(&home, "photos.zip", &[("a.jpg", b"a photo")]);
    let why = preview(other).await.unwrap_err().to_string();
    assert!(why.starts_with("not a modpack — expected modrinth.index.json"), "{why}");

    let gone = preview(home.0.root.join("gone.zip")).await.unwrap_err();
    assert!(matches!(gone, Error::Io(_)), "{gone}");
}

/// Import a pack of three files and run `meanwhile` once the first has landed,
/// when the process has the second under way and is waiting for room to pass on
/// more of it.
async fn interrupted(
    home: &Scratch,
    progress: &Progress,
    meanwhile: impl Fn(&Path) + Send + Sync + 'static,
) -> (Result<()>, PathBuf) {
    let archive = pack(
        home,
        "a.mrpack",
        &[
            ("modrinth.index.json", &modrinth_index()),
            ("overrides/config/first.toml", b"landed"),
            ("overrides/resourcepacks/second.zip", &big()),
            ("overrides/resourcepacks/third.zip", &big()),
        ],
    );
    let instance = &mut an_instance();
    let game = home.0.game_dir(&instance.id);
    std::fs::create_dir_all(&game).unwrap();
    std::fs::write(game.join("mine.txt"), "mine").unwrap();

    // Each file is asked about twice: which to ask the process for, and then as
    // it is written.
    let (asked, path) = (AtomicUsize::new(0), archive.clone());
    let overrides = Overrides::decided(move |_, _| {
        if asked.fetch_add(1, Ordering::Relaxed) == 4 {
            meanwhile(&path);
        }
        Landing::Replace
    });
    let nowhere = "http://127.0.0.1:9";
    let done = import_into_at(
        &offline(),
        nowhere,
        nowhere,
        &home.0,
        instance,
        &archive,
        None,
        &overrides,
        progress,
    )
    .await;
    let left = tree(&game);
    assert_eq!(left.keys().collect::<Vec<_>>(), ["mine.txt"], "something was left behind");
    (done.map(drop), archive)
}

#[tokio::test(flavor = "multi_thread")]
async fn cancelling_part_way_leaves_nothing_behind() {
    let home = a_home("cancel");
    let progress = Progress::silent("test");
    let cancel = progress.cancel_flag();
    let (done, _archive) =
        interrupted(&home, &progress, move |_| cancel.store(true, Ordering::Relaxed)).await;
    assert!(matches!(done, Err(Error::Cancelled)), "{done:?}");
    #[cfg(target_os = "linux")]
    seen_from_outside::is_gone(&_archive);
}

/// What only Linux can be asked: `/proc` shows every process as it is, down to
/// the files it would find if it looked.
#[cfg(target_os = "linux")]
mod seen_from_outside {
    use std::sync::{Arc, Mutex};
    use std::time::{Duration, Instant};

    use super::*;

    /// Every process that was started for this pack, as its folder in `/proc`.
    fn started_for(archive: &Path) -> Vec<(PathBuf, Vec<String>)> {
        let processes = std::fs::read_dir("/proc").unwrap().flatten().map(|entry| entry.path());
        processes
            .filter_map(|process| {
                let line = std::fs::read_to_string(process.join("cmdline")).ok()?;
                let words: Vec<String> = line.split('\0').map(str::to_string).collect();
                words.iter().any(|word| Path::new(word) == archive).then_some((process, words))
            })
            .collect()
    }

    /// The one that reads it, rather than the one that made the sandbox.
    fn reader(archive: &Path) -> PathBuf {
        let mut found = started_for(archive);
        found.retain(|(_, words)| words[1] == "read-pack");
        assert_eq!(found.len(), 1, "one process reads the pack: {found:?}");
        found.remove(0).0
    }

    pub fn is_gone(archive: &Path) {
        let waiting = Instant::now();
        while !started_for(archive).is_empty() {
            assert!(waiting.elapsed() < Duration::from_secs(10), "it outlived the import");
            std::thread::sleep(Duration::from_millis(20));
        }
    }

    /// What a process that is running can reach, `None` for no sandbox here.
    fn look_at(archive: &Path, home: &Path) -> Option<()> {
        let process = reader(archive);
        let told = std::fs::read(process.join("environ")).unwrap();
        for name in told.split(|b| *b == 0).filter_map(|var| var.split(|b| *b == b'=').next()) {
            let name = String::from_utf8_lossy(name);
            assert!(["", "PATH", "LD_LIBRARY_PATH", "PWD"].contains(&&*name), "it was told {name}");
        }
        let root = std::fs::read_link(process.join("ns/mnt")).unwrap();
        if root == std::fs::read_link("/proc/self/ns/mnt").unwrap() {
            return None;
        }

        // The filesystem as that process has it.
        let inside = |path: &Path| process.join("root").join(path.strip_prefix("/").unwrap());
        assert!(inside(archive).is_file(), "it cannot see the pack");
        let beside = std::fs::read_dir(inside(home)).unwrap().count();
        assert_eq!(beside, 1, "it can see more of Geode's folder than the pack");
        for out_of_reach in [
            home.join("instances"),
            home.join("accounts.json"),
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src"),
            dirs::home_dir().unwrap().join(".ssh"),
            PathBuf::from("/run"),
            PathBuf::from("/var"),
        ] {
            assert!(!inside(&out_of_reach).exists(), "it can reach {}", out_of_reach.display());
        }
        // Nowhere to write that is on the disk.
        let mounts = std::fs::read_to_string(process.join("mountinfo")).unwrap();
        for mount in mounts.lines() {
            let (place, kind) = mount.split_once(" - ").unwrap();
            let place: Vec<&str> = place.split(' ').collect();
            let on_disk = !["proc", "tmpfs", "devtmpfs", "devpts", "mqueue"]
                .contains(&kind.split(' ').next().unwrap());
            assert!(!on_disk || place[5].split(',').any(|is| is == "ro"), "it can write: {mount}");
        }

        let network = std::fs::read_to_string(process.join("net/dev")).unwrap();
        let cards: Vec<&str> =
            network.lines().skip(2).filter_map(|line| Some(line.split_once(':')?.0.trim())).collect();
        assert_eq!(cards, ["lo"], "it is on a network");
        assert_ne!(
            std::fs::read_link(process.join("ns/net")).unwrap(),
            std::fs::read_link("/proc/self/ns/net").unwrap(),
            "it can reach what else listens on this computer"
        );
        Some(())
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_pack_is_read_by_a_process_that_can_reach_only_the_pack() {
        let home = a_home("reach");
        std::fs::write(home.0.accounts_file(), "a secret").unwrap();
        let progress = Progress::silent("test");
        // Kept for afterwards, because a panic in the middle of an import only
        // says that the import failed.
        let seen = Arc::new(Mutex::new(None));
        let (result, root, cancel) = (seen.clone(), home.0.root.clone(), progress.cancel_flag());
        let (done, archive) = interrupted(&home, &progress, move |archive| {
            let looked = std::panic::catch_unwind(|| look_at(archive, &root));
            *result.lock().unwrap() = Some(looked);
            cancel.store(true, Ordering::Relaxed);
        })
        .await;
        assert!(matches!(done, Err(Error::Cancelled)), "{done:?}");
        is_gone(&archive);
        let looked = seen.lock().unwrap().take().expect("nobody looked");
        match looked {
            Ok(sandboxed) => assert!(
                sandboxed.is_some() || std::env::var_os("CI").is_none(),
                "the rest was not tested: there was no sandbox"
            ),
            Err(panic) => std::panic::resume_unwind(panic),
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_process_that_dies_part_way_leaves_nothing_behind_and_says_so() {
        let home = a_home("dies");
        let (done, archive) = interrupted(&home, &Progress::silent("test"), |archive| {
            let pid = reader(archive).file_name().unwrap().to_str().unwrap().parse().unwrap();
            // SAFETY: one signal, to the process this test started.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        })
        .await;
        assert_eq!(
            done.unwrap_err().to_string(),
            "The part of Geode that opens packs stopped before it was done with this one. Try \
             again, and if it happens twice, ask whoever the pack is from for another copy."
        );
        is_gone(&archive);

        // And trying again is all it takes: three files, beside the player's.
        let instance = &mut an_instance();
        import(&home, &archive, instance).await;
        assert_eq!(tree(&home.0.game_dir(&instance.id)).len(), 4);
    }
}
