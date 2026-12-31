use std::path::{Path, PathBuf};

use crate::error::{Error, Result};

/// On-disk layout for everything Geode owns.
///
/// Libraries, assets and Java runtimes are shared across every instance —
/// installing ten 1.21 instances costs one copy of the ~400 MB asset store,
/// not ten. Only `instances/<id>/.minecraft` is per-instance.
#[derive(Debug, Clone)]
pub struct Paths {
    pub root: PathBuf,
}

impl Default for Paths {
    fn default() -> Self {
        Self::new()
    }
}

impl Paths {
    pub fn new() -> Self {
        // GEODE_HOME lets you run a throwaway copy against a scratch directory
        // without touching a real install.
        let root = std::env::var_os("GEODE_HOME")
            .map(PathBuf::from)
            .unwrap_or_else(|| {
                dirs::data_dir()
                    .unwrap_or_else(|| PathBuf::from("."))
                    .join("geode")
            });
        Self { root }
    }

    pub fn config_file(&self) -> PathBuf {
        self.root.join("config.json")
    }
    /// This machine's identity for sharing: the certificate players pin.
    /// Losing it breaks every link already handed out, by design.
    pub fn share_dir(&self) -> PathBuf {
        self.root.join("share")
    }
    /// `geoded`'s identity: the certificate the app accepts it by. Not the one
    /// above, which is shown to strangers.
    pub fn host_dir(&self) -> PathBuf {
        self.root.join("host")
    }
    /// The certificate this computer shows the owner's other devices, a third
    /// one, and [`Self::manage_file`]. See [`crate::manage`].
    pub fn manage_dir(&self) -> PathBuf {
        self.root.join("manage")
    }
    /// The switch, the port, the password's hash and the devices let in.
    /// Written the way `accounts.json` is.
    pub fn manage_file(&self) -> PathBuf {
        self.manage_dir().join("manage.json")
    }
    pub fn accounts_file(&self) -> PathBuf {
        self.root.join("accounts.json")
    }
    pub fn instances(&self) -> PathBuf {
        self.root.join("instances")
    }
    pub fn instance(&self, id: &str) -> PathBuf {
        named(self.instances(), id)
    }
    /// Images the user uploaded for this instance — its icon and its banner.
    ///
    /// Beside `instance.json` rather than inside `.minecraft`, so exporting or
    /// wiping the game directory never takes the artwork with it.
    pub fn instance_media(&self, id: &str) -> PathBuf {
        self.instance(id).join("media")
    }
    /// What the last update from this instance's server changed in its
    /// settings files, for the panel that tells the player about it.
    ///
    /// Beside `instance.json` rather than inside `.minecraft`, for the reason
    /// `media/` is: no export and no pack ever carries it. And a file of its
    /// own rather than a field on `instance.json`, which long jobs rewrite
    /// whole — the hazard `server::share`'s module header describes.
    pub fn instance_sync(&self, id: &str) -> PathBuf {
        self.instance(id).join("last-sync.json")
    }
    /// The instance's singleplayer worlds — what vanilla calls `saves/`.
    ///
    /// One directory per world, each holding `level.dat` and the region files
    /// beside it. The directory name and the world's own `LevelName` are two
    /// different things and routinely disagree: Minecraft derives the folder
    /// from the name once, at creation, and suffixes it when it is taken, so a
    /// world called "New World" can live in `New World (1)`. See
    /// [`crate::instance::worlds`].
    pub fn instance_saves(&self, id: &str) -> PathBuf {
        self.game_dir(id).join("saves")
    }
    /// Zipped copies of this instance's worlds, one directory per world.
    ///
    /// Outside `.minecraft` altogether, which is the same placement a server's
    /// `backups/` has beside its `run/` and for the stronger version of the
    /// same reason. Inside `saves/` the next backup of a world would contain
    /// the last one; anywhere else under `.minecraft` an export, a duplicate
    /// or a pack walk would sweep up gigabytes of archive. Out here a world
    /// can be deleted and its copies still exist — which is what lets delete
    /// take one first.
    pub fn instance_world_backups(&self, id: &str) -> PathBuf {
        self.instance(id).join("world-backups")
    }
    /// Modpack plans. Not under `instances/` because a plan is not one: nothing
    /// is downloaded for it, and the same plan can be built more than once.
    pub fn plans(&self) -> PathBuf {
        self.root.join("plans")
    }
    pub fn plan(&self, id: &str) -> PathBuf {
        named(self.plans(), &format!("{id}.json"))
    }
    pub fn servers(&self) -> PathBuf {
        self.root.join("servers")
    }
    pub fn server(&self, id: &str) -> PathBuf {
        named(self.servers(), id)
    }
    /// A server's uploaded icon and banner, kept out of the run directory so a
    /// backup of the server is the server and not its decoration.
    pub fn server_media(&self, id: &str) -> PathBuf {
        self.server(id).join("media")
    }
    /// A server's working directory — where the jar runs, and where the world,
    /// `server.properties` and `eula.txt` live. Kept beside `server.json`
    /// rather than containing it, so a backup of the run directory is exactly
    /// the server's own data and none of our bookkeeping.
    pub fn server_run(&self, id: &str) -> PathBuf {
        self.server(id).join("run")
    }
    /// Beside the run directory rather than inside it, so a backup is never
    /// swept into the next one.
    pub fn server_backups(&self, id: &str) -> PathBuf {
        self.server(id).join("backups")
    }
    /// The copy of each synced settings file as it was when its settings were
    /// last published, which is what the next push is measured against.
    ///
    /// Beside the run directory for the same reasons `media/` and `backups/`
    /// are: a backup covers `run/` alone, so this can never be swept into one
    /// and handed back later as though it were the admin's own file, and the
    /// pack's own allowlisted walk of `run/` cannot see it, so it never
    /// travels to a player.
    pub fn server_published(&self, id: &str) -> PathBuf {
        self.server(id).join("published")
    }
    /// Where a server arriving from another machine is assembled.
    ///
    /// Outside `servers/` on purpose. [`crate::server::list`] reads every
    /// directory under `servers/`, so a half-arrived server there would show
    /// in the app as a real one the moment its `server.json` landed. A folder
    /// here is a transfer whose process died: nothing reads it, and the next
    /// attempt at that server clears it.
    pub fn transfers(&self) -> PathBuf {
        self.root.join("transfers")
    }
    pub fn transfer(&self, id: &str) -> PathBuf {
        named(self.transfers(), id)
    }
    /// The `geoded` hosts this copy of Geode can reach, and the token for
    /// each. Beside `accounts.json`, written the same way, because it holds
    /// the same kind of thing.
    pub fn hosts_file(&self) -> PathBuf {
        self.root.join("hosts.json")
    }
    /// This device's own key, and the computers whose servers it manages with
    /// it: see [`crate::manage::client`].
    pub fn computers_dir(&self) -> PathBuf {
        self.root.join("computers")
    }
    pub fn computers_file(&self) -> PathBuf {
        self.computers_dir().join("computers.json")
    }
    /// Keeping instances the same on two computers: what each has agreed on
    /// with the other, and what is on its way. See [`crate::sync`].
    pub fn sync_dir(&self) -> PathBuf {
        self.root.join("sync")
    }
    /// The hashes of an instance's files, so that they are not all read again.
    pub fn sync_seen(&self, id: &str) -> PathBuf {
        named(self.sync_dir().join("seen"), &format!("{id}.json"))
    }
    /// What both computers had of an instance when it was last the same on both.
    pub fn sync_base(&self, id: &str) -> PathBuf {
        named(self.sync_dir().join("base"), &format!("{id}.json"))
    }
    pub fn sync_arriving_all(&self) -> PathBuf {
        self.sync_dir().join("arriving")
    }
    /// Files for an instance that are not in place yet.
    pub fn sync_arriving(&self, id: &str) -> PathBuf {
        named(self.sync_arriving_all(), id)
    }
    /// The home folder a sandboxed game has in place of the player's, for what
    /// Java and the graphics driver keep in one. See [`crate::launch`].
    pub fn instance_home(&self, id: &str) -> PathBuf {
        self.instance(id).join("home")
    }
    /// The game's working directory — what vanilla calls `.minecraft`.
    pub fn game_dir(&self, id: &str) -> PathBuf {
        self.instance(id).join(".minecraft")
    }
    pub fn libraries(&self) -> PathBuf {
        self.root.join("libraries")
    }
    pub fn assets(&self) -> PathBuf {
        self.root.join("assets")
    }
    pub fn asset_objects(&self) -> PathBuf {
        self.assets().join("objects")
    }
    pub fn asset_indexes(&self) -> PathBuf {
        self.assets().join("indexes")
    }
    /// One asset index, under the id the version manifest gives it.
    ///
    /// This and the two below refuse an id that is not one safe component, for
    /// the reason [`version_name`] does: the manifest that names the file also
    /// names the URL and the hash it is checked against, so the hash proves
    /// nothing about where it may be written.
    pub fn asset_index(&self, id: &str) -> Result<PathBuf> {
        let id = single_name(id, "an asset index name")?;
        Ok(self.asset_indexes().join(format!("{}.json", id.display())))
    }
    /// The real-file tree that versions up to 1.7.2 read instead of the store.
    pub fn virtual_assets(&self, id: &str) -> Result<PathBuf> {
        let id = single_name(id, "an asset index name")?;
        Ok(self.assets().join("virtual").join(id))
    }
    pub fn log_config(&self, id: &str) -> Result<PathBuf> {
        let id = single_name(id, "a log configuration name")?;
        Ok(self.assets().join("log_configs").join(id))
    }
    pub fn versions(&self) -> PathBuf {
        self.root.join("versions")
    }
    /// Cached merged version manifest for a resolved (mc + loader) combo.
    ///
    /// Refuses an id that is not one safe component — see [`version_name`].
    pub fn version_dir(&self, id: &str) -> Result<PathBuf> {
        Ok(self.versions().join(version_name(id)?))
    }
    pub fn version_json(&self, id: &str) -> Result<PathBuf> {
        Ok(self.version_dir(id)?.join(format!("{id}.json")))
    }
    pub fn version_jar(&self, id: &str) -> Result<PathBuf> {
        Ok(self.version_dir(id)?.join(format!("{id}.jar")))
    }
    pub fn natives(&self, id: &str) -> Result<PathBuf> {
        Ok(self.root.join("natives").join(version_name(id)?))
    }
    pub fn java(&self) -> PathBuf {
        self.root.join("java")
    }
    pub fn cache(&self) -> PathBuf {
        self.root.join("cache")
    }
    /// What Geode brings with it to run: the command probe, a portable git,
    /// and what a sandboxed game opens links with.
    pub fn tools(&self) -> PathBuf {
        self.root.join("tools")
    }
    /// Where a modpack's archive is downloaded to, under the name its provider
    /// gives it.
    ///
    /// That name is whatever the pack's author uploaded, `net::fetch_one`
    /// creates the parent directory of anything it is given, and what lands
    /// here is written before a byte of it is read. So it has to be a name.
    pub fn pack_archive(&self, file_name: &str) -> Result<PathBuf> {
        let name = Path::new(file_name);
        if !is_one_name(name) {
            return Err(Error::msg(format!(
                "this pack's file is called {file_name:?}, which is not a name Geode will write \
                 into a folder"
            )));
        }
        Ok(self.cache().join("packs").join(name))
    }
    /// A screenshot that somebody opened from a sandboxed game, copied to where
    /// the game is not.
    pub fn opened(&self) -> PathBuf {
        self.cache().join("opened")
    }
    /// Pictures of the servers on a host, kept here for the window to load.
    pub fn host_pictures(&self, host: &str, server: &str) -> PathBuf {
        named(named(self.cache().join("hosts"), host), server)
    }
    pub fn icon_cache(&self) -> PathBuf {
        self.cache().join("icons")
    }
    /// A Forge or NeoForge installer jar, kept so a relaunch need not fetch it.
    ///
    /// `loader` is a version string that can have come from a pack, exactly as
    /// the ids [`version_name`] describes do, and so can the one below.
    pub fn loader_installer(&self, flavor: &str, loader: &str) -> Result<PathBuf> {
        let loader = version_name(loader)?;
        Ok(self
            .cache()
            .join("installers")
            .join(format!("{flavor}-{}.jar", loader.display())))
    }
    /// Where one installer's payloads are unpacked while it runs. The whole
    /// directory is deleted afterwards, which is the reason not to let a pack
    /// say where it is.
    pub fn loader_work(&self, loader: &str) -> Result<PathBuf> {
        Ok(self.cache().join("forge-work").join(version_name(loader)?))
    }
    pub fn logs(&self) -> PathBuf {
        self.root.join("logs")
    }
    /// Geode's own log, and the one before it. See [`crate::ownlog`].
    pub fn log_file(&self) -> PathBuf {
        self.logs().join("geode.log")
    }
    pub fn old_log_file(&self) -> PathBuf {
        self.logs().join("geode.old.log")
    }

    /// Resolve a Maven coordinate (`group:artifact:version[:classifier][@ext]`)
    /// to its path inside the shared library store.
    pub fn maven(&self, coord: &str) -> Result<PathBuf> {
        Ok(self.libraries().join(maven_relative_path(coord)?))
    }
    /// The path a manifest gives for a library, inside the shared store.
    ///
    /// Refused when it would leave the store. A library's `path`, `url` and
    /// `sha1` are three strings out of one document, so the download being
    /// checked against that hash says nothing about where it lands: whoever
    /// wrote the document wrote all three.
    pub fn library(&self, path: &str) -> Result<PathBuf> {
        Ok(self.libraries().join(library_path(PathBuf::from(path), path)?))
    }

    pub async fn ensure_all(&self) -> std::io::Result<()> {
        for d in [
            self.root.clone(),
            self.instances(),
            self.plans(),
            self.servers(),
            self.libraries(),
            self.asset_objects(),
            self.asset_indexes(),
            self.versions(),
            self.java(),
            self.icon_cache(),
            self.logs(),
        ] {
            tokio::fs::create_dir_all(&d).await?;
        }
        Ok(())
    }
}

/// `net.fabricmc:intermediary:1.21.4` -> `net/fabricmc/intermediary/1.21.4/intermediary-1.21.4.jar`
///
/// Also handles the `:classifier` and `@extension` suffixes that Forge and the
/// natives entries use, e.g.
/// `org.lwjgl:lwjgl:3.3.3:natives-linux` and `net.minecraftforge:forge:1.20.1-47.2.0:installer@jar`.
///
/// Refuses a coordinate that would not stay inside the directory it is joined
/// to. `PathBuf::push` *replaces* the buffer when handed something absolute, so
/// `g:/etc/cron.d/evil:1` came out as `/etc/cron.d/evil-1.jar`.
pub fn maven_relative_path(coord: &str) -> Result<PathBuf> {
    let whole = coord;
    let (coord, ext) = match coord.split_once('@') {
        Some((c, e)) => (c, e),
        None => (coord, "jar"),
    };

    let parts: Vec<&str> = coord.split(':').collect();
    let group = parts.first().copied().unwrap_or_default();
    let artifact = parts.get(1).copied().unwrap_or_default();
    let version = parts.get(2).copied().unwrap_or_default();
    let classifier = parts.get(3).copied();

    let filename = match classifier {
        Some(c) => format!("{artifact}-{version}-{c}.{ext}"),
        None => format!("{artifact}-{version}.{ext}"),
    };

    let mut p = PathBuf::new();
    for seg in group.split('.') {
        p.push(seg);
    }
    p.push(artifact);
    p.push(version);
    p.push(filename);
    library_path(p, whole)
}

/// `rel` if it stays inside the library store, or a refusal naming the string
/// it was made from.
fn library_path(rel: PathBuf, named: &str) -> Result<PathBuf> {
    if !is_safe_relative(&rel) {
        return Err(Error::msg(format!(
            "'{named}' is not a library Geode can keep files under"
        )));
    }
    Ok(rel)
}

/// A version id, checked to be a single safe directory name.
///
/// Every id under `versions/` and `natives/` can have come from a pack built
/// by a stranger: an `.mrpack`'s `dependencies` map and a CurseForge
/// `manifest.json`'s `minecraft` block are free-form JSON strings, they become
/// an instance's `mc_version` and `loader_version` on import, and
/// [`crate::meta::version_id`] interpolates them straight into the directory
/// name that the accessors above then join. A value holding `..` walked the
/// `create_dir_all`, the manifest write and the client-jar link out of
/// `GEODE_HOME` as the user.
///
/// The check is on the accessors rather than at one caller because the
/// accessor is the thing a new caller cannot forget — the same reason
/// [`crate::server::backup`]'s `resolve`, [`crate::logs::resolve`] and
/// `instance::content`'s `resolve_in` hold this rule for the other names that
/// arrive from outside: safe, and exactly one component.
fn version_name(id: &str) -> Result<&Path> {
    single_name(id, "a version name")
}

/// The same refusal for the other names a version manifest supplies, saying
/// `what` was wrong. One of the directories they name is deleted whole.
fn single_name<'a>(id: &'a str, what: &str) -> Result<&'a Path> {
    let p = Path::new(id);
    if !is_one_name(p) {
        return Err(Error::msg(format!("'{id}' is not {what} Geode can keep files under")));
    }
    Ok(p)
}

/// Whether `p` is the name of one thing inside whatever it is joined onto.
///
/// Asked as this rather than as [`is_safe_relative`] and a count of one,
/// because `.` passes both: it is one component and it escapes nothing. What
/// it names is the directory it is joined onto, so an id of `.` handed
/// `remove_dir_all` the folder every instance is kept in.
///
/// Windows reads any name made only of dots and spaces that way. `...`,
/// `.. ` and ` ..` are each an ordinary component to Rust, and on a Windows
/// machine each of them, joined, was the directory itself. Refused everywhere,
/// since nothing is called that anywhere.
///
/// And the whole of what was asked for: `survival/` is the folder `survival`
/// to the system and another name to whatever is keeping `survival` from being
/// touched while it runs.
pub fn is_one_name(p: &Path) -> bool {
    let whole = p.as_os_str();
    matches!(p.components().next(), Some(std::path::Component::Normal(name)) if name == whole)
        && !whole.to_string_lossy().trim_matches(['.', ' ']).is_empty()
}

/// `dir/name`, or a path nothing can be at when `name` is not one name.
///
/// The ids these are built from arrive from a webview, a host's listing and a
/// stranger's bundle, and several hundred places ask for a path by one. A
/// refusal here, rather than at each of them, is the only one a new caller
/// cannot forget. It is a path rather than a `Result` so that asking for one
/// stays an expression: a NUL is in no name on any system Geode runs on, so
/// the standard library refuses every read, write, create and delete of it
/// before the system is asked. Where a person can meet that refusal,
/// [`crate::instance::one_name`] says it in words first.
fn named(dir: PathBuf, name: &str) -> PathBuf {
    if is_one_name(Path::new(name)) {
        dir.join(name)
    } else {
        dir.join("\0")
    }
}

/// The list of what a server may load and its players be sent, by its `run/`.
/// Beside that and not inside it, where the server could write to it. See
/// [`crate::server::held_back`].
pub fn held_back_beside(run: &Path) -> PathBuf {
    run.with_file_name("held-back.json")
}

/// And where the files go that it does not name.
pub fn set_aside_beside(run: &Path) -> PathBuf {
    run.with_file_name("held-back")
}

/// How much more the disk that holds `dir` takes, or nothing where it does not
/// say.
pub fn free_space(dir: &Path) -> Option<u64> {
    #[cfg(unix)]
    {
        use std::os::unix::ffi::OsStrExt;
        let name = std::ffi::CString::new(dir.as_os_str().as_bytes()).ok()?;
        // SAFETY: plain numbers, for which nothing at all is a value.
        let mut disk: libc::statvfs = unsafe { std::mem::zeroed() };
        // SAFETY: a NUL-terminated path, and room for the answer.
        if unsafe { libc::statvfs(name.as_ptr(), &mut disk) } != 0 {
            return None;
        }
        // Each is another kind of number on another system.
        #[allow(clippy::unnecessary_cast)]
        Some(disk.f_bavail as u64 * disk.f_frsize as u64)
    }
    #[cfg(windows)]
    {
        use std::os::windows::ffi::OsStrExt;
        let name: Vec<u16> = dir.as_os_str().encode_wide().chain([0]).collect();
        let mut free = 0u64;
        // SAFETY: a NUL-terminated path, and room for the one answer asked for.
        let said = unsafe {
            windows_sys::Win32::Storage::FileSystem::GetDiskFreeSpaceExW(
                name.as_ptr(),
                &mut free,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
            )
        };
        (said != 0).then_some(free)
    }
}

/// How a file on disk goes into a zip Geode writes.
///
/// An entry that will pass 4 GiB has to say so before its first byte, or the
/// writer stops there and drops it. Said from a little under that, because a
/// file that will not shrink comes out slightly bigger than it went in, and one
/// in a running server can grow while it is read.
pub fn zip_entry(file: &Path) -> zip::write::SimpleFileOptions {
    let size = std::fs::metadata(file).map_or(0, |meta| meta.len());
    zip::write::FileOptions::default()
        .compression_method(zip::CompressionMethod::Deflated)
        .large_file(size > 4_000_000_000)
}

/// Reject path components that would escape the destination directory.
/// Used when extracting archives we did not create (mrpacks, natives, JREs).
///
/// It promises one thing: that joining `p` onto a directory lands inside that
/// directory. It does not promise the result is a *usable* path, and two cases
/// are worth knowing because they look like holes and are not:
///
/// * An empty name has no components, so this is `true` for `""`. Joined, it
///   names the destination directory itself, and the create then fails with
///   the operating system's "Is a directory". Callers that need a name rather
///   than a path ask [`is_one_name`], which rejects it; an extractor walking
///   a tree does not need to, because there is nothing to write.
/// * A NUL in a name is not checked here. It cannot bypass anything:
///   `File::create` refuses an interior NUL outright and creates nothing, so
///   the entry fails rather than landing anywhere unexpected.
pub fn is_safe_relative(p: &Path) -> bool {
    use std::path::Component;
    !p.components().any(|c| {
        matches!(
            c,
            Component::ParentDir | Component::RootDir | Component::Prefix(_)
        )
    })
}

/// The picture a stored icon or banner name means: one file in its owner's
/// media folder, or `None` for a name that is anything else.
///
/// Geode only ever writes a name it made up itself, but the record holding one
/// is not always Geode's own work: a server brought from another machine
/// arrives with that machine's `server.json` whole. Joined as it stands, a name
/// like `../../../accounts.json` is this machine's sign-ins — read into a pack
/// built for strangers, or unlinked when the picture is changed.
pub fn media_file(media: &Path, name: &str) -> Option<PathBuf> {
    let name = Path::new(name);
    crate::paths::is_one_name(name).then(|| media.join(name))
}

/// A data directory of its own under the system's temporary directory,
/// removed when the test ends however it ends.
///
/// A `remove_dir_all` at the end of a test does not run when the test panics,
/// which is exactly when the directory is worth having gone; a drop guard
/// does. The name carries a uuid rather than the process id so a reused pid
/// cannot hand a test the previous run's files.
///
/// Bind the guard for as long as the test uses its paths. `Scratch::new(..)`
/// whose `paths` are taken and whose guard is not kept drops at the end of
/// that statement, and the directory the test then fills is left behind —
/// which is the leak this exists to stop.
#[cfg(test)]
pub struct Scratch {
    pub paths: Paths,
}

#[cfg(test)]
impl Scratch {
    pub fn new(tag: &str) -> Self {
        let root = std::env::temp_dir().join(format!("geode-{tag}-{}", uuid::Uuid::new_v4()));
        Self {
            paths: Paths { root },
        }
    }
}

#[cfg(test)]
impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.paths.root);
    }
}

/// Put a pipe at `path`, so that whatever opens it waits there for the other
/// end. Standing in for one file of a world, it is how a test holds a copy open
/// part-way through for as long as it needs to.
#[cfg(all(test, unix))]
pub fn pipe(path: &Path) {
    use std::os::unix::ffi::OsStrExt;

    let name = std::ffi::CString::new(path.as_os_str().as_bytes()).unwrap();
    // SAFETY: a valid, NUL-terminated path.
    assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0, "no pipe was made");
}

/// Open a [`pipe`]'s write end once something is reading it, without blocking
/// forever if nothing ever does.
#[cfg(all(test, unix))]
pub async fn open_once_read(pipe: &Path) -> std::fs::File {
    use std::os::unix::fs::OpenOptionsExt;

    for _ in 0..2000 {
        // Refused with ENXIO while nobody has the pipe open to read.
        if let Ok(file) = std::fs::OpenOptions::new()
            .write(true)
            .custom_flags(libc::O_NONBLOCK)
            .open(pipe)
        {
            return file;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("nothing ever opened {}", pipe.display());
}

/// Insist that a file created here with no mode of its own comes out readable
/// by other accounts, and say so rather than passing when it does not.
///
/// Four tests — `config`'s `the_config_is_readable_only_by_its_owner`,
/// `auth::store`'s `a_credential_file_is_never_readable_by_anyone_else`,
/// `server::share`'s `only_this_account_can_read_a_servers_password` and
/// `share::identity`'s `the_key_is_readable_only_by_its_owner` — can only
/// detect their regression because the default for `O_CREAT` is
/// `0o666 & ~umask`, which is `0o644` on an ordinary desktop and on the CI
/// runners. Under `umask 077` it is already `0o600`, so every one of them
/// passes with the thing it is testing taken out. That is a property of the
/// machine rather than of the test, so each one measures it first: a suite
/// that cannot see the regression should say so, not report a pass.
///
/// Measured rather than read off `umask(2)`, which has no reader — asking for
/// the value means setting it, and setting process-wide state while the other
/// tests run on sibling threads is not something to do for a measurement. A
/// default ACL on the directory would show up here too, and in the same way it
/// shows up for the file under test.
#[cfg(all(test, unix))]
pub fn insist_others_could_read_a_plain_file(dir: &Path) {
    use std::os::unix::fs::PermissionsExt;

    std::fs::create_dir_all(dir).expect("a directory to measure in");
    let probe = dir.join(format!("umask-probe-{}", uuid::Uuid::new_v4()));
    std::fs::write(&probe, b"probe").expect("a file to measure");
    let mode = std::fs::metadata(&probe)
        .expect("the probe's mode")
        .permissions()
        .mode()
        & 0o777;
    let _ = std::fs::remove_file(&probe);

    assert!(
        mode & 0o077 != 0,
        "this test cannot detect the regression on this machine: a file created \
         with no mode of its own already comes out {mode:o}, so the umask is \
         doing the job the code under test is supposed to do. Run the suite \
         under `umask 022`, which is what CI does."
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_scratch_root_is_gone_once_its_guard_drops() {
        let root = {
            let scratch = Scratch::new("drops");
            std::fs::create_dir_all(scratch.paths.instances()).unwrap();
            scratch.paths.root.clone()
        };
        assert!(!root.exists(), "{} outlived its guard", root.display());
    }

    #[test]
    fn maven_plain() {
        assert_eq!(
            maven_relative_path("net.fabricmc:intermediary:1.21.4").unwrap(),
            PathBuf::from("net/fabricmc/intermediary/1.21.4/intermediary-1.21.4.jar")
        );
    }

    #[test]
    fn maven_with_classifier() {
        assert_eq!(
            maven_relative_path("org.lwjgl:lwjgl:3.3.3:natives-linux").unwrap(),
            PathBuf::from("org/lwjgl/lwjgl/3.3.3/lwjgl-3.3.3-natives-linux.jar")
        );
    }

    #[test]
    fn maven_with_extension() {
        assert_eq!(
            maven_relative_path("de.oceanlabs.mcp:mcp_config:1.20.1:mappings@txt").unwrap(),
            PathBuf::from("de/oceanlabs/mcp/mcp_config/1.20.1/mcp_config-1.20.1-mappings.txt")
        );
    }

    /// A library's place on disk comes from a document somebody else wrote —
    /// as a path, or as a coordinate a path is built from — and neither may
    /// leave the store.
    ///
    /// The coordinates are the three shapes that did. `PathBuf::push` drops
    /// what it holds when it is handed something absolute, so a `/` at the
    /// start of any one part was enough, and `..` needed nothing at all.
    #[test]
    fn a_library_named_by_a_manifest_stays_inside_the_store() {
        let paths = Paths {
            root: PathBuf::from("/home/somebody/.local/share/geode"),
        };
        for coord in [
            "/etc/cron.d:evil:1",
            "g:/etc/cron.d/evil:1",
            "a:/../../../../tmp/pwn:1",
            "a/../../../../../../tmp:evil:1",
            "a:b:..",
            "g:a:1:x/../../../../../evil",
            "g:a:1@/../../../../../evil",
        ] {
            let refused = paths
                .maven(coord)
                .expect_err(&format!("{coord:?} resolved to a path"))
                .to_string();
            assert!(
                refused.contains(coord) && refused.contains("is not a library"),
                "the refusal should name what was refused: {refused}"
            );
        }
        for path in ["/etc/cron.d/evil", "../evil.jar", "a/../../evil.jar"] {
            assert!(paths.library(path).is_err(), "library accepted {path:?}");
        }

        // The names real manifests carry, odd ones included.
        for (coord, at) in [
            (
                "net.fabricmc:sponge-mixin:0.15.4+mixin.0.8.7",
                "net/fabricmc/sponge-mixin/0.15.4+mixin.0.8.7/sponge-mixin-0.15.4+mixin.0.8.7.jar",
            ),
            (
                "net.md-5:SpecialSource:1.8.5",
                "net/md-5/SpecialSource/1.8.5/SpecialSource-1.8.5.jar",
            ),
            (
                "net.neoforged:neoform:1.21.1-20240808.144430:mappings-merged@txt",
                "net/neoforged/neoform/1.21.1-20240808.144430/neoform-1.21.1-20240808.144430-mappings-merged.txt",
            ),
        ] {
            assert_eq!(paths.maven(coord).unwrap(), paths.libraries().join(at));
            assert_eq!(paths.library(at).unwrap(), paths.libraries().join(at));
        }
    }

    #[test]
    fn rejects_traversal() {
        assert!(!is_safe_relative(Path::new("../evil")));
        assert!(!is_safe_relative(Path::new("/etc/passwd")));
        assert!(is_safe_relative(Path::new("mods/cool.jar")));
    }

    /// Every path an id is part of, given ids that would lead somewhere else.
    ///
    /// Asked of the disk rather than of the path, because that is where the
    /// guard is: `...` is a plain component to Rust, and only Windows can say
    /// that it is the folder it was joined onto. CI runs this there.
    #[test]
    fn an_id_that_is_not_one_name_leads_nowhere_from_any_accessor() {
        let scratch = Scratch::new("ids");
        let paths = &scratch.paths;
        type Accessor = fn(&Paths, &str) -> PathBuf;
        let accessors: [(&str, Accessor); 13] = [
            ("instance", Paths::instance),
            ("instance_media", Paths::instance_media),
            ("instance_sync", Paths::instance_sync),
            ("instance_saves", Paths::instance_saves),
            ("instance_world_backups", Paths::instance_world_backups),
            ("game_dir", Paths::game_dir),
            ("server", Paths::server),
            ("server_media", Paths::server_media),
            ("server_run", Paths::server_run),
            ("server_backups", Paths::server_backups),
            ("server_published", Paths::server_published),
            ("transfer", Paths::transfer),
            ("plan", Paths::plan),
        ];
        // What the ids below would reach: each folder itself, the one above
        // it, and somebody's real things in both.
        let kept = [
            paths.accounts_file(),
            paths.instances().join("survival/instance.json"),
            paths.servers().join("survival/server.json"),
            paths.transfers().join("survival/server.json"),
            paths.plans().join("survival.json"),
        ];
        for file in &kept {
            std::fs::create_dir_all(file.parent().unwrap()).unwrap();
            std::fs::write(file, b"kept").unwrap();
        }

        let absolute = paths.instances().display().to_string();
        for id in ["", ".", "..", "...", ".. ", " ..", ". .", "../servers", "a/../..", "survival/", &absolute] {
            for (name, accessor) in accessors {
                // A plan's file is `<id>.json`, which is one name for the ids
                // that are nothing but dots and spaces.
                if name == "plan" && !id.contains(['/', '\\']) {
                    continue;
                }
                let path = accessor(paths, id);
                assert!(std::fs::create_dir_all(&path).is_err(), "{name} made {id:?}: {path:?}");
                assert!(std::fs::write(&path, b"").is_err(), "{name} wrote {id:?}: {path:?}");
                assert!(std::fs::read_dir(&path).is_err(), "{name} read {id:?}: {path:?}");
                assert!(std::fs::remove_dir_all(&path).is_err(), "{name} deleted {id:?}: {path:?}");
            }
        }
        for file in &kept {
            assert_eq!(std::fs::read(file).unwrap(), b"kept", "{} is gone", file.display());
        }

        assert_eq!(paths.server_run("my server 1.21"), paths.servers().join("my server 1.21").join("run"));
        assert_eq!(paths.plan("plan-2"), paths.plans().join("plan-2.json"));
    }

    /// The file name in a provider's answer is its uploader's to choose.
    #[test]
    fn a_pack_whose_file_is_not_one_name_reaches_no_path() {
        let paths = Paths {
            root: PathBuf::from("/home/somebody/.local/share/geode"),
        };
        for name in ["../../accounts.json", "/etc/cron.d/evil", "a/b.mrpack", "..", ".", ""] {
            assert!(paths.pack_archive(name).is_err(), "pack_archive accepted {name:?}");
        }
        assert_eq!(
            paths.pack_archive("Fabulously Optimized v5.4.1.mrpack").unwrap(),
            paths.cache().join("packs/Fabulously Optimized v5.4.1.mrpack")
        );
    }

    /// A version id comes from a pack a stranger built, so the four accessors
    /// that turn one into a path refuse anything but a single safe name.
    ///
    /// `meta::version_id` interpolates a pack's `dependencies` values into the
    /// directory name — `fabric-loader-{loader_version}-{mc_version}`, or the
    /// Minecraft version alone for vanilla — and these four are then joined,
    /// `create_dir_all`ed, written to and hard-linked into. Checked on each
    /// accessor rather than on one caller, so every one of them is asserted
    /// here: a guard added to three of the four is the one a new caller walks
    /// through.
    #[test]
    fn a_version_id_that_is_not_one_name_reaches_no_path() {
        let paths = Paths {
            root: PathBuf::from("/home/somebody/.local/share/geode"),
        };
        for id in [
            "../escaped",
            "..",
            "a/b",
            "/etc/cron.d/evil",
            "fabric-loader-0.16.9-../../../escaped",
            "",
            ".",
            "...",
            " ..",
            "1.21.4/",
        ] {
            assert!(
                paths.version_dir(id).is_err(),
                "version_dir accepted {id:?}"
            );
            assert!(
                paths.version_json(id).is_err(),
                "version_json accepted {id:?}"
            );
            assert!(
                paths.version_jar(id).is_err(),
                "version_jar accepted {id:?}"
            );
            assert!(paths.natives(id).is_err(), "natives accepted {id:?}");
            // A loader version arrives the same way and is not a version id on
            // its own, so the two paths built from it alone are held to this
            // here. `loader_work` is the one that is deleted recursively.
            assert!(
                paths.loader_installer("neoforge", id).is_err(),
                "loader_installer accepted {id:?}"
            );
            assert!(
                paths.loader_work(id).is_err(),
                "loader_work accepted {id:?}"
            );
            // And the ids a version manifest gives the files beside it.
            assert!(
                paths.asset_index(id).is_err(),
                "asset_index accepted {id:?}"
            );
            assert!(
                paths.virtual_assets(id).is_err(),
                "virtual_assets accepted {id:?}"
            );
            assert!(paths.log_config(id).is_err(), "log_config accepted {id:?}");
        }

        // And the real ids every loader produces still resolve, under
        // `versions/<id>/` and `natives/<id>` exactly as before.
        for id in [
            "1.21.4",
            "fabric-loader-0.16.9-1.21.1",
            "quilt-loader-0.27.0-1.21.1",
            "neoforge-21.1.248",
            "1.20.1-forge-47.2.0",
            "3D Shareware v1.34",
        ] {
            assert_eq!(
                paths.version_dir(id).expect("a real version id resolves"),
                paths.versions().join(id)
            );
            assert_eq!(
                paths.version_json(id).expect("a real version id resolves"),
                paths.versions().join(id).join(format!("{id}.json"))
            );
            assert_eq!(
                paths.version_jar(id).expect("a real version id resolves"),
                paths.versions().join(id).join(format!("{id}.jar"))
            );
            assert_eq!(
                paths.natives(id).expect("a real version id resolves"),
                paths.root.join("natives").join(id)
            );
        }

        // The real names the other five are asked for.
        assert_eq!(
            paths.loader_installer("neoforge", "21.1.248").unwrap(),
            paths.cache().join("installers/neoforge-21.1.248.jar")
        );
        assert_eq!(
            paths.loader_work("1.20.1-47.2.0").unwrap(),
            paths.cache().join("forge-work/1.20.1-47.2.0")
        );
        assert_eq!(
            paths.asset_index("1.7.10").unwrap(),
            paths.asset_indexes().join("1.7.10.json")
        );
        assert_eq!(
            paths.virtual_assets("pre-1.6").unwrap(),
            paths.assets().join("virtual/pre-1.6")
        );
        assert_eq!(
            paths.log_config("client-1.21.2.xml").unwrap(),
            paths.assets().join("log_configs/client-1.21.2.xml")
        );
    }
}
