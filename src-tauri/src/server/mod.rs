//! Minecraft servers Geode runs and manages.
//!
//! A server is close enough to an instance to feel familiar — a Minecraft
//! version, a piece of server software, a folder of content — and different
//! enough to deserve its own model. It has no account and no window; it has a
//! console, a port, a EULA that must be accepted before it will start, and
//! content that may be plugins, mods, or both at once.
//!
//! The "both at once" case is not an edge: Mohist, Arclight and Banner exist
//! precisely to load Bukkit plugins alongside Forge or Fabric mods, and a manager that
//! assumes one or the other cannot describe them.

pub mod backup;
pub mod control;
pub mod from_pack;
pub mod from_plan;
pub mod git;
pub mod held_back;
pub mod install;
pub mod installer;
pub mod logs;
pub mod meta;
pub mod players;
pub mod probe;
pub mod properties;
pub mod refused;
pub mod run;
pub mod schedule;
pub mod share;
pub mod transfer;

use std::net::SocketAddr;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::paths::Paths;

/// The server software, which decides both where the jar comes from and what
/// kind of content the folder takes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum ServerKind {
    /// Mojang's own server jar. No plugins, no mods.
    #[default]
    Vanilla,
    Paper,
    Folia,
    Purpur,
    Spigot,
    /// Proxies. They sit in front of other servers and take plugins of their
    /// own, but host no world themselves.
    Velocity,
    Waterfall,
    Fabric,
    Quilt,
    NeoForge,
    Forge,
    /// Hybrids: a modded server that also implements the Bukkit API.
    Mohist,
    Arclight,
    Banner,
}

impl ServerKind {
    /// Every kind, in the order a picker should offer them: what most people
    /// want first, the modded loaders next, hybrids and proxies last.
    pub const ALL: &'static [ServerKind] = &[
        ServerKind::Paper,
        ServerKind::Purpur,
        ServerKind::Folia,
        ServerKind::Spigot,
        ServerKind::Vanilla,
        ServerKind::Fabric,
        ServerKind::Quilt,
        ServerKind::NeoForge,
        ServerKind::Forge,
        ServerKind::Mohist,
        ServerKind::Arclight,
        ServerKind::Banner,
        ServerKind::Velocity,
        ServerKind::Waterfall,
    ];

    pub fn as_str(self) -> &'static str {
        match self {
            ServerKind::Vanilla => "vanilla",
            ServerKind::Paper => "paper",
            ServerKind::Folia => "folia",
            ServerKind::Purpur => "purpur",
            ServerKind::Spigot => "spigot",
            ServerKind::Velocity => "velocity",
            ServerKind::Waterfall => "waterfall",
            ServerKind::Fabric => "fabric",
            ServerKind::Quilt => "quilt",
            ServerKind::NeoForge => "neoforge",
            ServerKind::Forge => "forge",
            ServerKind::Mohist => "mohist",
            ServerKind::Arclight => "arclight",
            ServerKind::Banner => "banner",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            ServerKind::Vanilla => "Vanilla",
            ServerKind::Paper => "Paper",
            ServerKind::Folia => "Folia",
            ServerKind::Purpur => "Purpur",
            ServerKind::Spigot => "Spigot",
            ServerKind::Velocity => "Velocity",
            ServerKind::Waterfall => "Waterfall",
            ServerKind::Fabric => "Fabric",
            ServerKind::Quilt => "Quilt",
            ServerKind::NeoForge => "NeoForge",
            ServerKind::Forge => "Forge",
            ServerKind::Mohist => "Mohist",
            ServerKind::Arclight => "Arclight",
            ServerKind::Banner => "Banner",
        }
    }

    /// One line saying what separates this kind from the others beside it in
    /// the picker.
    ///
    /// Here rather than in the frontend because `server_kinds` is fetched at
    /// runtime: a table keyed by kind id in TypeScript is not checked by
    /// anything, so a kind added here would render with no description and
    /// nothing would fail. This `match` is exhaustive, so the compiler asks
    /// for the sentence at the same time it asks for the name.
    ///
    /// The group heading above the tile already says what the kind *runs*
    /// (`takes_plugins`, `takes_mods`, `is_proxy`), so these do not repeat it
    /// — each one answers "why this one and not its neighbour". Capability
    /// claims agree with `mod_loader` and `plugin_loaders` above; nothing here
    /// names a Minecraft version, because which versions a kind supports is
    /// read from what the upstream publishes, never written down.
    pub fn blurb(self) -> &'static str {
        match self {
            // No "the usual choice" here, though it is: the create dialog
            // carries that as a badge on Paper's tile, where somebody
            // scanning fourteen of them will actually see it, and a blurb
            // saying it again under the badge said it twice. This answers
            // only "why this one and not its neighbour", like the rest.
            ServerKind::Paper => {
                "Faster than Spigot, fixes more, and nearly every plugin targets it."
            }
            ServerKind::Purpur => {
                "Paper with a long list of extra settings to tune. Runs Paper's plugins unchanged."
            }
            ServerKind::Folia => {
                "Paper spread across CPU cores for very large player counts. A plugin has to be written for it specially."
            }
            ServerKind::Spigot => {
                "The older server Paper is built on. Worth choosing only if a plugin asks for it by name."
            }
            ServerKind::Vanilla => "Mojang's own server, exactly as they ship it.",
            ServerKind::Fabric => "Light, quick to update, and what most new mods are built for.",
            ServerKind::Quilt => "A fork of Fabric that runs most Fabric mods as well as its own.",
            ServerKind::NeoForge => "A fork of Forge, and where much of Forge's mod development went.",
            ServerKind::Forge => {
                "The oldest modding platform. Many long-running packs are still built on it."
            }
            ServerKind::Mohist => "Forge mods beside Bukkit plugins. The best known of the three.",
            ServerKind::Arclight => {
                "The same idea as Mohist, built a different way. Worth trying if something misbehaves there."
            }
            ServerKind::Banner => "Fabric mods beside Bukkit plugins.",
            ServerKind::Velocity => {
                "The current proxy, and the one to pick unless something needs the older one."
            }
            ServerKind::Waterfall => {
                "The older BungeeCord-based proxy. Velocity has largely replaced it."
            }
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        Some(match s.to_ascii_lowercase().as_str() {
            "vanilla" => ServerKind::Vanilla,
            "paper" => ServerKind::Paper,
            "folia" => ServerKind::Folia,
            "purpur" => ServerKind::Purpur,
            "spigot" => ServerKind::Spigot,
            "velocity" => ServerKind::Velocity,
            "waterfall" => ServerKind::Waterfall,
            "fabric" => ServerKind::Fabric,
            "quilt" => ServerKind::Quilt,
            "neoforge" => ServerKind::NeoForge,
            "forge" => ServerKind::Forge,
            "mohist" => ServerKind::Mohist,
            "arclight" => ServerKind::Arclight,
            "banner" => ServerKind::Banner,
            _ => return None,
        })
    }

    /// Whether it loads Bukkit-style plugins from `plugins/`.
    pub fn takes_plugins(self) -> bool {
        matches!(
            self,
            ServerKind::Paper
                | ServerKind::Folia
                | ServerKind::Purpur
                | ServerKind::Spigot
                | ServerKind::Velocity
                | ServerKind::Waterfall
                | ServerKind::Mohist
                | ServerKind::Arclight
                | ServerKind::Banner
        )
    }

    /// Whether it loads mods from `mods/`.
    pub fn takes_mods(self) -> bool {
        matches!(
            self,
            ServerKind::Fabric
                | ServerKind::Quilt
                | ServerKind::NeoForge
                | ServerKind::Forge
                | ServerKind::Mohist
                | ServerKind::Arclight
                | ServerKind::Banner
        )
    }

    /// The loader name to ask a content provider for. Hybrids are asked as the
    /// mod loader they are built on, since that is what their mods are built
    /// for; their plugin side is searched separately as Bukkit.
    pub fn mod_loader(self) -> Option<&'static str> {
        Some(match self {
            ServerKind::Fabric | ServerKind::Banner => "fabric",
            ServerKind::Quilt => "quilt",
            ServerKind::NeoForge => "neoforge",
            ServerKind::Forge | ServerKind::Mohist | ServerKind::Arclight => "forge",
            _ => return None,
        })
    }

    /// The plugin platform to ask a provider for, most specific first: a Paper
    /// server runs Paper, Spigot and Bukkit plugins alike.
    pub fn plugin_loaders(self) -> &'static [&'static str] {
        match self {
            ServerKind::Paper | ServerKind::Mohist | ServerKind::Arclight | ServerKind::Banner => {
                &["paper", "spigot", "bukkit"]
            }
            ServerKind::Purpur => &["purpur", "paper", "spigot", "bukkit"],
            ServerKind::Folia => &["folia", "paper", "spigot", "bukkit"],
            ServerKind::Spigot => &["spigot", "bukkit"],
            ServerKind::Velocity => &["velocity"],
            ServerKind::Waterfall => &["waterfall", "bungeecord"],
            _ => &[],
        }
    }

    /// A proxy hosts no world of its own, so it has no level or difficulty to
    /// configure and nothing to back up but its configuration.
    pub fn is_proxy(self) -> bool {
        matches!(self, ServerKind::Velocity | ServerKind::Waterfall)
    }

    /// Why a server of this kind has no sandbox here and what to do about it,
    /// or `None` when it can have one.
    pub async fn sandbox_missing(self) -> Option<&'static str> {
        if cfg!(windows) && self.is_proxy() {
            return Some(
                "A proxy has to reach the servers behind it, and Windows keeps what is in a \
                 sandbox from connecting to anything else on this computer.",
            );
        }
        crate::sandbox::unavailable().await
    }

    /// Proxies read their own config format and never write `eula.txt`.
    pub fn needs_eula(self) -> bool {
        !self.is_proxy()
    }
}

/// Per-server overrides and settings that are ours rather than Minecraft's.
/// Anything the game itself owns lives in `server.properties`, which is edited
/// as a file rather than mirrored here.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ServerSettings {
    pub memory_mb: u32,
    pub java_path: Option<String>,
    pub java_args: Option<String>,
    /// Restart automatically when the process exits without being asked to.
    pub auto_restart: bool,
    /// Keep this many rotated logs. `None` keeps everything.
    pub keep_logs: Option<u32>,
    /// Keep this many backups, deleting the oldest as new ones are taken.
    /// `None` keeps every backup ever made.
    pub keep_backups: Option<u32>,
    /// Let the command probe ride along on this server's JVM.
    ///
    /// On by default, because without it the console cannot know what commands
    /// a mod or plugin registered. Off is offered because this is the one place
    /// Geode puts its own code inside somebody else's server process, and
    /// "don't" is a reasonable thing to want to be able to say.
    pub read_commands: bool,
    /// Start a Minecraft that has Log4Shell without closing it.
    ///
    /// Only for somebody who has a reason and has read the warning: anybody
    /// who can join can then run programs on this machine.
    pub allow_log4shell: bool,
    /// Start it with no sandbox around it, on the whole computer as whoever
    /// runs Geode. For somebody who has read the warning, like the one above.
    pub allow_unsandboxed: bool,
    /// Let it open connections to other devices on the same network, such as a
    /// database, from inside its sandbox. Without this only players there can
    /// connect to it. See `sandbox/home.rs`.
    pub allow_home_network: bool,
    /// The only ones it may connect to while that is off. Read again whenever
    /// it tries, so a change counts without a restart.
    pub home_allowed: Vec<SocketAddr>,
    /// Start this server when a headless host starts.
    ///
    /// Off by default, and asked for rather than inferred: a host that
    /// restored whatever happened to be running would also restore a server
    /// stopped deliberately a moment before the machine went down, and would
    /// decide for the admin which worlds are worth having online. The
    /// container's `restart: unless-stopped` brings back the daemon; this is
    /// what makes it bring back a server, and only one that was asked for.
    ///
    /// The app ignores it entirely. Opening Geode is not the same event as a
    /// machine booting, and closing it stops its servers on purpose.
    #[serde(default)]
    pub start_with_host: bool,
}

impl Default for ServerSettings {
    fn default() -> Self {
        Self {
            memory_mb: 4096,
            java_path: None,
            java_args: None,
            auto_restart: false,
            keep_logs: Some(20),
            keep_backups: Some(10),
            read_commands: true,
            allow_log4shell: false,
            allow_unsandboxed: false,
            allow_home_network: false,
            home_allowed: Vec::new(),
            start_with_host: false,
        }
    }
}

impl ServerSettings {
    /// What to ask the person before these settings become `new`, or `None`.
    /// The same rule as [`crate::instance::InstanceOverrides::needs_a_yes`],
    /// and a server has no command of its own to ask about.
    pub fn needs_a_yes(&self, new: &Self) -> Option<String> {
        let mut asks = Vec::new();
        if new.allow_unsandboxed && !self.allow_unsandboxed {
            asks.push(crate::instance::without_a_sandbox("server"));
        }
        if new.allow_home_network && !self.allow_home_network {
            asks.push(
                "This server could connect to the other devices on your network. Anybody who \
                 breaks into it could then go on to your router and your other computers. Only do \
                 this if it needs one of them, such as a database or another server."
                    .into(),
            );
        }
        let more: Vec<_> = new.home_allowed.iter().filter(|to| !self.home_allowed.contains(to)).collect();
        if !more.is_empty() {
            let more: Vec<_> = more.iter().map(|to| to.to_string()).collect();
            asks.push(format!(
                "This server could connect to {} on your network, and so could anybody who breaks \
                 into it. Only do this if you know what is there.",
                more.join(", ")
            ));
        }
        (!asks.is_empty()).then(|| asks.join("\n\n"))
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Server {
    pub id: String,
    pub name: String,
    /// An uploaded image, named relative to the server's `media` folder.
    #[serde(default)]
    pub icon: Option<String>,
    /// The artwork across the top of the server's page.
    #[serde(default)]
    pub banner: Option<String>,
    pub kind: ServerKind,
    pub mc_version: String,
    /// The modpack this server was built from, when it was built from one.
    ///
    /// Exactly what an instance records, and the same type: a server made from
    /// a pack is as much that pack as an instance made from it, and should be
    /// able to say so — its name, its artwork, and a way back to its page.
    #[serde(default)]
    pub pack: Option<crate::instance::PackSource>,
    /// The build or loader version of the jar in place, for update checks.
    #[serde(default)]
    pub build: String,
    /// File name of the jar to launch, relative to the run directory.
    #[serde(default)]
    pub jar: String,
    /// How this server is started. Modern Forge and NeoForge produce no jar at
    /// all — they leave an argument file and are launched from that — so the
    /// jar name by itself cannot describe every server.
    #[serde(default)]
    pub launch: installer::LaunchKind,
    /// The Java major version this server needs, worked out when the jar was
    /// installed. Recorded rather than derived at start-up so starting a
    /// server does not depend on being online.
    #[serde(default)]
    pub java_major: Option<u32>,
    #[serde(default)]
    pub created_at: i64,
    #[serde(default)]
    pub last_started: Option<i64>,
    /// Accepting Mojang's EULA is the user's act, not ours. Recorded here so
    /// the question is asked once, before the first start rather than after a
    /// failed one.
    #[serde(default)]
    pub eula_accepted: bool,
    #[serde(default)]
    pub settings: ServerSettings,
    /// Provenance for installed plugins and mods, exactly as an instance keeps
    /// it — disk stays the source of truth.
    #[serde(default)]
    pub content: Vec<crate::instance::content::ContentRecord>,
    /// Backups and commands this server runs on a timer.
    #[serde(default)]
    pub schedules: Vec<schedule::Schedule>,
    #[serde(default)]
    pub notes: String,
    // Whether and how this server is shared is deliberately not here: see
    // `share.rs` for why it lives in a file of its own.
    /// This server as it was when this copy was read or last saved, so a late
    /// save can tell what its own job changed from what was changed on disk
    /// while it waited. Never written.
    #[serde(skip)]
    as_loaded: Option<Box<Server>>,
}

/// Cardboard implements the Bukkit API as a Fabric mod, which makes plugin
/// support a property of what a server has installed rather than only of what
/// software it runs.
pub const CARDBOARD_SLUG: &str = "cardboard";

impl Server {
    /// Whether this server loads Bukkit-style plugins.
    ///
    /// Asked of the server rather than the kind, because Cardboard turns a
    /// Fabric server into one that takes plugins without changing what it is.
    pub fn takes_plugins(&self) -> bool {
        self.kind.takes_plugins() || self.has_cardboard()
    }

    /// Whether this server loads mods. Nothing installable changes this, so it
    /// is still the kind's own answer.
    pub fn takes_mods(&self) -> bool {
        self.kind.takes_mods()
    }

    /// Whether the software is actually in place and this server can start.
    ///
    /// Not the same question as "does it have a jar". From 1.17 a Forge or
    /// NeoForge server has no jar whatsoever — its installer leaves an argument
    /// file instead — so asking about the jar alone calls a perfectly good
    /// server uninstalled and refuses to start it.
    pub fn is_installed(&self) -> bool {
        match &self.launch {
            installer::LaunchKind::Jar => !self.jar.is_empty(),
            installer::LaunchKind::ArgFile(file) => !file.is_empty(),
        }
    }

    /// Cardboard sitting in this server's mods folder.
    pub fn has_cardboard(&self) -> bool {
        self.content.iter().any(|c| {
            c.kind == crate::instance::content::ContentKind::Mod
                && c.slug.as_deref() == Some(CARDBOARD_SLUG)
        })
    }

    /// Whether offering to add Cardboard makes sense here: it is a Fabric mod,
    /// and pointless on a server that already speaks Bukkit.
    pub fn can_add_cardboard(&self) -> bool {
        matches!(self.kind, ServerKind::Fabric | ServerKind::Quilt)
            && !self.kind.takes_plugins()
            && !self.has_cardboard()
    }

    /// The plugin platforms to search for this server, most specific first.
    pub fn plugin_loaders(&self) -> Vec<&'static str> {
        if self.kind.takes_plugins() {
            return self.kind.plugin_loaders().to_vec();
        }
        if self.has_cardboard() {
            // Cardboard reimplements Bukkit and Spigot. Paper's own extensions
            // are not there, so Paper-only plugins are not offered as if they
            // would work.
            return vec!["spigot", "bukkit"];
        }
        Vec::new()
    }

    pub fn new(name: String, kind: ServerKind, mc_version: String) -> Self {
        Self {
            id: crate::instance::slugify(&name),
            name,
            icon: None,
            banner: None,
            pack: None,
            kind,
            mc_version,
            build: String::new(),
            jar: String::new(),
            launch: installer::LaunchKind::default(),
            java_major: None,
            created_at: chrono::Utc::now().timestamp(),
            last_started: None,
            eula_accepted: false,
            settings: ServerSettings::default(),
            content: Vec::new(),
            schedules: Vec::new(),
            notes: String::new(),
            as_loaded: None,
        }
    }

    /// Write the whole server over what is on disk.
    ///
    /// For a load, a change and a save with nothing slow between them. A copy
    /// that has waited on the network, a download or a backup is out of date by
    /// the time it is written, and belongs to [`Server::save_if_present`].
    pub async fn save(&self, paths: &Paths) -> Result<()> {
        let dir = paths.server(&self.id);
        tokio::fs::create_dir_all(&dir).await?;
        write_atomic(&dir.join("server.json"), &serde_json::to_vec_pretty(self)?).await
    }

    /// Save a copy loaded before a long wait, unless the server is gone, and
    /// without losing what other jobs recorded while it waited.
    ///
    /// Every command that loads a server and awaits slow work before saving it
    /// saves through this: installing its software, installing or updating
    /// content, identifying untracked files, adding Cardboard, and starting a
    /// server, which may download Java first. A server deleted while the job
    /// ran stays deleted, rather than being written back from nothing, and one
    /// that has taken its id since is not this copy's to write to.
    ///
    /// Its screens stay open meanwhile, so what a job did not change itself is
    /// taken from disk as it is now: its name, its notes, its settings, its
    /// schedules. What follows is about the one field two jobs can both have
    /// been changing.
    ///
    /// Installs clicked one after another run side by side, each from its own
    /// copy, and the last to save would drop every mod the others recorded:
    /// their jars would read as untracked, with no update checks, and one from
    /// CurseForge would go to players as a copy rather than a reference. So the
    /// server is read again just before writing, and a record on disk for a
    /// file this copy neither has nor started with is kept. One for a file it
    /// did start with is a record its own job dropped, and stays dropped.
    ///
    /// A mod moved between Mods and Client mods meanwhile is the same file
    /// under the other kind. This copy's record of the kind it started with
    /// gives way to the moved one rather than staying beside it, where an
    /// update would put the mod back in the folder it was moved out of.
    ///
    /// What the admin has since said about a mod — which side it belongs on,
    /// and whether to **keep it on this server** — comes from disk whatever
    /// this copy says. Nothing slow sets either: each is one press, read and
    /// written in a moment, so disk is always the newer answer, and a long job
    /// that loaded before the press must not undo it. Putting a
    /// licence-restricted or private jar back in the pack cannot be undone at
    /// all, and telling players a mod is client-only after the admin said
    /// otherwise is the harm they pressed to stop.
    ///
    /// An answer is about the mod, not about the build it was given on, so a
    /// record is matched by project where there is one as well as by file name.
    /// An update finishing late recorded its new jar under a new name and
    /// dropped the old record, and the answer has to reach the new one or it
    /// goes with the old.
    ///
    /// All of this is only across the wait: a change landing between this read
    /// and its write is still lost.
    pub async fn save_if_present(&mut self, paths: &Paths) -> Result<()> {
        use crate::instance::content::{ContentKind, ContentRecord};

        let fresh = load(paths, &self.id).await?;
        // When it was made is the one thing about a server that never changes,
        // so it is what tells this one from the next to be given its id.
        if fresh.created_at != self.created_at {
            return Err(Error::msg(format!("server '{}' was not found", self.id)));
        }
        let was = self.as_loaded.take();
        if let Some(was) = &was {
            *self = self.brought_up_to(&fresh, was)?;
        }
        let same_file =
            |r: &ContentRecord, d: &ContentRecord| r.kind == d.kind && r.file_name == d.file_name;
        // The same mod under another file name: the build an update replaced,
        // which is the record an answer given during the wait was written on.
        let same_project = |r: &ContentRecord, d: &ContentRecord| {
            r.kind == d.kind
                && !d.project_id.is_empty()
                && r.provider == d.provider
                && r.project_id == d.project_id
        };
        let has = |records: &[ContentRecord], kind: ContentKind, name: &str| {
            records
                .iter()
                .any(|r| r.kind == kind && r.file_name == name)
        };
        let as_loaded = was.map(|was| was.content).unwrap_or_default();
        self.content.retain(|r| {
            let other = match r.kind {
                ContentKind::Mod => ContentKind::ClientMod,
                ContentKind::ClientMod => ContentKind::Mod,
                _ => return true,
            };
            let moved = has(&as_loaded, r.kind, &r.file_name)
                && !has(&as_loaded, other, &r.file_name)
                && !has(&fresh.content, r.kind, &r.file_name)
                && has(&fresh.content, other, &r.file_name);
            !moved
        });
        for current in &fresh.content {
            if !self
                .content
                .iter()
                .chain(&as_loaded)
                .any(|r| same_file(r, current))
            {
                self.content.push(current.clone());
            }
        }
        for record in &mut self.content {
            let said = fresh
                .content
                .iter()
                .find(|d| same_file(record, d))
                .or_else(|| fresh.content.iter().find(|d| same_project(record, d)));
            if let Some(said) = said {
                record.chosen_side = said.chosen_side;
                record.keep_on_server = said.keep_on_server;
            }
        }
        self.save(paths).await?;
        self.as_loaded = Some(Box::new(self.clone()));
        Ok(())
    }

    /// This copy with every field it has not changed since `was` as it is in
    /// `fresh`, all but `content`, which [`Self::save_if_present`] goes through
    /// a record at a time.
    ///
    /// Over JSON, so that a field added to a server later is kept across a wait
    /// without having to be named here.
    fn brought_up_to(&self, fresh: &Server, was: &Server) -> Result<Server> {
        let mut mine = serde_json::to_value(self)?;
        let was = serde_json::to_value(was)?;
        let mut fresh = serde_json::to_value(fresh)?;
        for (field, value) in mine.as_object_mut().into_iter().flatten() {
            if field != "content" && *value == was[field] {
                *value = fresh[field].take();
            }
        }
        Ok(serde_json::from_value(mine)?)
    }
}

/// Replace a file so that anyone reading it sees the old contents or the new,
/// never a mix.
///
/// A plain write truncates first and fills in after, and a reader in between
/// finds an empty or half-written file. Things that read server state to decide
/// what to do — whether anything is still shared, which code opens a pack —
/// would take that for "nothing here" and act on it. The new contents go to a
/// file beside the target, so the rename stays on one filesystem, and reach
/// the disk before the rename, so a crash leaves the old file rather than an
/// empty new one.
pub(crate) async fn write_atomic(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    replace(path, bytes, false).await
}

/// [`write_atomic`], for a file whose contents are a secret.
///
/// A rename hands the target whatever mode the temp file was created with, and
/// a default create is 0666 & ~umask — 0644 on an ordinary Linux desktop, for
/// the life of the file rather than for a moment. `share.json` holds the
/// password that decides who may download a server's pack, so at 0644 any
/// other account on the machine could read it and then fetch that pack from
/// anywhere, as a player, until the admin replaces the password — which
/// nothing would prompt them to do. So the temporary file is made by
/// [`crate::auth::store::create_private`], owner-only from the moment it
/// exists, and the rename hands the target that instead. The same goes for the
/// access list that stands in for a mode on Windows: a file keeps its own when
/// it is renamed.
pub(crate) async fn write_atomic_private(path: &std::path::Path, bytes: &[u8]) -> Result<()> {
    replace(path, bytes, true).await
}

/// What both of those do: a temporary file beside the target, `private` or
/// not, then a rename over it.
async fn replace(path: &std::path::Path, bytes: &[u8], private: bool) -> Result<()> {
    use std::sync::atomic::{AtomicU64, Ordering};
    use tokio::io::AsyncWriteExt;

    static NEXT: AtomicU64 = AtomicU64::new(0);

    let name = path
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or("file");
    // Named per write, so two saves of one file at once each rename a whole
    // file of their own rather than truncating each other's.
    let tmp = path.with_file_name(format!(
        ".{name}.{}-{}.tmp",
        std::process::id(),
        NEXT.fetch_add(1, Ordering::Relaxed)
    ));

    let written = async {
        let mut file = if private {
            crate::auth::store::create_private(&tmp).await?
        } else {
            tokio::fs::File::create(&tmp).await?
        };
        file.write_all(bytes).await?;
        file.flush().await?;
        file.sync_all().await?;
        drop(file);
        tokio::fs::rename(&tmp, path).await
    }
    .await;

    if let Err(e) = written {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(e.into());
    }
    Ok(())
}

/// The most Geode reads of a file that a server's own process writes.
///
/// `server.properties`, the four player lists, the profile cache and the
/// command tree all come out of a JVM with other people's mods in it, and each
/// is read whole every time one of the server's screens asks. This is far
/// above a real one — a ban is some 250 bytes, and the probe stops at 250,000
/// commands — so what it turns away is a file nobody meant to be read.
const SERVER_FILE_LIMIT: u64 = 32 * 1024 * 1024;

/// Read a file the server writes, or refuse one past [`SERVER_FILE_LIMIT`].
///
/// Counted as it is read rather than asked of the metadata first, which says
/// nothing about a link to a device.
async fn read_server_file(path: &std::path::Path) -> std::io::Result<Vec<u8>> {
    use tokio::io::AsyncReadExt;

    let file = tokio::fs::File::open(path).await?;
    let mut bytes = Vec::new();
    file.take(SERVER_FILE_LIMIT + 1).read_to_end(&mut bytes).await?;
    if bytes.len() as u64 > SERVER_FILE_LIMIT {
        return Err(std::io::Error::other(format!(
            "{} is over {} MB, which is more than this file ever is, so it was not read",
            path.file_name().unwrap_or_default().to_string_lossy(),
            SERVER_FILE_LIMIT / 1024 / 1024
        )));
    }
    Ok(bytes)
}

pub async fn load(paths: &Paths, id: &str) -> Result<Server> {
    let bytes = tokio::fs::read(paths.server(id).join("server.json"))
        .await
        .map_err(|_| Error::msg(format!("server '{id}' was not found")))?;
    let mut server: Server = serde_json::from_slice(&bytes).map_err(|e| Error::json("server.json", e))?;
    server.content.retain(|r| !left_by_dont_share(r));
    server.as_loaded = Some(Box::new(server.clone()));
    Ok(server)
}

/// A record that says nothing but that a mod was once kept from players.
///
/// Only the removed "don't share" choice ever wrote this shape: no provider,
/// the admin's own, not a dependency, no requirements looked up — and now,
/// nothing a person has since said about the mod either. Its choice no longer
/// means anything, and left in place it would stop a jar added by hand from
/// reading as untracked, so it could not be identified.
///
/// A record holding a choice the admin has made since — a side, or keeping the
/// file on this server — is **not** this, though it looks the same from the
/// front: see [`a_choice_about`].
fn left_by_dont_share(r: &crate::instance::content::ContentRecord) -> bool {
    r.provider.is_empty()
        && r.origin == crate::instance::content::Origin::User
        && !r.dependency
        && r.requires.is_none()
        && r.chosen_side.is_none()
        && !r.keep_on_server
}

pub async fn list(paths: &Paths) -> Result<Vec<Server>> {
    let mut out = Vec::new();
    let mut entries = match tokio::fs::read_dir(paths.servers()).await {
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
        if let Ok(server) = load(paths, &id).await {
            out.push(server);
        }
    }

    out.sort_by(|a, b| {
        b.last_started
            .unwrap_or(0)
            .cmp(&a.last_started.unwrap_or(0))
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
    });
    Ok(out)
}

/// Append a numeric suffix until the id is free on disk.
async fn unique_id(paths: &Paths, base: &str) -> String {
    let mut candidate = base.to_string();
    let mut n = 2;
    while tokio::fs::metadata(paths.server(&candidate)).await.is_ok() {
        candidate = format!("{base}-{n}");
        n += 1;
    }
    candidate
}

/// Create the server's folders. The jar arrives separately, because resolving
/// and downloading it can fail and a half-made folder is easier to explain
/// than a half-made record.
pub async fn create(
    paths: &Paths,
    name: String,
    kind: ServerKind,
    mc_version: String,
) -> Result<Server> {
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(Error::msg("give the server a name"));
    }

    let mut server = Server::new(name, kind, mc_version);
    server.id = unique_id(paths, &server.id).await;

    let run = paths.server_run(&server.id);
    tokio::fs::create_dir_all(&run).await?;
    if kind.takes_plugins() {
        tokio::fs::create_dir_all(run.join("plugins")).await?;
    }
    if kind.takes_mods() {
        tokio::fs::create_dir_all(run.join("mods")).await?;
    }

    server.save(paths).await?;
    server.as_loaded = Some(Box::new(server.clone()));
    Ok(server)
}

/// Take a server's sharing away, then its folder.
///
/// In that order: `remove_dir_all` stops at the first entry it cannot delete,
/// and a server whose `server.json` went first is already invisible in the UI
/// while its `share.json` still brings the listener and the router's mapping
/// back on every launch. Clearing first leaves a delete that fails as a server
/// that is present and not shared — visible, and fixable by hand. Both halves
/// live here so no caller can reach the second without the first.
pub async fn delete(paths: &Paths, id: &str) -> Result<()> {
    // The id, never the path it makes, and before the share is cleared so an
    // id that escapes costs nothing at all. `Path::starts_with` resolves no
    // `..`, so the guard that used to be here let `servers/..` through to
    // `remove_dir_all`, which the operating system reads as the whole of
    // `GEODE_HOME`. See [`crate::instance::one_name`].
    crate::instance::one_name(id)?;
    let dir = paths.server(id);
    share::clear(paths, id).await?;
    tokio::fs::remove_dir_all(&dir).await.map_err(|e| {
        // A folder that would not go is not a folder that was never there, and
        // the sharing is off either way: saying "not found" would send the
        // admin looking for a server still sitting in their list.
        match e.kind() {
            std::io::ErrorKind::NotFound => Error::msg(format!("server '{id}' was not found")),
            _ => Error::msg(format!(
                "server '{id}' could not be deleted ({e}) — it is no longer shared"
            )),
        }
    })?;
    Ok(())
}

/// The world folder's name, as `server.properties` declares it.
///
/// Pure so it can be tested without a server on disk. Blank counts as absent:
/// a half-edited properties file should not send datapacks to the run root.
fn level_name(declared: Option<&str>) -> String {
    declared
        .map(str::trim)
        .filter(|name| !name.is_empty())
        .unwrap_or("world")
        .to_string()
}

/// Where a server keeps one kind of content.
///
/// Everything lives in the run directory under its own name, with one
/// exception that matters: a server reads datapacks from *inside its world*,
/// not from the run root. Putting them in `run/datapacks` would create a folder
/// the server never looks at — files that appear installed and do nothing.
///
/// That one can be refused. The world's name is a path to Minecraft, so it can
/// name a folder outside the server, and what is installed, removed and listed
/// here follows it there. Nor is it taken for `world` when it cannot be read or
/// used, for the reason above.
pub async fn content_dir(
    paths: &Paths,
    id: &str,
    kind: crate::instance::content::ContentKind,
) -> Result<std::path::PathBuf> {
    let run = paths.server_run(id);
    if kind != crate::instance::content::ContentKind::DataPack {
        return Ok(run.join(kind.folder()));
    }

    let declared = properties::read(paths, id)
        .await?
        .into_iter()
        .find(|p| p.key == "level-name")
        .map(|p| p.value);
    let world = level_name(declared.as_deref());
    if !crate::paths::is_safe_relative(std::path::Path::new(&world)) {
        return Err(Error::msg(format!(
            "this server keeps its world outside its own folder (level-name is “{world}”), so \
             Geode leaves its datapacks alone"
        )));
    }
    Ok(run.join(world).join(kind.folder()))
}

/// How many content files this server holds, across every folder it has.
///
/// Counted off the folders, never off [`Server::content`]. Those are
/// provenance records for what Geode installed, and nothing ever reconciles
/// them against the directory: a jar dropped into `run/mods/` by hand has no
/// record and a record whose file was deleted outside Geode is never dropped,
/// so their length is "things Geode installed and still believes in" — which
/// is not what a card saying "N items" claims. The instance side learned this
/// the same way and is pinned against it by
/// `instance::content::the_mod_count_is_the_folder_and_not_the_records`.
///
/// The four folders are the ones the server's own Content tab shows, so the
/// card and the tab one click away are counting the same files. A folder that
/// is not there counts nothing, which is the honest answer for a proxy with no
/// world or a Paper server with no mods folder.
///
/// Costs four directory reads, and a fifth of `server.properties` for the
/// world the datapacks live in. Nothing is opened: this is a count of files,
/// not a listing of them.
pub async fn content_count(paths: &Paths, id: &str) -> usize {
    use crate::instance::content::{count_in, ContentKind};

    let mut total = 0;
    for kind in [
        ContentKind::Plugin,
        ContentKind::Mod,
        ContentKind::ClientMod,
        ContentKind::DataPack,
    ] {
        if let Ok(dir) = content_dir(paths, id, kind).await {
            total += count_in(&dir, kind).await;
        }
    }
    total
}

/// Where a modpack's or plan's mod goes when a server is built from it.
///
/// Half of a big pack exists to make the game look better, and none of that
/// runs on a server. It is still part of what the pack is to a player, so it is
/// kept for them in Client mods rather than left out.
pub(crate) fn folder_for(
    project: &crate::providers::Project,
) -> crate::instance::content::ContentKind {
    use crate::instance::content::ContentKind;
    if project.runs_on_a_server() {
        ContentKind::Mod
    } else {
        ContentKind::ClientMod
    }
}

/// Install one mod into a server, into whichever folder [`folder_for`] gives it.
///
/// No dependency walk. A pack already lists its whole closure, so chasing each
/// mod's dependencies would re-resolve what is about to be installed anyway, at
/// the cost of a network round trip per mod. A plan does not list one, so a
/// server built from it goes through [`add_missing`] once its mods are in.
///
/// `picked` is the version somebody chose for this mod in a plan; without one
/// it is the newest for this loader and Minecraft version.
#[allow(clippy::too_many_arguments)] // one mod's coordinates, travelling together
pub(crate) async fn install_one(
    client: &reqwest::Client,
    paths: &Paths,
    server: &mut Server,
    provider: &str,
    project_id: &str,
    picked: Option<&str>,
    loader: &str,
    game_version: &str,
    curseforge_key: Option<&str>,
    fallback: crate::install::blocked::Fallback<'_>,
) -> Result<String> {
    use crate::providers::{self, Provider};

    let provider = Provider::parse(provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let project = providers::project(client, provider, project_id, curseforge_key).await?;
    let kind = folder_for(&project);

    let versions = match picked {
        Some(id) => {
            vec![providers::version(client, provider, project_id, id, curseforge_key).await?]
        }
        None => {
            providers::versions(
                client,
                provider,
                project_id,
                Some(game_version),
                Some(loader),
                curseforge_key,
            )
            .await?
        }
    };
    let best = crate::install::content::pick_best(&versions)
        .ok_or_else(|| Error::msg(format!("no build for {loader} {game_version}")))?;

    crate::install::content::install_into(
        client,
        &content_dir(paths, &server.id, kind).await?,
        &mut server.content,
        best,
        kind,
        &project.name,
        project.icon_url.clone(),
        Some(project.slug.clone()),
        false,
        project.listed_side(),
        fallback,
    )
    .await
}

/// The folder of `kind` and, for Client mods, the one a player's game loads with
/// it. The server itself loads Mods alone.
async fn mod_folders(paths: &Paths, id: &str, kind: crate::instance::content::ContentKind) -> Result<(std::path::PathBuf, Option<std::path::PathBuf>)> {
    let beside = match kind {
        crate::instance::content::ContentKind::ClientMod => Some(content_dir(paths, id, crate::instance::content::ContentKind::Mod).await?),
        _ => None,
    };
    Ok((content_dir(paths, id, kind).await?, beside))
}

/// What this server's mods need and it does not have.
pub async fn missing_mods(
    paths: &Paths,
    server: &Server,
    jars: &crate::instance::jar::MetaCache,
) -> Result<Vec<crate::install::content::Missing>> {
    let mut missing = Vec::new();
    let Some(loader) = server.kind.mod_loader() else {
        return Ok(missing);
    };
    for kind in [crate::instance::content::ContentKind::Mod, crate::instance::content::ContentKind::ClientMod] {
        let (dir, beside) = mod_folders(paths, &server.id, kind).await?;
        missing.extend(
            crate::install::content::missing_in(&dir, beside.as_deref(), loader, jars).await?,
        );
    }
    Ok(missing)
}

/// Install what this server's mods need and it does not have.
///
/// Mods before Client mods, so that a library both want goes where the server
/// loads it, which is where players get it from as well.
pub async fn add_missing(
    client: &reqwest::Client,
    paths: &Paths,
    server: &mut Server,
    curseforge_key: Option<&str>,
    jars: &crate::instance::jar::MetaCache,
    progress: &crate::net::Progress,
) -> Result<crate::install::content::InstallReport> {
    let loader = server
        .kind
        .mod_loader()
        .ok_or_else(|| Error::msg("this server does not run mods"))?;
    let game_version = server.mc_version.clone();
    let mut report: Option<crate::install::content::InstallReport> = None;
    for kind in [crate::instance::content::ContentKind::Mod, crate::instance::content::ContentKind::ClientMod] {
        let (dir, beside) = mod_folders(paths, &server.id, kind).await?;
        let more = crate::install::content::add_missing(
            client,
            &dir,
            beside.as_deref(),
            &mut server.content,
            kind,
            &game_version,
            loader,
            curseforge_key,
            jars,
            progress,
        )
        .await?;
        match &mut report {
            Some(report) => {
                report.installed.extend(more.installed);
                report.skipped.extend(more.skipped);
            }
            None => report = Some(more),
        }
    }
    Ok(report.expect("the loop above runs twice"))
}

/// Move one mod between Mods and Client mods, turned off or not.
///
/// The file keeps its name, `.disabled` included, so it arrives in the state it
/// left, and its record moves with it, so it is still tracked for updates and
/// still travels as a reference. Refused, with nothing changed, when the other
/// folder already has that mod, on or off, under the same name or as the same
/// project under another.
pub async fn move_mod(
    paths: &Paths,
    server: &mut Server,
    file: &str,
    to_client: bool,
) -> Result<()> {
    use crate::instance::content::{disabled_name, is_content_file, strip_disabled, ContentKind};

    let rel = std::path::Path::new(file);
    if !crate::paths::is_one_name(rel) || !is_content_file(file, ContentKind::Mod) {
        return Err(Error::msg("invalid filename"));
    }
    let (from, to) = if to_client {
        (ContentKind::Mod, ContentKind::ClientMod)
    } else {
        (ContentKind::ClientMod, ContentKind::Mod)
    };
    let from_dir = content_dir(paths, &server.id, from).await?;
    let to_dir = content_dir(paths, &server.id, to).await?;

    // The other folder may have this mod under its name, or under another
    // name as the same project, such as a library a mod there brought in at a
    // newer version. Either way the loader, or a player's game, would find the
    // mod twice. Only a file on disk counts, since a record can outlive it.
    let base = strip_disabled(file).0.to_string();
    let project = server
        .content
        .iter()
        .find(|r| r.kind == from && r.file_name == base)
        .filter(|r| !r.provider.is_empty() && !r.project_id.is_empty());
    let mut taken = vec![base.clone()];
    taken.extend(
        server
            .content
            .iter()
            .filter(|r| {
                r.kind == to
                    && project
                        .is_some_and(|p| r.provider == p.provider && r.project_id == p.project_id)
            })
            .map(|r| r.file_name.clone()),
    );
    for name in taken {
        let disabled = disabled_name(&name);
        for on_disk in [&name, &disabled] {
            if tokio::fs::symlink_metadata(to_dir.join(on_disk))
                .await
                .is_ok()
            {
                return Err(Error::msg(format!(
                    "{name} is already in {}",
                    if to_client { "Client mods" } else { "Mods" }
                )));
            }
        }
    }

    tokio::fs::create_dir_all(&to_dir).await?;
    tokio::fs::rename(from_dir.join(file), to_dir.join(file)).await?;

    // A record of the destination's kind under this name belongs to no file,
    // since the folder had none, and would otherwise sit beside the one moving.
    server
        .content
        .retain(|r| !(r.kind == to && r.file_name == base));
    for record in &mut server.content {
        if record.kind == from && record.file_name == base {
            record.kind = to;
        }
    }
    held_back::renamed(&from_dir.join(file), &to_dir.join(file)).await
}

/// Say which side one of this server's mods belongs on, or go back to being
/// told.
///
/// Overrules the jar and the platform's listing both, because it is the one
/// answer somebody gave on purpose — see [`crate::instance::content::side_of`]
/// for the order. Nothing on disk moves: what changes is what the pack tells
/// players about this mod, and what the Content tab says about it.
///
/// Only `mods/`. A mod in Client mods is a client mod because of the folder it
/// is in, which is the admin's own decision already and one no loader can
/// contradict; the way to say a client mod belongs on the server is to move it.
///
/// A jar added by hand has no record to keep the answer on, so one is made
/// holding nothing else. It is not the shape the removed "don't share" lock
/// left behind — [`left_by_dont_share`] drops those and keeps this, because
/// this one still says something.
pub async fn set_mod_side(
    paths: &Paths,
    server: &mut Server,
    file: &str,
    side: Option<crate::instance::jar::Side>,
) -> Result<()> {
    use crate::instance::content::ContentKind;

    let base = a_mod_to_choose_about(paths, server, ContentKind::Mod, file).await?;
    if let Some(record) = server
        .content
        .iter_mut()
        .find(|r| r.kind == ContentKind::Mod && r.file_name == base)
    {
        record.chosen_side = side;
        return Ok(());
    }
    // Nothing said, and nothing to say it on: there is no choice to write.
    let Some(side) = side else {
        return Ok(());
    };
    server.content.push(crate::instance::content::ContentRecord {
        chosen_side: Some(side),
        ..a_choice_about(base, ContentKind::Mod)
    });
    Ok(())
}

/// Keep one of this server's mods off every pack it writes, or stop keeping it.
///
/// The file stays where it is and the server goes on loading it; what changes
/// is that no pack carries it — not its bytes, not a reference to it, not an
/// index entry, not a note naming where it came from, and not the revision
/// players check for changes. For the admin's own tooling, and for a jar whose
/// licence forbids passing it on.
///
/// Mods and client mods both, since a client mod is only in a server at all to
/// be sent on, and a licence that forbids that applies to it just the same.
///
/// A jar added by hand has no record to keep the answer on, so one is made
/// holding nothing else — see [`set_mod_side`], which does the same.
pub async fn set_mod_kept(
    paths: &Paths,
    server: &mut Server,
    kind: crate::instance::content::ContentKind,
    file: &str,
    keep: bool,
) -> Result<()> {
    use crate::instance::content::ContentKind;

    if !matches!(kind, ContentKind::Mod | ContentKind::ClientMod) {
        return Err(Error::msg(
            "only a mod can be kept on this server — a pack carries nothing else",
        ));
    }
    let base = a_mod_to_choose_about(paths, server, kind, file).await?;
    if let Some(record) = server
        .content
        .iter_mut()
        .find(|r| r.kind == kind && r.file_name == base)
    {
        record.keep_on_server = keep;
        return Ok(());
    }
    if !keep {
        return Ok(());
    }
    server.content.push(crate::instance::content::ContentRecord {
        keep_on_server: true,
        ..a_choice_about(base, kind)
    });
    Ok(())
}

/// Check that a file names a mod this server has, and give back the name its
/// record is keyed by.
///
/// Shared by the two things an admin can say about a file rather than about the
/// project it came from. Both have to work for a jar added by hand, and both
/// have to refuse a name that is not one of this server's files: a choice
/// recorded for a file that is not there is a record no file answers to, and
/// now one that a load keeps.
async fn a_mod_to_choose_about(
    paths: &Paths,
    server: &Server,
    kind: crate::instance::content::ContentKind,
    file: &str,
) -> Result<String> {
    use crate::instance::content::{disabled_name, is_content_file, strip_disabled};

    let rel = std::path::Path::new(file);
    if !crate::paths::is_one_name(rel) || !is_content_file(file, kind) {
        return Err(Error::msg("invalid filename"));
    }
    // Keyed on the enabled name, as every record is, while the file itself may
    // be on disk under either.
    let base = strip_disabled(file).0.to_string();
    let dir = content_dir(paths, &server.id, kind).await?;
    for name in [base.clone(), disabled_name(&base)] {
        if tokio::fs::symlink_metadata(dir.join(name)).await.is_ok() {
            return Ok(base);
        }
    }
    Err(Error::msg(format!(
        "{base} is not in this server's {} folder",
        kind.folder()
    )))
}

/// A record holding nothing but a choice somebody made about one file.
///
/// No provenance at all, which is the truth about a jar added by hand: it is
/// still untracked, it is still offered for identification, and identifying it
/// later fills these in around the choice rather than replacing it.
fn a_choice_about(
    file_name: String,
    kind: crate::instance::content::ContentKind,
) -> crate::instance::content::ContentRecord {
    crate::instance::content::ContentRecord {
        file_name,
        kind,
        provider: String::new(),
        project_id: String::new(),
        version_id: String::new(),
        name: String::new(),
        version_number: String::new(),
        slug: None,
        icon_url: None,
        dependency: false,
        origin: Default::default(),
        requires: None,
        side: None,
        chosen_side: None,
        keep_on_server: false,
        server_off: false,
        ignore_game_version: false,
        provider_file_name: None,
    }
}

/// One of this server's mods that only the platform's listing calls
/// client-side.
#[derive(Debug, Clone, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ListedClientOnly {
    /// The file as it sits in `mods/`, `.disabled` and all — what [`move_mod`]
    /// and [`set_mod_side`] take.
    pub file: String,
    /// What to call it to a person.
    pub name: String,
}

/// The mods in `mods/` that look like they are only for players, on nothing
/// but the platform's word.
///
/// What an admin is offered, never what is done for them: a listing is an
/// author's tick-box, and a mod moved out of a server on its word alone would
/// simply be missing there. Starting the server moves the ones whose *own jars*
/// declare it ([`move_client_only_mods`]) and deliberately leaves these.
///
/// A mod is here only while the listing is the whole of the evidence, which
/// [`crate::instance::content::side_of`] already works out: its answer names
/// the listing as the source exactly when neither the admin nor the jar
/// answered. So a jar that declares itself, and one the admin has since said
/// anything about — including by declining this very offer — is not offered,
/// and is not offered again on the next start.
pub async fn listed_client_only(
    paths: &Paths,
    server: &Server,
    jars: &crate::instance::jar::MetaCache,
) -> Result<Vec<ListedClientOnly>> {
    use crate::instance::content::{ContentKind, SideSource};
    use crate::instance::jar::Side;

    if !server.takes_mods() {
        return Ok(Vec::new());
    }
    let dir = content_dir(paths, &server.id, ContentKind::Mod).await?;
    let items =
        crate::instance::content::list_in(&dir, &server.content, ContentKind::Mod, jars).await?;
    Ok(items
        .into_iter()
        .filter(|item| {
            item.sided
                .is_some_and(|s| s.side == Side::Client && s.said_by == SideSource::Listing)
        })
        .map(|item| ListedClientOnly {
            file: item.file_name,
            name: item.name,
        })
        .collect())
}

/// Move every mod in Mods whose own jar says it only runs in a player's game
/// into Client mods, and name the files moved.
///
/// Run as a server starts, before its process exists, so the server never
/// loads a renderer or a minimap — at best dead weight, at worst a crash on
/// boot — while its players still get it with the pack.
///
/// Only the jar's own declaration counts. Modrinth's listing is an author's
/// tick-box and can be wrong, and a mod taken out of a server on its word would
/// simply be missing there; those are badged in the Content tab for the admin
/// to move. A move [`move_mod`] refuses — Client mods already has that mod —
/// is skipped, and the rest still move. A `mods/` or `client-mods/` that is a
/// link is somewhere else, perhaps shared with other servers, and nothing is
/// moved out of or into it: a pack sends nothing from a linked folder, so a mod
/// moved into one would stop reaching players.
pub async fn move_client_only_mods(paths: &Paths, server: &mut Server) -> Vec<String> {
    use crate::instance::content::{is_content_file, ContentKind};
    use crate::instance::jar::Side;

    if !server.takes_mods() {
        return Vec::new();
    }
    let (Ok(dir), Ok(client_dir)) = (
        content_dir(paths, &server.id, ContentKind::Mod).await,
        content_dir(paths, &server.id, ContentKind::ClientMod).await,
    ) else {
        return Vec::new();
    };
    let client_only = tokio::task::spawn_blocking(move || {
        if !std::fs::symlink_metadata(&dir).is_ok_and(|meta| meta.is_dir()) {
            return Vec::new();
        }
        // Missing is fine, since the first move makes it.
        match std::fs::symlink_metadata(&client_dir) {
            Ok(meta) if meta.is_dir() => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            _ => return Vec::new(),
        }
        let Ok(entries) = std::fs::read_dir(&dir) else {
            return Vec::new();
        };
        let mut names: Vec<String> = entries
            .flatten()
            // The entry's own type, so what a link points at is never read.
            .filter(|entry| entry.file_type().is_ok_and(|t| t.is_file()))
            .map(|entry| entry.file_name().to_string_lossy().to_string())
            .filter(|name| is_content_file(name, ContentKind::Mod))
            .filter(|name| {
                crate::instance::jar::read(&dir.join(name)).and_then(|meta| meta.side)
                    == Some(Side::Client)
            })
            .collect();
        names.sort();
        names
    })
    .await
    .unwrap_or_default();

    let mut moved = Vec::new();
    for name in client_only {
        if move_mod(paths, server, &name, true).await.is_ok() {
            moved.push(name);
        }
    }
    moved
}

/// Write `eula.txt`, which Mojang requires before a server will start.
///
/// Only ever called after the user has actually agreed in the UI. Writing it
/// on their behalf unasked would be forging a legal acceptance.
pub async fn accept_eula(paths: &Paths, server: &mut Server) -> Result<()> {
    let run = paths.server_run(&server.id);
    tokio::fs::create_dir_all(&run).await?;
    tokio::fs::write(
        run.join("eula.txt"),
        "# Accepted through Geode.\n\
         # https://aka.ms/MinecraftEULA\n\
         eula=true\n",
    )
    .await?;
    server.eula_accepted = true;
    server.save(paths).await
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::instance::jar::tests::fabric_jar;
    use crate::paths::Scratch;

    #[test]
    fn every_kind_round_trips_through_its_name() {
        for kind in [
            ServerKind::Vanilla,
            ServerKind::Paper,
            ServerKind::Folia,
            ServerKind::Purpur,
            ServerKind::Spigot,
            ServerKind::Velocity,
            ServerKind::Waterfall,
            ServerKind::Fabric,
            ServerKind::Quilt,
            ServerKind::NeoForge,
            ServerKind::Forge,
            ServerKind::Mohist,
            ServerKind::Arclight,
            ServerKind::Banner,
        ] {
            assert_eq!(ServerKind::parse(kind.as_str()), Some(kind), "{kind:?}");
        }
        assert_eq!(ServerKind::parse("not-a-server"), None);
    }

    #[test]
    fn only_loosening_a_servers_sandbox_needs_a_yes() {
        let kept = ServerSettings::default();
        let off = ServerSettings { allow_unsandboxed: true, ..kept.clone() };
        let more = ServerSettings { memory_mb: 8192, ..off.clone() };

        assert!(kept.needs_a_yes(&off).unwrap().contains("without a sandbox"));
        assert_eq!(off.needs_a_yes(&kept), None);
        assert_eq!(off.needs_a_yes(&more), None);
        let home = ServerSettings { allow_home_network: true, ..kept.clone() };
        assert!(kept.needs_a_yes(&home).unwrap().contains("other devices on your network"));
        assert_eq!(home.needs_a_yes(&kept), None);
        let at = |port: u16| SocketAddr::from(([192, 168, 1, 20], port));
        let one = ServerSettings { home_allowed: vec![at(80)], ..kept.clone() };
        let two = ServerSettings { home_allowed: vec![at(3306), at(80)], ..kept.clone() };
        let asked = one.needs_a_yes(&two).unwrap();
        assert!(asked.contains("192.168.1.20:3306") && !asked.contains(":80"), "{asked}");
        assert_eq!(two.needs_a_yes(&one), None);
        assert_eq!(kept.needs_a_yes(&ServerSettings { memory_mb: 8192, ..kept.clone() }), None);
    }

    #[test]
    fn a_hybrid_takes_both_plugins_and_mods() {
        // The whole reason these exist.
        for kind in [ServerKind::Mohist, ServerKind::Arclight, ServerKind::Banner] {
            assert!(kind.takes_plugins(), "{kind:?}");
            assert!(kind.takes_mods(), "{kind:?}");
            assert!(kind.mod_loader().is_some(), "{kind:?}");
            assert!(!kind.plugin_loaders().is_empty(), "{kind:?}");
        }
    }

    #[test]
    fn paper_takes_plugins_and_fabric_takes_mods_and_neither_takes_both() {
        assert!(ServerKind::Paper.takes_plugins());
        assert!(!ServerKind::Paper.takes_mods());
        assert!(ServerKind::Fabric.takes_mods());
        assert!(!ServerKind::Fabric.takes_plugins());
    }

    #[test]
    fn vanilla_takes_no_content_at_all() {
        assert!(!ServerKind::Vanilla.takes_plugins());
        assert!(!ServerKind::Vanilla.takes_mods());
        assert!(ServerKind::Vanilla.mod_loader().is_none());
        assert!(ServerKind::Vanilla.plugin_loaders().is_empty());
    }

    #[test]
    fn a_paper_server_is_offered_spigot_and_bukkit_plugins_too() {
        // Plugins written for the older APIs still run, and refusing to list
        // them would hide most of what exists.
        assert_eq!(
            ServerKind::Paper.plugin_loaders(),
            &["paper", "spigot", "bukkit"]
        );
        // Most specific first, so a Purpur-only plugin is reachable.
        assert_eq!(ServerKind::Purpur.plugin_loaders()[0], "purpur");
    }

    #[test]
    fn proxies_host_no_world_and_sign_no_eula() {
        for kind in [ServerKind::Velocity, ServerKind::Waterfall] {
            assert!(kind.is_proxy(), "{kind:?}");
            assert!(!kind.needs_eula(), "{kind:?}");
            assert!(kind.takes_plugins(), "{kind:?}");
            assert!(!kind.takes_mods(), "{kind:?}");
        }
        assert!(ServerKind::Paper.needs_eula());
        assert!(!ServerKind::Paper.is_proxy());
    }

    fn installed(
        slug: &str,
        kind: crate::instance::content::ContentKind,
    ) -> crate::instance::content::ContentRecord {
        crate::instance::content::ContentRecord {
            file_name: format!("{slug}.jar"),
            kind,
            provider: "modrinth".into(),
            project_id: "MLYQ9VGP".into(),
            version_id: "abc".into(),
            name: slug.into(),
            version_number: "1.0.0".into(),
            slug: Some(slug.into()),
            icon_url: None,
            dependency: false,
            origin: Default::default(),
            requires: None,
            side: None,
            chosen_side: None,
            keep_on_server: false,
            server_off: false,
            ignore_game_version: false,
            provider_file_name: None,
        }
    }

    #[test]
    fn a_fabric_server_takes_plugins_once_cardboard_is_installed() {
        use crate::instance::content::ContentKind;

        let mut server = Server::new("Test".into(), ServerKind::Fabric, "1.21.1".into());
        assert!(!server.takes_plugins());
        assert!(server.plugin_loaders().is_empty());
        assert!(server.can_add_cardboard());

        server.content.push(installed(CARDBOARD_SLUG, ContentKind::Mod));

        assert!(server.has_cardboard());
        assert!(server.takes_plugins());
        // Bukkit and Spigot, but not Paper: Cardboard does not implement
        // Paper's own extensions, and offering Paper plugins would promise
        // something that does not work.
        assert_eq!(server.plugin_loaders(), vec!["spigot", "bukkit"]);
        // Nothing left to offer once it is there.
        assert!(!server.can_add_cardboard());
        // It changes nothing about mods.
        assert!(server.takes_mods());
    }

    #[test]
    fn datapacks_go_inside_the_world_the_properties_name() {
        // The server reads them from its world folder. A renamed world moves
        // them with it, and anything in the run root is never looked at.
        assert_eq!(level_name(Some("survival")), "survival");
        // Absent, or present but blank, is Minecraft's own default.
        assert_eq!(level_name(None), "world");
        assert_eq!(level_name(Some("   ")), "world");
        assert_eq!(level_name(Some(" hardcore ")), "hardcore");
    }

    /// The name is one a mod, a transferred server or a host's API can set,
    /// and a server takes it as a path. Its Content tab removes and overwrites
    /// files wherever this points, which has to be inside the server.
    #[tokio::test]
    async fn a_world_outside_the_server_is_nowhere_geode_puts_a_datapack() {
        use crate::instance::content::ContentKind;

        let scratch = Scratch::new("server-level-name");
        let paths = scratch.paths.clone();
        let run = paths.server_run("survival");
        std::fs::create_dir_all(run.join("mods")).unwrap();
        std::fs::write(run.join("mods/lithium.jar"), b"").unwrap();
        let named = |name: &str| {
            std::fs::write(run.join("server.properties"), format!("level-name={name}\n")).unwrap()
        };

        for name in ["../../creative/run/world", "/srv/world", "worlds/../../world"] {
            named(name);
            let said = content_dir(&paths, "survival", ContentKind::DataPack)
                .await
                .expect_err(name)
                .to_string();
            assert!(said.contains(name), "{said}");
            // The rest of the server's content has nothing to do with it.
            assert_eq!(content_count(&paths, "survival").await, 1);
        }

        // Minecraft takes more than one folder here, so Geode does.
        named("worlds/survival");
        assert_eq!(
            content_dir(&paths, "survival", ContentKind::DataPack).await.unwrap(),
            run.join("worlds/survival/datapacks")
        );

        // Nor is a name nobody could read taken for `world`, which would be a
        // folder this server never looks in.
        std::fs::remove_file(run.join("server.properties")).unwrap();
        std::fs::create_dir(run.join("server.properties")).unwrap();
        content_dir(&paths, "survival", ContentKind::DataPack)
            .await
            .expect_err("it went to the default world");
    }

    #[test]
    fn a_forge_server_is_installed_even_though_it_has_no_jar() {
        let mut forge = Server::new("F".into(), ServerKind::Forge, "1.20.1".into());
        assert!(!forge.is_installed(), "nothing has been installed yet");

        // What the installer actually leaves: an argument file and no jar.
        forge.launch = installer::LaunchKind::ArgFile(
            "libraries/net/minecraftforge/forge/1.20.1-47.3.0/unix_args.txt".into(),
        );
        assert!(
            forge.is_installed(),
            "a server that launches from an argument file needs no jar, and \
             refusing to start it is the bug this guards"
        );
        assert!(forge.jar.is_empty());

        // The ordinary case still turns on the jar being there.
        let mut paper = Server::new("P".into(), ServerKind::Paper, "1.21.1".into());
        assert!(!paper.is_installed());
        paper.jar = "paper-1.21.1-123.jar".into();
        assert!(paper.is_installed());
    }

    #[test]
    fn cardboard_is_not_offered_where_it_would_do_nothing() {
        // Paper already speaks Bukkit, so adding a reimplementation of it is
        // pointless rather than merely redundant.
        let paper = Server::new("P".into(), ServerKind::Paper, "1.21.1".into());
        assert!(!paper.can_add_cardboard());
        assert!(paper.takes_plugins());
        assert_eq!(paper.plugin_loaders(), vec!["paper", "spigot", "bukkit"]);

        // Vanilla loads no mods at all, so there is nowhere to put it.
        let vanilla = Server::new("V".into(), ServerKind::Vanilla, "1.21.1".into());
        assert!(!vanilla.can_add_cardboard());
        assert!(!vanilla.takes_plugins());
    }

    #[test]
    fn something_merely_named_cardboard_is_not_cardboard() {
        use crate::instance::content::ContentKind;

        let mut server = Server::new("Test".into(), ServerKind::Fabric, "1.21.1".into());
        // The right slug in the wrong folder. A resource pack does not
        // implement the Bukkit API.
        server
            .content
            .push(installed(CARDBOARD_SLUG, ContentKind::ResourcePack));
        assert!(!server.has_cardboard());
        assert!(!server.takes_plugins());
    }

    fn scratch(tag: &str) -> Scratch {
        Scratch::new(&format!("server-{tag}"))
    }

    /// A reader of `server.json` used to be able to open it between the
    /// truncate and the write, find nothing parseable, and conclude the server
    /// was not there — the sharing service then stopped serving a server that
    /// was still shared. Saved over a large file, so a torn read has a wide
    /// window to land in, while another thread reads as fast as it can.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_reader_never_sees_half_a_saved_server() {
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let scratch = scratch("atomic");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Torn".into(), ServerKind::Fabric, "1.21.1".into());
        server.notes = "a".repeat(4 << 20);
        server.save(&paths).await.unwrap();

        let file = paths.server(&server.id).join("server.json");
        let stop = Arc::new(AtomicBool::new(false));
        let reader = std::thread::spawn({
            let stop = stop.clone();
            move || {
                let (mut reads, mut torn) = (0u32, 0u32);
                while !stop.load(Ordering::Relaxed) {
                    let bytes = std::fs::read(&file).expect("server.json went missing");
                    reads += 1;
                    if serde_json::from_slice::<Server>(&bytes).is_err() {
                        torn += 1;
                    }
                }
                (reads, torn)
            }
        });

        for round in 0..40 {
            server.notes = if round % 2 == 0 { "b" } else { "a" }.repeat(4 << 20);
            server.save(&paths).await.unwrap();
        }
        stop.store(true, Ordering::Relaxed);
        let (reads, torn) = reader.join().unwrap();

        assert!(reads > 40, "the reader barely ran ({reads} reads), so this proves nothing");
        assert_eq!(torn, 0, "{torn} of {reads} reads found a half-written server.json");

        // Nothing left behind beside it.
        let left: Vec<String> = std::fs::read_dir(paths.server(&server.id))
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        assert_eq!(left, vec!["server.json".to_string()]);
    }

    fn record(
        file: &str,
        provider: &str,
        project: &str,
    ) -> crate::instance::content::ContentRecord {
        crate::instance::content::ContentRecord {
            file_name: file.into(),
            provider: provider.into(),
            project_id: project.into(),
            ..installed("x", crate::instance::content::ContentKind::Mod)
        }
    }

    /// "Don't share" left a record behind for a jar added by hand, saying
    /// nothing else. Kept, it would stop that jar reading as untracked; every
    /// record that says something more stays.
    #[tokio::test]
    async fn a_record_left_by_dont_share_is_dropped_on_load() {
        use crate::instance::content::Origin;

        let scratch = scratch("left-by-dont-share");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Old".into(), ServerKind::Fabric, "1.21.1".into());
        let bare = |file: &str| crate::instance::content::ContentRecord {
            project_id: String::new(),
            version_id: String::new(),
            ..record(file, "", "")
        };
        server.content = vec![
            bare("hand.jar"),
            crate::instance::content::ContentRecord {
                origin: Origin::Server,
                ..bare("from-server.jar")
            },
            crate::instance::content::ContentRecord {
                dependency: true,
                ..bare("library.jar")
            },
            record("sodium.jar", "modrinth", "SODIUM"),
        ];
        server.save(&paths).await.unwrap();

        let loaded = load(&paths, &server.id).await.unwrap();
        let files: Vec<&str> = loaded
            .content
            .iter()
            .map(|r| r.file_name.as_str())
            .collect();
        assert_eq!(files, vec!["from-server.jar", "library.jar", "sodium.jar"]);
    }

    /// A side the admin set on a jar they added by hand has nowhere to live but
    /// a record of its own, and that record looks from the front exactly like
    /// the ones "don't share" left behind. It is not one: it says something,
    /// and it survives a load — while the jar still reads as untracked, so it
    /// can still be identified.
    #[tokio::test]
    async fn a_side_set_by_hand_on_an_untracked_jar_survives_a_load() {
        use crate::instance::content::{ContentKind, SideSource};
        use crate::instance::jar::Side;

        let scratch = scratch("side-by-hand");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Survival".into(), ServerKind::Fabric, "1.21.1".into());
        let dir = content_dir(&paths, &server.id, ContentKind::Mod).await.unwrap();
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(dir.join("anticheat.jar"), fabric_jar("anticheat", "*"))
            .await
            .unwrap();

        set_mod_side(&paths, &mut server, "anticheat.jar", Some(Side::Server))
            .await
            .unwrap();
        server.save(&paths).await.unwrap();

        let loaded = load(&paths, &server.id).await.unwrap();
        assert_eq!(
            loaded
                .content
                .iter()
                .map(|r| (r.file_name.as_str(), r.chosen_side))
                .collect::<Vec<_>>(),
            vec![("anticheat.jar", Some(Side::Server))],
        );

        let items = crate::instance::content::list_in(
            &dir,
            &loaded.content,
            ContentKind::Mod,
            &crate::instance::jar::MetaCache::new(),
        )
        .await
        .unwrap();
        assert_eq!(
            items[0].sided,
            Some(crate::instance::content::Sided {
                side: Side::Server,
                said_by: SideSource::Admin
            }),
            "the jar declares both sides; the admin said otherwise"
        );
        assert!(
            items[0].from_disk,
            "a choice is not provenance — the jar is still untracked"
        );
    }

    /// Handing the question back leaves no record behind for a jar that had
    /// none, and a choice is only ever recorded for a mod this server has.
    #[tokio::test]
    async fn a_side_can_be_handed_back_and_is_refused_for_a_mod_that_is_not_there() {
        use crate::instance::content::ContentKind;
        use crate::instance::jar::Side;

        let scratch = scratch("side-cleared");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Survival".into(), ServerKind::Fabric, "1.21.1".into());
        let dir = content_dir(&paths, &server.id, ContentKind::Mod).await.unwrap();
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(dir.join("spark.jar.disabled"), b"off but installed")
            .await
            .unwrap();

        // Named as it sits on disk, turned off, and recorded under the enabled
        // name every record is keyed by.
        set_mod_side(&paths, &mut server, "spark.jar.disabled", Some(Side::Both))
            .await
            .unwrap();
        assert_eq!(server.content.len(), 1);
        assert_eq!(server.content[0].file_name, "spark.jar");

        set_mod_side(&paths, &mut server, "spark.jar", None)
            .await
            .unwrap();
        assert_eq!(server.content[0].chosen_side, None);

        let error = set_mod_side(&paths, &mut server, "ghost.jar", Some(Side::Server))
            .await
            .expect_err("a mod that is not installed has no side to set");
        assert!(
            error.to_string().contains("is not in this server's mods"),
            "{error}"
        );
        assert_eq!(server.content.len(), 1, "nothing was recorded for it");

        set_mod_side(&paths, &mut server, "../escape.jar", Some(Side::Server))
            .await
            .expect_err("a path is not a file name");
        set_mod_side(&paths, &mut server, "notes.txt", Some(Side::Server))
            .await
            .expect_err("only a jar is a mod");
        assert!(server.content.iter().all(|r| r.kind == ContentKind::Mod));
    }

    /// What the offer holds, and what it leaves out. Only a mod the platform
    /// calls client-side while its own jar says nothing: one whose jar
    /// declares it is moved by starting the server instead, one listed for
    /// both sides is not a candidate at all, and one nothing has sided is not
    /// guessed at. Nothing moves from asking, and a jar the admin keeps where
    /// it is drops out of the offer rather than coming back on every start.
    #[tokio::test]
    async fn only_a_mod_the_listing_alone_calls_client_only_is_offered() {
        use crate::instance::content::ContentKind;
        use crate::instance::jar::{MetaCache, Side};

        let scratch = scratch("offer-client-only");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Survival".into(), ServerKind::Fabric, "1.21.1".into());
        let dir = content_dir(&paths, &server.id, ContentKind::Mod).await.unwrap();
        tokio::fs::create_dir_all(&dir).await.unwrap();
        for (file, environment) in [
            ("zoom.jar", "*"),
            ("sodium.jar", "client"),
            ("create.jar", "*"),
            ("mystery.jar", "*"),
        ] {
            tokio::fs::write(
                dir.join(file),
                fabric_jar(file.trim_end_matches(".jar"), environment),
            )
            .await
            .unwrap();
        }
        let listed = |file: &str, side: Option<Side>| crate::instance::content::ContentRecord {
            side,
            ..record(file, "modrinth", file)
        };
        server.content = vec![
            listed("zoom.jar", Some(Side::Client)),
            listed("sodium.jar", Some(Side::Client)),
            listed("create.jar", Some(Side::Both)),
        ];

        let offered = |server: &Server| {
            let paths = paths.clone();
            let server = server.clone();
            async move {
                listed_client_only(&paths, &server, &MetaCache::new())
                    .await
                    .unwrap()
                    .into_iter()
                    .map(|mod_| mod_.file)
                    .collect::<Vec<_>>()
            }
        };
        assert_eq!(offered(&server).await, vec!["zoom.jar".to_string()]);

        // Asking moved nothing.
        let mut left: Vec<String> = std::fs::read_dir(&dir)
            .unwrap()
            .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
            .collect();
        left.sort();
        assert_eq!(
            left,
            vec!["create.jar", "mystery.jar", "sodium.jar", "zoom.jar"]
        );

        // Declining is the admin answering, and the answer is what retires the
        // offer: not a flag of its own, so nothing else can disagree with it.
        set_mod_side(&paths, &mut server, "zoom.jar", Some(Side::Both))
            .await
            .unwrap();
        assert!(offered(&server).await.is_empty());
    }

    /// A backup or a Java download loaded this server minutes before the admin
    /// held a jar back. Its late save writes the copy it loaded, and putting
    /// that jar back into the pack is the one mistake here that cannot be
    /// undone: it goes to whoever downloads next.
    #[tokio::test]
    async fn a_late_save_does_not_undo_keeping_a_mod_here() {
        use crate::instance::content::ContentKind;

        let scratch = scratch("late-save-kept");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Survival".into(), ServerKind::Fabric, "1.21.1".into());
        server.content = vec![record("spark.jar", "modrinth", "SPARK")];
        let dir = content_dir(&paths, &server.id, ContentKind::Mod).await.unwrap();
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(dir.join("spark.jar"), b"the admin's own build")
            .await
            .unwrap();
        server.save(&paths).await.unwrap();

        // The long job's copy, loaded before the press.
        let mut waiting = load(&paths, &server.id).await.unwrap();

        let mut admin = load(&paths, &server.id).await.unwrap();
        set_mod_kept(&paths, &mut admin, ContentKind::Mod, "spark.jar", true)
            .await
            .unwrap();
        admin.save(&paths).await.unwrap();

        waiting.last_started = Some(7);
        waiting.save_if_present(&paths).await.unwrap();

        let after = load(&paths, &server.id).await.unwrap();
        assert!(
            after.content.iter().all(|r| r.keep_on_server),
            "the late save put a held-back jar back in the pack: {:?}",
            after.content
        );
        assert_eq!(after.last_started, Some(7), "the job still saved its work");
    }

    /// The same window, with the long job that makes the press hardest to
    /// keep: by the time an update has downloaded, the record the admin
    /// pressed Keep on is gone and the mod is recorded under the new build's
    /// name. An answer about a mod has to follow the mod, or the next player
    /// download carries a jar the admin took out of the pack.
    #[tokio::test]
    async fn a_late_update_keeps_a_mod_held_back_under_its_new_name() {
        use crate::instance::content::ContentKind;

        let scratch = scratch("late-update-kept");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Survival".into(), ServerKind::Fabric, "1.21.1".into());
        server.content = vec![record("spark-1.jar", "modrinth", "SPARK")];
        let dir = content_dir(&paths, &server.id, ContentKind::Mod).await.unwrap();
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(dir.join("spark-1.jar"), b"the admin's own build")
            .await
            .unwrap();
        server.save(&paths).await.unwrap();

        // The update's copy, loaded before the press.
        let mut updating = load(&paths, &server.id).await.unwrap();

        let mut admin = load(&paths, &server.id).await.unwrap();
        set_mod_kept(&paths, &mut admin, ContentKind::Mod, "spark-1.jar", true)
            .await
            .unwrap();
        admin.save(&paths).await.unwrap();

        // What the install leaves behind: the old record dropped, the new
        // build recorded with the hold as this stale copy knew it.
        updating.content.retain(|r| r.file_name != "spark-1.jar");
        updating
            .content
            .push(record("spark-2.jar", "modrinth", "SPARK"));
        updating.save_if_present(&paths).await.unwrap();

        let after = load(&paths, &server.id).await.unwrap();
        assert_eq!(
            after
                .content
                .iter()
                .map(|r| (r.file_name.as_str(), r.keep_on_server))
                .collect::<Vec<_>>(),
            vec![("spark-2.jar", true)],
            "the update carried the hold off with the build it replaced"
        );
    }

    /// An install with dependencies downloads for a minute while the admin
    /// fixes a wrong side on another mod. Its late save must not hand that
    /// question back to the listing that had it wrong, which would tell every
    /// player the mod is client-only on that listing's word.
    #[tokio::test]
    async fn a_late_save_does_not_undo_a_side_the_admin_set() {
        use crate::instance::content::ContentKind;
        use crate::instance::jar::Side;

        let scratch = scratch("late-save-side");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Survival".into(), ServerKind::Fabric, "1.21.1".into());
        server.content = vec![record("spark.jar", "modrinth", "SPARK")];
        let dir = content_dir(&paths, &server.id, ContentKind::Mod).await.unwrap();
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(dir.join("spark.jar"), b"a profiler, listed client-only")
            .await
            .unwrap();
        server.save(&paths).await.unwrap();

        // The install's copy, loaded before the admin answered.
        let mut installing = load(&paths, &server.id).await.unwrap();

        let mut admin = load(&paths, &server.id).await.unwrap();
        set_mod_side(&paths, &mut admin, "spark.jar", Some(Side::Server))
            .await
            .unwrap();
        admin.save(&paths).await.unwrap();

        // The walk finished: a mod of its own recorded, and this copy saved.
        installing
            .content
            .push(record("lithium.jar", "modrinth", "LITHIUM"));
        installing.save_if_present(&paths).await.unwrap();

        let after = load(&paths, &server.id).await.unwrap();
        let side = |file: &str| {
            after
                .content
                .iter()
                .find(|r| r.file_name == file)
                .map(|r| r.chosen_side)
        };
        assert_eq!(
            side("spark.jar"),
            Some(Some(Side::Server)),
            "the late save handed the side back to the listing: {:?}",
            after.content
        );
        assert_eq!(
            side("lithium.jar"),
            Some(None),
            "the install still saved its own work"
        );
    }

    /// The id a webview sends is what is deleted, so one naming the folder the
    /// servers are kept in would take all of them, with their backups.
    #[tokio::test]
    async fn a_delete_cannot_be_pointed_at_the_servers_folder_itself() {
        let scratch = Scratch::new("server-delete-escape");
        let paths = scratch.paths.clone();
        let world = paths.server_run("survival").join("world");
        tokio::fs::create_dir_all(&world).await.unwrap();

        for id in [".", "./", "..", "survival/..", ""] {
            let refused = delete(&paths, id).await.expect_err("an id that is not one name");
            assert!(
                refused.to_string().contains("not a name Geode can keep files under"),
                "{id}: {refused}"
            );
        }
        assert!(world.exists(), "every server went with it");
    }

    /// Deleted while the job ran. Writing the copy back would bring the
    /// server back from nothing.
    #[tokio::test]
    async fn a_late_save_does_not_bring_back_a_deleted_server() {
        let scratch = scratch("late-save-deleted");
        let paths = scratch.paths.clone();
        let server = Server::new("Gone".into(), ServerKind::Fabric, "1.21.1".into());
        server.save(&paths).await.unwrap();

        let mut job = load(&paths, &server.id).await.unwrap();
        delete(&paths, &server.id).await.unwrap();

        job.save_if_present(&paths).await.unwrap_err();
        assert!(!paths.server(&server.id).exists(), "the deleted server was written again");
    }

    /// Deleted while the job ran, and another server put under the same id
    /// since: made here under the old name, or moved here from another machine.
    /// The job knew the old one, and its save would be a mix of the two.
    #[tokio::test]
    async fn a_late_save_leaves_another_server_under_the_same_id_alone() {
        let scratch = scratch("late-save-another");
        let paths = scratch.paths.clone();
        let mut old = Server::new("Survival".into(), ServerKind::Spigot, "1.21.1".into());
        old.created_at = 1;
        old.save(&paths).await.unwrap();
        let mut job = load(&paths, "survival").await.unwrap();
        delete(&paths, "survival").await.unwrap();

        let mut arrived = Server::new("Survival".into(), ServerKind::Fabric, "1.20.1".into());
        arrived.created_at = 2;
        arrived.jar = "fabric.jar".into();
        arrived.save(&paths).await.unwrap();

        job.jar = "spigot-1.21.1.jar".into();
        job.save_if_present(&paths).await.unwrap_err();
        let after = load(&paths, "survival").await.unwrap();
        assert_eq!((after.jar.as_str(), after.kind), ("fabric.jar", ServerKind::Fabric));
    }

    /// Two installs clicked one after the other, or a start waiting on a Java
    /// download while an install finishes. Whichever saves last must not take
    /// the other's record with it, or that mod reads as untracked — and one
    /// from CurseForge goes to players as a copy.
    #[tokio::test]
    async fn a_late_save_keeps_what_another_job_saved_while_it_waited() {
        let scratch = scratch("keep-other-job");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Overlap".into(), ServerKind::Fabric, "1.21.1".into());
        server.content = vec![
            record("sodium.jar", "modrinth", "SODIUM"),
            record("old.jar", "modrinth", "OLD"),
        ];
        server.save(&paths).await.unwrap();

        let mut waiting = load(&paths, &server.id).await.unwrap();

        let mut other = load(&paths, &server.id).await.unwrap();
        other
            .content
            .push(record("create-cf.jar", "curseforge", "328085"));
        other.save_if_present(&paths).await.unwrap();

        // The waiting job removes a mod it started with, adds its own, and
        // saves last.
        waiting.content.retain(|r| r.file_name != "old.jar");
        waiting
            .content
            .push(record("lithium.jar", "modrinth", "LITHIUM"));
        waiting.last_started = Some(7);
        waiting.save_if_present(&paths).await.unwrap();

        let after = load(&paths, &server.id).await.unwrap();
        let files = |server: &Server| {
            let mut files: Vec<String> =
                server.content.iter().map(|r| r.file_name.clone()).collect();
            files.sort();
            files
        };
        assert_eq!(
            files(&after),
            vec!["create-cf.jar", "lithium.jar", "sodium.jar"],
            "a record was lost, or a removal undone"
        );
        assert_eq!(after.last_started, Some(7));

        // The same copy goes on to remove the mod installed meanwhile, and
        // saves again. What it saved the first time is now what it started
        // from, so that removal is its own, and stays.
        waiting.content.retain(|r| r.file_name != "create-cf.jar");
        waiting.save_if_present(&paths).await.unwrap();
        let again = load(&paths, &server.id).await.unwrap();
        assert_eq!(
            files(&again),
            vec!["lithium.jar", "sodium.jar"],
            "a removal on a second save was undone"
        );
    }

    /// What a server card's "N items" is counting: the four folders the
    /// server's own Content tab shows, not `content`.
    ///
    /// The instance side has the same test for the same reason — a card read
    /// 53 for a folder of 57 jars — and the server card used to be the version
    /// that still counted records. A jar dropped into `run/mods/` by hand has
    /// no record and is still a file the server holds; a record whose file was
    /// deleted outside Geode is not. Datapacks are counted inside the world
    /// `server.properties` names, which is the one folder whose place is not
    /// fixed.
    #[tokio::test]
    async fn the_server_card_counts_the_folders_and_not_the_records() {
        let scratch = scratch("content-count");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Counter".into(), ServerKind::Paper, "1.21.1".into());
        let run = paths.server_run(&server.id);

        for (folder, names) in [
            // Two with records, one dropped in by hand, one turned off.
            ("plugins", &["essentials.jar", "handdropped.jar"][..]),
            ("mods", &["sodium.jar", "iris.jar.disabled"][..]),
            ("client-mods", &["minimap.jar"][..]),
        ] {
            tokio::fs::create_dir_all(run.join(folder)).await.unwrap();
            for name in names {
                tokio::fs::write(run.join(folder).join(name), b"x")
                    .await
                    .unwrap();
            }
        }
        // Not content: neither is counted, in a folder that holds both.
        tokio::fs::write(run.join("mods/README.txt"), b"x")
            .await
            .unwrap();
        tokio::fs::create_dir_all(run.join("mods/.index")).await.unwrap();

        // Inside the world, which is where a server reads them from, and the
        // world is whatever `server.properties` calls it.
        tokio::fs::write(run.join("server.properties"), b"level-name=earth\n")
            .await
            .unwrap();
        tokio::fs::create_dir_all(run.join("earth/datapacks"))
            .await
            .unwrap();
        tokio::fs::write(run.join("earth/datapacks/vanilla-tweaks.zip"), b"x")
            .await
            .unwrap();
        // A datapack in the folder a server never reads is not installed.
        tokio::fs::create_dir_all(run.join("datapacks")).await.unwrap();
        tokio::fs::write(run.join("datapacks/stray.zip"), b"x")
            .await
            .unwrap();

        server.content = vec![
            record("essentials.jar", "modrinth", "A"),
            record("sodium.jar", "modrinth", "B"),
            // Its file was deleted outside Geode; the record stayed.
            record("gone.jar", "modrinth", "C"),
        ];

        let held = content_count(&paths, &server.id).await;
        assert_eq!(held, 6, "every file in the four folders, and only those");
        // The shape the instance side was fixed for, so this is not passing by
        // the two numbers happening to agree.
        assert_ne!(
            server.content.len(),
            held,
            "the records and the folders must differ here or this test proves nothing"
        );
    }

    /// A Modrinth project with the given server-side listing.
    fn listed(server_side: Option<&str>) -> crate::providers::Project {
        serde_json::from_value(serde_json::json!({
            "provider": "modrinth", "id": "P", "slug": "p", "name": "P",
            "summary": "", "downloads": 0, "follows": 0, "author": "",
            "kind": "mod", "pageUrl": "", "clientSide": "required",
            "serverSide": server_side,
        }))
        .unwrap()
    }

    /// Building a server from a pack keeps the pack's client-only mods for
    /// players instead of leaving them out, and anything that may run on a
    /// server — including a platform that says nothing — goes where it loads.
    #[test]
    fn a_pack_mod_no_server_runs_is_kept_for_players() {
        use crate::instance::content::ContentKind;

        assert_eq!(
            folder_for(&listed(Some("unsupported"))),
            ContentKind::ClientMod
        );
        for server_side in [Some("required"), Some("optional"), None] {
            assert_eq!(
                folder_for(&listed(server_side)),
                ContentKind::Mod,
                "{server_side:?}"
            );
        }
    }

    /// A move takes the mod's record and its on or off state with it, and
    /// refuses to land on a mod the other folder already has, or to reach
    /// outside the folder.
    #[tokio::test]
    async fn moving_a_mod_between_folders_takes_its_record_and_its_state() {
        use crate::instance::content::ContentKind;

        let scratch = scratch("move-mod");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Mover".into(), ServerKind::Fabric, "1.21.1".into());
        let run = paths.server_run(&server.id);
        tokio::fs::create_dir_all(run.join("mods")).await.unwrap();
        tokio::fs::write(run.join("mods/x.jar.disabled"), b"x")
            .await
            .unwrap();
        server.content = vec![record("x.jar", "modrinth", "X")];

        move_mod(&paths, &mut server, "x.jar.disabled", true)
            .await
            .unwrap();
        assert!(run.join("client-mods/x.jar.disabled").is_file());
        assert!(!run.join("mods/x.jar.disabled").exists());
        assert_eq!(server.content.len(), 1);
        assert_eq!(server.content[0].kind, ContentKind::ClientMod);

        // Mods has an x.jar of its own now, so moving the other one back would
        // put two copies of the mod side by side.
        tokio::fs::write(run.join("mods/x.jar"), b"another")
            .await
            .unwrap();
        let err = move_mod(&paths, &mut server, "x.jar.disabled", false)
            .await
            .expect_err("a move onto a mod already there must be refused");
        assert!(err.to_string().contains("already in Mods"), "{err}");
        assert!(run.join("client-mods/x.jar.disabled").is_file());
        assert_eq!(std::fs::read(run.join("mods/x.jar")).unwrap(), b"another");
        assert_eq!(server.content[0].kind, ContentKind::ClientMod);

        // Refused for its name, before anything is looked at, and not because
        // the check above happens to find a file where the name leads.
        tokio::fs::write(run.join("x.jar"), b"outside")
            .await
            .unwrap();
        tokio::fs::create_dir_all(run.join("mods/old"))
            .await
            .unwrap();
        tokio::fs::write(run.join("mods/old/y.jar"), b"parked")
            .await
            .unwrap();
        for name in ["../x.jar", "old/y.jar"] {
            let err = move_mod(&paths, &mut server, name, true)
                .await
                .expect_err("a name that is not one file in the folder must be refused");
            assert_eq!(err.to_string(), "invalid filename", "{name}");
        }
        assert!(run.join("x.jar").is_file());
        assert!(run.join("mods/old/y.jar").is_file());
        assert_eq!(server.content.len(), 1);
    }

    /// A library a client mod brought into Client mods, and the same library
    /// at another version that a mod in Mods brought in later. Moving the
    /// first across would give the loader two copies of one mod, so it is
    /// refused. A record whose file is gone is no copy, and refuses nothing.
    #[tokio::test]
    async fn a_move_onto_the_same_project_under_another_name_is_refused() {
        use crate::instance::content::ContentKind;

        let scratch = scratch("move-same-project");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Mover".into(), ServerKind::Fabric, "1.21.1".into());
        let run = paths.server_run(&server.id);
        for rel in ["client-mods/cloth-15.0.jar", "mods/cloth-15.1.jar.disabled"] {
            let path = run.join(rel);
            tokio::fs::create_dir_all(path.parent().unwrap())
                .await
                .unwrap();
            tokio::fs::write(path, b"cloth").await.unwrap();
        }
        server.content = vec![
            crate::instance::content::ContentRecord {
                kind: ContentKind::ClientMod,
                ..record("cloth-15.0.jar", "modrinth", "CLOTH")
            },
            record("cloth-15.1.jar", "modrinth", "CLOTH"),
        ];
        let tracked = |server: &Server| {
            server
                .content
                .iter()
                .map(|r| (r.kind, r.file_name.clone()))
                .collect::<Vec<_>>()
        };
        let before = tracked(&server);

        let err = move_mod(&paths, &mut server, "cloth-15.0.jar", false)
            .await
            .expect_err("a second copy of the project in Mods must be refused");
        assert_eq!(err.to_string(), "cloth-15.1.jar is already in Mods");
        assert!(run.join("client-mods/cloth-15.0.jar").is_file());
        assert!(!run.join("mods/cloth-15.0.jar").exists());
        assert_eq!(tracked(&server), before);

        tokio::fs::remove_file(run.join("mods/cloth-15.1.jar.disabled"))
            .await
            .unwrap();
        move_mod(&paths, &mut server, "cloth-15.0.jar", false)
            .await
            .unwrap();
        assert!(run.join("mods/cloth-15.0.jar").is_file());
    }

    /// Starting a server takes out of Mods what its own jar says only a player's
    /// game runs, record and all. A jar for both sides stays, and so does one
    /// only Modrinth lists as client-side, since a listing can be wrong. A mod
    /// Client mods already has is left where it is, and the rest still move.
    #[tokio::test]
    async fn starting_moves_the_mods_that_declare_they_only_run_in_players_games() {
        use crate::instance::content::ContentKind;
        use crate::instance::jar::Side;

        let scratch = scratch("start-moves-client-mods");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Starter".into(), ServerKind::Fabric, "1.21.1".into());
        let run = paths.server_run(&server.id);
        tokio::fs::create_dir_all(run.join("mods")).await.unwrap();
        tokio::fs::create_dir_all(run.join("client-mods"))
            .await
            .unwrap();
        for (rel, environment) in [
            ("mods/minimap.jar", "client"),
            ("mods/both.jar", "*"),
            ("mods/listed.jar", "*"),
            ("mods/already.jar", "client"),
            ("client-mods/already.jar", "client"),
        ] {
            tokio::fs::write(run.join(rel), fabric_jar("x", environment))
                .await
                .unwrap();
        }
        server.content = vec![
            record("minimap.jar", "modrinth", "MINIMAP"),
            crate::instance::content::ContentRecord {
                side: Some(Side::Client),
                ..record("listed.jar", "modrinth", "LISTED")
            },
        ];

        let moved = move_client_only_mods(&paths, &mut server).await;

        assert_eq!(moved, vec!["minimap.jar"]);
        assert!(run.join("client-mods/minimap.jar").is_file());
        assert!(!run.join("mods/minimap.jar").exists());
        for stays in ["both.jar", "listed.jar", "already.jar"] {
            assert!(run.join("mods").join(stays).is_file(), "{stays} was moved");
        }
        let kind = |file: &str| {
            server
                .content
                .iter()
                .find(|r| r.file_name == file)
                .map(|r| r.kind)
        };
        assert_eq!(kind("minimap.jar"), Some(ContentKind::ClientMod));
        assert_eq!(kind("listed.jar"), Some(ContentKind::Mod));
    }

    /// A `client-mods/` that is a link is somewhere else, and a pack sends
    /// nothing from it, so a jar moved through it would stop reaching players
    /// and turn up in a folder the admin never put it in. Starting moves
    /// nothing then. A `client-mods/` that is not there yet is made by the move.
    #[cfg(unix)]
    #[tokio::test]
    async fn starting_moves_nothing_into_a_linked_client_mods_folder() {
        use crate::instance::content::ContentKind;

        let scratch = scratch("start-linked-client-mods");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Linked".into(), ServerKind::Fabric, "1.21.1".into());
        let run = paths.server_run(&server.id);
        let elsewhere = paths.root.join("elsewhere");
        tokio::fs::create_dir_all(run.join("mods")).await.unwrap();
        tokio::fs::create_dir_all(&elsewhere).await.unwrap();
        tokio::fs::write(
            run.join("mods/minimap.jar"),
            fabric_jar("minimap", "client"),
        )
        .await
        .unwrap();
        std::os::unix::fs::symlink(&elsewhere, run.join("client-mods")).unwrap();
        server.content = vec![record("minimap.jar", "modrinth", "MINIMAP")];

        assert!(move_client_only_mods(&paths, &mut server).await.is_empty());
        assert!(run.join("mods/minimap.jar").is_file());
        assert_eq!(std::fs::read_dir(&elsewhere).unwrap().count(), 0);
        assert_eq!(server.content[0].kind, ContentKind::Mod);

        std::fs::remove_file(run.join("client-mods")).unwrap();
        assert_eq!(
            move_client_only_mods(&paths, &mut server).await,
            vec!["minimap.jar"]
        );
        assert!(run.join("client-mods/minimap.jar").is_file());
    }

    /// A move made while another job waited, in either direction. The waiting
    /// copy still has the mod's record under the folder it left, and saving it
    /// beside the moved one would leave the mod tracked in both — where an
    /// update would put it back in the folder it was just moved out of.
    #[tokio::test]
    async fn a_late_save_keeps_a_move_made_while_it_waited() {
        use crate::instance::content::ContentKind;

        let scratch = scratch("late-save-move");
        let paths = scratch.paths.clone();
        let mut server = Server::new("Overlap".into(), ServerKind::Fabric, "1.21.1".into());
        server.content = vec![record("x.jar", "modrinth", "X")];
        server.save(&paths).await.unwrap();
        let run = paths.server_run(&server.id);
        tokio::fs::create_dir_all(run.join("mods")).await.unwrap();
        tokio::fs::write(run.join("mods/x.jar"), b"x")
            .await
            .unwrap();

        for (to_client, moved_to) in [(true, ContentKind::ClientMod), (false, ContentKind::Mod)] {
            let mut waiting = load(&paths, &server.id).await.unwrap();

            let mut other = load(&paths, &server.id).await.unwrap();
            move_mod(&paths, &mut other, "x.jar", to_client)
                .await
                .unwrap();
            other.save(&paths).await.unwrap();

            // The waiting job's own install, which the save keeps as well.
            let own = format!("own-{to_client}.jar");
            waiting.content.push(record(&own, "modrinth", "OWN"));
            waiting.save_if_present(&paths).await.unwrap();

            let after = load(&paths, &server.id).await.unwrap();
            let x: Vec<ContentKind> = after
                .content
                .iter()
                .filter(|r| r.file_name == "x.jar")
                .map(|r| r.kind)
                .collect();
            assert_eq!(x, vec![moved_to], "the move was undone or doubled");
            assert!(after.content.iter().any(|r| r.file_name == own), "{own}");
        }
    }

    #[test]
    fn a_new_server_has_not_accepted_anything() {
        let server = Server::new("Test".into(), ServerKind::Paper, "1.21.1".into());
        assert!(!server.eula_accepted);
        assert_eq!(server.id, "test");
        assert_eq!(server.settings.memory_mb, 4096);
    }
}
