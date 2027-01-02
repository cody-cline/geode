//! Everything a person does to a server, wherever the server is and wherever they
//! are: what the app's commands do on this computer, and `geoded` does for an app
//! on another one.
//!
//! Each of these is a command in `commands.rs` of the same name, with the same
//! arguments, which only passes it on. A host is sent that name and those
//! arguments ([`call`]), so a server's page is one page and not two.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::events::EventSink;
use crate::instance::content::{ContentItem, ContentKind};
use crate::instance;
use crate::net::Progress;
use crate::providers::{self, Provider, Version};
use crate::share;
use crate::state::AppState;

/// What all of it is done with.
pub struct Control<'a> {
    pub state: &'a AppState,
    /// Where what happens is told: a window, or whoever watches a host.
    pub sink: EventSink,
    /// The most memory one server gets, where somebody set that.
    pub max_heap_mb: Option<u32>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerView {
    #[serde(flatten)]
    pub server: crate::server::Server,
    pub running: bool,
    /// What *this* server can do, rather than what its kind can. Cardboard
    /// makes a Fabric server take plugins, and the UI should not have to
    /// rediscover that from the content list.
    pub takes_plugins: bool,
    pub takes_mods: bool,
    pub can_add_cardboard: bool,
    /// Whether its software is in place, which is not the same as having a jar
    /// — modern Forge and NeoForge servers have none.
    pub installed: bool,
    /// The software's proper name — "NeoForge", not the "neoforge" the id uses.
    /// Sent rather than mapped in the UI, so there is one list of these.
    pub kind_name: String,
    /// Whether it hosts a world of its own. A proxy does not, so it has no
    /// place to put datapacks and no level to configure.
    pub has_world: bool,
    /// Whether Mojang's EULA has to be accepted before it will start. A proxy
    /// reads its own config format and never writes `eula.txt`.
    ///
    /// Its own field rather than read off [`Self::has_world`], which is the
    /// same boolean today for the same reason: one is about where a world
    /// lives and the other about whose licence applies, and a screen that
    /// asked the first question to answer the second would be right by
    /// coincidence. `ServerKind::needs_eula` is where the fact is decided.
    pub needs_eula: bool,
    /// The loader its mods are built for — "forge" for a Mohist server, not
    /// "mohist". Sent rather than derived in the UI so the hybrids stay right
    /// in one place: this is what a search has to be narrowed to, and getting
    /// it wrong is how a Forge server ends up being offered Fabric mods.
    pub mod_loader: Option<String>,
    /// How many plugins, mods, client mods and datapacks sit in this server's
    /// folders. Counted off the folders rather than off `content`, for the
    /// reason `server::content_count` gives: the records are what Geode
    /// installed, which is not what the server holds.
    pub content_count: usize,
    /// Why this computer cannot sandbox this server and what to do about it,
    /// or `None` when it can. Whether it wants a sandbox is in its settings.
    pub sandbox_missing: Option<&'static str>,
    /// Whether Geode can keep a server in its sandbox from the other devices on
    /// this network, which is what `allow_home_network` turns off.
    pub keeps_from_home: bool,
    /// Absolute paths to the uploaded images, resolved the same way an
    /// instance's are.
    pub icon_path: Option<String>,
    pub banner_path: Option<String>,
    /// The address this server's links were last taken at, while it is shared.
    /// What the lists compare against the address Geode can see now, to badge a
    /// server whose links have gone stale without opening its Share tab.
    pub last_link_address: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerPatch {
    pub name: Option<String>,
    pub notes: Option<String>,
    pub settings: Option<crate::server::ServerSettings>,
    /// The whole list, edited as a unit — there are only ever a handful.
    pub schedules: Option<Vec<crate::server::schedule::Schedule>>,
}

/// A server's sharing as its admin sees it, shared now or stopped.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerShareView {
    /// The server's password.
    pub code: String,
    pub link: Option<String>,
    /// The second link, for a player on the admin's own network, so they can
    /// click rather than type this machine's address. Beside `link`, never
    /// instead of it: it reaches no further than this network.
    pub local_link: Option<String>,
    pub include_config: bool,
    /// What happens to a player's own changes to the files in that folder.
    /// `None` while the folder is not sent at all.
    ///
    /// Answered even for a share that has chosen nothing, as the behaviour
    /// then in force — which is `enforce`, because replacing every file on
    /// every update is what sending a config folder has always done.
    pub config_policy: Option<share::manifest::Policy>,
    /// False while sharing is stopped. The password is kept either way.
    pub shared: bool,
    pub unsupported: Option<String>,
    /// The address this server's links were last taken at, if the admin has
    /// taken one. What the Share tab goes by to say the address has moved on
    /// since, and that those links lead nowhere now.
    pub last_link_address: Option<String>,
    /// How this server appears in its players' multiplayer list, once the
    /// admin has said. `None` means no row is written for anybody.
    pub listing: Option<share::manifest::Listing>,
    /// How much memory a player's game gets when they have not chosen for
    /// themselves. `None` leaves it to each player's own Geode.
    pub player_memory_mb: Option<u32>,
    /// What to offer them before they have: the server's own name, and a game
    /// address worked out from what is already known — or nothing to put in
    /// that field, when it cannot be worked out.
    pub suggested: crate::server::share::Suggestion,
    /// The address packs come down, shown beside the game address so the two
    /// cannot be mistaken for each other. `None` while none is known.
    pub pack_address: Option<String>,
    /// Mods this server does not allow its players to run, with the admin's
    /// reason for each. Empty unless they have said.
    pub forbidden: Vec<share::manifest::Forbidden>,
}

/// Do one of these by its name, for somebody on another computer.
macro_rules! calls {
    ($($name:ident($($arg:ident: $kind:ty),*))*) => {
        pub async fn call(cx: &Control<'_>, name: &str, args: serde_json::Value) -> Result<serde_json::Value> {
            match name {
                $(stringify!($name) => {
                    #[derive(Deserialize)]
                    #[serde(rename_all = "camelCase")]
                    struct Args { $($arg: $kind),* }
                    let Args { $($arg),* } = serde_json::from_value(args)
                        .map_err(|e| Error::msg(format!("{name} was asked with something else than it takes: {e}")))?;
                    Ok(serde_json::to_value(Box::pin($name(cx, $($arg),*)).await?)?)
                })*
                _ => Err(Error::msg(format!("this Geode does not know how to do '{name}'. Update it."))),
            }
        }

        /// Whether [`call`] can do something of this name.
        pub fn knows(name: &str) -> bool {
            [$(stringify!($name)),*].contains(&name)
        }
    };
}

calls! {
    server_report(id: String, log_name: Option<String>, live: Option<String>)
    server_commands(id: String)
    list_servers()
    get_server(id: String)
    create_server(name: String, kind: String, version: String)
    delete_server(id: String)
    update_server(id: String, patch: ServerPatch)
    accept_server_eula(id: String)
    add_cardboard(id: String)
    start_server(id: String)
    stop_server(id: String)
    kill_server(id: String)
    send_server_command(id: String, command: String)
    running_servers()
    list_server_content(id: String, kind: String)
    remove_server_content(id: String, kind: String, file: String)
    set_server_content_enabled(id: String, kind: String, file: String, enabled: bool)
    list_server_held_back(id: String)
    allow_server_held_back(id: String, files: Vec<crate::server::held_back::HeldBack>)
    about_held_back(id: String, files: Vec<crate::server::held_back::HeldBack>)
    delete_server_held_back(id: String, files: Vec<crate::server::held_back::HeldBack>)
    list_server_refused(id: String)
    server_refused_seen(id: String)
    check_server_content_updates(id: String)
    apply_server_content_update(id: String, provider: String, project_id: String, version_id: String, kind: String)
    link_untracked_server_content(id: String)
    install_server_content(id: String, provider: String, project_id: String, version_id: Option<String>, kind: String)
    move_server_mod(id: String, file: String, to_client: bool)
    set_server_mod_side(id: String, file: String, side: Option<String>)
    list_server_client_only_mods(id: String)
    list_server_missing_mods(id: String)
    add_server_missing_mods(id: String)
    set_server_mod_kept(id: String, kind: String, file: String, keep: bool)
    list_server_logs(id: String)
    read_server_log(id: String, name: String)
    delete_server_log(id: String, name: String)
    list_server_backups(id: String)
    create_server_backup(id: String)
    delete_server_backup(id: String, name: String)
    restore_server_backup(id: String, name: String)
    read_server_properties(id: String)
    game_port_clashes(id: String, port: Option<u16>)
    write_server_properties(id: String, properties: Vec<crate::server::properties::Property>)
    server_player_lists(id: String)
    server_online_players(id: String)
    add_to_server_list(id: String, list: String, target: String, reason: Option<String>, level: Option<u8>)
    remove_from_server_list(id: String, list: String, target: String, uuid: Option<String>)
    kick_server_player(id: String, name: String, reason: Option<String>)
    set_server_whitelist(id: String, on: bool)
    set_server_forbidden(id: String, forbidden: Vec<share::manifest::Forbidden>)
    set_server_listing(id: String, name: String, address: String)
    set_server_player_memory(id: String, memory_mb: Option<u32>)
    get_share_status()
    get_share_settings()
    recheck_router()
    set_share_settings(settings: crate::config::ShareConfig)
    get_server_share(id: String)
    share_server(id: String)
    unshare_server(id: String)
    set_server_share_config(id: String, include: bool, policy: Option<share::manifest::Policy>)
    get_server_settings_picker(id: String)
    set_server_settings_picks(id: String, picks: Vec<share::pack::Pick>)
    review_server_settings(id: String)
    push_server_settings(id: String, settings: Vec<crate::settings::push::Wanted>)
    share_link_copied(id: String)
    rotate_server_share_code(id: String)
    create_server_from_modpack(provider: String, project_id: String, version_id: Option<String>, kind: String, name: Option<String>)
    create_server_from_plan(plan: crate::plan::Plan, loader: String, game_version: String, name: Option<String>)
    clear_server_image(id: String, slot: String)
    cancel_task(id: String)
}

/// Costs one small read per server — `share.json`, then `share.link.json` for
/// the shared ones — on top of the `server.json` the list has already read,
/// plus the folder reads `server::content_count` names. The list is a folder
/// of servers, not a feed, so that stays in the noise; a separate command
/// would have cost the same reads and left the list able to disagree with
/// itself between refreshes.
pub(crate) async fn server_view(mut server: crate::server::Server, state: &AppState) -> ServerView {
    // The record can have come from another machine whole, links and all — see
    // [`instance::PackSource::with_its_providers_links`].
    server.pack = server.pack.map(instance::PackSource::with_its_providers_links);
    let media = state.paths.server_media(&server.id);
    ServerView {
        icon_path: media_path(&media, &server.icon),
        banner_path: media_path(&media, &server.banner),
        content_count: crate::server::content_count(&state.paths, &server.id).await,
        sandbox_missing: server.kind.sandbox_missing().await,
        #[cfg(target_os = "linux")]
        keeps_from_home: crate::sandbox::home::possible(),
        #[cfg(not(target_os = "linux"))]
        keeps_from_home: false,
        running: state.servers.is_running(&server.id),
        takes_plugins: server.takes_plugins(),
        takes_mods: server.takes_mods(),
        can_add_cardboard: server.can_add_cardboard(),
        installed: server.is_installed(),
        kind_name: server.kind.display_name().to_string(),
        needs_eula: server.kind.needs_eula(),
        has_world: !server.kind.is_proxy(),
        mod_loader: server.kind.mod_loader().map(str::to_string),
        last_link_address: crate::server::share::shared_link_address(&state.paths, &server.id)
            .await,
        // Moved last, so the capabilities above can still read it.
        server,
    }
}

/// A disabled mod is still worth listing — "I disabled it and it still breaks"
/// is information, and a reader cannot infer it from a name.
pub(crate) fn describe_content(name: &str, version: &str, enabled: bool) -> String {
    let base = if version.is_empty() {
        name.to_string()
    } else {
        format!("{name} {version}")
    };
    if enabled {
        base
    } else {
        format!("{base} [disabled]")
    }
}

/// Prefer the log file, fall back to whatever the console had.
///
/// The file is the better source — it covers the whole run — but a server that
/// died before writing one, or an instance launched from elsewhere, leaves only
/// what was captured live.
pub(crate) async fn pick_log(path: Result<std::path::PathBuf>, live: Option<String>) -> String {
    if let Ok(path) = path {
        if let Ok(text) = crate::diagnostics::tail_of(&path).await {
            if !text.trim().is_empty() {
                return text;
            }
        }
    }
    live.unwrap_or_default()
}

pub(crate) fn parse_server_kind(s: &str) -> Result<crate::server::ServerKind> {
    crate::server::ServerKind::parse(s)
        .ok_or_else(|| Error::msg(format!("unknown server type '{s}'")))
}

/// Which of a server's folders a new install goes into.
///
/// A mod Modrinth lists as not running on servers is kept for players in
/// Client mods rather than put where the server would load it. Only a fresh
/// install is routed: an update names its version and stays in the folder it
/// is in, and so does a project the server already has in Mods, where the
/// admin put it or kept it.
pub(crate) fn install_folder(
    asked: ContentKind,
    version_id: Option<&str>,
    project: &crate::providers::Project,
    records: &[crate::instance::content::ContentRecord],
) -> ContentKind {
    let in_mods = records.iter().any(|r| {
        r.kind == ContentKind::Mod
            && r.provider == project.provider.as_str()
            && r.project_id == project.id
    });
    if asked == ContentKind::Mod
        && version_id.is_none()
        && project.listed_side() == Some(crate::instance::jar::Side::Client)
        && !in_mods
    {
        ContentKind::ClientMod
    } else {
        asked
    }
}

pub(crate) fn players(state: &AppState) -> crate::server::players::Manager<'_> {
    crate::server::players::Manager {
        paths: &state.paths,
        servers: &state.servers,
        http: &state.http,
    }
}

pub(crate) fn parse_player_list(s: &str) -> Result<crate::server::players::PlayerList> {
    crate::server::players::PlayerList::parse(s)
        .ok_or_else(|| Error::msg(format!("unknown player list '{s}'")))
}

pub(crate) async fn share_view(
    state: &AppState,
    server: &crate::server::Server,
    share: &crate::server::share::ServerShare,
) -> ServerShareView {
    let config = state.config().await;
    let link = state
        .share
        .link_for(&state.paths, &config.share, share)
        .await
        .map(|link| share::link::for_the_web(&link.to_url()));
    let local_link = state
        .share
        .local_link_for(&state.paths, &config.share, share)
        .await
        .map(|link| share::link::for_the_web(&link.to_url()));
    // The address this machine is reachable at, whether or not the listener is
    // up: a link needs one that works *now*, but a suggestion for a settings
    // field is only "what would this be", and withholding it while the
    // listener is down would ask the admin to type what Geode knows.
    let status = state.share.status(&state.paths, &config.share).await;
    let reachable =
        share::service::reachable_address(&config.share, &status.mapping, status.detected);
    ServerShareView {
        code: share.code.display(),
        link,
        local_link,
        include_config: share.include_config,
        config_policy: share
            .include_config
            .then(|| share.settings.policy_for(std::path::Path::new("config"))),
        shared: share.shared,
        unsupported: share::pack::client_loader(server).err().map(|e| e.to_string()),
        last_link_address: crate::server::share::link_address(&state.paths, &server.id).await,
        listing: share.listing.clone(),
        player_memory_mb: share.player_memory_mb,
        suggested: crate::server::share::suggest(&state.paths, server, reachable.as_ref()).await,
        pack_address: reachable.map(|address| address.display()),
        forbidden: share.forbidden.clone(),
    }
}

/// The share state of a server that must be shared right now for the command
/// to mean anything.
pub(crate) async fn shared(state: &AppState, id: &str) -> Result<crate::server::share::ServerShare> {
    crate::server::share::load(&state.paths, id)
        .await?
        .filter(|share| share.shared)
        .ok_or_else(|| Error::msg("this server is not being shared"))
}

/// Refuse a public address that could only ever produce a link that does not
/// work, while the admin is still looking at the setting.
pub(crate) fn check_public_address(address: &str, port: u16) -> Result<()> {
    let parsed = share::link::Address::parse(address, port)
        .map_err(|e| Error::msg(format!("that public address cannot be used: {e}")))?;

    // An address nobody else can connect to: every player would reach their
    // own machine, or nothing. The same test a game address is held to, so
    // the two cannot drift apart.
    if let Some(ip) = parsed.unreachable_ip() {
        return Err(Error::msg(format!(
            "{ip} is not an address players can connect to — use this machine's public address, or a domain or tunnel"
        )));
    }

    // Built into a real link and read back, exactly as a player's Geode will:
    // an address the parser accepts can still make a link too long to read.
    let sample = share::link::Link {
        pin: matches!(parsed, share::link::Address::Direct { .. }).then_some(share::link::Pin([0; 32])),
        address: parsed,
        code: share::code::Code::generate(),
    };
    share::link::Link::parse(&sample.to_url())
        .map(|_| ())
        .map_err(|e| Error::msg(format!("links made with that public address would not work: {e}")))
}

/// Resolve a plan and find the target that was asked for, as its index into
/// the resolution.
///
/// Re-resolved rather than trusting a target round-tripped through the
/// frontend: the per-mod verdicts decide which file each mod gets, and they
/// are cheap to recompute against the session cache.
///
/// The index rather than the target itself, because a `PlanTarget` borrows from
/// the resolution it was found in.
///
/// Both callers have already made a progress job and registered its cancel flag
/// by the time they get here, so a failure is ended here too: the dock drops a
/// job only when it hears one is done, and a resolve that Modrinth cannot answer
/// would otherwise leave a bar and a live flag behind for the rest of the
/// session.
pub(crate) async fn resolved_target(
    state: &AppState,
    plan: &crate::plan::Plan,
    loader: &str,
    game_version: &str,
    cf_key: Option<&str>,
    progress: &Progress,
) -> Result<(crate::plan::resolve::Resolution, usize)> {
    let found: Result<(crate::plan::resolve::Resolution, usize)> = async {
        let matrix = state.connector.get(&state.http).await.unwrap_or_default();
        // A saved plan's mods, as in `resolve_plan`: no instance, so no
        // record, so no override to honour.
        let no_overrides = std::collections::HashSet::new();
        let resolution = crate::plan::resolve::resolve(
            &state.http,
            &plan.mods,
            &no_overrides,
            &matrix,
            &state.plan_support,
            cf_key,
            progress,
        )
        .await?;

        let chosen = resolution
            .targets
            .iter()
            .position(|t| t.loader == loader && t.game_version == game_version)
            .ok_or_else(|| {
                Error::msg(format!(
                    "{loader} {game_version} is no longer one of this plan's options — \
                     resolve it again"
                ))
            })?;
        Ok((resolution, chosen))
    }
    .await;

    if let Err(e) = &found {
        state.clear_cancel(progress.id());
        progress.fail(&e.to_string()).await;
    }
    found
}

pub(crate) fn parse_kind(s: &str) -> Result<ContentKind> {
    ContentKind::parse(s).ok_or_else(|| Error::msg(format!("unknown content type '{s}'")))
}

/// Close out a job in the dock, whichever way it went.
pub(crate) async fn finish<T>(progress: &Progress, result: Result<T>) -> Result<T> {
    progress.settle(&result).await;
    result
}

/// An uploaded image's full path, if it is still there.
pub(crate) fn media_path(dir: &std::path::Path, name: &Option<String>) -> Option<String> {
    let path = crate::paths::media_file(dir, name.as_ref()?)?;
    path.is_file().then(|| path.to_string_lossy().to_string())
}

/// Which picture is being set.
pub(crate) fn parse_slot(slot: &str) -> Result<&'static str> {
    match slot {
        "icon" => Ok("icon"),
        "banner" => Ok("banner"),
        _ => Err(Error::msg("unknown image slot")),
    }
}

/// Copy a chosen image into an owner's `media` folder and hand back its name.
///
/// The name carries a timestamp rather than being just `icon.png`: the webview
/// caches by URL, and reusing a name leaves it showing the picture you replaced.
pub(crate) async fn store_image(dir: &std::path::Path, slot: &str, source: &str) -> Result<String> {
    /// Generous for artwork, small enough that a mistaken video is refused.
    const MAX_BYTES: u64 = 8 * 1024 * 1024;

    let source = std::path::PathBuf::from(source);
    let ext = source
        .extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .filter(|e| matches!(e.as_str(), "png" | "jpg" | "jpeg" | "webp" | "gif"))
        .ok_or_else(|| Error::msg("pick a PNG, JPEG, WebP or GIF"))?;

    let size = tokio::fs::metadata(&source)
        .await
        .map_err(|_| Error::msg("that file could not be read"))?
        .len();
    if size > MAX_BYTES {
        return Err(Error::msg("that image is larger than 8 MB"));
    }

    tokio::fs::create_dir_all(dir).await?;
    let name = format!("{slot}-{}.{ext}", chrono::Utc::now().timestamp_millis());
    tokio::fs::copy(&source, dir.join(&name)).await?;
    Ok(name)
}

/// Remove the picture another one, or none, has taken the place of.
///
/// Only out of the media folder: the old name is whatever the record held, and
/// a record can have come from another machine.
pub(crate) async fn drop_image(dir: &std::path::Path, old: Option<String>, next: Option<&String>) {
    let Some(old) = old.filter(|old| Some(old) != next) else {
        return;
    };
    if let Some(path) = crate::paths::media_file(dir, &old) {
        let _ = tokio::fs::remove_file(path).await;
    }
}

/// Start or stop the pack server to match what is shared now.
pub(crate) async fn reconcile_sharing(cx: &Control<'_>) {
    cx.state.share.reconcile(cx.state, Some(cx.sink.clone())).await;
}

/// The same, for a server.
pub async fn server_report(
    cx: &Control<'_>,
    id: String,
    log_name: Option<String>,
    live: Option<String>,
) -> Result<String> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;

    let mut facts = vec![
        ("Minecraft".to_string(), server.mc_version.clone()),
        (
            "Software".to_string(),
            format!("{} {}", server.kind.display_name(), server.build),
        ),
        ("Memory".to_string(), format!("{} MB", server.settings.memory_mb)),
    ];
    if let Some(major) = server.java_major {
        facts.push(("Java".to_string(), major.to_string()));
    }
    if let Some(args) = &server.settings.java_args {
        facts.push(("Java arguments".to_string(), args.clone()));
    }

    // A hybrid runs both, and which one a broken thing came from is exactly
    // what a reader needs to know.
    let mut content = Vec::new();
    for kind in [ContentKind::Mod, ContentKind::Plugin] {
        if (kind == ContentKind::Mod && !server.takes_mods())
            || (kind == ContentKind::Plugin && !server.takes_plugins())
        {
            continue;
        }
        let dir = crate::server::content_dir(&state.paths, &id, kind).await?;
        let items = crate::instance::content::list_in(&dir, &server.content, kind, &state.jars)
            .await
            .unwrap_or_default();
        for item in items {
            let label = describe_content(&item.name, &item.version, item.enabled);
            content.push(match kind {
                ContentKind::Plugin => format!("{label} (plugin)"),
                _ => label,
            });
        }
    }

    let subject = crate::diagnostics::Subject {
        kind: "server",
        name: server.name.clone(),
        facts,
        content,
        crash_dir: Some(crate::server::logs::crash_dir(&state.paths, &id)),
    };

    let log = pick_log(
        crate::server::logs::path(&state.paths, &id, log_name.as_deref().unwrap_or("latest.log")),
        live,
    )
    .await;
    Ok(crate::diagnostics::report(&subject, &log).await)
}

/// Every command this server has, as the server itself reported them.
///
/// Written by the probe that rides along on the server's own JVM, so it covers
/// vanilla, every mod and every plugin alike, and needs nobody to join. Empty
/// until the server has run once — there is nowhere else this could be known
/// from, since a mod declares its commands nowhere but in its code.
pub async fn server_commands(
    cx: &Control<'_>,
    id: String,
) -> Result<Vec<crate::server::probe::CommandNode>> {
    let state = cx.state;
    Ok(crate::server::probe::read(&state.paths, &id).await)
}

pub async fn list_servers(
    cx: &Control<'_>,
) -> Result<Vec<ServerView>> {
    let state = cx.state;
    let servers = crate::server::list(&state.paths).await?;
    let mut views = Vec::with_capacity(servers.len());
    for server in servers {
        views.push(server_view(server, state).await);
    }
    Ok(views)
}

pub async fn get_server(
    cx: &Control<'_>,
    id: String,
) -> Result<ServerView> {
    let state = cx.state;
    Ok(server_view(crate::server::load(&state.paths, &id).await?, state).await)
}

/// Create the server and put its jar in place.
pub async fn create_server(
    cx: &Control<'_>,
    name: String,
    kind: String,
    version: String,
) -> Result<ServerView> {
    let state = cx.state;
    let kind = parse_server_kind(&kind)?;
    let mut server = crate::server::create(&state.paths, name, kind, version).await?;

    let progress = Progress::new(cx.sink.clone(), format!("server:{}", server.id));
    // So that a device managing this computer cannot start the same install
    // beside this one.
    let _job = state.jobs.claim(progress.id());
    state.register_cancel(progress.id(), progress.cancel_flag());
    let result =
        crate::server::install::install_jar(&state.http, &state.paths, &mut server, &progress).await;
    state.clear_cancel(progress.id());

    match result {
        Ok(()) => {
            progress.finish().await;
            Ok(server_view(server, state).await)
        }
        Err(e) => {
            // The folder stays: a server with no jar is something the UI can
            // offer to retry, and deleting it would throw away the name and
            // settings the user just chose.
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

pub async fn delete_server(
    cx: &Control<'_>,
    id: String,
) -> Result<()> {
    let state = cx.state;
    let hold = state.servers.hold(&id, "stop the server before deleting it")?;
    let deleted = crate::server::delete(&state.paths, &id).await;
    drop(hold);
    state.manage.console.forget(&id);
    // Whichever way the delete went. If that was the last one shared, the pack
    // server and the router's port go too, rather than staying open for a
    // server that no longer exists.
    reconcile_sharing(cx).await;
    deleted
}

pub async fn update_server(
    cx: &Control<'_>,
    id: String,
    patch: ServerPatch,
) -> Result<ServerView> {
    let state = cx.state;
    let mut server = crate::server::load(&state.paths, &id).await?;
    if let Some(name) = patch.name {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(Error::msg("the server needs a name"));
        }
        server.name = name;
    }
    if let Some(notes) = patch.notes {
        server.notes = notes;
    }
    if let Some(settings) = patch.settings {
        server.settings = settings;
    }
    if let Some(mut schedules) = patch.schedules {
        // A new schedule is stamped as if it had just run, so adding one does
        // not immediately fire it.
        let now = chrono::Utc::now().timestamp();
        for schedule in &mut schedules {
            if schedule.last_run.is_none() {
                schedule.last_run = Some(now);
            }
        }
        server.schedules = schedules;
    }
    server.save(&state.paths).await?;
    Ok(server_view(server, state).await)
}

/// Record that the user accepted Mojang's EULA, and write `eula.txt`.
///
/// Its own command because it is the user's act: the UI asks, they answer, and
/// only then does the file exist.
pub async fn accept_server_eula(
    cx: &Control<'_>,
    id: String,
) -> Result<ServerView> {
    let state = cx.state;
    let mut server = crate::server::load(&state.paths, &id).await?;
    crate::server::accept_eula(&state.paths, &mut server).await?;
    Ok(server_view(server, state).await)
}

/// Install Cardboard, which lets a Fabric server load Bukkit plugins.
///
/// Its own command rather than an ordinary mod install because of what it
/// changes: the `plugins` folder means nothing until Cardboard is there to read
/// it, and afterwards this server should be offered plugins it could not run
/// before.
pub async fn add_cardboard(
    cx: &Control<'_>,
    id: String,
) -> Result<ServerView> {
    let state = cx.state;
    let mut server = crate::server::load(&state.paths, &id).await?;

    if server.kind.takes_plugins() {
        return Err(Error::msg(format!(
            "a {} server already runs Bukkit plugins on its own",
            server.kind.display_name()
        )));
    }
    if !matches!(
        server.kind,
        crate::server::ServerKind::Fabric | crate::server::ServerKind::Quilt
    ) {
        return Err(Error::msg(format!(
            "Cardboard is a Fabric mod, so it cannot run on a {} server",
            server.kind.display_name()
        )));
    }
    if server.has_cardboard() {
        return Err(Error::msg("Cardboard is already installed here"));
    }

    let progress = Progress::new(cx.sink.clone(), format!("server:{}", server.id));
    progress.stage("Finding Cardboard", 1).await;

    // One block, one failure path: every step below can fail, and the dock
    // drops a job only when it hears one is done, so a step that returned
    // straight out would leave its bar there for the rest of the session.
    let result = async {
        let slug = crate::server::CARDBOARD_SLUG;
        let project = providers::project(&state.http, Provider::Modrinth, slug, None).await?;
        // Quilt runs Fabric mods, and Cardboard only publishes for Fabric.
        let versions = providers::versions(
            &state.http,
            Provider::Modrinth,
            slug,
            Some(&server.mc_version),
            Some("fabric"),
            None,
        )
        .await?;
        let best = crate::install::content::pick_best(&versions).ok_or_else(|| {
            Error::msg(format!(
                "Cardboard has no build for Minecraft {}",
                server.mc_version
            ))
        })?;
        progress.advance(1, &project.name).await;

        let run = state.paths.server_run(&server.id);
        progress.stage("Installing Cardboard", 1).await;
        crate::install::content::install_into(
            &state.http,
            &run.join(ContentKind::Mod.folder()),
            &mut server.content,
            best,
            ContentKind::Mod,
            &project.name,
            project.icon_url.clone(),
            Some(project.slug.clone()),
            false,
            project.listed_side(),
            crate::install::blocked::Fallback::live(&progress),
        )
        .await?;

        // The folder a plugin gets dropped into should exist before anyone goes
        // looking for it.
        tokio::fs::create_dir_all(run.join(ContentKind::Plugin.folder())).await?;
        server.save_if_present(&state.paths).await
    }
    .await;

    if let Err(e) = result {
        progress.fail(&e.to_string()).await;
        return Err(e);
    }
    progress.finish().await;

    Ok(server_view(server, state).await)
}

pub async fn start_server(
    cx: &Control<'_>,
    id: String,
) -> Result<crate::server::run::ServerStart> {
    let state = cx.state;
    crate::server::run::start(
        &cx.sink.clone(),
        &state.paths,
        &state.http,
        &state.servers,
        &id,
        cx.max_heap_mb,
    )
    .await
}

/// Ask the server to stop the way an operator would, so it saves first.
pub async fn stop_server(
    cx: &Control<'_>,
    id: String,
) -> Result<bool> {
    let state = cx.state;
    Ok(state.servers.stop(&id))
}

pub async fn kill_server(
    cx: &Control<'_>,
    id: String,
) -> Result<bool> {
    let state = cx.state;
    Ok(state.servers.kill(&id))
}

pub async fn send_server_command(
    cx: &Control<'_>,
    id: String,
    command: String,
) -> Result<bool> {
    let state = cx.state;
    Ok(state.servers.send(&id, &command))
}

pub async fn running_servers(
    cx: &Control<'_>,
) -> Result<Vec<String>> {
    let state = cx.state;
    Ok(state.servers.running_ids())
}

/// Plugins or mods installed in a server, read from the folder itself.
pub async fn list_server_content(
    cx: &Control<'_>,
    id: String,
    kind: String,
) -> Result<Vec<ContentItem>> {
    let state = cx.state;
    let kind = parse_kind(&kind)?;
    let server = crate::server::load(&state.paths, &id).await?;
    let dir = crate::server::content_dir(&state.paths, &id, kind).await?;
    instance::content::list_in(&dir, &server.content, kind, &state.jars).await
}

pub async fn remove_server_content(
    cx: &Control<'_>,
    id: String,
    kind: String,
    file: String,
) -> Result<()> {
    let state = cx.state;
    let kind = parse_kind(&kind)?;
    let mut server = crate::server::load(&state.paths, &id).await?;
    let dir = crate::server::content_dir(&state.paths, &id, kind).await?;
    instance::content::remove_in(&dir, &mut server.content, kind, &file).await?;
    server.save(&state.paths).await?;
    crate::server::held_back::removed(&dir.join(&file)).await
}

pub async fn set_server_content_enabled(
    cx: &Control<'_>,
    id: String,
    kind: String,
    file: String,
    enabled: bool,
) -> Result<String> {
    let state = cx.state;
    let kind = parse_kind(&kind)?;
    let dir = crate::server::content_dir(&state.paths, &id, kind).await?;
    let now = instance::content::set_enabled_in(&dir, &file, enabled).await?;
    crate::server::held_back::renamed(&dir.join(&file), &dir.join(&now)).await?;
    Ok(now)
}

/// Copy files the user picked into one of a server's folders.
///
/// The same affordance an instance has. Nothing is looked up: a file put here
/// by hand stays untracked until something identifies it, exactly as it would
/// in an instance.
pub async fn add_local_server_content(
    cx: &Control<'_>,
    id: String,
    kind: String,
    files: Vec<String>,
) -> Result<usize> {
    let state = cx.state;
    let kind = parse_kind(&kind)?;
    let dir = crate::server::content_dir(&state.paths, &id, kind).await?;
    tokio::fs::create_dir_all(&dir).await?;
    let servers = tokio::fs::canonicalize(state.paths.servers()).await?;

    let mut added = 0;
    for file in files {
        let source = std::path::PathBuf::from(&file);
        let Some(name) = source.file_name() else {
            continue;
        };
        if tokio::fs::copy(&source, dir.join(name)).await.is_ok() {
            added += 1;
            // The file picked, and not the copy, which a running server could
            // have changed by now. One out of a server's own folder is no more
            // the admin's for being copied, so nothing says that it is.
            let from = tokio::fs::canonicalize(&source).await?;
            if !from.starts_with(&servers) {
                let picked = crate::net::sha256_file(&from).await?;
                crate::server::held_back::put(&dir.join(name), picked).await?;
            }
        }
    }
    Ok(added)
}

/// Take a server's icon or banner away.
pub async fn clear_server_image(cx: &Control<'_>, id: String, slot: String) -> Result<ServerView> {
    set_server_image(cx, id, slot, None).await
}

/// Stop a job that says how far it is under this name.
pub async fn cancel_task(cx: &Control<'_>, id: String) -> Result<bool> {
    Ok(cx.state.cancel(&id))
}

/// What this server was kept from connecting to on the home network lately.
pub async fn list_server_refused(
    cx: &Control<'_>,
    id: String,
) -> Result<Vec<crate::server::refused::Refused>> {
    crate::server::refused::list(&cx.state.paths, &id).await
}

/// The admin has been asked about those, so not to ask again.
pub async fn server_refused_seen(cx: &Control<'_>, id: String) -> Result<()> {
    crate::server::refused::seen(&cx.state.paths, &id).await
}

/// What this server put among its own mods and plugins while it ran, which it
/// does not load and players do not get until the admin says so.
pub async fn list_server_held_back(
    cx: &Control<'_>,
    id: String,
) -> Result<Vec<crate::server::held_back::HeldBack>> {
    let state = cx.state;
    crate::server::held_back::list(&state.paths.server_run(&id)).await
}

/// Let some of those through, once the admin has said yes to each by name
/// outside the window.
///
/// That is asked where the admin is: see [`about_held_back`].
pub async fn allow_server_held_back(
    cx: &Control<'_>,
    id: String,
    files: Vec<crate::server::held_back::HeldBack>,
) -> Result<()> {
    crate::server::held_back::allow(&cx.state.paths.server_run(&id), files).await
}

/// What to ask the admin before [`allow_server_held_back`].
pub async fn about_held_back(
    cx: &Control<'_>,
    id: String,
    files: Vec<crate::server::held_back::HeldBack>,
) -> Result<String> {
    let paths = &cx.state.paths;
    let server = crate::server::load(paths, &id).await?;
    crate::server::held_back::question(&paths.server_run(&id), &server.name, &files).await
}

/// Delete some of those.
pub async fn delete_server_held_back(
    cx: &Control<'_>,
    id: String,
    files: Vec<crate::server::held_back::HeldBack>,
) -> Result<()> {
    let state = cx.state;
    crate::server::held_back::delete(&state.paths.server_run(&id), &files).await
}

/// Newer versions available for what is installed in a server.
pub async fn check_server_content_updates(
    cx: &Control<'_>,
    id: String,
) -> Result<Vec<crate::install::content::UpdateCandidate>> {
    let state = cx.state;
    let config = state.config().await;
    let server = crate::server::load(&state.paths, &id).await?;
    let progress = Progress::new(cx.sink.clone(), format!("updates:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    let result = crate::install::content::check_updates(
        &state.http,
        &server.content,
        &server.mc_version,
        server.kind.mod_loader(),
        config.effective_curseforge_key().as_deref(),
        &progress,
    )
    .await;

    state.clear_cancel(progress.id());
    if let Err(e) = &result {
        progress.fail(&e.to_string()).await;
    }
    result
}

/// Install a named newer version over what a server has.
///
/// The kind travels with it because a server's folders are not implied by the
/// project: the same file is a mod in one folder and a plugin in another.
pub async fn apply_server_content_update(
    cx: &Control<'_>,
    id: String,
    provider: String,
    project_id: String,
    version_id: String,
    kind: String,
) -> Result<crate::install::content::InstallReport> {
    install_server_content(cx, id, provider, project_id, Some(version_id), kind).await
}

/// Identify files dropped into a server's folders by hand, by their hashes.
pub async fn link_untracked_server_content(
    cx: &Control<'_>,
    id: String,
) -> Result<crate::install::content::LinkReport> {
    let state = cx.state;
    let mut server = crate::server::load(&state.paths, &id).await?;
    let progress = Progress::new(cx.sink.clone(), format!("link:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    // Only the folders this server actually has. Looking in the others would
    // hash nothing and report on a folder that does not exist.
    let mut wanted = Vec::new();
    if server.takes_mods() {
        wanted.extend([ContentKind::Mod, ContentKind::ClientMod]);
    }
    if server.takes_plugins() {
        wanted.push(ContentKind::Plugin);
    }
    if !server.kind.is_proxy() {
        wanted.push(ContentKind::DataPack);
    }

    let mut folders = Vec::new();
    for kind in wanted {
        // The only one that can have no folder is a datapack, and the mods and
        // plugins are still worth linking without it.
        if let Ok(dir) = crate::server::content_dir(&state.paths, &id, kind).await {
            folders.push((kind, dir));
        }
    }

    let result = crate::install::content::link_untracked_in(
        &state.http,
        &folders,
        &mut server.content,
        &state.jars,
        state.cf_key().await.as_deref(),
        &progress,
    )
    .await;

    state.clear_cancel(progress.id());
    match result {
        Ok(report) => {
            server.save_if_present(&state.paths).await?;
            Ok(report)
        }
        Err(e) => {
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

/// Install a plugin or mod into a server.
///
/// The caller says which it is, because the two live in different folders and
/// a project's own type cannot always tell them apart — Modrinth lists plenty
/// of multi-platform projects as mods that are equally plugins.
pub async fn install_server_content(
    cx: &Control<'_>,
    id: String,
    provider: String,
    project_id: String,
    version_id: Option<String>,
    kind: String,
) -> Result<crate::install::content::InstallReport> {
    let state = cx.state;
    let provider = Provider::parse(&provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let kind = parse_kind(&kind)?;
    let cf_key = state.cf_key().await;

    let mut server = crate::server::load(&state.paths, &id).await?;
    let project = providers::project(&state.http, provider, &project_id, cf_key.as_deref()).await?;
    let kind = install_folder(kind, version_id.as_deref(), &project, &server.content);

    // SpigotMC lists Bukkit plugins and nothing else. A proxy speaks its own
    // plugin API and would take the jar, write it into plugins/, and fail at
    // start-up for a reason nothing had mentioned.
    if provider == Provider::Spiget && kind == ContentKind::Plugin {
        let speaks_bukkit = server
            .plugin_loaders()
            .iter()
            .any(|l| *l == "bukkit" || *l == "spigot");
        if !speaks_bukkit {
            return Err(Error::msg(format!(
                "{} is a Bukkit plugin, and a {} server does not load those. \
                 Look for a {} plugin instead.",
                project.name,
                server.kind.display_name(),
                server
                    .plugin_loaders()
                    .first()
                    .copied()
                    .unwrap_or("different"),
            )));
        }
    }

    // A Paper server runs Paper, Spigot and Bukkit plugins alike, so each is
    // tried in turn rather than insisting on the most specific one.
    // Asked of the server rather than its kind: a Fabric server with Cardboard
    // installed takes Bukkit plugins, and the kind alone cannot know that.
    let loaders: Vec<&str> = match kind {
        ContentKind::Plugin => server.plugin_loaders(),
        ContentKind::Mod | ContentKind::ClientMod => server.kind.mod_loader().into_iter().collect(),
        _ => Vec::new(),
    };

    // Falling back to "any loader" is right for a plugin and wrong for a mod.
    // Plugins are routinely published with no loader tag at all — most of
    // SpigotMC predates the idea — so insisting on one would refuse files that
    // work. A mod always declares its loader, so an untagged match is not a
    // lenient reading of the metadata, it is a Fabric jar being put into a
    // Forge server, where it will not load and will not say why.
    let allow_any_loader = !matches!(kind, ContentKind::Mod | ContentKind::ClientMod);
    let attempts: Vec<Option<&str>> = loaders
        .iter()
        .map(|l| Some(*l))
        .chain(allow_any_loader.then_some(None))
        .collect();

    let mut chosen: Option<Version> = None;
    for loader in attempts {
        let versions = providers::versions(
            &state.http,
            provider,
            &project_id,
            Some(&server.mc_version),
            loader,
            cf_key.as_deref(),
        )
        .await
        .unwrap_or_default();

        if let Some(want) = &version_id {
            if let Some(exact) = versions.iter().find(|v| &v.id == want) {
                chosen = Some(exact.clone());
                break;
            }
        } else if let Some(best) = crate::install::content::pick_best_or_blocked(&versions) {
            chosen = Some(best.clone());
            break;
        }
        // Only fall through to an unfiltered query when there was a filter to
        // drop; otherwise the last pass repeats the first.
        if loaders.is_empty() {
            break;
        }
    }

    let version = chosen.ok_or_else(|| {
        Error::msg(format!(
            "{} has no build for {} {}",
            project.name,
            server.kind.display_name(),
            server.mc_version
        ))
    })?;

    let dir = crate::server::content_dir(&state.paths, &id, kind).await?;
    let progress = Progress::new(cx.sink.clone(), format!("server-content:{id}:{project_id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    // The same walk an instance gets, from the same code: a mod that needs
    // three others brings the three. The loader is whichever one matched the
    // version above, so a plugin's dependencies are looked up as plugins.
    let dep_loader = loaders.first().copied().unwrap_or_default();
    let mc_version = server.mc_version.clone();
    let result = crate::install::content::install_with_dependencies_into(
        &state.http,
        &dir,
        &mut server.content,
        &version,
        &project,
        kind,
        &mc_version,
        dep_loader,
        cf_key.as_deref(),
        &progress,
    )
    .await;

    // Saved either way: a walk that failed part-way through still put files on
    // disk, and a record list that does not mention them is worse than none.
    let _ = server.save_if_present(&state.paths).await;

    state.clear_cancel(progress.id());
    match result {
        Ok(report) => {
            progress.finish().await;
            Ok(report)
        }
        Err(e) => {
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

/// Move a server's mod between Mods and Client mods, record and all.
///
/// Refused while the server runs. The loader read `mods/` when it started, so
/// a move would change nothing until a restart, and the Content tab would
/// stop describing the server that is running.
pub async fn move_server_mod(
    cx: &Control<'_>,
    id: String,
    file: String,
    to_client: bool,
) -> Result<()> {
    let state = cx.state;
    let _hold = state
        .servers
        .hold(&id, "Stop the server before moving mods between folders")?;
    let mut server = crate::server::load(&state.paths, &id).await?;
    crate::server::move_mod(&state.paths, &mut server, &file, to_client).await?;
    server.save(&state.paths).await
}

/// Say which side one of a server's mods belongs on, or hand the question back.
///
/// `side` is `client`, `server`, `both`, or nothing at all to go back to what
/// the jar and the listing work out between them. Allowed while the server
/// runs: no file moves, and what changes is what its pack tells players.
pub async fn set_server_mod_side(
    cx: &Control<'_>,
    id: String,
    file: String,
    side: Option<String>,
) -> Result<()> {
    let state = cx.state;
    let side = match side.as_deref() {
        None | Some("") => None,
        Some("client") => Some(crate::instance::jar::Side::Client),
        Some("server") => Some(crate::instance::jar::Side::Server),
        Some("both") => Some(crate::instance::jar::Side::Both),
        Some(other) => {
            return Err(Error::msg(format!(
                "'{other}' is not a side — say client, server or both"
            )))
        }
    };
    let mut server = crate::server::load(&state.paths, &id).await?;
    crate::server::set_mod_side(&state.paths, &mut server, &file, side).await?;
    server.save(&state.paths).await
}

/// The mods in a server's Mods folder that only the platform's listing calls
/// client-side — the offer, which nothing acts on until the admin does.
///
/// Starting the server moves out the ones whose own jars declare themselves
/// client-only. These are the ones it leaves, because a listing can be wrong
/// and a mod taken out of a server on its word would simply be missing there.
pub async fn list_server_client_only_mods(
    cx: &Control<'_>,
    id: String,
) -> Result<Vec<crate::server::ListedClientOnly>> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;
    crate::server::listed_client_only(&state.paths, &server, &state.jars).await
}

/// What a server's mods need and it does not have.
pub async fn list_server_missing_mods(
    cx: &Control<'_>,
    id: String,
) -> Result<Vec<crate::install::content::Missing>> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;
    crate::server::missing_mods(&state.paths, &server, &state.jars).await
}

/// Install what a server's mods need and it does not have.
pub async fn add_server_missing_mods(
    cx: &Control<'_>,
    id: String,
) -> Result<crate::install::content::InstallReport> {
    let state = cx.state;
    let mut server = crate::server::load(&state.paths, &id).await?;
    let cf_key = state.cf_key().await;
    let progress = Progress::new(cx.sink.clone(), format!("server-missing:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());
    let result = crate::server::add_missing(
        &state.http,
        &state.paths,
        &mut server,
        cf_key.as_deref(),
        &state.jars,
        &progress,
    )
    .await;
    // Either way, as `install_server_content` does: what did go in is there.
    let _ = server.save_if_present(&state.paths).await;
    state.clear_cancel(progress.id());
    progress.settle(&result).await;
    result
}

/// Keep one of a server's mods off the packs it writes, or stop keeping it.
///
/// The server goes on loading the file; no pack carries it. Allowed while the
/// server runs, and the next pack a player downloads is the one that changes.
pub async fn set_server_mod_kept(
    cx: &Control<'_>,
    id: String,
    kind: String,
    file: String,
    keep: bool,
) -> Result<()> {
    let state = cx.state;
    let kind = parse_kind(&kind)?;
    let mut server = crate::server::load(&state.paths, &id).await?;
    crate::server::set_mod_kept(&state.paths, &mut server, kind, &file, keep).await?;
    server.save(&state.paths).await
}

/// The server's logs: the one it is writing now, and the ones it rotated.
pub async fn list_server_logs(
    cx: &Control<'_>,
    id: String,
) -> Result<Vec<crate::server::logs::LogFile>> {
    let state = cx.state;
    crate::server::logs::list(&state.paths, &id).await
}

/// One log as text, decompressed if it has been rotated.
pub async fn read_server_log(
    cx: &Control<'_>,
    id: String,
    name: String,
) -> Result<String> {
    let state = cx.state;
    crate::server::logs::read(&state.paths, &id, &name).await
}

pub async fn delete_server_log(
    cx: &Control<'_>,
    id: String,
    name: String,
) -> Result<()> {
    let state = cx.state;
    crate::server::logs::delete(&state.paths, &id, &name).await
}

pub async fn list_server_backups(
    cx: &Control<'_>,
    id: String,
) -> Result<Vec<crate::server::backup::BackupInfo>> {
    let state = cx.state;
    crate::server::backup::list(&state.paths, &id).await
}

pub async fn create_server_backup(
    cx: &Control<'_>,
    id: String,
) -> Result<crate::server::backup::BackupInfo> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;
    let progress = Progress::new(cx.sink.clone(), format!("server-backup:{id}"));
    // No cancel flag is registered, so the dock's Cancel does nothing here on
    // purpose: whether a half-written archive is safe to abandon is undecided.
    // Registering one would not be enough on its own either — `backup::create`
    // zips the whole run directory inside one `spawn_blocking` with nowhere to
    // read the flag.

    let result =
        crate::server::backup::create(&state.paths, &state.servers, &id, &progress).await;
    match result {
        Ok(info) => {
            progress.finish().await;
            // Retention is the point of the setting; applying it only when a
            // new backup lands keeps the folder bounded without a sweeper.
            if let Some(keep) = server.settings.keep_backups {
                let _ = crate::server::backup::prune(&state.paths, &id, keep as usize).await;
            }
            Ok(info)
        }
        Err(e) => {
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

pub async fn delete_server_backup(
    cx: &Control<'_>,
    id: String,
    name: String,
) -> Result<()> {
    let state = cx.state;
    crate::server::backup::delete(&state.paths, &id, &name).await
}

/// Unpack a backup over the server's files. When that is refused is
/// [`crate::server::backup::restore`]'s to say.
pub async fn restore_server_backup(
    cx: &Control<'_>,
    id: String,
    name: String,
) -> Result<()> {
    let state = cx.state;
    let progress = Progress::new(cx.sink.clone(), format!("server-restore:{id}"));
    let result =
        crate::server::backup::restore(&state.paths, &state.servers, &id, &name, &progress).await;
    finish(&progress, result).await
}

/// The server's own `server.properties`. Empty until it has been started once,
/// because the server writes that file rather than us.
pub async fn read_server_properties(
    cx: &Control<'_>,
    id: String,
) -> Result<Vec<crate::server::properties::Property>> {
    let state = cx.state;
    crate::server::properties::read(&state.paths, &id).await
}

/// The other servers already set to this game port, by name.
///
/// Asked as the port is being set, so a clash is said then rather than when
/// the second server fails to start. Said, not enforced — see
/// [`crate::server::properties::clashes`] for why, and for what it cannot see.
/// `port` is what the admin has typed; without one, the port this server
/// already has.
pub async fn game_port_clashes(
    cx: &Control<'_>,
    id: String,
    port: Option<u16>,
) -> Result<Vec<String>> {
    let state = cx.state;
    crate::server::properties::clashes(&state.paths, &id, port).await
}

pub async fn write_server_properties(
    cx: &Control<'_>,
    id: String,
    properties: Vec<crate::server::properties::Property>,
) -> Result<()> {
    let state = cx.state;
    crate::server::properties::write(&state.paths, &id, &properties).await
}

/// The whitelist, the operators and both ban lists, read from the files
/// Minecraft itself writes, plus what this server's console can be asked.
///
/// Read from the files whether or not the server is running: it keeps them
/// current as it changes them. Only writing them depends on who is holding
/// them — see `server::players`.
pub async fn server_player_lists(
    cx: &Control<'_>,
    id: String,
) -> Result<crate::server::players::PlayerLists> {
    let state = cx.state;
    players(state).lists(&id).await
}

/// Who is on the server right now, asked of the server itself.
pub async fn server_online_players(
    cx: &Control<'_>,
    id: String,
) -> Result<crate::server::players::Online> {
    let state = cx.state;
    players(state).online(&id).await
}

/// Put somebody on one of those lists.
///
/// `level` is an operator's permission level and is only accepted while the
/// server is stopped, because `/op` has no level argument.
pub async fn add_to_server_list(
    cx: &Control<'_>,
    id: String,
    list: String,
    target: String,
    reason: Option<String>,
    level: Option<u8>,
) -> Result<crate::server::players::Change> {
    let state = cx.state;
    players(state)
        .add(
            &id,
            parse_player_list(&list)?,
            &target,
            reason.as_deref(),
            level,
        )
        .await
}

/// Take somebody off one of those lists.
///
/// `uuid` is the key the row carries, and while the server is stopped it is
/// what the row is found by — these files are keyed by UUID, and a name can
/// name more than one row.
pub async fn remove_from_server_list(
    cx: &Control<'_>,
    id: String,
    list: String,
    target: String,
    uuid: Option<String>,
) -> Result<crate::server::players::Change> {
    let state = cx.state;
    players(state)
        .remove(&id, parse_player_list(&list)?, &target, uuid.as_deref())
        .await
}

/// Put a player off the server now. Nothing is written: a kick lasts until they
/// reconnect.
pub async fn kick_server_player(
    cx: &Control<'_>,
    id: String,
    name: String,
    reason: Option<String>,
) -> Result<crate::server::players::Change> {
    let state = cx.state;
    players(state).kick(&id, &name, reason.as_deref()).await
}

/// Turn the whitelist on or off — the `white-list` setting, next to the list it
/// governs rather than buried in the properties table.
pub async fn set_server_whitelist(
    cx: &Control<'_>,
    id: String,
    on: bool,
) -> Result<crate::server::players::Change> {
    let state = cx.state;
    players(state).set_whitelist(&id, on).await
}

/// Set the mods this server does not allow its players to run.
///
/// The whole list at once, because the Share tab holds it and sends what it
/// should be: an entry taken out there is taken out here, and there is nothing
/// to reconcile. Each is held to the same rules a pack off the network is —
/// [`share::manifest::Forbidden::checked`] — so a list that names a file
/// rather than a mod is refused in front of the admin rather than ignored
/// later.
///
/// Players hear about it on their next Play: the list rides the revision, so
/// adding one sends everybody an update, and it is applied again on every
/// update after that. It is a rule and not a wall — client-side only, which
/// the tab says beside it.
///
/// The same mod named twice is one rule, and the second is dropped: two rows
/// saying the same thing is the admin's typing rather than their intent, and
/// one reason has to win anyway.
pub async fn set_server_forbidden(
    cx: &Control<'_>,
    id: String,
    forbidden: Vec<share::manifest::Forbidden>,
) -> Result<ServerShareView> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;
    let mut share = crate::server::share::load(&state.paths, &id)
        .await?
        .ok_or_else(|| Error::msg("this server has not been shared yet — share it first"))?;

    let mut rules: Vec<share::manifest::Forbidden> = Vec::new();
    for entry in &forbidden {
        let rule = entry.checked()?;
        let already = rules.iter().any(|kept: &share::manifest::Forbidden| {
            (&kept.provider, &kept.project_id, &kept.mod_id)
                == (&rule.provider, &rule.project_id, &rule.mod_id)
        });
        if !already {
            rules.push(rule);
        }
    }
    share.forbidden = rules;
    crate::server::share::save(&state.paths, &id, &share).await?;
    Ok(share_view(state, &server, &share).await)
}

/// Set how this server appears in its players' multiplayer list.
///
/// An empty name means the server's own, rather than an empty row. The address
/// is the one players type into Minecraft's Add Server, which is **not** the
/// address packs come down — [`share::link::game_address`] is what refuses the
/// confusions, including an `https://` share address pasted in by mistake.
///
/// Players hear about a change on their next Play, through the server's own
/// description, with nothing downloaded: a rename is not a reason to send
/// everybody a pack again.
pub async fn set_server_listing(
    cx: &Control<'_>,
    id: String,
    name: String,
    address: String,
) -> Result<ServerShareView> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;
    let mut share = crate::server::share::load(&state.paths, &id)
        .await?
        .ok_or_else(|| Error::msg("this server has not been shared yet — share it first"))?;

    let name = match name.trim() {
        "" => server.name.clone(),
        typed => typed.to_string(),
    };
    share.listing = Some(
        share::manifest::Listing {
            name,
            address,
        }
        .checked()?,
    );
    crate::server::share::save(&state.paths, &id, &share).await?;
    Ok(share_view(state, &server, &share).await)
}

/// Set how much memory this server's players start with, or `None` to leave it
/// to each of them. Players hear on their next Play, with nothing downloaded.
pub async fn set_server_player_memory(
    cx: &Control<'_>,
    id: String,
    memory_mb: Option<u32>,
) -> Result<ServerShareView> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;
    let mut share = crate::server::share::load(&state.paths, &id)
        .await?
        .ok_or_else(|| Error::msg("this server has not been shared yet — share it first"))?;
    share.player_memory_mb = memory_mb;
    crate::server::share::save(&state.paths, &id, &share).await?;
    Ok(share_view(state, &server, &share).await)
}

pub async fn get_share_status(
    cx: &Control<'_>,
) -> Result<share::service::ShareStatus> {
    let state = cx.state;
    let config = state.config().await;
    Ok(state.share.status(&state.paths, &config.share).await)
}

/// How this computer is set up to share, for a window that is on another one.
pub async fn get_share_settings(cx: &Control<'_>) -> Result<crate::config::ShareConfig> {
    Ok(cx.state.config().await.share)
}

/// Ask the router again now, rather than when the mapping next renews.
///
/// The answer the Share tab shows is otherwise up to half an hour old, which
/// is no use to an admin who has just changed something on their router.
pub async fn recheck_router(
    cx: &Control<'_>,
) -> Result<share::service::ShareStatus> {
    let state = cx.state;
    let config = state.config().await;
    state
        .share
        .recheck_router(
            &state.paths,
            &config.share,
            Some(cx.sink.clone()),
        )
        .await
}

pub async fn set_share_settings(
    cx: &Control<'_>,
    settings: crate::config::ShareConfig,
) -> Result<share::service::ShareStatus> {
    let state = cx.state;
    // Below 1024 needs privileges on most systems and some routers refuse to
    // map it; refused here rather than failing somewhere less clear later.
    if settings.port < 1024 {
        return Err(Error::msg("pick a port from 1024 to 65535"));
    }
    let public_address = settings
        .public_address
        .as_deref()
        .map(str::trim)
        .filter(|a| !a.is_empty())
        .map(str::to_string);
    if let Some(address) = &public_address {
        check_public_address(address, settings.port)?;
    }

    let mut config = state.config().await;
    config.share = crate::config::ShareConfig {
        public_address,
        ..settings
    };
    config.save(&state.paths).await?;
    state.set_config(config.clone()).await;

    reconcile_sharing(cx).await;
    Ok(state.share.status(&state.paths, &config.share).await)
}

/// The server's sharing, shared now or stopped; `None` only for a server that
/// has never been shared.
pub async fn get_server_share(
    cx: &Control<'_>,
    id: String,
) -> Result<Option<ServerShareView>> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;
    Ok(match crate::server::share::load(&state.paths, &id).await? {
        Some(share) => Some(share_view(state, &server, &share).await),
        None => None,
    })
}

pub async fn share_server(
    cx: &Control<'_>,
    id: String,
) -> Result<ServerShareView> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;
    // Refused before a password exists rather than after: a share that can
    // only ever answer "not supported" would hand players a link that goes
    // nowhere.
    share::pack::client_loader(&server)?;
    let share = crate::server::share::start(&state.paths, &id).await?;
    reconcile_sharing(cx).await;
    Ok(share_view(state, &server, &share).await)
}

/// Stop sharing, keeping the server's password for when it is shared again.
pub async fn unshare_server(
    cx: &Control<'_>,
    id: String,
) -> Result<()> {
    let state = cx.state;
    crate::server::share::stop(&state.paths, &id).await?;
    reconcile_sharing(cx).await;
    Ok(())
}

/// Send this server's `config/` folder or stop sending it, and say what
/// happens to a player's own changes to it when the admin has picked one.
///
/// `policy` is `None` from the switch that turns the folder on and off, which
/// leaves the choice where it is: turning it back on is the behaviour the
/// admin already picked rather than a fresh guess, and a guess here would move
/// the push counter and write every player's settings files whole. A choice is
/// stamped with the next push by
/// [`share::manifest::Settings::choose`], which is also what makes picking
/// what is already in force cost nobody a download.
pub async fn set_server_share_config(
    cx: &Control<'_>,
    id: String,
    include: bool,
    policy: Option<share::manifest::Policy>,
) -> Result<ServerShareView> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;
    let mut share = shared(state, &id).await?;
    let before = share.settings.at;
    share.send_config(include, policy);
    crate::server::share::save(&state.paths, &id, &share).await?;
    // Choosing to keep the folder in sync publishes what is in it now, which
    // is what every later push is measured against — and it is the right
    // moment, because the choice also sends every player those files whole.
    // Only when the choice actually moved: re-publishing when the admin picks
    // what is already in force would make their unpushed edits the baseline
    // and lose them without a word.
    if share.settings.at != before && policy == Some(share::manifest::Policy::Merge) {
        crate::settings::push::publish_all(&state.paths, &id, before).await?;
    }
    // A pack already being built or sent was built as the share was, and one
    // with `config/` in it must not keep streaming once config is not sent.
    state.share.cut_revoked(&state.paths).await;
    Ok(share_view(state, &server, &share).await)
}

/// Every settings file this server has, what each one would do, and every
/// path that will never travel — the listing the admin picks from.
///
/// Reads each file, because a format is what a file holds and never what it is
/// called, so saying whether a row can be kept in sync means looking inside
/// it. Asked for by the Share tab and by nothing on a player's path.
pub async fn get_server_settings_picker(
    cx: &Control<'_>,
    id: String,
) -> Result<share::pack::SettingsPicker> {
    let state = cx.state;
    share::pack::settings_picker(&state.paths, &id).await
}

/// Set which of this server's settings files travel and what each one does.
///
/// The whole list at once, because the Share tab holds it and sends what it
/// should be — see [`crate::server::share::ServerShare::pick`]. An empty list
/// goes back to sending the `config/` folder whole.
///
/// A path picked for the first time whose behaviour is to keep the player's
/// own changes gets its baseline taken now, which is the right moment for the
/// same reason choosing that behaviour for the folder is: this is also when
/// every player is sent the file whole, so what it holds now is what they
/// have.
pub async fn set_server_settings_picks(
    cx: &Control<'_>,
    id: String,
    picks: Vec<share::pack::Pick>,
) -> Result<ServerShareView> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;
    let mut share = shared(state, &id).await?;
    let before = share.settings.at;
    share.pick(&picks)?;
    crate::server::share::save(&state.paths, &id, &share).await?;
    if share.settings.at != before {
        crate::settings::push::publish_all(&state.paths, &id, before).await?;
    }
    // A pack already being built or sent was built from the picks as they
    // were, and one carrying a file this server no longer sends must not keep
    // streaming it.
    state.share.cut_revoked(&state.paths).await;
    Ok(share_view(state, &server, &share).await)
}

/// Which settings have moved in this server's own config files since it last
/// published them, for the admin to look at before anything is sent.
///
/// Read-only for the admin's files, with one exception that is not an edit to
/// any of them: a file kept in sync that has appeared since the choice was
/// made has no published copy to compare with, and gets one taken now. What it
/// holds is what players who do not have it are sent, so it is the baseline by
/// definition.
pub async fn review_server_settings(
    cx: &Control<'_>,
    id: String,
) -> Result<crate::settings::push::Review> {
    let state = cx.state;
    crate::settings::push::review(&state.paths, &id).await
}

/// Send the settings the admin confirmed: they become this server's own, and
/// reach every player the next time they press Play.
///
/// There is no undo, and the Share tab says so beside the button: a push that
/// went out cannot be recalled, and changing one's mind means changing the
/// setting again and pushing that. What makes that safe is that a push only
/// ever names the settings in it — a player's own changes to everything else
/// in the file are untouched — and that the push's number never moves again,
/// so a player who changes one back keeps their change.
pub async fn push_server_settings(
    cx: &Control<'_>,
    id: String,
    settings: Vec<crate::settings::push::Wanted>,
) -> Result<ServerShareView> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;
    crate::settings::push::push(&state.paths, &id, &settings).await?;
    let share = crate::server::share::load(&state.paths, &id)
        .await?
        .ok_or_else(|| Error::msg("this server has not been shared yet — share it first"))?;
    Ok(share_view(state, &server, &share).await)
}

/// The admin has taken this server's link to send it: remember the address it
/// points at.
///
/// Called when a link is taken and at no other time, because that is when
/// there start to be links in other people's hands. Geode re-reads the public
/// address while it shares, and when what it sees is no longer this, the Share
/// tab says the links already sent lead nowhere and the link above the note is
/// the one to send now.
pub async fn share_link_copied(
    cx: &Control<'_>,
    id: String,
) -> Result<ServerShareView> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;
    let share = shared(state, &id).await?;
    let config = state.config().await;
    state
        .share
        .remember_link_address(&state.paths, &config.share, &id)
        .await?;
    Ok(share_view(state, &server, &share).await)
}

/// Replace a server's password, whether it is shared now or stopped. Everyone
/// holding the old link is cut off at once: the pack server reads passwords
/// fresh on every request, a preview or download already under way with the
/// old one is cut as soon as the new one is saved, and nothing but sharing ever
/// writes the file the password lives in.
pub async fn rotate_server_share_code(
    cx: &Control<'_>,
    id: String,
) -> Result<ServerShareView> {
    let state = cx.state;
    let server = crate::server::load(&state.paths, &id).await?;
    let share = crate::server::share::replace_password(&state.paths, &id).await?;
    state.share.cut_revoked(&state.paths).await;
    Ok(share_view(state, &server, &share).await)
}

/// Install a modpack as a server rather than as an instance.
pub async fn create_server_from_modpack(
    cx: &Control<'_>,
    provider: String,
    project_id: String,
    version_id: Option<String>,
    kind: String,
    name: Option<String>,
) -> Result<crate::server::from_plan::ServerBuildReport> {
    let state = cx.state;
    let provider = Provider::parse(&provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let kind = parse_server_kind(&kind)?;
    let cf_key = state.cf_key().await;

    let progress = Progress::new(cx.sink.clone(), format!("pack-server:{project_id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    let result = async {
        let contents = crate::plan::pack::detailed(
            &state.http,
            &state.paths,
            provider,
            &project_id,
            version_id.as_deref(),
            cf_key.as_deref(),
            &progress,
        )
        .await?;
        crate::server::from_pack::from_modpack(
            &state.http,
            &state.paths,
            &contents,
            kind,
            name,
            cf_key.as_deref(),
            &progress,
        )
        .await
    }
    .await;

    state.clear_cancel(progress.id());
    match result {
        Ok(report) => {
            progress.finish().await;
            Ok(report)
        }
        Err(e) => {
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

/// Build a plan into a server rather than an instance.
///
/// The plan resolves exactly as it would for an instance; what differs is that
/// mods which do not run on a server go into its Client mods, and that most
/// targets cannot be a server at all.
pub async fn create_server_from_plan(
    cx: &Control<'_>,
    plan: crate::plan::Plan,
    loader: String,
    game_version: String,
    name: Option<String>,
) -> Result<crate::server::from_plan::ServerBuildReport> {
    let state = cx.state;
    let cf_key = state.cf_key().await;

    let progress = Progress::new(cx.sink.clone(), format!("plan-server:{}", plan.id));
    state.register_cancel(progress.id(), progress.cancel_flag());

    let result = async {
        let (resolution, chosen) = resolved_target(
            state,
            &plan,
            &loader,
            &game_version,
            cf_key.as_deref(),
            &progress,
        )
        .await?;
        crate::server::from_plan::from_plan(
            &state.http,
            &state.paths,
            &plan,
            &resolution.targets[chosen],
            name,
            cf_key.as_deref(),
            &progress,
        )
        .await
    }
    .await;

    state.clear_cancel(progress.id());
    match result {
        Ok(report) => {
            progress.finish().await;
            Ok(report)
        }
        Err(e) => {
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

/// The same for a server.
pub async fn set_server_image(
    cx: &Control<'_>,
    id: String,
    slot: String,
    source: Option<String>,
) -> Result<ServerView> {
    let state = cx.state;
    let slot = parse_slot(&slot)?;
    let mut server = crate::server::load(&state.paths, &id).await?;
    let dir = state.paths.server_media(&id);

    let previous = if slot == "icon" {
        server.icon.clone()
    } else {
        server.banner.clone()
    };
    let next = match source {
        Some(path) => Some(store_image(&dir, slot, &path).await?),
        None => None,
    };
    drop_image(&dir, previous, next.as_ref()).await;

    if slot == "icon" {
        server.icon = next;
    } else {
        server.banner = next;
    }
    server.save(&state.paths).await?;
    Ok(server_view(server, state).await)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Only a fresh install of a mod Modrinth lists as client-only is sent to
    /// Client mods. An update, a project the server already has in Mods, and
    /// anything listed otherwise or not at all stays where it was asked for.
    #[test]
    fn a_mod_no_server_runs_goes_to_client_mods() {
        use crate::instance::content::ContentRecord;

        let listed = |client: Option<&str>, server: Option<&str>| -> crate::providers::Project {
            serde_json::from_value(serde_json::json!({
                "provider": "modrinth", "id": "SODIUM", "slug": "sodium", "name": "Sodium",
                "summary": "", "downloads": 0, "follows": 0, "author": "",
                "kind": "mod", "pageUrl": "", "clientSide": client, "serverSide": server,
            }))
            .unwrap()
        };
        let client_only = listed(Some("required"), Some("unsupported"));
        let in_mods: ContentRecord = serde_json::from_value(serde_json::json!({
            "fileName": "sodium.jar", "kind": "mod", "provider": "modrinth",
            "projectId": "SODIUM", "versionId": "v", "name": "Sodium", "versionNumber": "1",
        }))
        .unwrap();
        let in_client_mods = ContentRecord {
            kind: ContentKind::ClientMod,
            ..in_mods.clone()
        };

        assert_eq!(
            install_folder(ContentKind::Mod, None, &client_only, &[]),
            ContentKind::ClientMod
        );
        assert_eq!(
            install_folder(ContentKind::Mod, None, &client_only, &[in_client_mods]),
            ContentKind::ClientMod
        );
        assert_eq!(
            install_folder(ContentKind::Mod, Some("v2"), &client_only, &[]),
            ContentKind::Mod
        );
        assert_eq!(
            install_folder(ContentKind::Mod, None, &client_only, &[in_mods]),
            ContentKind::Mod
        );
        for (client, server) in [
            (Some("unsupported"), Some("required")),
            (Some("required"), Some("required")),
            (None, None),
        ] {
            assert_eq!(
                install_folder(ContentKind::Mod, None, &listed(client, server), &[]),
                ContentKind::Mod,
                "{client:?} {server:?}"
            );
        }
        assert_eq!(
            install_folder(
                ContentKind::ClientMod,
                None,
                &listed(Some("required"), Some("required")),
                &[]
            ),
            ContentKind::ClientMod
        );
    }

    /// An address that parses can still be one no player can use. Those are
    /// refused while the admin is looking at the setting, not discovered when
    /// every player's lookup fails.
    #[test]
    fn a_public_address_that_can_only_make_broken_links_is_refused() {
        for unusable in ["0.0.0.0", "[::]", "224.0.0.1", "255.255.255.255"] {
            let err = check_public_address(unusable, 25590).expect_err(unusable);
            assert!(err.to_string().contains("not an address players can connect to"), "{unusable}: {err}");
        }
        let overlong = format!("https://pack.example.com/{}", "a".repeat(2000));
        let err = check_public_address(&overlong, 25590).expect_err("an overlong address");
        assert!(err.to_string().contains("would not work"), "{err}");

        // Now that the pack server listens on IPv6, an IPv6 address is fine.
        for usable in ["203.0.113.7", "play.example.com", "host.playit.gg:12345", "https://pack.example.com", "[2001:db8::5]:25590"] {
            check_public_address(usable, 25590).unwrap_or_else(|e| panic!("{usable}: {e}"));
        }
    }
}
