pub mod content;
pub mod export;
pub mod jar;
pub mod logs;
pub mod modpack;
pub mod multiplayer;
/// The byte-level NBT walk `servers.dat` and `level.dat` share.
pub mod nbt;
pub mod pack_reader;
pub mod pack_update;
pub mod prism;
pub mod replan;
pub mod retarget;
pub mod worlds;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::meta::Loader;
use crate::paths::Paths;

/// Per-instance overrides. `None` means "inherit the global setting", which is
/// why these are options rather than values copied at creation time — changing
/// the global default should move every instance that never opted out.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct InstanceOverrides {
    pub memory_mb: Option<u32>,
    pub java_args: Option<String>,
    pub java_path: Option<String>,
    pub width: Option<u32>,
    pub height: Option<u32>,
    pub fullscreen: Option<bool>,
    /// Shell command run before launch; a non-zero exit aborts the launch.
    pub pre_launch_command: Option<String>,
    pub post_exit_command: Option<String>,
    /// Connect straight to a server on launch.
    pub quick_play_server: Option<String>,
    /// Environment variables for the game's own process.
    ///
    /// The JVM is spawned with whatever Geode itself was started with, which
    /// is almost never what a particular instance wants: a driver override, a
    /// Wayland or X11 choice, a Mesa toggle. Without somewhere to put them
    /// the only way to pass one was to start the whole launcher with it.
    ///
    /// A `BTreeMap` so a saved instance round-trips in a stable order rather
    /// than reshuffling its own file on every write.
    #[serde(default)]
    pub env: std::collections::BTreeMap<String, String>,
    /// A command to run the game through — `gamemoderun`, `mangohud`,
    /// `prime-run`.
    ///
    /// Prefixed to the Java command rather than handed to a shell: this is
    /// one program with arguments, and a shell here would make every
    /// character of it meaningful for no gain. The hooks above are the place
    /// where a shell is the point.
    #[serde(default)]
    pub wrapper_command: Option<String>,
    /// Start a Minecraft that has Log4Shell without closing it. Set by hand
    /// and never by a pack, which is why nothing that imports one names it.
    #[serde(default)]
    pub allow_log4shell: Option<bool>,
    /// Whether the game may start outside the sandbox that keeps it to this
    /// instance, where Geode can make one. Like the one above, `true` is
    /// somebody having read the warning, and never something a pack asked for.
    #[serde(default)]
    pub allow_unsandboxed: Option<bool>,
    /// Whether the game may use the microphone from inside its sandbox, which
    /// is what a voice chat mod is for. Off until somebody turns it on, and
    /// like the two above never something a pack asked for.
    #[serde(default)]
    pub allow_microphone: Option<bool>,
}

/// Whether a game that nobody has said anything about runs in a sandbox. Not
/// yet on Windows and macOS, where Geode is new at it and nobody has played for
/// long in one. Making it so there too is a change to this line.
pub const SANDBOXED_UNLESS_SAID: bool = cfg!(target_os = "linux");

impl InstanceOverrides {
    /// Whether the game starts with no sandbox because somebody said so, or
    /// because nobody said otherwise.
    pub fn runs_free(&self) -> bool {
        self.allow_unsandboxed.unwrap_or(!SANDBOXED_UNLESS_SAID)
    }

    /// What to ask the person before these settings become `new`, or `None`
    /// when there is nothing to ask.
    ///
    /// The window shows text from strangers, so it is not taken at its word for
    /// a setting that runs a command on this computer or takes the sandbox
    /// away or opens the microphone. The app asks in a dialog the window cannot
    /// answer, and saves nothing without a yes. Clearing a command and turning
    /// either of the others back asks nothing.
    pub fn needs_a_yes(&self, new: &Self) -> Option<String> {
        // As `run_hook` reads one, where spaces alone are no command.
        fn hook(command: &Option<String>) -> &str {
            command.as_deref().unwrap_or_default().trim()
        }

        let mut asks = Vec::new();
        for (when, was, now) in [
            ("Before every launch", &self.pre_launch_command, &new.pre_launch_command),
            ("Every time the game closes", &self.post_exit_command, &new.post_exit_command),
        ] {
            let now = hook(now);
            if !now.is_empty() && now != hook(was) {
                asks.push(format!(
                    "{when}, this command would run on this computer, outside the sandbox:\n\n{}",
                    nothing_hidden(now)
                ));
            }
        }
        if new.runs_free() && !self.runs_free() {
            asks.push(without_a_sandbox("game"));
        }
        if new.allow_microphone.unwrap_or_default() && !self.allow_microphone.unwrap_or_default() {
            asks.push(
                "This game could use your microphone. Every mod in it could then listen while the \
                 game is open. Only do this for voice chat, and if you trust the mods."
                    .into(),
            );
        }
        (!asks.is_empty()).then(|| asks.join("\n\n"))
    }
}

/// What taking the sandbox away means. A server asks with the same words.
pub(crate) fn without_a_sandbox(what: &str) -> String {
    format!(
        "This {what} would run without a sandbox. A bad mod, or anybody who breaks into this \
         {what}, could then read and change everything you can on this computer. Only do this if \
         something will not work with the sandbox on, and you trust everything this {what} runs."
    )
}

/// A command as the dialog shows it: on one line, with every character that
/// would not be seen written out, and saying so when there is more of it.
pub(crate) fn nothing_hidden(command: &str) -> String {
    // Enough for a real command, and few enough lines to leave the buttons on
    // the screen when there are two.
    const SHOWN: usize = 300;
    let mut shown = String::new();
    let mut rest = command.chars();
    while shown.len() < SHOWN {
        match rest.next() {
            None => return shown,
            // `escape_debug` writes these out too, and they can be seen.
            Some(c @ ('"' | '\'' | '\\')) => shown.push(c),
            Some(c) => shown.extend(c.escape_debug()),
        }
    }
    match rest.count() {
        0 => shown,
        more => format!("{shown} … and {more} more characters that do not fit here"),
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Instance {
    pub id: String,
    pub name: String,
    pub mc_version: String,
    #[serde(default)]
    pub loader: Loader,
    #[serde(default)]
    pub loader_version: String,
    /// An uploaded image, named relative to the instance's `media` folder.
    /// Never an absolute path: `instance.json` has to survive the data
    /// directory moving.
    #[serde(default)]
    pub icon: Option<String>,
    /// The artwork across the top of the instance's page, same rules.
    #[serde(default)]
    pub banner: Option<String>,
    #[serde(default)]
    pub group: Option<String>,
    #[serde(default)]
    pub notes: String,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub last_played: Option<i64>,
    #[serde(default)]
    pub play_seconds: u64,
    #[serde(default)]
    pub overrides: InstanceOverrides,
    /// Provenance for content installed from Modrinth or CurseForge, keyed by
    /// filename. The files on disk stay the source of truth for what is
    /// present; this only records where each one came from.
    #[serde(default)]
    pub content: Vec<content::ContentRecord>,
    /// Set when the instance was created from a modpack.
    #[serde(default)]
    pub pack: Option<PackSource>,
    /// The content files the pack above brought, as it brought them.
    ///
    /// The one thing that tells a pack's mod from one the player added beside
    /// it. Both are the player's to delete and both get their own update
    /// checks — unlike a server's files, which carry a tag on their record —
    /// so there is nothing on a record to read it off, and an update that
    /// guessed would be guessing about whether to delete somebody's mod.
    ///
    /// `None` is an instance from before this was recorded, and reads as
    /// "nobody knows", which makes an update add and replace but remove
    /// nothing. That is the only safe answer: every file in it looks equally
    /// like the player's. The update records the list as it goes, so the one
    /// after it knows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pack_files: Option<Vec<PackFile>>,
    /// The server this was joined from. Read to recognise a link opened again,
    /// to hold a typed address to the certificate it had, and to bring the
    /// instance up to that server's pack whenever Play is pressed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joined: Option<crate::share::link::Link>,
    /// This joined instance keeps its server's server-side mods turned off,
    /// now and for everything the server sends later.
    ///
    /// Mods only the server needs do nothing in a player's game but take time
    /// to load, so a player may do without them. They still arrive, turned
    /// off, so turning them back on needs no download.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub server_side_mods_off: bool,
    /// The server revision this joined instance last installed completely, so
    /// a newer one can be told apart. `None` until an install from the server
    /// finishes, which makes the next check update it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joined_revision: Option<String>,
    /// The joined server's id on the admin's machine. Kept apart from the
    /// link, whose password can be replaced, so the same server is still
    /// recognised under a new one.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joined_server_id: Option<String>,
    /// How far this instance has caught up with the server's settings pushes:
    /// the `at` of the last pack from it that landed completely.
    ///
    /// One integer, and the whole client side of keeping a player's own
    /// changes. A synced file is written whole while this is below the push
    /// its behaviour was chosen at, and is the player's from then on. `None`
    /// is a joined instance from before any of this, which reads as 0 and so
    /// is below every push — it gets each synced file whole exactly once,
    /// which is right, because today's replacing means their copy already
    /// holds the admin's values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub settings_at: Option<u32>,
    /// Synced settings files the server sent that this instance could not
    /// write, by path inside the game directory.
    ///
    /// `settings_at` alone says this instance has caught up with a push, which
    /// a file that could not be written has not — and once it is both there
    /// and caught up, nothing would ever send it again. So the paths that did
    /// not land are kept beside the number, offered again on the next Play
    /// whatever behaviour was chosen for them, and they are also what makes an
    /// update due at all while one is outstanding (`commands::fetch_due`).
    /// Replaced by each update rather than added to, so a path the server
    /// stops sending drops out of it.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub settings_owed: Vec<String>,
    /// The player has turned off the server's settings reaching this
    /// instance: nothing of theirs is written, whatever behaviour the admin
    /// chose for it.
    ///
    /// One switch for the whole class, which is `server_side_mods_off`'s
    /// precedent, and with no silent exception — a file the admin replaces
    /// every time stops being replaced too, because a switch that said it
    /// stopped the server's changes and did not would be worse than no switch.
    /// Nothing already on disk is touched when it is turned on; nothing here
    /// is undoable. And `settings_at` does not move while it is on, so
    /// turning it back off applies the whole backlog in one pass.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub server_settings_off: bool,
    /// The game address this instance's row in `servers.dat` was last written
    /// at, which is how the row is found again to rename or move it instead of
    /// adding a second one beside it.
    ///
    /// Remembered here rather than marked inside the row, because Minecraft
    /// reads a row into an object of known keys and writes only those back —
    /// so a marker of Geode's own would be destroyed the first time the player
    /// edited their list. See `instance::multiplayer`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub joined_listing_address: Option<String>,
    /// Whether that row is one the player wrote, claimed rather than added.
    ///
    /// Theirs to name: it is never edited again, only found by its address and
    /// claimed afresh. Without this, the address alone would make it look like
    /// a row of Geode's on the next Play, and the name they chose would be
    /// rewritten to the admin's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub joined_listing_claimed: bool,
}

/// Where an instance came from, and enough of the source's identity to keep
/// showing it. An instance built from a pack should look like that pack, not
/// like a generic folder that once had files copied into it — so the artwork
/// and blurb are stored rather than re-fetched, and survive being offline.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PackSource {
    pub name: String,
    pub version: String,
    #[serde(default)]
    pub provider: Option<String>,
    #[serde(default)]
    pub project_id: Option<String>,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub icon_url: Option<String>,
    #[serde(default)]
    pub banner_url: Option<String>,
    #[serde(default)]
    pub summary: Option<String>,
    #[serde(default)]
    pub page_url: Option<String>,
    /// The pack version id, so an update check knows what it is comparing to.
    #[serde(default)]
    pub version_id: Option<String>,
}

/// One content file an instance's pack brought, as the pack brought it.
///
/// Keyed the way a content record is — by kind and the *enabled* file name —
/// so the player turning a mod off does not make it a different file.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PackFile {
    pub kind: content::ContentKind,
    pub file_name: String,
    /// The pack itself had it turned off. A file that is off for this reason
    /// is not off by the player's choice, and the next version of the pack
    /// decides it again.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub off: bool,
    /// The provider and project the pack said this file is, when it said.
    /// Empty for a jar a pack carried in its overrides with nothing to link
    /// back to, which is matched by file name alone.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub provider: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub project_id: String,
}

impl PackFile {
    /// The provider and project this is, when it names one.
    pub fn project(&self) -> Option<(String, String)> {
        (!self.provider.is_empty() && !self.project_id.is_empty())
            .then(|| (self.provider.clone(), self.project_id.clone()))
    }
}

impl PackSource {
    /// A pack installed from a provider, keeping its artwork and blurb.
    pub fn from_project(
        project: &crate::providers::Project,
        version_number: String,
        version_id: String,
    ) -> Self {
        Self {
            name: project.name.clone(),
            version: version_number,
            provider: Some(project.provider.as_str().to_string()),
            project_id: Some(project.id.clone()),
            slug: Some(project.slug.clone()),
            icon_url: project.icon_url.clone(),
            banner_url: project.banner_url.clone(),
            summary: (!project.summary.is_empty()).then(|| project.summary.clone()),
            page_url: (!project.page_url.is_empty()).then(|| project.page_url.clone()),
            version_id: Some(version_id),
        }
    }

    /// The same source, with only the links its named provider could have
    /// given.
    ///
    /// For a source read out of a pack somebody handed over, or out of a server
    /// brought from another machine. The page is opened from a badge that names
    /// the provider — "Open Awesome SMP on Modrinth" — and the artwork is
    /// loaded again on every launch, so an address of the author's own choosing
    /// would be a link that lies about where it goes and a way to be told each
    /// time Geode is opened. A pack with artwork of its own carries it as a
    /// file, which none of this touches.
    pub fn with_its_providers_links(mut self) -> Self {
        let homes: &[&str] = match self.provider.as_deref() {
            Some("modrinth") => &["modrinth.com"],
            // CurseForge keeps its pages at one and its pictures at the other.
            Some("curseforge") => &["curseforge.com", "forgecdn.net"],
            _ => &[],
        };
        let theirs = |link: &String| {
            url::Url::parse(link).is_ok_and(|url| {
                url.scheme() == "https"
                    && url.host_str().is_some_and(|host| {
                        homes.iter().any(|home| {
                            host.strip_suffix(home)
                                .is_some_and(|sub| sub.is_empty() || sub.ends_with('.'))
                        })
                    })
            })
        };
        for link in [&mut self.page_url, &mut self.icon_url, &mut self.banner_url] {
            *link = link.take().filter(|link| theirs(link));
        }
        self
    }

    /// A pack imported from a file on disk: a name and version, nothing to
    /// link back to.
    pub fn local(name: String, version: String, provider: Option<String>) -> Self {
        Self {
            name,
            version,
            provider,
            project_id: None,
            slug: None,
            icon_url: None,
            banner_url: None,
            summary: None,
            page_url: None,
            version_id: None,
        }
    }
}

impl Instance {
    pub fn new(name: String, mc_version: String, loader: Loader, loader_version: String) -> Self {
        Self {
            id: slugify(&name),
            name,
            mc_version,
            loader,
            loader_version,
            icon: None,
            banner: None,
            group: None,
            notes: String::new(),
            created_at: chrono::Utc::now().timestamp(),
            last_played: None,
            play_seconds: 0,
            overrides: InstanceOverrides::default(),
            content: Vec::new(),
            pack: None,
            pack_files: None,
            joined: None,
            server_side_mods_off: false,
            joined_revision: None,
            joined_server_id: None,
            settings_at: None,
            settings_owed: Vec::new(),
            server_settings_off: false,
            joined_listing_address: None,
            joined_listing_claimed: false,
        }
    }

    pub async fn save(&self, paths: &Paths) -> Result<()> {
        let dir = paths.instance(&self.id);
        tokio::fs::create_dir_all(&dir).await?;
        let bytes = serde_json::to_vec_pretty(self)?;
        crate::server::write_atomic(&dir.join("instance.json"), &bytes).await
    }

    /// Save what a job did to the list of mods, and nothing else of this copy.
    /// `before` is the list as it was when the job loaded it.
    ///
    /// For a job that downloads between loading the record and saving it. Two
    /// mods can be on their way at once, one can be taken out while another
    /// arrives, and the instance can be renamed meanwhile; saving this copy
    /// whole put all of that back to how the job had found it.
    pub async fn save_content_since(
        &self,
        paths: &Paths,
        before: &[content::ContentRecord],
    ) -> Result<()> {
        let same = |a: &content::ContentRecord, b: &content::ContentRecord| {
            a.kind == b.kind && a.file_name == b.file_name
        };
        // Two that finish together would otherwise each miss the other.
        let _turn = crate::net::turn(&paths.instance(&self.id)).await;
        let mut now = load(paths, &self.id).await?;
        for gone in before.iter().filter(|b| !self.content.iter().any(|r| same(r, b))) {
            now.content.retain(|r| !same(r, gone));
        }
        for record in self.content.iter().filter(|r| !before.contains(r)) {
            match now.content.iter_mut().find(|r| same(r, record)) {
                Some(old) => *old = record.clone(),
                None => now.content.push(record.clone()),
            }
        }
        now.save(paths).await
    }
}

/// An id, checked to be a single safe directory name.
///
/// Every id Geode keeps files under is made by [`slugify`] — an instance's, a
/// server's, a plan's — and so is one safe name by construction. What arrives
/// from somewhere else is not: a webview sends the id of the thing to delete,
/// a host's listing sends the id of a server to bring here, and a bundle
/// arrives under the name a stranger asked for. An id holding `..` resolves
/// out of `GEODE_HOME` the moment it is joined onto a directory and handed to
/// `remove_dir_all` or a write.
///
/// Checked on the id rather than on the path it makes, because a path is the
/// wrong thing to ask: `Path::starts_with` is a lexical component-prefix test
/// and resolves no `..`, so `instances/..` passes a guard that compares it
/// against `instances` and names `GEODE_HOME` on the disk.
///
/// The same rule, [`crate::paths::is_one_name`], that [`crate::logs::resolve`],
/// [`crate::server::backup`]'s `resolve`, `instance::content`'s `resolve_in`
/// and [`crate::paths`]'s `version_name` hold for the other names that come
/// from outside. The `Paths` accessors hold it too, where no caller can forget
/// it, but all they can do is lead nowhere. This is the refusal that says why.
pub fn one_name(id: &str) -> Result<()> {
    if !crate::paths::is_one_name(std::path::Path::new(id)) {
        return Err(Error::msg(format!(
            "'{id}' is not a name Geode can keep files under"
        )));
    }
    Ok(())
}

/// Directory-safe id derived from the display name. Instances keep their id for
/// life even if renamed, so this only has to be unique at creation.
pub fn slugify(name: &str) -> String {
    let mut out = String::with_capacity(name.len());
    let mut last_dash = false;
    for ch in name.chars() {
        if ch.is_ascii_alphanumeric() {
            out.push(ch.to_ascii_lowercase());
            last_dash = false;
        } else if !last_dash && !out.is_empty() {
            out.push('-');
            last_dash = true;
        }
    }
    let trimmed = out.trim_end_matches('-').to_string();
    if trimmed.is_empty() {
        format!("instance-{}", &uuid::Uuid::new_v4().to_string()[..8])
    } else {
        trimmed
    }
}

/// Append a numeric suffix until the id is free on disk.
pub async fn unique_id(paths: &Paths, base: &str) -> String {
    let mut candidate = base.to_string();
    let mut n = 2;
    while tokio::fs::metadata(paths.instance(&candidate))
        .await
        .is_ok()
    {
        candidate = format!("{base}-{n}");
        n += 1;
    }
    candidate
}

pub async fn load(paths: &Paths, id: &str) -> Result<Instance> {
    let path = paths.instance(id).join("instance.json");
    let bytes = tokio::fs::read(&path)
        .await
        .map_err(|_| Error::NoSuchInstance(id.to_string()))?;
    serde_json::from_slice(&bytes).map_err(|e| Error::json("instance.json", e))
}

pub async fn list(paths: &Paths) -> Result<Vec<Instance>> {
    let mut out = Vec::new();
    let mut entries = match tokio::fs::read_dir(paths.instances()).await {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(out),
        Err(e) => return Err(e.into()),
    };

    while let Some(entry) = entries.next_entry().await? {
        if !entry.file_type().await?.is_dir() {
            continue;
        }
        let Some(id) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        // A directory without a readable instance.json is not ours — skip it
        // rather than failing the whole listing.
        if let Ok(instance) = load(paths, &id).await {
            out.push(instance);
        }
    }

    out.sort_by(|a, b| {
        b.last_played
            .unwrap_or(0)
            .cmp(&a.last_played.unwrap_or(0))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

pub async fn create(
    paths: &Paths,
    name: String,
    mc_version: String,
    loader: Loader,
    loader_version: String,
) -> Result<Instance> {
    let mut instance = Instance::new(name, mc_version, loader, loader_version);
    instance.id = unique_id(paths, &instance.id).await;

    let game_dir = paths.game_dir(&instance.id);
    for sub in ["mods", "config", "resourcepacks", "shaderpacks", "saves"] {
        tokio::fs::create_dir_all(game_dir.join(sub)).await?;
    }
    instance.save(paths).await?;
    Ok(instance)
}

pub async fn delete(paths: &Paths, id: &str) -> Result<()> {
    // The id, never the path it makes: `Path::starts_with` resolves no `..`,
    // so the guard that used to be here let `instances/..` through to
    // `remove_dir_all`, which the operating system reads as `GEODE_HOME`. See
    // [`one_name`].
    one_name(id)?;
    let dir = paths.instance(id);
    tokio::fs::remove_dir_all(&dir)
        .await
        .map_err(|_| Error::NoSuchInstance(id.to_string()))?;
    Ok(())
}

pub async fn duplicate(paths: &Paths, id: &str, new_name: String) -> Result<Instance> {
    let source = load(paths, id).await?;
    let mut copy = source.clone();
    copy.id = unique_id(paths, &slugify(&new_name)).await;
    copy.name = new_name;
    copy.created_at = chrono::Utc::now().timestamp();
    copy.last_played = None;
    copy.play_seconds = 0;
    // A copy is the player's own, not a join. Kept, its newer date would make
    // the pin it carries the one a typed address is held to — a certificate
    // the server may have replaced since, and a later join already knows.
    copy.joined = None;
    // Nothing updates a copy from a server, so there is no later pack for the
    // setting to apply to, and no revision or server for it to be behind.
    copy.server_side_mods_off = false;
    copy.joined_revision = None;
    copy.joined_server_id = None;
    // The copy has its own `.minecraft`, and the row in it was copied along
    // with the rest. Forgetting which address it was written at is what keeps
    // a later change to the server from editing a row this copy no longer
    // updates from — nothing does.
    copy.joined_listing_address = None;
    copy.joined_listing_claimed = false;

    // Nobody is watching this one: duplicating is a command with no job of its
    // own in the dock.
    let quiet = crate::net::Progress::silent(format!("duplicate:{id}"));
    copy_dir(&paths.game_dir(id), &paths.game_dir(&copy.id), &quiet).await?;
    // The copy keeps the original's `icon` and `banner` names, so the files
    // they refer to have to come along or it would point at nothing.
    let _ = copy_dir(
        &paths.instance_media(id),
        &paths.instance_media(&copy.id),
        &quiet,
    )
    .await;
    copy.save(paths).await?;
    Ok(copy)
}

/// Recursive copy. Instance trees are shallow but can hold thousands of files
/// (world regions), so this walks iteratively rather than recursing.
///
/// Counted and stopped per file, because the tree can be tens of thousands of
/// files and gigabytes of world: a copy that reports nothing and cannot be
/// cancelled leaves a user watching an empty bar and a Cancel button that does
/// nothing until it finishes. Callers nobody is watching pass a silent handle.
pub async fn copy_dir(
    from: &std::path::Path,
    to: &std::path::Path,
    progress: &crate::net::Progress,
) -> Result<()> {
    let mut stack = vec![(from.to_path_buf(), to.to_path_buf())];
    while let Some((src, dst)) = stack.pop() {
        tokio::fs::create_dir_all(&dst).await?;
        let mut entries = match tokio::fs::read_dir(&src).await {
            Ok(e) => e,
            Err(_) => continue,
        };
        while let Some(entry) = entries.next_entry().await? {
            progress.check_cancelled()?;
            let file_type = entry.file_type().await?;
            let target = dst.join(entry.file_name());
            if file_type.is_dir() {
                stack.push((entry.path(), target));
            } else if file_type.is_file() {
                tokio::fs::copy(entry.path(), target).await?;
                progress
                    .advance(1, &entry.file_name().to_string_lossy())
                    .await;
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Scratch;

    #[test]
    fn slugify_normalizes() {
        assert_eq!(slugify("My Cool Pack 1.21"), "my-cool-pack-1-21");
        assert_eq!(slugify("  spaces  "), "spaces");
    }

    #[test]
    fn slugify_collapses_runs() {
        assert_eq!(slugify("a///b"), "a-b");
    }

    fn overrides(before: &str, after: &str, allow_unsandboxed: Option<bool>) -> InstanceOverrides {
        InstanceOverrides {
            pre_launch_command: Some(before.into()),
            post_exit_command: Some(after.into()),
            allow_unsandboxed,
            ..Default::default()
        }
    }

    /// Where a game runs without one until somebody turns it on, saying
    /// nothing is what turns it off again, and that has to ask as well.
    #[test]
    fn saying_nothing_about_a_sandbox_means_what_it_does_on_this_system() {
        let said = |allow| overrides("", "", allow);
        assert_eq!(said(None).runs_free(), !SANDBOXED_UNLESS_SAID);
        assert_eq!(said(Some(false)).needs_a_yes(&said(None)).is_some(), !SANDBOXED_UNLESS_SAID);
        assert_eq!(said(None).needs_a_yes(&said(Some(true))).is_some(), SANDBOXED_UNLESS_SAID);
        assert_eq!(said(None).needs_a_yes(&said(Some(false))), None);
        assert_eq!(said(Some(true)).needs_a_yes(&said(Some(false))), None);
    }

    #[test]
    fn a_command_or_a_sandbox_taken_away_needs_a_yes() {
        let plain = overrides("", "", Some(false));
        let asked = |old: &InstanceOverrides, new: &InstanceOverrides| {
            old.needs_a_yes(new).expect("nothing was asked")
        };

        assert!(asked(&plain, &overrides("mount /mods", "", Some(false))).contains("mount /mods"));
        assert!(asked(&plain, &overrides("", "sync-saves", Some(false))).contains("sync-saves"));
        assert!(asked(&plain, &overrides("", "", Some(true))).contains("without a sandbox"));

        let voice = InstanceOverrides { allow_microphone: Some(true), ..plain.clone() };
        assert!(asked(&plain, &voice).contains("microphone"));
        assert_eq!(voice.needs_a_yes(&voice), None);
        assert_eq!(voice.needs_a_yes(&plain), None);

        // Changed, and moved from one to the other.
        let set = overrides("mount /mods", "", Some(false));
        let changed = asked(&set, &overrides("mount /mods; more", "", None));
        assert!(changed.contains("mount /mods; more"));
        assert!(asked(&set, &overrides("", "mount /mods", None)).contains("game closes"));

        // One question names all of it.
        let all = asked(&plain, &overrides("first", "second", Some(true)));
        for part in ["first", "second", "without a sandbox"] {
            assert!(all.contains(part), "{part} is not in: {all}");
        }
        // And only what is new.
        let sandbox = asked(&set, &overrides("mount /mods", "", Some(true)));
        assert!(!sandbox.contains("mount /mods"), "{sandbox}");
    }

    #[test]
    fn everything_else_is_saved_without_asking() {
        let plain = InstanceOverrides::default();
        let set = overrides("mount /mods", "sync-saves", Some(true));

        assert_eq!(set.needs_a_yes(&set), None);
        assert_eq!(set.needs_a_yes(&plain), None, "all of it taken back");
        assert_eq!(set.needs_a_yes(&overrides("", "", Some(false))), None);
        assert_eq!(plain.needs_a_yes(&overrides(" ", "\n", Some(false))), None);
        let more = InstanceOverrides {
            memory_mb: Some(8192),
            wrapper_command: Some("gamemoderun".into()),
            ..set.clone()
        };
        assert_eq!(set.needs_a_yes(&more), None);
    }

    #[test]
    fn a_command_cannot_hide_part_of_itself() {
        assert_eq!(nothing_hidden(r#"C:\a.exe "b c" 'd'"#), r#"C:\a.exe "b c" 'd'"#);
        // A line break, a character that turns the rest around, one with no
        // width, and the one that would end the text for the dialog.
        assert_eq!(
            nothing_hidden("true\nrm\u{202e}\u{200b}\0\t-r"),
            r"true\nrm\u{202e}\u{200b}\0\t-r"
        );

        let long = nothing_hidden(&format!("true{}; more", " ".repeat(5000)));
        assert!(long.len() < 400, "{} long", long.len());
        assert!(long.ends_with("and 4710 more characters that do not fit here"), "{long}");
        assert_eq!(nothing_hidden(&"a".repeat(300)), "a".repeat(300));
    }

    /// An `instance.json` that stops half-way does not read, and an instance
    /// that does not read is not in the Library. So a save puts a whole file in
    /// the old one's place rather than writing over it, and a crash or a full
    /// disk part-way costs the save and not the instance.
    ///
    /// A second name for the old file is what tells the two apart: it still
    /// holds what it did.
    #[tokio::test]
    async fn a_save_puts_a_whole_file_in_the_old_ones_place() {
        let scratch = Scratch::new("instance-save-whole");
        let paths = scratch.paths.clone();
        let mut instance =
            Instance::new("Survival".into(), "1.21.1".into(), Loader::Fabric, String::new());
        instance.save(&paths).await.unwrap();
        let old = paths.root.join("the-old-file");
        std::fs::hard_link(paths.instance("survival").join("instance.json"), &old).unwrap();

        instance.notes = "changed".into();
        instance.save(&paths).await.unwrap();
        let old: Instance = serde_json::from_slice(&std::fs::read(old).unwrap()).unwrap();
        assert_eq!(old.notes, "", "the file was written over in place");
        assert_eq!(load(&paths, "survival").await.unwrap().notes, "changed");
    }

    /// The id the webview sends is what a delete is held to, because the path
    /// it makes cannot be: the guard this replaced compared
    /// `paths.instance(id)` against `paths.instances()` with
    /// `Path::starts_with`, which is a component-prefix test that resolves no
    /// `..`. So `instances/..` started with `instances`, was not equal to it,
    /// and `remove_dir_all` was handed a path the operating system reads as
    /// `GEODE_HOME` — every instance and its worlds, every server, and
    /// `accounts.json` with the tokens in it.
    #[tokio::test]
    async fn a_delete_cannot_be_pointed_outside_the_instances_tree() {
        let scratch = Scratch::new("delete-escape");
        let paths = scratch.paths.clone();
        create(&paths, "Survival".into(), "1.21.1".into(), Loader::Fabric, "0.16.9".into())
            .await
            .unwrap();
        tokio::fs::write(paths.accounts_file(), b"tokens").await.unwrap();

        for id in [
            "..",
            // The tree itself: safe to join, one component, and no name at all.
            ".",
            "./",
            "...",
            ".. ",
            "survival/",
            "../instances",
            "survival/../..",
            "../../../../../../tmp",
            &paths.root.to_string_lossy(),
        ] {
            let refused = delete(&paths, id).await.expect_err("an id outside the tree");
            assert!(
                refused.to_string().contains("not a name Geode can keep files under"),
                "{id}: {refused}"
            );
        }

        assert!(paths.accounts_file().exists(), "GEODE_HOME was emptied");
        assert!(paths.instance("survival").exists(), "the instances went with it");
        // And a real id still deletes the one instance it names.
        delete(&paths, "survival").await.unwrap();
        assert!(!paths.instance("survival").exists());
        assert!(paths.accounts_file().exists());
    }

    /// Duplicating a joined instance makes a copy that is not itself a join.
    #[tokio::test]
    async fn a_copy_of_a_joined_instance_is_not_a_join() {
        let scratch = Scratch::new("dup");
        let paths = scratch.paths.clone();
        let mut original = create(&paths, "Survival".into(), "1.21.1".into(), Loader::Fabric, "0.16.9".into())
            .await
            .unwrap();
        original.joined = Some(
            crate::share::link::Link::parse(&format!(
                "geode://join?addr=203.0.113.7:25590&code=GEODE-ABCDE-FGHJK&pin={}",
                "ab".repeat(32)
            ))
            .unwrap(),
        );
        original.server_side_mods_off = true;
        original.joined_revision = Some("abc".into());
        original.joined_server_id = Some("survival".into());
        original.save(&paths).await.unwrap();

        let copy = duplicate(&paths, &original.id, "Backup".into()).await.unwrap();
        assert!(copy.joined.is_none());
        assert!(!copy.server_side_mods_off);
        let saved = load(&paths, &copy.id).await.unwrap();
        assert!(saved.joined.is_none());
        assert!(!saved.server_side_mods_off);
        assert!(saved.joined_revision.is_none() && saved.joined_server_id.is_none());
        assert!(load(&paths, &original.id).await.unwrap().joined.is_some());
    }

    #[test]
    fn slugify_falls_back_for_empty() {
        assert!(slugify("!!!").starts_with("instance-"));
    }
}
