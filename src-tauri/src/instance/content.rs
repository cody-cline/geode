//! Managing the files inside an instance: mods, resource packs, shader packs.
//!
//! Disk is the source of truth. `instance.json` only records *provenance* —
//! which project and version a file came from — so that a jar dragged in by
//! hand still shows up, and deleting a file outside the launcher does not leave
//! a phantom entry.

use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::paths::Paths;

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum ContentKind {
    #[default]
    Mod,
    ResourcePack,
    ShaderPack,
    DataPack,
    /// Server plugins. Only servers have a `plugins/` folder; an instance that
    /// somehow has one lists nothing, which is the honest answer.
    Plugin,
    /// A mod a server keeps for its players and never loads.
    ///
    /// Only servers have these, in `client-mods/`, a folder no loader reads —
    /// which is the point: a renderer or a minimap in `mods/` is at best dead
    /// weight on a server and at worst a crash on boot. A player receives each
    /// one as an ordinary mod in `mods/`.
    ClientMod,
}

impl ContentKind {
    pub fn folder(self) -> &'static str {
        match self {
            ContentKind::Mod => "mods",
            ContentKind::ResourcePack => "resourcepacks",
            ContentKind::ShaderPack => "shaderpacks",
            ContentKind::DataPack => "datapacks",
            ContentKind::Plugin => "plugins",
            ContentKind::ClientMod => "client-mods",
        }
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s {
            "mod" => Some(ContentKind::Mod),
            "resourcepack" => Some(ContentKind::ResourcePack),
            "shaderpack" | "shader" => Some(ContentKind::ShaderPack),
            "datapack" => Some(ContentKind::DataPack),
            "plugin" => Some(ContentKind::Plugin),
            "clientmod" => Some(ContentKind::ClientMod),
            _ => None,
        }
    }
}

/// Who put a file here.
///
/// A client that has joined a server's pack holds two kinds of thing at once:
/// the server's mods, which are the server's to decide on, and its own, which
/// are nobody else's business. Keeping them in one list with a tag — rather
/// than two lists — is what lets a player add a minimap to a server pack
/// without being able to delete the server's anti-cheat.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Origin {
    /// Installed here, by whoever uses this machine.
    #[default]
    User,
    /// Arrived with a server's shared pack.
    ///
    /// Can be turned off — deciding a mod is not for you is a local choice —
    /// but not deleted. The list belongs to the server, and sharing runs one
    /// way, so removing an entry would leave the next sync to put it back.
    Server,
}

impl Origin {
    pub fn is_default(&self) -> bool {
        *self == Self::User
    }
}

/// Provenance for one installed file.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentRecord {
    pub file_name: String,
    pub kind: ContentKind,
    /// `modrinth` or `curseforge`.
    pub provider: String,
    pub project_id: String,
    pub version_id: String,
    pub name: String,
    pub version_number: String,
    #[serde(default)]
    pub slug: Option<String>,
    #[serde(default)]
    pub icon_url: Option<String>,
    /// Installed as a dependency rather than chosen directly. Shown dimmed and
    /// offered for cleanup when the parent goes away.
    #[serde(default)]
    pub dependency: bool,
    /// Whether this arrived with a server's pack or was installed here.
    #[serde(default, skip_serializing_if = "Origin::is_default")]
    pub origin: Origin,
    /// Project ids this version requires, from the same provider.
    ///
    /// `None` means nobody has looked yet — records written before this was
    /// tracked, and anything that arrived through a modpack. The distinction
    /// matters: an empty list is a promise that this needs nothing, and
    /// treating "unknown" as that promise is how you end up telling someone to
    /// delete a library half their mods depend on.
    #[serde(default)]
    pub requires: Option<Vec<String>>,
    /// Which side this belongs on, as told by someone other than the jar.
    ///
    /// On a server or a player's own install, that is Modrinth's listing,
    /// captured when it was installed. On a joined instance's server files, it
    /// is how the server classified the file. `None` when nobody has said —
    /// CurseForge lists nothing, and records written before this was kept are
    /// not filled in after the fact.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub side: Option<super::jar::Side>,
    /// Which side a person said this belongs on, overruling every other
    /// source. `None` — which is almost every record — means nobody has said,
    /// and the jar and the listing answer as before.
    ///
    /// Only an admin's own servers have these, set in the Content tab for a
    /// mod whose worked-out side is wrong. It has to be kept apart from
    /// [`ContentRecord::side`], which is what a platform or a server said: a
    /// person's answer is the only one nothing else may sharpen, and merging
    /// the two would let the next identify or update overwrite it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub chosen_side: Option<super::jar::Side>,
    /// This file stays on the server it is installed on: no pack it writes
    /// carries it, by any route.
    ///
    /// For an admin's own tooling, and for a jar whose licence forbids passing
    /// it on. The server still loads it — this is not an off switch — and it
    /// is enforced where the pack decides what to send, in
    /// [`crate::share::pack::server_mods`], so a kept file is never indexed,
    /// referenced, embedded, named in a note or hashed into a revision.
    ///
    /// Only an admin's own servers have these. A player's instance has no
    /// pack to write, and a file that arrived from a server is the server's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_on_server: bool,
    /// The server had this turned off when it last sent it.
    ///
    /// Only ever set on a joined instance's server files, where a file that is
    /// off may be off because the server said so or because the player chose
    /// to. The two are different promises: turning server-side mods back on
    /// is the player undoing their own choice, never the server's.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub server_off: bool,
    /// Look for this mod's files without asking which Minecraft version they
    /// are for.
    ///
    /// Mod authors under-declare constantly — a jar built for 1.21.1 usually
    /// runs on 1.21.4 — and every provider query Geode makes passes the
    /// instance's version, so a mod the author has not listed it for has no
    /// file to install and no update to offer. This is the person saying they
    /// will take that risk for this one mod.
    ///
    /// Three things it deliberately is not, and all three are load-bearing:
    ///
    /// * **Not the loader.** A Fabric jar in a Forge `mods/` folder does
    ///   nothing at all, so ignoring the loader buys a broken instance with no
    ///   upside. The one case where crossing loaders works is Sinytra
    ///   Connector, which [`crate::plan::resolve::Fit::Connector`] already
    ///   models properly from Connector's own published files.
    /// * **Not a preference.** It is asked only after the honest question has
    ///   no answer, everywhere it is read. A mod that does have a build for
    ///   this instance gets that build, and goes back to getting it the moment
    ///   its author publishes one — so a mod carried on an old build is not
    ///   stuck on it.
    /// * **Not a compatibility claim.** Nothing here has looked inside the
    ///   jar. A mod running outside what it declares can stop the game
    ///   starting, which is why the screen that offers the box says so and why
    ///   a flagged install that fails is still reported as failed.
    ///
    /// Only a mod, and only one with a provider: the override relaxes a
    /// provider query and there is nothing to relax about a jar somebody
    /// dropped in by hand. Never a server's own mod — the server chooses the
    /// version its mods run at. Carried across installs, updates, pack updates
    /// and re-targets, because none of those is the person changing their mind;
    /// [`set_ignore_game_version`] is the only thing that clears it.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_game_version: bool,
    /// What the platform calls this file, when that is not what it is called
    /// here.
    ///
    /// A pack's index entry for a file nobody looked up is an address built
    /// from this record — `…/data/<project>/versions/<version>/<name>` — and
    /// the name in it has to be the author's, not the one on this disk. A jar
    /// added by hand keeps whatever the admin's copy was called (a browser's
    /// `… (1).jar`, a GitHub release asset, a copy renamed to force load
    /// order), so an address built from that name 404s, and one dead reference
    /// fails every player's update rather than landing in a report.
    /// [`crate::install::content::link_untracked_in`] has the matched file in
    /// hand and is the one place that writes this down.
    ///
    /// `None` for a file Geode installed itself, which lands under the
    /// platform's own name, and for every record written before this was kept.
    /// Both fall back to the name on disk, which is what every pack built so
    /// far has used — right in the first case, and all there is in the second,
    /// since a server's export asks nobody anything.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub provider_file_name: Option<String>,
}

/// Who said which side a mod belongs on.
///
/// Kept beside the answer because the sources are not equally trustworthy, and
/// because the weakest of them — nobody having said anything — has to be
/// tellable from a mod that really does belong on both sides. Showing those two
/// the same way is what made a NeoForge or CurseForge mod, which declares
/// nothing anywhere, look like one Geode knew about.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum SideSource {
    /// The folder it is in. No loader reads `client-mods/`, so a mod there is
    /// a client mod however it is listed.
    Folder,
    /// The person running the server said so, in the Content tab.
    Admin,
    /// The jar's own metadata.
    Jar,
    /// The platform's listing, captured when the mod was installed.
    Listing,
    /// The server that sent this file, for a joined instance's copy of it.
    Server,
    /// Nobody. Treated as both sides, which is what a loader does with it, but
    /// never shown as though something had said so.
    Nobody,
}

/// Where a mod belongs, and on whose word.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Sided {
    pub side: super::jar::Side,
    pub said_by: SideSource,
}

impl Sided {
    /// What a joined instance's copy of a server's mod is: the server's own
    /// classification, or nobody's word at all.
    ///
    /// The server's answer rather than this machine's, because the server is
    /// where that mod is installed and sided; second-guessing it from the jar
    /// here would disagree with the pack the player was sent.
    fn told_by_the_server(side: Option<super::jar::Side>) -> Self {
        match side {
            Some(side) => Sided {
                side,
                said_by: SideSource::Server,
            },
            None => Sided {
                side: super::jar::Side::Both,
                said_by: SideSource::Nobody,
            },
        }
    }
}

/// Where a mod belongs, from everything known about it, and who said so.
///
/// The one place the sources are ordered. They disagree, so the order is the
/// whole answer:
///
/// 1. The folder, because it is the admin's own decision: a mod in Client mods
///    is a client mod whatever it says, since no loader reads that folder.
/// 2. What a person said, which is the only answer somebody gave on purpose,
///    and so the only one nothing else may sharpen.
/// 3. What the jar declares, because that is what the loader enforces.
/// 4. The listing, which is an author's tick-box and the only word there is
///    for a jar that says nothing — most of NeoForge, and all of CurseForge.
///    It is not believed when it says the server alone. Create is listed as
///    optional for players and Corpse x Curios as not for them at all, and
///    nobody joins a server that has either without having it too: a mod that
///    is on for nothing costs a player a little memory, and one that is off by
///    mistake costs them the server.
///
/// Nothing said anywhere is both sides, never a guess at one: a wrong guess
/// leaves a server missing a mod, or a player without one. It comes back as
/// [`SideSource::Nobody`] rather than as a declaration, because a caller
/// showing it must not claim Geode knows something it does not.
pub fn side_of(
    kind: ContentKind,
    chosen: Option<super::jar::Side>,
    declared: Option<super::jar::Side>,
    listed: Option<super::jar::Side>,
) -> Sided {
    use super::jar::Side;
    use SideSource::{Admin, Folder, Jar, Listing, Nobody};

    let (side, said_by) = match (kind, chosen, declared, listed) {
        (ContentKind::ClientMod, ..) => (Side::Client, Folder),
        (_, Some(side), _, _) => (side, Admin),
        // A jar declaring both sides says nothing the listing cannot sharpen,
        // so a one-sided listing is read before it and a both-sided one after.
        (_, _, Some(side @ (Side::Client | Side::Server)), _) => (side, Jar),
        (_, _, _, Some(Side::Client)) => (Side::Client, Listing),
        (_, _, Some(Side::Both), _) => (Side::Both, Jar),
        (_, _, _, Some(Side::Both)) => (Side::Both, Listing),
        _ => (Side::Both, Nobody),
    };
    Sided { side, said_by }
}

/// One row in the instance's content list.
#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ContentItem {
    pub file_name: String,
    pub kind: ContentKind,
    pub name: String,
    pub version: String,
    pub enabled: bool,
    pub size: u64,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub provider: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub version_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub icon_url: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub slug: Option<String>,
    pub dependency: bool,
    /// Read from the jar itself when we have no provenance record.
    pub from_disk: bool,
    /// Where this came from. A server's own mods can be turned off here but
    /// not deleted, and the UI has to say so rather than offer a button that
    /// fails.
    #[serde(default, skip_serializing_if = "Origin::is_default")]
    pub origin: Origin,
    /// File names of installed mods this one needs.
    #[serde(default)]
    pub requires: Vec<String>,
    /// File names of installed mods that need this one.
    #[serde(default)]
    pub required_by: Vec<String>,
    /// Pulled in as a dependency, and nothing installed still needs it.
    #[serde(default)]
    pub unused: bool,
    /// The jar told us what it needs. When false, its edges are guesswork from
    /// the provider's list, or absent — so it cannot be used to argue that
    /// something else is unused.
    #[serde(default)]
    pub declares_deps: bool,
    /// The mod ids this file answers to. Display names vary — Fabric API is
    /// "Forgified Fabric API" on NeoForge — but the ids do not, so this is what
    /// to match on when a specific mod needs recognising.
    #[serde(default)]
    pub mod_ids: Vec<String>,
    /// Which side a mod belongs on and who said so, for mods and client mods
    /// only — `None` for everything else, which has no sides.
    ///
    /// Worked out with [`side_of`], except for a file that arrived with a
    /// server's pack: that one carries the server's own answer, or nobody's.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub sided: Option<Sided>,
    /// The admin is keeping this file on the server: its pack never carries
    /// it. Always false on an instance, which writes nobody a pack.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub keep_on_server: bool,
    /// This mod's files are looked for without asking which Minecraft version
    /// they are for — see [`ContentRecord::ignore_game_version`]. What the box
    /// on the row is showing.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub ignore_game_version: bool,
}

pub(crate) const DISABLED_SUFFIX: &str = ".disabled";

/// A disabled file is the same file with `.disabled` appended — the convention
/// every other launcher uses, so toggling here is visible to them too.
pub(crate) fn strip_disabled(name: &str) -> (&str, bool) {
    match name.strip_suffix(DISABLED_SUFFIX) {
        Some(base) => (base, false),
        None => (name, true),
    }
}

/// The other name the same file goes by, the inverse of [`strip_disabled`].
pub(crate) fn disabled_name(name: &str) -> String {
    format!("{name}{DISABLED_SUFFIX}")
}

pub(crate) fn is_content_file(name: &str, kind: ContentKind) -> bool {
    let (base, _) = strip_disabled(name);
    let lower = base.to_ascii_lowercase();
    match kind {
        // A plugin is a jar as much as a mod is. What differs is the folder it
        // belongs in and what loads it, neither of which the name can show.
        ContentKind::Mod | ContentKind::ClientMod | ContentKind::Plugin => lower.ends_with(".jar"),
        ContentKind::ResourcePack | ContentKind::DataPack => lower.ends_with(".zip"),
        ContentKind::ShaderPack => lower.ends_with(".zip") || lower.ends_with(".zip.txt"),
    }
}

/// List everything of one kind in an instance, joining disk state with any
/// provenance we recorded at install time.
pub async fn list(
    paths: &Paths,
    instance: &super::Instance,
    kind: ContentKind,
    jars: &super::jar::MetaCache,
) -> Result<Vec<ContentItem>> {
    list_in(
        &paths.game_dir(&instance.id).join(kind.folder()),
        &instance.content,
        kind,
        jars,
    )
    .await
}

/// The same listing, for any folder holding content and any records describing
/// it.
///
/// Servers keep both somewhere else, and nothing about reading a folder
/// depends on which kind of thing owns it.
pub async fn list_in(
    dir: &Path,
    records: &[ContentRecord],
    kind: ContentKind,
    jars: &super::jar::MetaCache,
) -> Result<Vec<ContentItem>> {
    let mut items = Vec::new();
    // Kept alongside `items` by index; only mods have any.
    let mut metas: Vec<Option<super::jar::JarMeta>> = Vec::new();

    let mut entries = match tokio::fs::read_dir(dir).await {
        Ok(e) => e,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(items),
        Err(e) => return Err(e.into()),
    };

    while let Some(entry) = entries.next_entry().await? {
        if !entry.file_type().await?.is_file() {
            continue;
        }
        let file_name = entry.file_name().to_string_lossy().to_string();
        if !is_content_file(&file_name, kind) {
            continue;
        }
        let (base_name, enabled) = strip_disabled(&file_name);
        let size = entry.metadata().await.map(|m| m.len()).unwrap_or(0);

        // Records are keyed by the enabled filename so toggling does not orphan
        // the provenance.
        let record = records
            .iter()
            .find(|r| r.file_name == base_name && r.kind == kind);

        // Every mod is read, not just the untracked ones: the jar is where the
        // dependency graph comes from. Plugins declare themselves too, in a
        // different file, and reading it is what gives a plugins folder real
        // edges rather than only the ones recorded at install time.
        let meta = match kind {
            ContentKind::Mod | ContentKind::ClientMod | ContentKind::Plugin => {
                jars.get(&entry.path()).await
            }
            _ => None,
        };

        let mut item = match record {
            // A record that knows only whose a file is — a server's override
            // jar — has no name or version of its own to offer, so it reads
            // like any untracked file, and keeps the one thing it does know.
            //
            // The admin's own, holding only a choice they made about the file,
            // reads as untracked *including* [`ContentItem::from_disk`]: it
            // says nothing about where the file came from, so identifying it
            // is still the right offer. A server's file is the exception that
            // branch exists for — identifying one would rewrite the record
            // that marks it the server's and leave the player able to delete
            // it.
            Some(r) if r.provider.is_empty() => ContentItem {
                file_name: file_name.clone(),
                kind,
                name: meta
                    .as_ref()
                    .and_then(|m| m.name.clone())
                    .unwrap_or_else(|| base_name.to_string()),
                version: meta
                    .as_ref()
                    .and_then(|m| m.version.clone())
                    .unwrap_or_default(),
                enabled,
                size,
                dependency: false,
                from_disk: r.origin != Origin::Server,
                origin: r.origin,
                ..Default::default()
            },
            Some(r) => ContentItem {
                file_name: file_name.clone(),
                kind,
                name: r.name.clone(),
                version: r.version_number.clone(),
                enabled,
                size,
                provider: Some(r.provider.clone()),
                project_id: Some(r.project_id.clone()),
                version_id: Some(r.version_id.clone()),
                icon_url: r.icon_url.clone(),
                slug: r.slug.clone(),
                dependency: r.dependency,
                from_disk: false,
                origin: r.origin,
                ..Default::default()
            },
            None => ContentItem {
                file_name: file_name.clone(),
                kind,
                name: meta
                    .as_ref()
                    .and_then(|m| m.name.clone())
                    .unwrap_or_else(|| base_name.to_string()),
                version: meta
                    .as_ref()
                    .and_then(|m| m.version.clone())
                    .unwrap_or_default(),
                enabled,
                size,
                dependency: false,
                from_disk: true,
                ..Default::default()
            },
        };
        item.mod_ids = meta.as_ref().map(|m| m.primary.clone()).unwrap_or_default();
        item.keep_on_server = record.is_some_and(|r| r.keep_on_server);
        item.ignore_game_version = record.is_some_and(|r| r.ignore_game_version);
        if matches!(kind, ContentKind::Mod | ContentKind::ClientMod) {
            // A server's file is the server's to classify, and a joined
            // instance takes its word rather than second-guessing it here.
            item.sided = Some(match record {
                Some(r) if r.origin == Origin::Server => Sided::told_by_the_server(r.side),
                _ => side_of(
                    kind,
                    record.and_then(|r| r.chosen_side),
                    meta.as_ref().and_then(|m| m.side),
                    record.and_then(|r| r.side),
                ),
            });
        }
        items.push(item);
        metas.push(meta);
    }

    // Plugins get edges too, now that servers draw the same dependency field.
    // Their jars declare nothing we can read — a Bukkit `plugin.yml` is not a
    // mod manifest — so `metas` is all `None` and only the project ids recorded
    // at install time contribute. That is still worth drawing, and it stays
    // honest either way: `declares_deps` is false, saying the jar did not tell
    // us, and `unused` only ever marks something installed *as* a dependency,
    // so a plugin dropped in by hand is never called unneeded.
    if matches!(
        kind,
        ContentKind::Mod | ContentKind::ClientMod | ContentKind::Plugin
    ) {
        link(&mut items, &metas, records);
    }

    // Sorting last keeps `items` and `metas` aligned while the graph is built.
    items.sort_by_key(|i| i.name.to_lowercase());
    Ok(items)
}

/// Mod ids vary in punctuation across loaders — `cloth-config` on Fabric,
/// `cloth_config` on NeoForge — and the same mod keeps its meaning across both.
pub(crate) fn id_key(id: &str) -> String {
    id.to_ascii_lowercase().replace('-', "_")
}

/// Fill in each item's dependency edges, and mark libraries nothing needs.
///
/// Edges come from two places and are unioned rather than chosen between: what
/// the jars declare, and the required project ids recorded at install time.
/// Both are incomplete in different ways, and for deciding that something is
/// unused, a missed edge is the expensive mistake — it invites you to delete a
/// library that is holding the instance up.
fn link(
    items: &mut [ContentItem],
    metas: &[Option<super::jar::JarMeta>],
    records: &[ContentRecord],
) {
    // Which files answer to a given mod id, and which to a given project. Kept
    // as lists because several mods can carry a copy of the same library.
    let mut is_id: HashMap<String, Vec<usize>> = HashMap::new();
    let mut carries_id: HashMap<String, Vec<usize>> = HashMap::new();
    let mut by_project: HashMap<(String, String), usize> = HashMap::new();
    for (i, item) in items.iter().enumerate() {
        if let Some(meta) = &metas[i] {
            for id in &meta.primary {
                is_id.entry(id_key(id)).or_default().push(i);
            }
            for id in &meta.bundled {
                carries_id.entry(id_key(id)).or_default().push(i);
            }
        }
        if let (Some(provider), Some(project)) = (&item.provider, &item.project_id) {
            by_project.insert((provider.clone(), project.clone()), i);
        }
    }

    // Who answers for an id, best candidate first.
    //
    // Being the library beats shipping a copy of it, and not needing the id
    // beats needing it — a mod that asks for fabric-resource-loader-v0 while
    // also carrying one is plainly not where that module comes from, even
    // though Fabric API only carries it too. Nothing ever answers for itself,
    // or a mod bundling its own dependency would satisfy its own requirement
    // and the edge would disappear.
    let wants = |i: usize, key: &str| {
        metas[i]
            .as_ref()
            .is_some_and(|m| m.requires.iter().any(|r| id_key(r) == key))
    };
    let resolve = |from: usize, id: &str| -> Option<usize> {
        let key = id_key(id);
        let rank = |m: &HashMap<String, Vec<usize>>, needy: bool| {
            m.get(&key).and_then(|found| {
                found
                    .iter()
                    .find(|&&i| i != from && wants(i, &key) == needy)
                    .copied()
            })
        };
        rank(&is_id, false)
            .or_else(|| rank(&is_id, true))
            .or_else(|| rank(&carries_id, false))
            .or_else(|| rank(&carries_id, true))
    };

    let mut edges: Vec<BTreeSet<usize>> = vec![BTreeSet::new(); items.len()];
    for (i, item) in items.iter().enumerate() {
        if let Some(meta) = &metas[i] {
            for id in &meta.requires {
                if let Some(target) = resolve(i, id) {
                    edges[i].insert(target);
                }
            }
        }

        let base = strip_disabled(&item.file_name).0;
        let recorded = records
            .iter()
            .find(|r| r.file_name == base && r.kind == item.kind)
            .and_then(|r| r.requires.as_ref().map(|ids| (r.provider.clone(), ids)));
        if let Some((provider, ids)) = recorded {
            for id in ids {
                if let Some(&target) = by_project.get(&(provider.clone(), id.clone())) {
                    edges[i].insert(target);
                }
            }
        }

        edges[i].remove(&i);
    }

    let names: Vec<String> = items.iter().map(|i| i.file_name.clone()).collect();
    for (i, targets) in edges.iter().enumerate() {
        items[i].requires = targets.iter().map(|&t| names[t].clone()).collect();
        items[i].declares_deps = metas[i].is_some();
        for &t in targets {
            items[t].required_by.push(names[i].clone());
        }
    }
    for item in items.iter_mut() {
        item.unused = item.dependency && item.required_by.is_empty();
    }
}

pub fn content_dir(paths: &Paths, instance_id: &str, kind: ContentKind) -> PathBuf {
    paths.game_dir(instance_id).join(kind.folder())
}

/// How many files of one kind an instance holds, counted off the folder alone.
///
/// The same files [`list`] would return, for a caller that wants only the
/// number: a jar nobody kept a record for is one of them, a record whose file
/// has gone is not, and a file that is turned off is still a file the instance
/// holds. The provenance records are not the count — counting those is what
/// made a library card say 53 mods for a folder of 57 jars.
///
/// What it leaves out is the expensive half of a listing: every jar opened and
/// read for its manifest and its dependency edges, which a count does not need
/// and a screen that builds a view per instance cannot afford.
///
/// Best-effort, like the rest of reading a folder here: a directory that
/// cannot be read counts nothing, since the alternative is a whole library
/// screen failing over one instance.
pub async fn count(paths: &Paths, instance_id: &str, kind: ContentKind) -> usize {
    count_in(&content_dir(paths, instance_id, kind), kind).await
}

/// The same count, of a folder named directly.
///
/// A server's folders are not an instance's: its mods sit under its run
/// directory and its datapacks inside whichever world `server.properties`
/// names, so the caller works out the path. Named `_in` like [`list_in`],
/// [`remove_in`] and [`set_enabled_in`] beside it, for the same reason.
pub async fn count_in(dir: &Path, kind: ContentKind) -> usize {
    let Ok(mut entries) = tokio::fs::read_dir(dir).await else {
        return 0;
    };
    let mut found = 0;
    // The name first, because it is already in hand and rules out most of a
    // folder; only what the name admits costs a look at the kind of entry it is.
    while let Ok(Some(entry)) = entries.next_entry().await {
        if !is_content_file(&entry.file_name().to_string_lossy(), kind) {
            continue;
        }
        if entry.file_type().await.is_ok_and(|t| t.is_file()) {
            found += 1;
        }
    }
    found
}

/// Resolve a user-supplied filename inside a content folder, rejecting anything
/// that tries to escape it.
fn resolve_in(dir: &Path, file: &str) -> Result<PathBuf> {
    let rel = Path::new(file);
    if !crate::paths::is_one_name(rel) {
        return Err(Error::msg("invalid filename"));
    }
    Ok(dir.join(rel))
}

pub async fn set_enabled_in(dir: &Path, file: &str, enabled: bool) -> Result<String> {
    let current = resolve_in(dir, file)?;
    let (base, currently_enabled) = strip_disabled(file);
    if currently_enabled == enabled {
        return Ok(file.to_string());
    }

    let new_name = if enabled {
        base.to_string()
    } else {
        disabled_name(base)
    };
    let target = resolve_in(dir, &new_name)?;
    tokio::fs::rename(&current, &target).await?;
    Ok(new_name)
}

pub async fn remove_in(
    dir: &Path,
    records: &mut Vec<ContentRecord>,
    kind: ContentKind,
    file: &str,
) -> Result<()> {
    let (base, _) = strip_disabled(file);

    // A server's mods are not the player's to delete. Turning one off is fine —
    // deciding a mod is not for you is a local choice, and the file stays where
    // the next sync expects it — but removing the entry would only leave the
    // server to put it back, because sharing runs one way.
    if records
        .iter()
        .any(|r| r.file_name == base && r.kind == kind && r.origin == Origin::Server)
    {
        return Err(Error::msg(format!(
            "{base} came from the server's pack, so it cannot be removed here. \
             Turn it off instead if you do not want it."
        )));
    }

    let path = resolve_in(dir, file)?;
    tokio::fs::remove_file(&path).await?;
    records.retain(|r| !(r.file_name == base && r.kind == kind));
    Ok(())
}

/// Turn a joined instance's server-side mods on or off, all at once.
///
/// Only the server's own mods that it classified as needing nothing but the
/// server are touched, by renaming each to or from `.disabled`, so the choice
/// can be changed later without downloading anything. The player's own mods,
/// and the server's mods for both sides, are left as they are.
///
/// Turning them on never turns on one the server itself had off: that was the
/// admin's decision, not the player's. It does turn on one the player switched
/// off by hand, since "on" is a choice about all of them. The setting is kept
/// on the instance either way, and applies to what the server sends later.
///
/// Returns how many files changed state. A record whose file is gone is
/// skipped, the same as anywhere a record outlives its file.
pub async fn set_server_side_mods(
    paths: &Paths,
    instance: &mut super::Instance,
    on: bool,
) -> Result<usize> {
    let dir = content_dir(paths, &instance.id, ContentKind::Mod);

    let mut changed = 0;
    for record in &instance.content {
        let servers_side_mod = record.origin == Origin::Server
            && record.kind == ContentKind::Mod
            && record.side == Some(super::jar::Side::Server);
        if !servers_side_mod || (on && record.server_off) {
            continue;
        }
        let Some((on_disk, enabled)) = either_name_in(&dir, &record.file_name).await else {
            continue;
        };
        if enabled != on {
            set_enabled_in(&dir, &on_disk, on).await?;
            changed += 1;
        }
    }
    instance.server_side_mods_off = !on;
    Ok(changed)
}

/// A regular file at this path, and not a link to one — the same files a
/// content listing shows.
pub(crate) async fn is_regular_file(path: &Path) -> bool {
    tokio::fs::symlink_metadata(path)
        .await
        .is_ok_and(|meta| meta.is_file())
}

/// Whichever of a file's two names is in this folder, and whether that one is
/// the enabled name. Takes the enabled name, the one records are keyed by.
///
/// Both can be there at once — a mod on disk on and off is two files and one
/// record — and the enabled copy is the one the game loads, so that is the one
/// reported.
///
/// A link under either name is not a file here, by [`is_regular_file`]. The
/// sharing code's own `share::pack::on_disk` follows links on purpose and
/// answers in the opposite sense, so the two are not interchangeable.
pub(crate) async fn either_name_in(dir: &Path, name: &str) -> Option<(String, bool)> {
    if is_regular_file(&dir.join(name)).await {
        return Some((name.to_string(), true));
    }
    let disabled = disabled_name(name);
    is_regular_file(&dir.join(&disabled))
        .await
        .then_some((disabled, false))
}

pub async fn set_enabled(
    paths: &Paths,
    instance_id: &str,
    kind: ContentKind,
    file: &str,
    enabled: bool,
) -> Result<String> {
    set_enabled_in(&content_dir(paths, instance_id, kind), file, enabled).await
}

pub async fn remove(
    paths: &Paths,
    instance: &mut super::Instance,
    kind: ContentKind,
    file: &str,
) -> Result<()> {
    let dir = content_dir(paths, &instance.id, kind);
    remove_in(&dir, &mut instance.content, kind, file).await
}

/// Whether one project's mod here is installed with its Minecraft version
/// ignored.
///
/// Keyed by the project, not the file, because the one caller asks while
/// applying an update — which is exactly when the file name changes.
pub fn ignores_game_version(records: &[ContentRecord], provider: &str, project_id: &str) -> bool {
    records.iter().any(|r| {
        r.kind == ContentKind::Mod
            && r.provider == provider
            && r.project_id == project_id
            && r.ignore_game_version
    })
}

/// Say whether one mod's files are looked for without asking which Minecraft
/// version they are for — see [`ContentRecord::ignore_game_version`], which is
/// where what this means is written down.
///
/// The only thing that ever clears the flag. Everything else that rewrites a
/// record carries it across, because an update is not the person changing
/// their mind about the mod.
///
/// Refused rather than quietly recorded for everything the override could not
/// mean, because a box that reads as ticked while nothing acts on it is the
/// kind of lie this file exists to avoid. A jar with no provenance has no
/// provider query to relax; a server's own mod runs at the version the server
/// chose. Mods only: this reaches the loader rules and the re-target stranding
/// machinery, and both are about `mods/`.
pub fn set_ignore_game_version(
    records: &mut [ContentRecord],
    kind: ContentKind,
    file: &str,
    ignore: bool,
) -> Result<()> {
    if kind != ContentKind::Mod {
        return Err(Error::msg(
            "only a mod can be installed outside the Minecraft version it declares",
        ));
    }
    // Records are keyed by the enabled name, and the row offering the box may
    // be a jar that is currently off.
    let (base, _) = strip_disabled(file);
    let Some(record) = records
        .iter_mut()
        .find(|r| r.kind == kind && r.file_name == base && !r.provider.is_empty())
    else {
        return Err(Error::msg(format!(
            "{base} was not installed from Modrinth or CurseForge, so there is no version \
             filter to drop — a jar in the mods folder is loaded exactly as it is"
        )));
    };
    if record.origin == Origin::Server {
        return Err(Error::msg(format!(
            "{} came from the server's pack, so the server decides which version it runs",
            record.name
        )));
    }
    record.ignore_game_version = ignore;
    Ok(())
}

#[cfg(test)]
mod tests {
    use crate::instance::jar::tests::fabric_jar;

    /// The override has to survive `instance.json`, and every record already
    /// on disk predates it.
    ///
    /// Both halves are the same bug from opposite ends. A field that does not
    /// round-trip loses the choice at the next save — the person ticks the box,
    /// the app restarts, and their mod is turned off by the next re-target
    /// after all. A field without `#[serde(default)]` is worse: every existing
    /// `instance.json` in the world stops parsing, and the instance is gone
    /// from the library.
    #[test]
    fn the_override_survives_the_file_and_an_older_record_has_none() {
        let flagged = ContentRecord {
            ignore_game_version: true,
            ..record("sodium.jar", ContentKind::Mod, "AANobbMI", &[])
        };
        let json = serde_json::to_string(&flagged).unwrap();
        assert!(
            json.contains("ignoreGameVersion"),
            "the flag is not written out, so it is lost at the next save: {json}"
        );
        let read: ContentRecord = serde_json::from_str(&json).unwrap();
        assert!(
            read.ignore_game_version,
            "the flag did not survive a round trip through instance.json"
        );

        // Not written at all when it is off, which is almost every record, and
        // read back as off — the discipline `requires` states in this file:
        // nobody having said anything is its own answer.
        let plain = record("jei.jar", ContentKind::Mod, "u6dRKJwZ", &[]);
        let json = serde_json::to_string(&plain).unwrap();
        assert!(
            !json.contains("ignoreGameVersion"),
            "an untouched record carries the flag into every file: {json}"
        );

        let older = r#"{"fileName":"jei.jar","kind":"mod","provider":"modrinth",
            "projectId":"p","versionId":"v","name":"JEI","versionNumber":"1.0"}"#;
        let read: ContentRecord = serde_json::from_str(older).unwrap();
        assert!(
            !read.ignore_game_version,
            "a record written before the box existed reads as ticked"
        );
    }

    /// The box is refused everywhere it could not mean anything, rather than
    /// recorded and ignored.
    ///
    /// A ticked box that nothing acts on is the lie this file exists to avoid:
    /// the override relaxes a *provider* query, so a jar nobody can look up has
    /// nothing to relax, and a server's mod runs the version the server chose —
    /// the same rule `check_updates` and `replan::versionless` both keep.
    #[test]
    fn the_box_is_refused_where_it_would_mean_nothing() {
        let mut records = vec![
            record("sodium.jar", ContentKind::Mod, "AANobbMI", &[]),
            ContentRecord {
                origin: Origin::Server,
                ..record("anticheat.jar", ContentKind::Mod, "AC", &[])
            },
            ContentRecord {
                provider: String::new(),
                project_id: String::new(),
                ..record("by-hand.jar", ContentKind::Mod, "", &[])
            },
            record("faithful.zip", ContentKind::ResourcePack, "RP", &[]),
        ];

        set_ignore_game_version(&mut records, ContentKind::Mod, "sodium.jar", true).unwrap();
        assert!(records[0].ignore_game_version, "the player's own mod");

        // And off again: this is the only thing that clears it.
        set_ignore_game_version(&mut records, ContentKind::Mod, "sodium.jar", false).unwrap();
        assert!(!records[0].ignore_game_version, "the box would not untick");

        // A jar currently turned off is the same mod, and its record is keyed
        // by the name it goes by when it is on.
        set_ignore_game_version(&mut records, ContentKind::Mod, "sodium.jar.disabled", true)
            .unwrap();
        assert!(
            records[0].ignore_game_version,
            "the box does nothing on a row whose jar is turned off"
        );

        for (kind, file, who) in [
            (ContentKind::Mod, "anticheat.jar", "a server's own mod"),
            (ContentKind::Mod, "by-hand.jar", "a jar with no provenance"),
            (ContentKind::Mod, "not-here.jar", "a file that is not here"),
            (ContentKind::ResourcePack, "faithful.zip", "a resource pack"),
        ] {
            assert!(
                set_ignore_game_version(&mut records, kind, file, true).is_err(),
                "{who} was given a version override that nothing would act on"
            );
        }
        assert!(
            !records[1].ignore_game_version && !records[2].ignore_game_version,
            "a refusal still wrote the flag: {records:?}"
        );
    }

    /// A record written before origins existed is the player's own. Reading it
    /// back as the server's would lock somebody out of deleting their own mods.
    #[test]
    fn an_older_record_belongs_to_the_user() {
        let json = r#"{"fileName":"jei.jar","kind":"mod","provider":"modrinth",
            "projectId":"p","versionId":"v","name":"JEI","versionNumber":"1.0"}"#;
        let record: ContentRecord = serde_json::from_str(json).unwrap();
        assert_eq!(record.origin, Origin::User);
    }

    /// The rule the server share rests on: a player may turn the server's mods
    /// off, but the list is the server's. Deleting one would only leave the
    /// next sync to put it back, so it is refused where it is attempted rather
    /// than silently undone later.
    #[tokio::test]
    async fn a_server_mod_can_be_turned_off_but_not_removed() {
        let scratch = Scratch::new("origin");
        let dir = scratch.paths.root.clone();
        tokio::fs::create_dir_all(&dir).await.unwrap();
        tokio::fs::write(dir.join("anticheat.jar"), b"x").await.unwrap();
        tokio::fs::write(dir.join("minimap.jar"), b"x").await.unwrap();

        let mut records = vec![
            ContentRecord {
                origin: Origin::Server,
                ..record("anticheat.jar", ContentKind::Mod, "AC", &[])
            },
            ContentRecord {
                origin: Origin::User,
                ..record("minimap.jar", ContentKind::Mod, "MM", &[])
            },
        ];

        let err = remove_in(&dir, &mut records, ContentKind::Mod, "anticheat.jar")
            .await
            .expect_err("the server's mod must not be removable");
        assert!(err.to_string().contains("cannot be removed"), "{err}");
        assert!(dir.join("anticheat.jar").is_file(), "the file was deleted anyway");
        assert_eq!(records.len(), 2, "the record was dropped anyway");

        // Turning it off is still allowed, and is the offered alternative.
        let renamed = set_enabled_in(&dir, "anticheat.jar", false).await.unwrap();
        assert_eq!(renamed, "anticheat.jar.disabled");

        // Even disabled, it is still the server's.
        let err = remove_in(&dir, &mut records, ContentKind::Mod, "anticheat.jar.disabled")
            .await
            .expect_err("disabling must not become a way around the rule");
        assert!(err.to_string().contains("cannot be removed"), "{err}");

        // The player's own mod is theirs to delete.
        remove_in(&dir, &mut records, ContentKind::Mod, "minimap.jar")
            .await
            .unwrap();
        assert!(!dir.join("minimap.jar").exists());
        assert_eq!(records.len(), 1);
    }

    /// A server.json written while mods could be held back from players still
    /// reads, and the choice it carried is gone on the next save rather than
    /// written back.
    #[test]
    fn an_old_record_with_a_sharing_choice_still_reads() {
        let json = r#"{"fileName":"jei.jar","kind":"mod","provider":"modrinth",
            "projectId":"p","versionId":"v","name":"JEI","versionNumber":"1.0",
            "sharing":{"excluded":true,"serverOnly":true}}"#;
        let record: ContentRecord = serde_json::from_str(json).unwrap();
        assert_eq!(record.file_name, "jei.jar");
        let written = serde_json::to_string(&record).unwrap();
        assert!(!written.contains("sharing"), "{written}");
    }

    /// The default is not written out, so adding this field does not rewrite
    /// every existing server.json with noise.
    #[test]
    fn the_default_is_not_written_to_disk() {
        let record = ContentRecord {
            file_name: "jei.jar".into(),
            kind: ContentKind::Mod,
            provider: "modrinth".into(),
            project_id: "p".into(),
            version_id: "v".into(),
            name: "JEI".into(),
            version_number: "1.0".into(),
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
        };
        let json = serde_json::to_string(&record).unwrap();
        assert!(!json.contains("origin"), "{json}");

        let servers = ContentRecord {
            origin: Origin::Server,
            ..record
        };
        let json = serde_json::to_string(&servers).unwrap();
        assert!(
            json.contains(r#""origin":"server""#),
            "an actual origin is written: {json}"
        );
    }
    use super::*;
    use crate::instance::jar::JarMeta;
    use crate::paths::Scratch;

    fn item(file: &str, dependency: bool) -> ContentItem {
        ContentItem {
            file_name: file.into(),
            kind: ContentKind::Mod,
            name: file.into(),
            dependency,
            ..Default::default()
        }
    }

    fn plugin(file: &str, dependency: bool) -> ContentItem {
        ContentItem {
            file_name: file.into(),
            kind: ContentKind::Plugin,
            name: file.into(),
            dependency,
            ..Default::default()
        }
    }

    fn record(file: &str, kind: ContentKind, project: &str, requires: &[&str]) -> ContentRecord {
        ContentRecord {
            file_name: file.into(),
            kind,
            provider: "modrinth".into(),
            project_id: project.into(),
            version_id: "1".into(),
            name: file.into(),
            version_number: "1".into(),
            slug: None,
            icon_url: None,
            dependency: false,
            origin: Default::default(),
            requires: Some(requires.iter().map(|s| s.to_string()).collect()),
            side: None,
            chosen_side: None,
            keep_on_server: false,
            server_off: false,
            ignore_game_version: false,
            provider_file_name: None,
        }
    }

    /// Two installs side by side, with a rename and a removal while they run.
    /// Each used to save the whole record as it had loaded it, so the last to
    /// finish won: the other mod's jar stayed in the folder with nothing to say
    /// where it came from, the old name came back, and so did the removed mod.
    #[tokio::test]
    async fn an_install_saves_what_it_did_and_not_what_it_had_read() {
        let scratch = crate::paths::Scratch::new("content-save-since");
        let paths = scratch.paths.clone();
        let mut inst = crate::instance::create(
            &paths,
            "Survival".into(),
            "1.21.1".into(),
            crate::instance::Loader::Fabric,
            "0.16.9".into(),
        )
        .await
        .unwrap();
        let m = |file: &str| record(file, ContentKind::Mod, file, &[]);
        inst.content = vec![m("old.jar"), m("unwanted.jar"), m("kept.jar")];
        inst.save(&paths).await.unwrap();

        // Both load; one brings a mod, the other updates one.
        let before = inst.content.clone();
        let (mut first, mut second) = (inst.clone(), inst.clone());
        first.content.push(m("sodium.jar"));
        second.content.retain(|r| r.file_name != "old.jar");
        second.content.push(m("new.jar"));

        let mut meanwhile = inst.clone();
        meanwhile.name = "Hardcore".into();
        meanwhile.content.retain(|r| r.file_name != "unwanted.jar");
        meanwhile.save(&paths).await.unwrap();

        let (a, b) = tokio::join!(
            first.save_content_since(&paths, &before),
            second.save_content_since(&paths, &before),
        );
        a.unwrap();
        b.unwrap();

        let now = crate::instance::load(&paths, &inst.id).await.unwrap();
        let mut files: Vec<_> = now.content.iter().map(|r| r.file_name.as_str()).collect();
        files.sort();
        assert_eq!(files, ["kept.jar", "new.jar", "sodium.jar"]);
        assert_eq!(now.name, "Hardcore");
    }

    fn meta(primary: &[&str], requires: &[&str]) -> Option<JarMeta> {
        Some(JarMeta {
            primary: primary.iter().map(|s| s.to_string()).collect(),
            requires: requires.iter().map(|s| s.to_string()).collect(),
            ..Default::default()
        })
    }

    fn bundling(primary: &[&str], bundled: &[&str], requires: &[&str]) -> Option<JarMeta> {
        let mut m = meta(primary, requires).unwrap();
        m.bundled = bundled.iter().map(|s| s.to_string()).collect();
        Some(m)
    }

    #[test]
    fn a_library_two_mods_share_is_not_unused_until_both_go() {
        let mut items = vec![
            item("a.jar", false),
            item("b.jar", false),
            item("lib.jar", true),
        ];
        let metas = vec![
            meta(&["a"], &["lib"]),
            meta(&["b"], &["lib"]),
            meta(&["lib"], &[]),
        ];
        link(&mut items, &metas, &[]);

        assert_eq!(items[2].required_by, vec!["a.jar", "b.jar"]);
        assert_eq!(items[0].requires, vec!["lib.jar"]);
        assert!(!items[2].unused);

        // Drop one dependent: the other still holds it up.
        let mut items = vec![item("b.jar", false), item("lib.jar", true)];
        link(
            &mut items,
            &[meta(&["b"], &["lib"]), meta(&["lib"], &[])],
            &[],
        );
        assert!(!items[1].unused);

        // Drop the last one and it is finally loose.
        let mut items = vec![item("lib.jar", true)];
        link(&mut items, &[meta(&["lib"], &[])], &[]);
        assert!(items[0].unused);
    }

    #[test]
    fn a_mod_that_carries_a_copy_still_points_at_the_real_library() {
        // Mod Menu ships its own fabric-resource-loader-v0, but an installed
        // Fabric API is what the loader will actually use for it.
        let mut items = vec![item("modmenu.jar", false), item("fabric-api.jar", false)];
        let metas = vec![
            bundling(
                &["modmenu"],
                &["fabric-resource-loader-v0"],
                &["fabric-resource-loader-v0"],
            ),
            bundling(&["fabric-api"], &["fabric-resource-loader-v0"], &[]),
        ];
        link(&mut items, &metas, &[]);
        assert_eq!(items[0].requires, vec!["fabric-api.jar"]);
        assert_eq!(items[1].required_by, vec!["modmenu.jar"]);
    }

    #[test]
    fn the_library_itself_beats_a_mod_carrying_a_copy_of_it() {
        let mut items = vec![
            item("needs-cloth.jar", false),
            item("also-bundles-cloth.jar", false),
            item("cloth-config.jar", true),
        ];
        let metas = vec![
            meta(&["needy"], &["cloth-config"]),
            bundling(&["other"], &["cloth-config"], &[]),
            meta(&["cloth-config"], &[]),
        ];
        link(&mut items, &metas, &[]);
        assert_eq!(items[0].requires, vec!["cloth-config.jar"]);
    }

    #[test]
    fn a_mod_that_needs_an_id_is_not_treated_as_its_source() {
        // Both carry a copy of the module; only Fabric API is not asking for
        // one, so it is the one that answers.
        let mut items = vec![
            item("modmenu.jar", false),
            item("fabric-api.jar", false),
            item("sodium.jar", false),
        ];
        let metas = vec![
            bundling(
                &["modmenu"],
                &["fabric-resource-loader-v0"],
                &["fabric-resource-loader-v0"],
            ),
            bundling(&["fabric-api"], &["fabric-resource-loader-v0"], &[]),
            meta(&["sodium"], &["fabric-resource-loader-v0"]),
        ];
        link(&mut items, &metas, &[]);
        assert_eq!(items[0].requires, vec!["fabric-api.jar"]);
        assert_eq!(items[2].requires, vec!["fabric-api.jar"]);
        assert!(items[1].requires.is_empty());
    }

    #[test]
    fn a_mod_you_chose_is_never_reported_unused() {
        let mut items = vec![item("chosen.jar", false)];
        link(&mut items, &[meta(&["chosen"], &[])], &[]);
        assert!(!items[0].unused);
    }

    #[test]
    fn ids_match_across_the_loaders_punctuation() {
        // Fabric writes cloth-config, NeoForge writes cloth_config, and the
        // same jar can be asked for either way.
        let mut items = vec![item("mod.jar", false), item("cloth.jar", true)];
        let metas = vec![
            meta(&["mod"], &["cloth-config"]),
            meta(&["cloth_config"], &[]),
        ];
        link(&mut items, &metas, &[]);
        assert_eq!(items[1].required_by, vec!["mod.jar"]);
        assert!(!items[1].unused);
    }

    #[test]
    fn falls_back_to_the_recorded_project_ids() {
        // Neither jar declares anything readable, so the only edge available is
        // the one the provider gave us at install time.
        let mut items = vec![item("mod.jar", false), item("lib.jar", true)];
        items[0].provider = Some("modrinth".into());
        items[0].project_id = Some("AAA".into());
        items[1].provider = Some("modrinth".into());
        items[1].project_id = Some("BBB".into());

        let records = vec![ContentRecord {
            file_name: "mod.jar".into(),
            kind: ContentKind::Mod,
            provider: "modrinth".into(),
            project_id: "AAA".into(),
            version_id: "1".into(),
            name: "Mod".into(),
            version_number: "1".into(),
            slug: None,
            icon_url: None,
            dependency: false,
            origin: Default::default(),
            requires: Some(vec!["BBB".into()]),
            side: None,
            chosen_side: None,
            keep_on_server: false,
            server_off: false,
            ignore_game_version: false,
            provider_file_name: None,
        }];
        link(&mut items, &[None, None], &records);

        assert_eq!(items[1].required_by, vec!["mod.jar"]);
        assert!(!items[1].unused);
        assert!(!items[0].declares_deps);
    }

    #[test]
    fn plugins_link_through_their_records_too() {
        // A Bukkit jar declares nothing we can read — `plugin.yml` is not a mod
        // manifest — so `metas` is all None and the ids recorded at install
        // time are the only edges available. This is the path a server's
        // dependency field depends on entirely.
        let mut items = vec![plugin("essentials.jar", false), plugin("vault.jar", true)];
        items[0].provider = Some("modrinth".into());
        items[0].project_id = Some("AAA".into());
        items[1].provider = Some("modrinth".into());
        items[1].project_id = Some("BBB".into());

        let records = vec![record("essentials.jar", ContentKind::Plugin, "AAA", &["BBB"])];
        link(&mut items, &[None, None], &records);

        assert_eq!(items[0].requires, vec!["vault.jar"]);
        assert_eq!(items[1].required_by, vec!["essentials.jar"]);
        // The jar told us nothing; only the install record did, and saying so
        // is how the UI knows not to trust this as a complete picture.
        assert!(!items[0].declares_deps);
        // It arrived as a dependency and something still needs it.
        assert!(!items[1].unused);
    }

    /// The gate this covers lives in `list_in`, not in `link`. Linking was
    /// always kind-agnostic; plugins were simply never handed to it, so every
    /// plugin came back with empty edges and a server's dependency field drew
    /// a row of disconnected discs. A `link`-level test would pass either way,
    /// which is why this one goes through the folder.
    #[tokio::test]
    async fn a_plugins_folder_comes_back_with_its_edges() {
        let scratch = Scratch::new("plugin-link");
        let dir = scratch.paths.root.clone();
        tokio::fs::create_dir_all(&dir).await.expect("create");

        // The bytes do not matter: a plugin jar is never opened, because there
        // is no reader for a Bukkit manifest.
        for name in ["essentials.jar", "vault.jar"] {
            tokio::fs::write(dir.join(name), b"PK").await.expect("write");
        }

        let records = vec![
            record("essentials.jar", ContentKind::Plugin, "AAA", &["BBB"]),
            record("vault.jar", ContentKind::Plugin, "BBB", &[]),
        ];

        let items = list_in(
            &dir,
            &records,
            ContentKind::Plugin,
            &crate::instance::jar::MetaCache::new(),
        )
        .await
        .expect("the folder should list");

        let essentials = items
            .iter()
            .find(|i| i.file_name == "essentials.jar")
            .expect("essentials");
        let vault = items
            .iter()
            .find(|i| i.file_name == "vault.jar")
            .expect("vault");

        assert_eq!(
            essentials.requires,
            vec!["vault.jar"],
            "a plugin's recorded dependency should become an edge"
        );
        assert_eq!(vault.required_by, vec!["essentials.jar"]);
    }

    /// The folder outranks a person, a person outranks the jar, and the jar
    /// outranks the listing. A declaration of both sides says nothing a
    /// listing cannot sharpen, and silence everywhere is both rather than a
    /// guess. Each answer names who gave it, so the weakest of them is not
    /// read as a declaration.
    #[test]
    fn side_of_prefers_the_folder_then_a_person_then_the_jar_then_the_listing() {
        use crate::instance::jar::Side;
        use ContentKind::{ClientMod, Mod};
        use SideSource::{Admin, Folder, Jar, Listing, Nobody};

        let table = [
            (
                ClientMod,
                Some(Side::Server),
                Some(Side::Server),
                Some(Side::Server),
                Side::Client,
                Folder,
            ),
            (
                Mod,
                Some(Side::Server),
                Some(Side::Client),
                Some(Side::Client),
                Side::Server,
                Admin,
            ),
            (
                Mod,
                Some(Side::Both),
                Some(Side::Client),
                None,
                Side::Both,
                Admin,
            ),
            (
                Mod,
                None,
                Some(Side::Client),
                Some(Side::Server),
                Side::Client,
                Jar,
            ),
            (
                Mod,
                None,
                Some(Side::Server),
                Some(Side::Client),
                Side::Server,
                Jar,
            ),
            (
                Mod,
                None,
                Some(Side::Both),
                Some(Side::Client),
                Side::Client,
                Listing,
            ),
            // Never on a listing's word: see Create, in `side_of`.
            (Mod, None, None, Some(Side::Server), Side::Both, Nobody),
            (Mod, None, Some(Side::Both), Some(Side::Server), Side::Both, Jar),
            (Mod, None, Some(Side::Both), None, Side::Both, Jar),
            (Mod, None, None, Some(Side::Both), Side::Both, Listing),
            (Mod, None, None, None, Side::Both, Nobody),
        ];
        for (kind, chosen, declared, listed, side, said_by) in table {
            assert_eq!(
                side_of(kind, chosen, declared, listed),
                Sided { side, said_by },
                "{kind:?} chosen={chosen:?} declared={declared:?} listed={listed:?}"
            );
        }
    }

    /// The two answers that used to look identical. A mod every source is
    /// silent about is treated as both sides — that is what a loader does with
    /// it — but nothing said so, and a row that showed the same thing for both
    /// told the admin Geode knew where a mod belonged when it did not.
    #[test]
    fn a_mod_nobody_has_sided_is_not_a_mod_declared_for_both_sides() {
        use crate::instance::jar::Side;

        let nobody = side_of(ContentKind::Mod, None, None, None);
        let declared = side_of(ContentKind::Mod, None, Some(Side::Both), None);

        assert_eq!(nobody.side, declared.side, "both are loaded on both sides");
        assert_eq!(nobody.said_by, SideSource::Nobody);
        assert_eq!(declared.said_by, SideSource::Jar);
        assert_ne!(nobody, declared);
    }

    /// Client mods are read like mods — the jar opened, the record found — and
    /// never borrow the record of a mod in the other folder with the same file
    /// name.
    #[tokio::test]
    async fn a_client_mods_folder_lists_like_mods() {
        let scratch = Scratch::new("client-mods");
        let dir = scratch.paths.root.join("client-mods");
        tokio::fs::create_dir_all(&dir).await.unwrap();
        // Declares both sides, so only the folder can make it a client mod.
        tokio::fs::write(dir.join("minimap.jar"), fabric_jar("minimap", "*"))
            .await
            .unwrap();

        let records = vec![
            record("minimap.jar", ContentKind::Mod, "IN-MODS", &[]),
            record("minimap.jar", ContentKind::ClientMod, "IN-CLIENT-MODS", &[]),
        ];
        let items = list_in(
            &dir,
            &records,
            ContentKind::ClientMod,
            &crate::instance::jar::MetaCache::new(),
        )
        .await
        .unwrap();

        assert_eq!(items.len(), 1, "{items:?}");
        assert_eq!(items[0].kind, ContentKind::ClientMod);
        assert_eq!(items[0].project_id.as_deref(), Some("IN-CLIENT-MODS"));
        assert_eq!(items[0].mod_ids, vec!["minimap"], "the jar was not read");
        assert_eq!(
            items[0].sided,
            Some(Sided {
                side: crate::instance::jar::Side::Client,
                said_by: SideSource::Folder
            })
        );
    }

    /// Each mod row says where it belongs. A file that came from a server
    /// carries the server's word or none, never what the jar says on its own.
    #[tokio::test]
    async fn the_list_says_which_side_each_mod_is_on() {
        use crate::instance::jar::Side;

        let scratch = Scratch::new("list-sides");
        let dir = scratch.paths.root.clone();
        tokio::fs::create_dir_all(&dir).await.unwrap();
        for (file, environment) in [
            ("tick-profiler.jar", "server"),
            ("zoom.jar", "*"),
            ("from-server.jar", "client"),
        ] {
            tokio::fs::write(
                dir.join(file),
                fabric_jar(&file.replace(['.', '-'], ""), environment),
            )
            .await
            .unwrap();
        }
        let records = vec![
            ContentRecord {
                side: Some(Side::Client),
                ..record("zoom.jar", ContentKind::Mod, "ZOOM", &[])
            },
            ContentRecord {
                origin: Origin::Server,
                ..record("from-server.jar", ContentKind::Mod, "SRV", &[])
            },
        ];

        let items = list_in(
            &dir,
            &records,
            ContentKind::Mod,
            &crate::instance::jar::MetaCache::new(),
        )
        .await
        .unwrap();
        let sided = |file: &str| {
            items
                .iter()
                .find(|i| i.file_name == file)
                .unwrap_or_else(|| panic!("{file} is not listed: {items:?}"))
                .sided
                .expect("a mod is sided")
        };
        assert_eq!(
            sided("tick-profiler.jar"),
            Sided {
                side: Side::Server,
                said_by: SideSource::Jar
            }
        );
        assert_eq!(
            sided("zoom.jar"),
            Sided {
                side: Side::Client,
                said_by: SideSource::Listing
            },
            "the jar declares both sides, so the listing sharpens it"
        );
        assert_eq!(
            sided("from-server.jar"),
            Sided {
                side: Side::Both,
                said_by: SideSource::Nobody
            },
            "the server said nothing, and its jar is not asked instead"
        );
    }

    /// The switch reaches only the server's own server-side mods. Turning them
    /// off leaves the server's other mods and the player's own alone; turning
    /// them on leaves off what the server itself had off. A record whose file
    /// is gone is passed over, and the choice is kept either way.
    #[tokio::test]
    async fn turning_server_side_mods_off_and_on_touches_only_the_servers_server_side_mods() {
        use crate::instance::jar::Side;

        let scratch = Scratch::new("server-side");
        let paths = scratch.paths.clone();
        let mut instance = super::super::Instance::new(
            "Joined".into(),
            "1.21.1".into(),
            crate::meta::Loader::Fabric,
            "0.16.9".into(),
        );
        let dir = content_dir(&paths, &instance.id, ContentKind::Mod);
        tokio::fs::create_dir_all(&dir).await.unwrap();
        for file in [
            "profiler.jar",
            "admin-off.jar.disabled",
            "both.jar",
            "mine.jar",
        ] {
            tokio::fs::write(dir.join(file), b"x").await.unwrap();
        }
        let servers = |file: &str, side: Option<Side>| ContentRecord {
            origin: Origin::Server,
            side,
            ..record(file, ContentKind::Mod, file, &[])
        };
        instance.content = vec![
            servers("profiler.jar", Some(Side::Server)),
            ContentRecord {
                server_off: true,
                ..servers("admin-off.jar", Some(Side::Server))
            },
            servers("both.jar", None),
            ContentRecord {
                side: Some(Side::Server),
                ..record("mine.jar", ContentKind::Mod, "MINE", &[])
            },
            servers("gone.jar", Some(Side::Server)),
        ];
        let on_disk = || {
            let mut names: Vec<String> = std::fs::read_dir(&dir)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
                .collect();
            names.sort();
            names
        };

        let changed = set_server_side_mods(&paths, &mut instance, false)
            .await
            .unwrap();
        assert_eq!(changed, 1);
        assert!(instance.server_side_mods_off);
        assert_eq!(
            on_disk(),
            vec![
                "admin-off.jar.disabled",
                "both.jar",
                "mine.jar",
                "profiler.jar.disabled"
            ]
        );

        let changed = set_server_side_mods(&paths, &mut instance, true)
            .await
            .unwrap();
        assert_eq!(changed, 1);
        assert!(!instance.server_side_mods_off);
        assert_eq!(
            on_disk(),
            vec![
                "admin-off.jar.disabled",
                "both.jar",
                "mine.jar",
                "profiler.jar"
            ]
        );
    }

    /// The one place that answers "which of a file's two names is here", for
    /// everything that turns a mod on or off. A folder can hold both at once,
    /// and the enabled copy is the one the game loads, so that is the one
    /// reported — reporting the other would have a caller rename a stale copy
    /// over the live jar. A link under either name is not a file here.
    #[tokio::test]
    async fn the_enabled_name_is_the_one_reported_when_both_are_on_disk() {
        let scratch = Scratch::new("either-name");
        let dir = scratch.paths.root.clone();
        tokio::fs::create_dir_all(&dir).await.unwrap();

        tokio::fs::write(dir.join("x.jar"), b"on").await.unwrap();
        tokio::fs::write(dir.join("x.jar.disabled"), b"off")
            .await
            .unwrap();
        assert_eq!(
            either_name_in(&dir, "x.jar").await,
            Some(("x.jar".to_string(), true))
        );

        tokio::fs::remove_file(dir.join("x.jar")).await.unwrap();
        assert_eq!(
            either_name_in(&dir, "x.jar").await,
            Some(("x.jar.disabled".to_string(), false))
        );

        assert_eq!(either_name_in(&dir, "gone.jar").await, None);

        #[cfg(unix)]
        {
            tokio::fs::write(dir.join("real.jar"), b"x").await.unwrap();
            std::os::unix::fs::symlink(dir.join("real.jar"), dir.join("link.jar")).unwrap();
            assert_eq!(either_name_in(&dir, "link.jar").await, None);
        }
    }

    #[test]
    fn a_record_of_another_kind_is_never_borrowed() {
        // The same file name can sit in mods/ and in plugins/. Matching on the
        // name alone would hang one folder's dependencies off the other's file.
        let mut items = vec![plugin("shared.jar", false), plugin("dep.jar", true)];
        items[0].provider = Some("modrinth".into());
        items[0].project_id = Some("AAA".into());
        items[1].provider = Some("modrinth".into());
        items[1].project_id = Some("BBB".into());

        // A mod's record, for a plugin of the same name.
        let records = vec![record("shared.jar", ContentKind::Mod, "AAA", &["BBB"])];
        link(&mut items, &[None, None], &records);

        assert!(items[0].requires.is_empty());
        assert!(items[1].required_by.is_empty());
    }

    #[test]
    fn a_disabled_file_still_matches_its_record() {
        let mut items = vec![item("mod.jar.disabled", false), item("lib.jar", true)];
        items[0].provider = Some("modrinth".into());
        items[0].project_id = Some("AAA".into());
        items[1].provider = Some("modrinth".into());
        items[1].project_id = Some("BBB".into());

        let records = vec![ContentRecord {
            // Records key off the enabled name.
            file_name: "mod.jar".into(),
            kind: ContentKind::Mod,
            provider: "modrinth".into(),
            project_id: "AAA".into(),
            version_id: "1".into(),
            name: "Mod".into(),
            version_number: "1".into(),
            slug: None,
            icon_url: None,
            dependency: false,
            origin: Default::default(),
            requires: Some(vec!["BBB".into()]),
            side: None,
            chosen_side: None,
            keep_on_server: false,
            server_off: false,
            ignore_game_version: false,
            provider_file_name: None,
        }];
        link(&mut items, &[None, None], &records);
        assert_eq!(items[1].required_by, vec!["mod.jar.disabled"]);
    }

    /// What a library card's "53 mods" is counting. It is the folder, not the
    /// provenance records: a jar dragged in by hand has no record and is still
    /// a mod the instance holds, a record whose file has gone is not one, and
    /// a turned-off jar is. Counting the records is what made a card read 53
    /// for an instance holding 57 jars.
    ///
    /// Proved against [`list_in`] rather than against a number typed here, so
    /// the count and the list the instance's own page shows cannot come to
    /// disagree about what a mod is.
    #[tokio::test]
    async fn the_mod_count_is_the_folder_and_not_the_records() {
        let scratch = Scratch::new("count");
        let mods = content_dir(&scratch.paths, "i", ContentKind::Mod);
        tokio::fs::create_dir_all(&mods).await.unwrap();
        for name in [
            "jei.jar",
            "sodium.jar",
            // No record for these two: dropped in from a download.
            "handdropped.jar",
            "lithium.jar",
            // Turned off is still held.
            "iris.jar.disabled",
            // Neither of these is a mod.
            "notes.txt",
            "config.toml",
        ] {
            tokio::fs::write(mods.join(name), b"x").await.unwrap();
        }
        // packwiz's index sits in the mods folder and is not a mod either.
        tokio::fs::create_dir_all(mods.join(".index")).await.unwrap();

        // A resource pack is not a mod, and neither is a record for a file
        // that has since been deleted outside the launcher.
        let packs = content_dir(&scratch.paths, "i", ContentKind::ResourcePack);
        tokio::fs::create_dir_all(&packs).await.unwrap();
        tokio::fs::write(packs.join("faithful.zip"), b"x").await.unwrap();
        let records = vec![
            record("jei.jar", ContentKind::Mod, "AAA", &[]),
            record("sodium.jar", ContentKind::Mod, "BBB", &[]),
            record("iris.jar", ContentKind::Mod, "CCC", &[]),
            record("deleted.jar", ContentKind::Mod, "DDD", &[]),
            record("faithful.zip", ContentKind::ResourcePack, "EEE", &[]),
        ];

        let mods_held = count(&scratch.paths, "i", ContentKind::Mod).await;
        assert_eq!(mods_held, 5, "every jar in mods/, and only those");
        // The "53 mods for 57 jars" shape, so this test is not passing by a
        // coincidence between the two numbers.
        assert_ne!(
            records.iter().filter(|r| r.kind == ContentKind::Mod).count(),
            mods_held,
            "the records and the folder have to disagree here or nothing is proved"
        );
        assert_eq!(
            count(&scratch.paths, "i", ContentKind::ResourcePack).await,
            1,
            "resource packs are counted as resource packs, not as mods"
        );

        let jars = crate::instance::jar::MetaCache::new();
        let listed = list_in(&mods, &records, ContentKind::Mod, &jars)
            .await
            .unwrap();
        assert_eq!(
            listed.len(),
            mods_held,
            "the count and the instance's own list must mean the same thing"
        );
        assert!(
            listed.iter().any(|i| i.file_name == "handdropped.jar"),
            "the untracked jar is the one the records would have missed"
        );
    }
}
