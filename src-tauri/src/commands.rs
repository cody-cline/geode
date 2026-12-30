//! The IPC surface. Most commands validate, delegate and return; the install
//! commands additionally own the policy that decides which file goes where, and
//! launch owns the order its steps run in, because neither rule can be enforced
//! anywhere a caller could go round it.

use std::path::PathBuf;

use serde::{Deserialize, Serialize};
use tauri::{AppHandle, Manager, State};
use tauri_plugin_updater::UpdaterExt;

use crate::auth::store::{Account, AccountView, AccountsFile};
use crate::error::{Context, Error, Result};
use crate::instance::content::{ContentItem, ContentKind};
use crate::instance::{self, Instance};
use crate::manage::client::{ComputerView, Computers};
use crate::meta::Loader;
use crate::net::Progress;
use crate::providers::{self, Project, Provider, SearchQuery, SearchResults, Version};
use crate::share;
use crate::state::AppState;

// ---------------------------------------------------------------------------
// Config
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn get_config(state: State<'_, AppState>) -> Result<serde_json::Value> {
    Ok(state.config().await.redacted())
}

/// Saved settings. The CurseForge key travels separately so it is never part of
/// a routine settings round-trip.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ConfigPatch {
    pub memory_mb: Option<u32>,
    pub java_args: Option<String>,
    pub java_path: Option<Option<String>>,
    pub client_id: Option<Option<String>>,
    pub theme: Option<String>,
    pub accent: Option<String>,
    pub hide_on_launch: Option<bool>,
    pub close_to_tray: Option<bool>,
    pub concurrent_downloads: Option<usize>,
    pub show_snapshots: Option<bool>,
    /// "Skip this one", and `Some(None)` for "stop skipping it".
    ///
    /// `Some(None)` needs the help: serde answers a JSON `null` on the outer
    /// `Option` without recursing into the inner one, so `null` and a field
    /// nobody sent both arrive as `None` and "stop skipping it" cannot be said
    /// at all. [`double_option`] is what tells the two apart.
    #[serde(default, deserialize_with = "double_option")]
    pub skipped_update: Option<Option<String>>,
}

/// Read a field that distinguishes "not sent" from "sent as `null`".
///
/// `#[serde(default)]` covers the absent case with `None`, and this covers the
/// present one: the inner `Option` is deserialised normally — `null` becoming
/// `None` and a value `Some` — and then wrapped, so only a field that was
/// actually sent ever reads as `Some`.
fn double_option<'de, D, T>(deserializer: D) -> std::result::Result<Option<Option<T>>, D::Error>
where
    D: serde::Deserializer<'de>,
    T: Deserialize<'de>,
{
    Deserialize::deserialize(deserializer).map(Some)
}

#[tauri::command]
pub async fn set_config(
    state: State<'_, AppState>,
    patch: ConfigPatch,
) -> Result<serde_json::Value> {
    let mut config = state.config().await;
    if let Some(v) = patch.memory_mb {
        config.memory_mb = v.clamp(512, 65536);
    }
    if let Some(v) = patch.java_args {
        config.java_args = v;
    }
    if let Some(v) = patch.java_path {
        config.java_path = v.filter(|s| !s.trim().is_empty());
    }
    if let Some(v) = patch.client_id {
        config.client_id = v.filter(|s| !s.trim().is_empty());
    }
    if let Some(v) = patch.theme {
        config.theme = v;
    }
    if let Some(v) = patch.accent {
        config.accent = crate::config::valid_accent(&v);
    }
    if let Some(v) = patch.hide_on_launch {
        config.hide_on_launch = v;
    }
    if let Some(v) = patch.close_to_tray {
        config.close_to_tray = v;
    }
    if let Some(v) = patch.concurrent_downloads {
        config.concurrent_downloads = v.clamp(1, 64);
    }
    if let Some(v) = patch.show_snapshots {
        config.show_snapshots = v;
    }
    if let Some(v) = patch.skipped_update {
        config.skipped_update = v.filter(|s| !s.trim().is_empty());
    }

    config.save(&state.paths).await?;
    state.set_config(config.clone()).await;
    Ok(config.redacted())
}


#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AppInfo {
    pub version: String,
    pub data_dir: String,
    /// Geode's own log, for somebody reporting a problem to find.
    pub log_file: String,
    pub platform: String,
    pub has_client_id: bool,
}

/// Total physical RAM, so the memory slider has a meaningful upper bound
/// instead of an arbitrary one.
#[tauri::command]
pub async fn system_memory_mb() -> Result<u64> {
    Ok(total_memory_mb())
}

fn total_memory_mb() -> u64 {
    use sysinfo::System;
    let mut system = System::new();
    system.refresh_memory();
    (system.total_memory() / (1024 * 1024)).max(2048)
}

#[tauri::command]
pub async fn app_info(state: State<'_, AppState>) -> Result<AppInfo> {
    let config = state.config().await;
    Ok(AppInfo {
        version: env!("CARGO_PKG_VERSION").into(),
        data_dir: state.paths.root.to_string_lossy().to_string(),
        log_file: state.paths.log_file().to_string_lossy().to_string(),
        platform: crate::meta::piston::current_os().to_string(),
        has_client_id: config.effective_client_id().is_some(),
    })
}

// ---------------------------------------------------------------------------
// Updating Geode itself
// ---------------------------------------------------------------------------

/// What Settings shows about updating, and what pressing Install would do.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct UpdateStatus {
    /// The version running right now.
    pub current: String,
    /// Whether this build can install an update, which is whether it was
    /// compiled with a public key to verify one against. False does not mean
    /// nothing was checked: the version comparison runs either way, read from
    /// the signed manifest with a key and from the public releases API
    /// without one. What it means is that Geode will not fetch or replace
    /// anything, and Settings offers the releases page instead of Install.
    pub configured: bool,
    /// The newer version waiting, once it has passed [`crate::update::offer`].
    /// `None` covers every quiet no as much as it covers "nothing is newer".
    pub available: Option<String>,
    /// Its release notes, as the manifest or the release gave them.
    pub notes: Option<String>,
    /// The version the person chose to skip, while that skip still means
    /// anything, so Settings can say so and offer to stop skipping it. One
    /// setting for both modes, so a release skipped in either stays skipped.
    pub skipped: Option<String>,
    /// Why Install cannot be pressed this minute, from
    /// [`crate::update::restart_would_interrupt`]. The install command asks
    /// again for itself; this is only so the reason is on screen before
    /// somebody presses a button that would be turned away.
    ///
    /// Always `None` when `configured` is false: nothing is going to be
    /// installed and nothing is going to restart, so a running game is not in
    /// anybody's way and saying it was would be a warning about an event that
    /// cannot happen.
    pub blocked: Option<String>,
}

/// Put a crash in the window in Geode's own log.
///
/// The window has a console, which nobody with a bug to report has open, and
/// the log is the file they are asked for.
#[tauri::command]
pub fn log_window_failure(message: String) {
    crate::ownlog::from_window(&message);
}

/// The updater, or `None` in a build with no public key to verify against.
///
/// Every route to the plugin goes through here. `updater_builder` reads state
/// that exists only once the plugin is registered, and `lib.rs` registers it
/// only when there is a key — so asking a keyless build for an updater would
/// panic rather than politely fail, and no other code should be in a position
/// to try.
fn updater(app: &AppHandle) -> Result<Option<tauri_plugin_updater::Updater>> {
    if crate::update::public_key().is_none() {
        return Ok(None);
    }
    Ok(Some(
        app.updater_builder()
            .timeout(crate::update::MANIFEST_TIMEOUT)
            .build()
            .ctx("preparing the updater")?,
    ))
}

/// Ask GitHub whether there is a newer Geode, and decide whether to mention it.
///
/// Run when Settings opens, when the person presses Check again, and once at
/// start — never on a timer, and it installs nothing of its own accord. A
/// manifest or a release that is missing, unreachable or not valid JSON comes
/// back as an error for the caller to show or swallow; what it never comes back
/// as is an update, and what it must never come back as is "up to date".
///
/// Where it looks depends on what this build can do with the answer, and the
/// two are mutually exclusive by construction — one `match` with no way
/// through both arms:
///
/// * compiled with a public key: the signed manifest, through the updater
///   plugin, and [`install_update`] can install what it names;
/// * compiled without one: the public releases API, read directly. Nothing can
///   be installed from it — there is no signature to check and no plugin to
///   check one with — so the version is reported and the person fetches it
///   from the releases page themselves. Saying nothing at all would be the
///   worse answer: reading that API needs no key, and somebody running an old
///   Geode is better served by being told than by being protected from the
///   news.
#[tauri::command]
pub async fn check_for_update(app: AppHandle, state: State<'_, AppState>) -> Result<UpdateStatus> {
    let current = env!("CARGO_PKG_VERSION").to_string();
    let config = state.config().await;
    let mut status = UpdateStatus {
        configured: false,
        available: None,
        notes: None,
        skipped: config
            .skipped_update
            .clone()
            // A skip this build has since moved past is spent: telling
            // somebody running 0.3.0 that they skipped 0.2.0 is noise.
            .filter(|skipped| crate::update::offer(&current, skipped, None).is_ok()),
        blocked: None,
        current: current.clone(),
    };

    let named = match updater(&app)? {
        Some(updater) => {
            status.configured = true;
            // Only this arm leads to an install, so only this arm has a
            // restart to warn about.
            status.blocked = crate::update::restart_would_interrupt(&state);
            updater
                .check()
                .await
                .ctx("checking for a newer Geode")?
                .map(|found| crate::update::Announced {
                    version: found.version.clone(),
                    notes: found.body.clone(),
                })
        }
        None => Some(crate::update::latest_release(&state.http).await?.announced()),
    };

    // One comparison for both, so the version already running, a downgrade, a
    // version that will not parse and a skipped one are refused the same way
    // whichever source named it — and a skip made in either mode is honoured
    // by the other, because it is one stored setting read in one place.
    if let Some(announced) =
        named.and_then(|named| named.worth_mentioning(&current, config.skipped_update.as_deref()))
    {
        status.notes = announced.notes;
        status.available = Some(announced.version);
    }
    Ok(status)
}

/// Download the waiting update, verify it, replace this build and restart into
/// it.
///
/// Nothing on disk is touched until the signature checks out: the plugin
/// verifies the whole download against the public key compiled into this
/// binary before it hands the bytes over to be installed, so an unsigned or
/// tampered bundle fails here with the installed Geode untouched.
#[tauri::command]
pub async fn install_update(app: AppHandle, state: State<'_, AppState>) -> Result<()> {
    let Some(updater) = updater(&app)? else {
        return Err(Error::msg(
            "This build of Geode cannot update itself — it was compiled without the key that \
             proves an update came from the same place it did. Download the new version from \
             the releases page instead.",
        ));
    };

    // Asked again here, not only in the UI: the button was drawn from a status
    // that may be minutes old, and a game can have been started since.
    if let Some(why) = crate::update::restart_would_interrupt(&state) {
        return Err(Error::msg(why));
    }

    let current = env!("CARGO_PKG_VERSION");
    let Some(mut found) = updater.check().await.ctx("checking for a newer Geode")? else {
        return Err(Error::msg("Geode is already up to date."));
    };
    // The safety half of the decision, made again against what the manifest
    // says now rather than what it said when the button was drawn. A skip is
    // deliberately not consulted: somebody who presses Install has changed
    // their mind about this version, and that is theirs to change.
    if crate::update::offer(current, &found.version, None).is_err() {
        return Err(Error::msg(format!(
            "The releases page is offering Geode {}, which is not an update to {current}, so \
             nothing was installed.",
            found.version
        )));
    }

    // The `Update` the check hands back carries no timeout whatever the
    // builder was given, so without this a mirror that accepts the connection
    // and then stalls holds this command open for the life of the process.
    found.timeout = Some(crate::update::DOWNLOAD_TIMEOUT);

    // Downloaded and verified, but *not* installed: the two are separate calls
    // on purpose, because what goes between them is the check below.
    let bytes = found
        .download(|_, _| {}, || {})
        .await
        .ctx("downloading and verifying the update")?;

    // Asked a second time, and this is the ask that matters. The first was
    // minutes ago, before a download of a hundred megabytes or more, and the
    // window stayed live throughout it: `launch_instance` and the server
    // commands hold no lock against this one, and an `invoke` promise being
    // pending stops nobody pressing Play. A game started while those bytes
    // were arriving is exactly the case this feature exists to refuse.
    //
    // Nothing is written yet, so turning away here costs only the download.
    // The gap that is left — between this line and the restart below — is
    // microseconds of local file work rather than minutes on the network, and
    // closing it entirely would need a lock across every command that starts
    // anything.
    if let Some(why) = crate::update::restart_would_interrupt(&state) {
        return Err(Error::msg(why));
    }

    found.install(bytes).ctx("installing the update")?;

    // Windows never reaches this line: its installer closes Geode itself. On
    // Linux and macOS the new files are in place while this process is still
    // the old build, so it has to be replaced.
    app.restart();
}

// ---------------------------------------------------------------------------
// Versions
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct GameVersion {
    pub id: String,
    pub kind: String,
    pub release_time: String,
}

#[tauri::command]
pub async fn list_game_versions(
    state: State<'_, AppState>,
    include_snapshots: bool,
) -> Result<Vec<GameVersion>> {
    let manifest = state.manifests.get(&state.http, &state.paths).await?;
    Ok(manifest
        .versions
        .into_iter()
        .filter(|v| include_snapshots || v.kind == "release")
        .map(|v| GameVersion {
            id: v.id,
            kind: v.kind,
            release_time: v.release_time,
        })
        .collect())
}

#[tauri::command]
pub async fn list_loader_versions(
    state: State<'_, AppState>,
    loader: String,
    game_version: String,
) -> Result<Vec<String>> {
    let loader = Loader::parse(&loader).ok_or_else(|| Error::msg("unknown loader"))?;
    crate::meta::loader_versions(&state.http, loader, &game_version).await
}

// ---------------------------------------------------------------------------
// Instances
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct InstanceView {
    #[serde(flatten)]
    pub instance: Instance,
    pub running: bool,
    /// How many mods the instance holds: the jars in its `mods/` folder, the
    /// ones turned off included, whether or not Geode knows where any of them
    /// came from. Resource packs and shaders are not mods and are not in it.
    pub mod_count: usize,
    /// Absolute paths to the uploaded images, or `None` when none is set or the
    /// file has since gone. Resolved here so the UI never builds a path or
    /// needs to know where the data directory is.
    pub icon_path: Option<String>,
    pub banner_path: Option<String>,
    /// Why this computer cannot sandbox a game, or `None` when it can, as a
    /// server's view says for a server.
    pub sandbox_missing: Option<&'static str>,
}

/// An uploaded image's full path, if it is still there.
fn media_path(dir: &std::path::Path, name: &Option<String>) -> Option<String> {
    let path = crate::paths::media_file(dir, name.as_ref()?)?;
    path.is_file().then(|| path.to_string_lossy().to_string())
}

/// Costs one folder read per instance and opens nothing: the mod count is a
/// count of files. [`instance::content::list`] joins those same files with
/// what is recorded about each one and would answer it too, but it opens every
/// jar in the instance for its manifest to do it — right for one instance's
/// page, and measured at a few hundred times the cost on a screen that builds
/// a view for every instance there is.
async fn view(instance: Instance, state: &AppState) -> InstanceView {
    let media = state.paths.instance_media(&instance.id);
    InstanceView {
        running: state.games.is_running(&instance.id),
        mod_count: instance::content::count(&state.paths, &instance.id, ContentKind::Mod).await,
        icon_path: media_path(&media, &instance.icon),
        banner_path: media_path(&media, &instance.banner),
        sandbox_missing: crate::sandbox::unavailable().await,
        instance,
    }
}

/// Which picture is being set.
fn parse_slot(slot: &str) -> Result<&'static str> {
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
async fn store_image(dir: &std::path::Path, slot: &str, source: &str) -> Result<String> {
    /// Generous for artwork, small enough that a mistaken video is refused.
    const MAX_BYTES: u64 = 8 * 1024 * 1024;

    let source = PathBuf::from(source);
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
async fn drop_image(dir: &std::path::Path, old: Option<String>, next: Option<&String>) {
    let Some(old) = old.filter(|old| Some(old) != next) else {
        return;
    };
    if let Some(path) = crate::paths::media_file(dir, &old) {
        let _ = tokio::fs::remove_file(path).await;
    }
}

#[tauri::command]
pub async fn list_instances(state: State<'_, AppState>) -> Result<Vec<InstanceView>> {
    let mut views = Vec::new();
    for instance in instance::list(&state.paths).await? {
        views.push(view(instance, &state).await);
    }
    Ok(views)
}

#[tauri::command]
pub async fn get_instance(state: State<'_, AppState>, id: String) -> Result<InstanceView> {
    Ok(view(instance::load(&state.paths, &id).await?, &state).await)
}

#[tauri::command]
pub async fn create_instance(
    state: State<'_, AppState>,
    name: String,
    game_version: String,
    loader: String,
    loader_version: String,
) -> Result<InstanceView> {
    let loader = Loader::parse(&loader).ok_or_else(|| Error::msg("unknown loader"))?;
    if loader != Loader::Vanilla && loader_version.trim().is_empty() {
        return Err(Error::msg(format!(
            "pick a {} version",
            loader.display_name()
        )));
    }
    let name = name.trim().to_string();
    if name.is_empty() {
        return Err(Error::msg("give the instance a name"));
    }

    let created =
        instance::create(&state.paths, name, game_version, loader, loader_version).await?;
    Ok(view(created, &state).await)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct InstancePatch {
    pub name: Option<String>,
    pub icon: Option<Option<String>>,
    pub group: Option<Option<String>>,
    pub notes: Option<String>,
    pub game_version: Option<String>,
    pub loader: Option<String>,
    pub loader_version: Option<String>,
    pub overrides: Option<instance::InstanceOverrides>,
}

#[tauri::command]
pub async fn update_instance(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    patch: InstancePatch,
) -> Result<InstanceView> {
    if let Some(new) = &patch.overrides {
        let old = instance::load(&state.paths, &id).await?.overrides;
        if let Some(about) = old.needs_a_yes(new) {
            crate::desktop::ask(&app, about).await?;
        }
    }
    // Read after the question and not before it. It waits for as long as
    // somebody takes, and a game that closes meanwhile writes its play time.
    let mut inst = instance::load(&state.paths, &id).await?;

    if let Some(name) = patch.name {
        let name = name.trim().to_string();
        if name.is_empty() {
            return Err(Error::msg("the instance needs a name"));
        }
        inst.name = name;
    }
    if let Some(group) = patch.group {
        inst.group = group.filter(|g| !g.trim().is_empty());
    }
    if let Some(notes) = patch.notes {
        inst.notes = notes;
    }
    if let Some(v) = patch.game_version {
        inst.mc_version = v;
    }
    if let Some(l) = patch.loader {
        inst.loader = Loader::parse(&l).ok_or_else(|| Error::msg("unknown loader"))?;
    }
    if let Some(v) = patch.loader_version {
        inst.loader_version = v;
    }
    if let Some(o) = patch.overrides {
        inst.overrides = o;
    }

    inst.save(&state.paths).await?;
    Ok(view(inst, &state).await)
}

/// Set or clear an instance's icon or banner.
///
/// Its own command rather than part of the patch, because it has to touch the
/// filesystem: a picture is a file to copy, not a string to store.
#[tauri::command]
pub async fn set_instance_image(
    state: State<'_, AppState>,
    id: String,
    slot: String,
    source: Option<String>,
) -> Result<InstanceView> {
    let slot = parse_slot(&slot)?;
    let mut inst = instance::load(&state.paths, &id).await?;
    let dir = state.paths.instance_media(&id);

    let previous = if slot == "icon" {
        inst.icon.clone()
    } else {
        inst.banner.clone()
    };
    // The new file lands before the old one goes, so a failed copy leaves the
    // instance with the picture it already had.
    let next = match source {
        Some(path) => Some(store_image(&dir, slot, &path).await?),
        None => None,
    };
    drop_image(&dir, previous, next.as_ref()).await;

    if slot == "icon" {
        inst.icon = next;
    } else {
        inst.banner = next;
    }
    inst.save(&state.paths).await?;
    Ok(view(inst, &state).await)
}

/// The same for a server.
#[tauri::command]
pub async fn set_server_image(
    state: State<'_, AppState>,
    id: String,
    slot: String,
    source: Option<String>,
) -> Result<ServerView> {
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
    Ok(server_view(server, &state).await)
}

const STILL_HELD: &str = "Wait for Geode to finish with this instance first. It is still copying \
                          or changing its files.";

/// Hold a whole instance still while a command copies or rewrites it, or say
/// why it cannot be.
///
/// [`instance::worlds`] does this for itself, one world at a time. These
/// commands reach past any one world, and asking whether the game is running
/// at the top of a job that takes minutes says nothing about the rest of it:
/// Play pressed during a re-target started the game on mods half of which had
/// been swapped. Bind what comes back for the length of the job.
///
/// `stop_first` is the refusal while the game runs, which each caller words
/// for what it was about to do.
fn hold_instance(state: &AppState, id: &str, stop_first: &str) -> Result<crate::state::Hold> {
    // The hold and then the questions, a launch before a game — the order
    // `worlds::only_when_stopped` asks in, for its reasons.
    let held = state.games.hold(id, None).ok_or_else(|| Error::msg(STILL_HELD))?;
    if state.games.is_launching(id) {
        return Err(Error::msg("Wait for the game to finish starting"));
    }
    if state.games.is_running(id) {
        return Err(Error::msg(stop_first));
    }
    if state.is_adding_content(id) {
        return Err(Error::msg("Wait for the mods being installed to finish"));
    }
    Ok(held)
}

/// Refuse to change one mod while a job is copying or rewriting all of them: a
/// duplicate, a re-target or a pack's update. Each works from the list of mods
/// it read when it began, so a change made meanwhile is missed by the copy or
/// written over when the job saves.
///
/// A question and not a hold, because people add mods while they play, and two
/// at once. [`hold_instance`] refuses in its turn while one is on its way.
fn not_while_held(state: &AppState, id: &str) -> Result<()> {
    if state.games.is_held_whole(id) {
        return Err(Error::msg(STILL_HELD));
    }
    Ok(())
}

#[tauri::command]
pub async fn delete_instance(state: State<'_, AppState>, id: String) -> Result<()> {
    let _held = hold_instance(&state, &id, "stop the game before deleting this instance")?;
    // Written down first: gone without that, it would only be fetched again.
    state.sync.before_delete(&id).await?;
    instance::delete(&state.paths, &id).await?;
    state.sync.poke();
    Ok(())
}

#[tauri::command]
pub async fn duplicate_instance(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<InstanceView> {
    // A duplicate carries the worlds, so it is a copy of every one of them and
    // is held to what `copy_world` is.
    let _held = hold_instance(
        &state,
        &id,
        "Stop the game before duplicating this instance. Minecraft keeps its world open while it \
         runs and only writes level.dat when it saves, so the copy's worlds would be missing the \
         part that identifies them.",
    )?;
    let copy = instance::duplicate(&state.paths, &id, name.trim().to_string()).await?;
    Ok(view(copy, &state).await)
}

/// Move an instance to a different Minecraft version or loader, re-pointing
/// every mod it tracks at a file built for the new pair.
///
/// `to_copy` is which instance it lands on: `true` for a copy, `false` for
/// this one, and `null` to leave the choice to Geode — which is a copy
/// whenever there is something a one-way change would cost. The report says
/// which happened, what moved, what had to be turned off and what was never
/// examined.
#[tauri::command]
pub async fn retarget_instance(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    loader: String,
    game_version: String,
    to_copy: Option<bool>,
) -> Result<crate::instance::retarget::RetargetReport> {
    // The game has its mods and its version open, and moving them under it
    // would mislead the player about what is running at best.
    let _held = hold_instance(
        &state,
        &id,
        "Stop the game before changing this instance's Minecraft version or loader",
    )?;

    let config = state.config().await;
    let inst = instance::load(&state.paths, &id).await?;
    let java_override = inst
        .overrides
        .java_path
        .clone()
        .or_else(|| config.java_path.clone())
        .map(PathBuf::from);

    let progress = Progress::new(crate::desktop::sink(app), format!("retarget:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    // Being unable to read Connector's matrix costs the Connector option, not
    // the answer: a Fabric-only mod is then reported as having nowhere to go on
    // a NeoForge target, which is what it has without Connector.
    let matrix = state.connector.get(&state.http).await.unwrap_or_default();

    let result = crate::instance::retarget::retarget(
        &state.http,
        &state.paths,
        &state.manifests,
        &matrix,
        // The same cache the preview filled, so applying a target reads the
        // file lists it was ranked on rather than asking again for its own.
        &state.plan_support,
        &id,
        &loader,
        &game_version,
        to_copy,
        java_override.as_deref(),
        config.effective_curseforge_key().as_deref(),
        &progress,
    )
    .await;

    state.clear_cancel(progress.id());
    finish(&progress, result).await
}

#[tauri::command]
pub async fn instance_folder(state: State<'_, AppState>, id: String) -> Result<String> {
    Ok(state.paths.game_dir(&id).to_string_lossy().to_string())
}

// ---------------------------------------------------------------------------
// Content
// ---------------------------------------------------------------------------

fn parse_kind(s: &str) -> Result<ContentKind> {
    ContentKind::parse(s).ok_or_else(|| Error::msg(format!("unknown content type '{s}'")))
}

#[tauri::command]
pub async fn list_content(
    state: State<'_, AppState>,
    id: String,
    kind: String,
) -> Result<Vec<ContentItem>> {
    let kind = parse_kind(&kind)?;
    let inst = instance::load(&state.paths, &id).await?;
    instance::content::list(&state.paths, &inst, kind, &state.jars).await
}

#[tauri::command]
pub async fn set_content_enabled(
    state: State<'_, AppState>,
    id: String,
    kind: String,
    file: String,
    enabled: bool,
) -> Result<String> {
    not_while_held(&state, &id)?;
    let kind = parse_kind(&kind)?;
    instance::content::set_enabled(&state.paths, &id, kind, &file, enabled).await
}

/// Look for one mod's files without asking which Minecraft version they are
/// for, or stop doing that.
///
/// Changes nothing on disk: the jar in the folder stays exactly as it is. What
/// changes is the question Geode puts to the provider the next time it looks
/// for a build of this mod — on an update check, and on a re-target, which
/// without this turns a mod off when it cannot find one.
#[tauri::command]
pub async fn set_content_ignore_game_version(
    state: State<'_, AppState>,
    id: String,
    kind: String,
    file: String,
    ignore: bool,
) -> Result<()> {
    not_while_held(&state, &id)?;
    let kind = parse_kind(&kind)?;
    let mut inst = instance::load(&state.paths, &id).await?;
    instance::content::set_ignore_game_version(&mut inst.content, kind, &file, ignore)?;
    inst.save(&state.paths).await
}

/// Turn a joined instance's server-side mods on or off, and say how many
/// changed.
#[tauri::command]
pub async fn set_server_side_mods(
    state: State<'_, AppState>,
    id: String,
    on: bool,
) -> Result<usize> {
    // The game has its mods open, and a jar renamed under it would not stop it
    // loading, only mislead the player about what is running. And a launch
    // preparing may be updating from the server, renaming the very jars this
    // would rename, and it settles them from the setting as it saw it.
    let _held = hold_instance(&state, &id, "Stop the game before changing server-side mods")?;
    let mut inst = instance::load(&state.paths, &id).await?;
    if inst.joined.is_none() {
        return Err(Error::msg(
            "only an instance joined from a server has server-side mods",
        ));
    }
    let changed = instance::content::set_server_side_mods(&state.paths, &mut inst, on).await?;
    inst.save(&state.paths).await?;
    Ok(changed)
}

/// Let the server's settings changes reach this instance, or stop them.
///
/// Nothing on disk changes either way: this decides what the *next* update
/// writes, and nothing here is undoable. While it is off, how far the
/// instance has caught up does not move either, so turning it back on applies
/// everything the server pushed in the meantime in one pass.
#[tauri::command]
pub async fn set_server_settings_allowed(
    state: State<'_, AppState>,
    id: String,
    on: bool,
) -> Result<()> {
    let mut inst = instance::load(&state.paths, &id).await?;
    if inst.joined.is_none() {
        return Err(Error::msg(
            "only an instance joined from a server receives settings from one",
        ));
    }
    inst.server_settings_off = !on;
    inst.save(&state.paths).await
}

/// What the last update from this instance's server changed in its settings
/// files. `None` until one has changed something.
#[tauri::command]
pub async fn last_server_sync(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<crate::settings::report::LastSync>> {
    crate::settings::report::load(&state.paths, &id).await
}

/// Put one setting back to what this instance had before the server changed
/// it.
///
/// The value written is the one Geode recorded as theirs, found by path and
/// key in that report — so nothing arriving here decides what goes into a
/// file. It sticks: the push it came in never moves again, so no later update
/// applies it a second time.
#[tauri::command]
pub async fn change_setting_back(
    state: State<'_, AppState>,
    id: String,
    path: String,
    key: Vec<String>,
) -> Result<crate::settings::report::LastSync> {
    // The game rewrites its own config from memory when it exits, over
    // anything written under it — so this would last until they quit. And a
    // launch preparing may be writing the same files from the server.
    let _held = hold_instance(&state, &id, "Stop the game before changing a setting back")?;
    crate::settings::report::change_back(&state.paths, &id, &path, &key).await
}

#[tauri::command]
pub async fn remove_content(
    state: State<'_, AppState>,
    id: String,
    kind: String,
    file: String,
) -> Result<()> {
    not_while_held(&state, &id)?;
    let kind = parse_kind(&kind)?;
    let mut inst = instance::load(&state.paths, &id).await?;
    instance::content::remove(&state.paths, &mut inst, kind, &file).await?;
    inst.save(&state.paths).await
}

/// Copy files the user picked (or dropped) into the right content folder.
#[tauri::command]
pub async fn add_local_content(
    state: State<'_, AppState>,
    id: String,
    kind: String,
    files: Vec<String>,
) -> Result<usize> {
    not_while_held(&state, &id)?;
    let kind = parse_kind(&kind)?;
    add_local_files(&state.paths, &id, kind, &files).await
}

/// What [`add_local_content`] does, without an IPC handle in the way.
async fn add_local_files(
    paths: &crate::paths::Paths,
    id: &str,
    kind: ContentKind,
    files: &[String],
) -> Result<usize> {
    let inst = instance::load(paths, id).await?;

    // Copying over a server's mod replaces the jar while the record — and the
    // server badge on it — stays, which is the one thing every other way into
    // this folder refuses. Whichever name the file goes by on disk: a pack's
    // mod turned off is the same mod. Refused before anything is copied, so a
    // pick holding one leaves the folder exactly as it was.
    //
    // Case is folded here and nowhere else, because this is the one route whose
    // name comes off the player's own disk rather than from a record or a
    // provider: on macOS and Windows a `Sodium.jar` the player picked lands on
    // the server's `sodium.jar`, and on Linux it lands beside it, which is a
    // second copy of the same mod the loader will not start on.
    let refused = files
        .iter()
        .filter_map(|file| std::path::Path::new(file).file_name()?.to_str())
        .map(|name| instance::content::strip_disabled(name).0)
        .find(|base| {
            inst.content.iter().any(|r| {
                r.file_name.eq_ignore_ascii_case(base)
                    && r.kind == kind
                    && r.origin == instance::content::Origin::Server
            })
        });
    if let Some(base) = refused {
        return Err(Error::msg(format!(
            "{base} came from the server's pack, so it cannot be replaced here. \
             Turn it off instead if you do not want it."
        )));
    }

    let dir = instance::content::content_dir(paths, id, kind);
    tokio::fs::create_dir_all(&dir).await?;

    let mut added = 0;
    for file in files {
        let source = PathBuf::from(file);
        let Some(name) = source.file_name() else {
            continue;
        };
        if tokio::fs::copy(&source, dir.join(name)).await.is_ok() {
            added += 1;
        }
    }
    Ok(added)
}

/// Whether Fabric mods can be offered for this instance via Sinytra Connector.
///
/// Answered from the files Connector publishes, so it stays correct as it gains
/// or drops versions without anything here changing.
#[tauri::command]
pub async fn connector_support(
    state: State<'_, AppState>,
    game_version: String,
    loader: String,
) -> Result<crate::connector::ConnectorSupport> {
    crate::connector::support_for(&state.http, &state.connector, &game_version, &loader).await
}

#[allow(clippy::too_many_arguments)] // one mod to install, and how to look for it
#[tauri::command]
pub async fn install_content(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    provider: String,
    project_id: String,
    version_id: Option<String>,
    // Install the mod's Fabric build and bring in the Connector runtime.
    via_connector: Option<bool>,
    // Take the newest build whatever Minecraft version it declares, and record
    // that choice against the mod — see
    // `instance::content::ContentRecord::ignore_game_version`.
    ignore_game_version: Option<bool>,
) -> Result<crate::install::content::InstallReport> {
    not_while_held(&state, &id)?;
    let provider = Provider::parse(&provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let cf_key = state.cf_key().await;

    let mut inst = instance::load(&state.paths, &id).await?;
    let before = inst.content.clone();
    let project = providers::project(&state.http, provider, &project_id, cf_key.as_deref()).await?;

    let ignore_game_version = ignore_game_version.unwrap_or(false);
    // Refused here as well as in the setter, because the two are reached
    // separately and the rule belongs with the thing that enforces it.
    if ignore_game_version && project.kind.install_kind() != Some(ContentKind::Mod) {
        return Err(Error::msg(
            "only a mod can be installed outside the Minecraft version it declares",
        ));
    }

    let via_connector = via_connector.unwrap_or(false);
    if via_connector {
        // Re-check rather than trusting the caller: the UI decides whether to
        // offer this, but the rule belongs with the thing that enforces it.
        let support = crate::connector::support_for(
            &state.http,
            &state.connector,
            &inst.mc_version,
            inst.loader.as_str(),
        )
        .await?;
        if !support.supported {
            return Err(Error::msg(format!(
                "Sinytra Connector has no build for Minecraft {} on {}, so Fabric mods \
                 cannot run there",
                inst.mc_version,
                inst.loader.display_name()
            )));
        }
    }

    // A Connector install wants the mod's Fabric build, not one for the
    // instance's own loader — that is the whole point of the route.
    let loader = if via_connector {
        Some("fabric")
    } else {
        (project.kind.install_kind() == Some(ContentKind::Mod)).then(|| inst.loader.as_str())
    };
    let mut versions = providers::versions(
        &state.http,
        provider,
        &project_id,
        Some(&inst.mc_version),
        loader,
        cf_key.as_deref(),
    )
    .await?;

    // Whether the honest question has an answer: the exact file the person
    // picked, or any file at all when they picked none.
    let answered = |vs: &[crate::providers::Version]| match &version_id {
        Some(want) => vs.iter().any(|v| &v.id == want),
        None => crate::install::content::pick_best_or_blocked(vs).is_some(),
    };
    // Asked again with no Minecraft version only when it had none — a fallback
    // everywhere it is read and a preference nowhere, so a mod that does have
    // a build for this instance still gets that build. `ignored` is whether
    // the override actually changed the question, which is not the same as
    // having been offered: the box can be ticked on a mod that fits perfectly.
    let mut ignored = false;
    if ignore_game_version && !answered(&versions) {
        let mut any = providers::versions(
            &state.http,
            provider,
            &project_id,
            None,
            loader,
            cf_key.as_deref(),
        )
        .await?;
        crate::install::content::newest_first(&mut any);
        versions = any;
        ignored = true;
    }

    let version = match &version_id {
        Some(want) => versions
            .iter()
            .find(|v| &v.id == want)
            .ok_or_else(|| Error::msg("that version is no longer available"))?,
        None => crate::install::content::pick_best_or_blocked(&versions).ok_or_else(|| {
            // Said without naming a Minecraft version when none was asked
            // about: "no release for Minecraft 1.21.4" over a question that
            // never mentioned 1.21.4 sends somebody looking in the wrong
            // place.
            Error::msg(if ignored {
                format!(
                    "{} has no build for {} at all — its Minecraft version was not asked about, \
                     so this is not something ignoring it can fix",
                    project.name,
                    inst.loader.display_name()
                )
            } else {
                format!(
                    "{} has no release for Minecraft {} on {}",
                    project.name,
                    inst.mc_version,
                    inst.loader.display_name()
                )
            })
        })?,
    };

    let progress = Progress::new(crate::desktop::sink(app), format!("install:{id}:{project_id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());
    // Asked again now that whoever wants the whole instance can see this.
    if let Err(e) = not_while_held(&state, &id) {
        state.clear_cancel(progress.id());
        return Err(e);
    }

    // The runtime goes in first: a Fabric jar in a (Neo)Forge mods folder does
    // nothing on its own, and a failure here should stop before that happens.
    let mut connector_added = Vec::new();
    if via_connector {
        match crate::connector::ensure_stack(&state.http, &state.paths, &mut inst, &progress).await
        {
            Ok(added) => connector_added = added,
            Err(e) => {
                state.clear_cancel(progress.id());
                let _ = inst.save_content_since(&state.paths, &before).await;
                progress.fail(&e.to_string()).await;
                return Err(e);
            }
        }
    }

    // A Connector install resolves the mod's dependencies as Fabric ones —
    // they run through the same layer, and asking for (Neo)Forge builds of them
    // would find nothing.
    //
    // A mod carried in outside the version it declares resolves its own
    // the version it *is* built for, for the same reason and the one
    // `plan::build` and `instance::retarget` both state: a dependency follows
    // the mod. Only where the override actually fired — the build chosen
    // otherwise lists this instance's version, and reading the newest version
    // off it would resolve against one the instance is not.
    let dep_game_version = match ignored
        .then(|| crate::plan::resolve::newest_game_version(&version.game_versions))
        .flatten()
    {
        Some(built_for) => built_for.clone(),
        None => inst.mc_version.clone(),
    };
    let dep_loader = if via_connector {
        "fabric"
    } else {
        inst.loader.as_str()
    };

    let result = crate::install::content::install_with_dependencies(
        &state.http,
        &state.paths,
        &mut inst,
        version,
        &project,
        &dep_game_version,
        dep_loader,
        cf_key.as_deref(),
        &progress,
    )
    .await;

    state.clear_cancel(progress.id());
    match result {
        Ok(mut report) => {
            // Written onto the record the install just made, and only when
            // the override actually carried this mod — `ignored`, not the box.
            // The box is a filter over a whole search: ticking it to find one
            // mod and then installing a second from the same list must not
            // leave that second mod wearing a permanent override it never
            // needed. A per-mod choice is what was asked for.
            //
            // Only ever here: every later rewrite of that record carries the
            // flag across by itself — see `install::content::install_into` —
            // which is what makes it survive an update.
            let recorded = match (ignored, report.installed.first()) {
                (true, Some(landed)) => crate::instance::content::set_ignore_game_version(
                    &mut inst.content,
                    ContentKind::Mod,
                    landed,
                    true,
                ),
                _ => Ok(()),
            };
            // What actually happened, not what was asked for, so the toast
            // can name a standing override only where one was recorded.
            report.ignored_game_version = ignored;
            // Report the runtime alongside the mod so the toast can say what
            // else arrived and why.
            for name in connector_added {
                report.installed.push(name);
            }
            // Saved before that is answered: the jar is on disk either way, and
            // records that disagree with the folder are worse than a box that
            // did not stick.
            inst.save_content_since(&state.paths, &before).await?;
            recorded?;
            progress.finish().await;
            Ok(report)
        }
        Err(e) => {
            // Persist whatever did land so the folder and the manifest agree.
            let _ = inst.save_content_since(&state.paths, &before).await;
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

/// Install a modpack as a brand-new instance.
///
/// A pack is not content you add to an instance — it defines one, including its
/// Minecraft version and loader. So this downloads the pack, creates the
/// instance its manifest describes, and imports into that.
#[tauri::command]
pub async fn install_modpack(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: String,
    project_id: String,
    version_id: Option<String>,
    name: Option<String>,
) -> Result<InstanceView> {
    let provider = Provider::parse(&provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let cf_key = state.cf_key().await;

    let project = providers::project(&state.http, provider, &project_id, cf_key.as_deref()).await?;
    if project.kind != providers::ProjectKind::Modpack {
        return Err(Error::msg(format!("{} is not a modpack", project.name)));
    }

    // Packs are not filtered by loader or game version: the pack chooses those.
    let versions = providers::versions(
        &state.http,
        provider,
        &project_id,
        None,
        None,
        cf_key.as_deref(),
    )
    .await?;
    let version = match &version_id {
        Some(want) => versions
            .iter()
            .find(|v| &v.id == want)
            .ok_or_else(|| Error::msg("that pack version is no longer available"))?,
        None => crate::install::content::pick_best(&versions)
            .ok_or_else(|| Error::msg(format!("{} has no downloadable release", project.name)))?,
    };

    if let Some(reason) = &version.blocked_reason {
        return Err(Error::msg(reason.clone()));
    }
    let file = version
        .primary_file()
        .ok_or_else(|| Error::msg(format!("{} has no downloadable file", project.name)))?;

    let archive = state.paths.pack_archive(&file.filename)?;

    let progress = Progress::new(crate::desktop::sink(app), format!("pack:{}", project.id));
    state.register_cancel(progress.id(), progress.cancel_flag());

    let made = async {
        progress.stage("Downloading pack", 1).await;
        crate::net::fetch_one(
            &state.http,
            &crate::net::Download::new(file.url.clone(), archive.clone())
                .sha1(file.sha1.clone())
                .size(file.size)
                .label(project.name.clone()),
        )
        .await?;
        progress.advance(1, &file.filename).await;

        let preview = share::pack::preview(&archive).await?;
        if preview.needs_curseforge_key && cf_key.is_none() {
            return Err(Error::msg(
                "CurseForge is off in this build, so what this pack holds cannot be looked up",
            ));
        }

        let display_name = name
            .map(|n| n.trim().to_string())
            .filter(|n| !n.is_empty())
            .unwrap_or_else(|| project.name.clone());

        let inst = instance::create(
            &state.paths,
            display_name,
            preview.mc_version,
            preview.loader,
            preview.loader_version,
        )
        .await?;
        Ok((inst, preview.format))
    }
    .await;
    let (mut inst, format) = match made {
        Ok(made) => made,
        Err(e) => {
            state.clear_cancel(progress.id());
            progress.fail(&e.to_string()).await;
            return Err(e);
        }
    };

    // Both halves, exactly as a pack file the user picked themselves gets. A
    // `.geodepack` can be published on a provider like any other pack, and
    // read with the mrpack reader alone it arrives stripped of its settings,
    // its artwork and every reference its Geode half carried.
    let result = share::pack::import(
        &state.http,
        &state.paths,
        &mut inst,
        &archive,
        cf_key.as_deref(),
        &progress,
    )
    .await;

    // Record where it came from so updates and re-imports have provenance.
    inst.pack = Some(instance::PackSource::from_project(
        &project,
        version.version_number.clone(),
        version.id.clone(),
    ));
    // And which files are the pack's rather than the player's, which is the
    // only thing a later update has to tell them apart by.
    instance::pack_update::record_what_arrived(&state.paths, &mut inst, &archive, &format)
        .await;

    state.clear_cancel(progress.id());
    // Save regardless: a partly imported pack is more useful than a directory
    // the launcher refuses to acknowledge.
    inst.save(&state.paths).await?;

    match result {
        Ok(missing) if missing.is_empty() => {
            progress.finish().await;
            Ok(view(inst, &state).await)
        }
        // The instance exists and holds most of the pack, so what needs the
        // user is said through the job rather than returned instead of the
        // instance — the same rule `import_modpack` states. Returning this as
        // a failure would invite a retry, and a retry makes a second instance.
        Ok(missing) => {
            progress
                .fail(&format!(
                    "{} of this pack's files need a hand: {}",
                    missing.len(),
                    missing.join(", ")
                ))
                .await;
            Ok(view(inst, &state).await)
        }
        Err(e) => {
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

/// Whether the platform has a newer version of the pack this instance was
/// built from.
///
/// `None` is "nothing to offer", which an instance that was not built from a
/// pack, or built from a file on disk, also answers.
#[tauri::command]
pub async fn check_pack_update(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<instance::pack_update::PackUpdate>> {
    let inst = instance::load(&state.paths, &id).await?;
    let cf_key = state.cf_key().await;
    instance::pack_update::check(&state.http, &inst, cf_key.as_deref()).await
}

/// What updating this instance to a pack version would do, before any of it is
/// done.
///
/// Downloads the pack to read it, which is the only way to know, and leaves it
/// in the cache so [`apply_pack_update`] does not fetch it twice.
#[tauri::command]
pub async fn plan_pack_update(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    version_id: String,
) -> Result<instance::pack_update::UpdatePlan> {
    let inst = instance::load(&state.paths, &id).await?;
    let cf_key = state.cf_key().await;
    let progress = Progress::new(crate::desktop::sink(app), format!("packplan:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    let plan = instance::pack_update::plan(
        &state.http,
        &state.paths,
        &inst,
        &version_id,
        cf_key.as_deref(),
        &progress,
    )
    .await;
    state.clear_cancel(progress.id());

    // Failed or finished explicitly, for the reason `export_plan` gives: the
    // dock drops a job only when it hears one is done.
    match &plan {
        Ok(_) => progress.finish().await,
        Err(e) => progress.fail(&e.to_string()).await,
    }
    plan
}

/// Bring this instance up to a newer version of its pack, in place.
///
/// Reports what did not land *beside* the instance rather than instead of it,
/// the same rule [`import_modpack`] states: once the files are moving, a
/// failure is a list to act on and the instance still launches on the version
/// it had.
#[tauri::command]
pub async fn apply_pack_update(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    version_id: String,
) -> Result<PackImport> {
    // It replaces the mods the game has open, and deletes the ones the new
    // version dropped.
    let _held = hold_instance(&state, &id, "Stop the game before updating this pack")?;
    let mut inst = instance::load(&state.paths, &id).await?;
    let cf_key = state.cf_key().await;
    let progress = Progress::new(crate::desktop::sink(app), format!("packupdate:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    let result = instance::pack_update::apply(
        &state.http,
        &state.paths,
        &mut inst,
        &version_id,
        cf_key.as_deref(),
        &progress,
    )
    .await;
    state.clear_cancel(progress.id());
    // Saved either way: a partly applied update is what the instance now is,
    // and a folder its manifest disagrees with is worse than a short pack.
    inst.save(&state.paths).await?;

    match result {
        Ok(problems) if problems.is_empty() => {
            progress.finish().await;
            Ok(PackImport {
                instance: view(inst, &state).await,
                problems,
            })
        }
        Ok(problems) => {
            let detail = format!(
                "{} part{} of this update need a hand: {}",
                problems.len(),
                if problems.len() == 1 { "" } else { "s" },
                problems.join(", ")
            );
            progress.fail(&detail).await;
            Ok(PackImport {
                instance: view(inst, &state).await,
                problems,
            })
        }
        Err(e) => {
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

/// Identify files that arrived without provenance and link them to their
/// project, so they get a real name and join update checks.
#[tauri::command]
pub async fn link_untracked_content(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<crate::install::content::LinkReport> {
    not_while_held(&state, &id)?;
    let mut inst = instance::load(&state.paths, &id).await?;
    let before = inst.content.clone();
    let cf_key = state.cf_key().await;
    let progress = Progress::new(crate::desktop::sink(app), format!("link:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    let result = crate::install::content::link_untracked(
        &state.http,
        &state.paths,
        &mut inst,
        &state.jars,
        cf_key.as_deref(),
        &progress,
    )
    .await;

    state.clear_cancel(progress.id());
    match result {
        Ok(report) => {
            inst.save_content_since(&state.paths, &before).await?;
            Ok(report)
        }
        Err(e) => {
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

#[tauri::command]
pub async fn check_content_updates(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<crate::install::content::UpdateCandidate>> {
    let config = state.config().await;
    let inst = instance::load(&state.paths, &id).await?;
    let progress = Progress::new(crate::desktop::sink(app), format!("updates:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    let result = crate::install::content::check_updates(
        &state.http,
        &inst.content,
        &inst.mc_version,
        Some(inst.loader.as_str()),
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

#[tauri::command]
pub async fn apply_content_update(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    provider: String,
    project_id: String,
    version_id: String,
) -> Result<crate::install::content::InstallReport> {
    // Applied with what this mod's own record says, never with what a caller
    // passed. An update offered for a flagged mod is a build the filtered
    // question does not return — `check_updates` asked the wider one on
    // purpose — so applying it without the override would refuse the very
    // version it had just offered, with "that version is no longer available".
    let inst = instance::load(&state.paths, &id).await?;
    let ignore = instance::content::ignores_game_version(&inst.content, &provider, &project_id);
    install_content(
        app,
        state,
        id,
        provider,
        project_id,
        Some(version_id),
        None,
        Some(ignore),
    )
    .await
}

// ---------------------------------------------------------------------------
// Providers
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn search_projects(
    state: State<'_, AppState>,
    query: SearchQuery,
) -> Result<SearchResults> {
    let config = state.config().await;
    providers::search(
        &state.http,
        &query,
        config.effective_curseforge_key().as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn get_project(
    state: State<'_, AppState>,
    provider: String,
    id: String,
) -> Result<Project> {
    let provider = Provider::parse(&provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let config = state.config().await;
    providers::project(
        &state.http,
        provider,
        &id,
        config.effective_curseforge_key().as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn get_project_description(
    state: State<'_, AppState>,
    provider: String,
    id: String,
) -> Result<String> {
    let provider = Provider::parse(&provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let config = state.config().await;
    providers::description(
        &state.http,
        provider,
        &id,
        config.effective_curseforge_key().as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn get_project_versions(
    state: State<'_, AppState>,
    provider: String,
    id: String,
    game_version: Option<String>,
    loader: Option<String>,
) -> Result<Vec<Version>> {
    let provider = Provider::parse(&provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let config = state.config().await;
    providers::versions(
        &state.http,
        provider,
        &id,
        game_version.as_deref(),
        loader.as_deref(),
        config.effective_curseforge_key().as_deref(),
    )
    .await
}

#[tauri::command]
pub async fn get_categories(state: State<'_, AppState>, kind: String) -> Result<Vec<String>> {
    let kind =
        providers::ProjectKind::parse(&kind).ok_or_else(|| Error::msg("unknown project type"))?;
    providers::modrinth::categories(&state.http, kind).await
}

// ---------------------------------------------------------------------------
// Plans
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_plans(state: State<'_, AppState>) -> Result<Vec<crate::plan::Plan>> {
    crate::plan::list(&state.paths).await
}

#[tauri::command]
pub async fn get_plan(state: State<'_, AppState>, id: String) -> Result<crate::plan::Plan> {
    crate::plan::load(&state.paths, &id).await
}

#[tauri::command]
pub async fn create_plan(state: State<'_, AppState>, name: String) -> Result<crate::plan::Plan> {
    crate::plan::create(&state.paths, name).await
}

/// Save a whole plan. The list of mods is small and edited as a unit, so the
/// frontend owns it and writes it back rather than issuing an add/remove call
/// per row.
///
/// Every mod enters a plan through here, whatever route it came by, which makes
/// this the one place worth asking whether a CurseForge entry is really a
/// Modrinth mod wearing the wrong name.
#[tauri::command]
pub async fn save_plan(
    state: State<'_, AppState>,
    mut plan: crate::plan::Plan,
) -> Result<crate::plan::Plan> {
    crate::plan::prefer::prefer_modrinth(&state.http, &mut plan.mods, &state.plan_twins).await;
    // Rewriting identities can turn two entries into one, so de-duplication —
    // which `save` does — has to happen after, not before.
    crate::plan::save(&state.paths, plan).await
}

#[tauri::command]
pub async fn delete_plan(state: State<'_, AppState>, id: String) -> Result<()> {
    crate::plan::delete(&state.paths, &id).await
}

/// Work out which loader and game version can run this plan.
#[tauri::command]
pub async fn resolve_plan(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<crate::plan::resolve::Resolution> {
    let plan = crate::plan::load(&state.paths, &id).await?;
    let config = state.config().await;
    let progress = Progress::new(crate::desktop::sink(app), format!("plan:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    // Being unable to read Connector's matrix costs us the Connector option,
    // not the answer — `resolve` says so in its warnings.
    let matrix = state.connector.get(&state.http).await.unwrap_or_default();

    // A plan is a list of projects on disk with no instance behind it, so
    // nothing in it can have been told to ignore its Minecraft version — that
    // is a choice recorded against an installed file. `resolve_instance`
    // below is the one caller with any to pass.
    let no_overrides = std::collections::HashSet::new();

    let result = crate::plan::resolve::resolve(
        &state.http,
        &plan.mods,
        &no_overrides,
        &matrix,
        &state.plan_support,
        config.effective_curseforge_key().as_deref(),
        &progress,
    )
    .await;

    state.clear_cancel(progress.id());
    match result {
        Ok(resolution) => {
            progress.finish().await;
            Ok(resolution)
        }
        Err(e) => {
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

/// The same question, asked of an installed instance: which loaders and
/// Minecraft versions could run the mods it already has, and what would each
/// one cost.
///
/// Read-only. It applies nothing — no download, no rename, and nothing written
/// to `instance.json`.
#[tauri::command]
pub async fn resolve_instance(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<crate::plan::resolve::Resolution> {
    let inst = instance::load(&state.paths, &id).await?;
    let config = state.config().await;
    let progress = Progress::new(crate::desktop::sink(app), format!("replan:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    // As above: an unreadable Connector matrix costs the Connector option, not
    // the answer.
    let matrix = state.connector.get(&state.http).await.unwrap_or_default();

    let result = instance::replan::resolve(
        &state.http,
        &state.paths,
        &inst,
        &state.jars,
        &matrix,
        &state.plan_support,
        config.effective_curseforge_key().as_deref(),
        &progress,
    )
    .await;

    state.clear_cancel(progress.id());
    finish(&progress, result).await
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
async fn resolved_target(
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

/// Create an instance at the chosen target and install the whole plan into it.
#[tauri::command]
pub async fn build_plan(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    loader: String,
    game_version: String,
    name: Option<String>,
) -> Result<crate::plan::build::BuildReport> {
    let plan = crate::plan::load(&state.paths, &id).await?;
    let cf_key = state.cf_key().await;

    let progress = Progress::new(crate::desktop::sink(app), format!("plan-build:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    let result = async {
        let (resolution, chosen) = resolved_target(
            &state,
            &plan,
            &loader,
            &game_version,
            cf_key.as_deref(),
            &progress,
        )
        .await?;
        crate::plan::build::build(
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

/// List the mods in a published modpack, stripped of the version it was built
/// for, so they can be copied into a plan.
#[tauri::command]
pub async fn pack_contents(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: String,
    project_id: String,
    version_id: Option<String>,
) -> Result<Vec<crate::plan::PlanMod>> {
    let provider = Provider::parse(&provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let config = state.config().await;
    let progress = Progress::new(crate::desktop::sink(app), format!("pack-read:{project_id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    let result = crate::plan::pack::contents(
        &state.http,
        &state.paths,
        provider,
        &project_id,
        version_id.as_deref(),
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

// ---------------------------------------------------------------------------
// Servers
// ---------------------------------------------------------------------------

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

/// Costs one small read per server — `share.json`, then `share.link.json` for
/// the shared ones — on top of the `server.json` the list has already read,
/// plus the folder reads `server::content_count` names. The list is a folder
/// of servers, not a feed, so that stays in the noise; a separate command
/// would have cost the same reads and left the list able to disagree with
/// itself between refreshes.
async fn server_view(mut server: crate::server::Server, state: &AppState) -> ServerView {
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

/// What the create dialog needs to describe each choice.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ServerKindInfo {
    pub id: String,
    pub name: String,
    /// What separates this kind from the others in its group, from
    /// `ServerKind::blurb` — the software's own fact, not the dialog's.
    pub blurb: String,
    pub takes_plugins: bool,
    pub takes_mods: bool,
    pub is_proxy: bool,
}

fn kind_info(kind: crate::server::ServerKind) -> ServerKindInfo {
    ServerKindInfo {
        id: kind.as_str().to_string(),
        name: kind.display_name().to_string(),
        blurb: kind.blurb().to_string(),
        takes_plugins: kind.takes_plugins(),
        takes_mods: kind.takes_mods(),
        is_proxy: kind.is_proxy(),
    }
}

#[tauri::command]
pub async fn server_kinds() -> Result<Vec<ServerKindInfo>> {
    Ok(crate::server::ServerKind::ALL
        .iter()
        .map(|&kind| kind_info(kind))
        .collect())
}

/// Which server software could run this modpack.
///
/// Answered from the published version's own loader list rather than by
/// downloading the pack, so the choice can be offered before committing to a
/// few hundred megabytes. A Forge pack comes back as Forge, Mohist and
/// Arclight — the last two run the same mods and take Bukkit plugins as well,
/// which is the reason for asking rather than assuming.
#[tauri::command]
pub async fn server_kinds_for_pack(
    state: State<'_, AppState>,
    provider: String,
    project_id: String,
    version_id: Option<String>,
) -> Result<Vec<ServerKindInfo>> {
    let provider = Provider::parse(&provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let cf_key = state.cf_key().await;

    // Packs are never filtered by loader or version: the pack chose those.
    let versions =
        providers::versions(&state.http, provider, &project_id, None, None, cf_key.as_deref())
            .await?;
    let version = match &version_id {
        Some(want) => versions.iter().find(|v| &v.id == want),
        None => crate::install::content::pick_best(&versions),
    }
    .ok_or_else(|| Error::msg("that pack version is no longer available"))?;

    let mut seen = std::collections::HashSet::new();
    let mut out = Vec::new();
    for loader in &version.loaders {
        for kind in crate::server::from_pack::kinds_for(loader) {
            if seen.insert(kind) {
                out.push(kind_info(kind));
            }
        }
    }
    Ok(out)
}

/// Install a modpack as a server rather than as an instance.
#[tauri::command]
pub async fn create_server_from_modpack(
    app: AppHandle,
    state: State<'_, AppState>,
    provider: String,
    project_id: String,
    version_id: Option<String>,
    kind: String,
    name: Option<String>,
) -> Result<crate::server::from_plan::ServerBuildReport> {
    let provider = Provider::parse(&provider).ok_or_else(|| Error::msg("unknown provider"))?;
    let kind = parse_server_kind(&kind)?;
    let cf_key = state.cf_key().await;

    let progress = Progress::new(crate::desktop::sink(app), format!("pack-server:{project_id}"));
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
#[tauri::command]
pub async fn create_server_from_plan(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    loader: String,
    game_version: String,
    name: Option<String>,
) -> Result<crate::server::from_plan::ServerBuildReport> {
    let plan = crate::plan::load(&state.paths, &id).await?;
    let cf_key = state.cf_key().await;

    let progress = Progress::new(crate::desktop::sink(app), format!("plan-server:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    let result = async {
        let (resolution, chosen) = resolved_target(
            &state,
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

// ---------------------------------------------------------------------------
// Worlds
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_worlds(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<instance::worlds::World>> {
    instance::worlds::list(&state.paths, &id).await
}

/// Change the name Minecraft shows for a world. The folder it lives in is left
/// alone — see [`instance::worlds::rename`] for why those are two things.
#[tauri::command]
pub async fn rename_world(
    state: State<'_, AppState>,
    id: String,
    folder: String,
    name: String,
) -> Result<instance::worlds::World> {
    instance::worlds::rename(&state.paths, &state.games, &id, &folder, &name).await
}

#[tauri::command]
pub async fn copy_world(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    folder: String,
    name: String,
) -> Result<instance::worlds::World> {
    let progress = Progress::new(crate::desktop::sink(app), format!("world-copy:{id}:{folder}"));
    let result =
        instance::worlds::copy(&state.paths, &state.games, &id, &folder, &name, &progress).await;
    finish(&progress, result).await
}

#[tauri::command]
pub async fn list_world_backups(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<instance::worlds::WorldBackup>> {
    instance::worlds::list_backups(&state.paths, &id).await
}

#[tauri::command]
pub async fn back_up_world(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    folder: String,
) -> Result<instance::worlds::WorldBackup> {
    let progress = Progress::new(crate::desktop::sink(app), format!("world-backup:{id}:{folder}"));
    let result =
        instance::worlds::back_up(&state.paths, &state.games, &id, &folder, &progress).await;
    finish(&progress, result).await
}

#[tauri::command]
pub async fn restore_world(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    folder: String,
    name: String,
) -> Result<instance::worlds::World> {
    let progress = Progress::new(crate::desktop::sink(app), format!("world-restore:{id}:{folder}"));
    let result =
        instance::worlds::restore(&state.paths, &state.games, &id, &folder, &name, &progress).await;
    finish(&progress, result).await
}

#[tauri::command]
pub async fn delete_world_backup(
    state: State<'_, AppState>,
    id: String,
    folder: String,
    name: String,
) -> Result<()> {
    instance::worlds::delete_backup(&state.paths, &id, &folder, &name).await
}

/// Take a world from a zip or a folder the player picked.
#[tauri::command]
pub async fn import_world(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    path: String,
) -> Result<instance::worlds::World> {
    let progress = Progress::new(crate::desktop::sink(app), format!("world-import:{id}"));
    let result = instance::worlds::import(
        &state.paths,
        &state.games,
        &id,
        std::path::Path::new(&path),
        &progress,
    )
    .await;
    finish(&progress, result).await
}

/// Delete a world, after backing it up.
///
/// The backup is not optional and the returned one is what the screen tells
/// the player it kept; [`instance::worlds::delete`] has the reasoning.
#[tauri::command]
pub async fn delete_world(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    folder: String,
) -> Result<instance::worlds::WorldBackup> {
    let progress = Progress::new(crate::desktop::sink(app), format!("world-delete:{id}:{folder}"));
    let result =
        instance::worlds::delete(&state.paths, &state.games, &id, &folder, &progress).await;
    finish(&progress, result).await
}

/// Close out a job in the dock, whichever way it went.
async fn finish<T>(progress: &Progress, result: Result<T>) -> Result<T> {
    progress.settle(&result).await;
    result
}

// ---------------------------------------------------------------------------
// Log files, and handing them to somebody who can read them
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_instance_logs(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<crate::logs::LogFile>> {
    crate::instance::logs::list(&state.paths, &id).await
}

#[tauri::command]
pub async fn read_instance_log(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<String> {
    crate::instance::logs::read(&state.paths, &id, &name).await
}

#[tauri::command]
pub async fn delete_instance_log(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<()> {
    crate::instance::logs::delete(&state.paths, &id, &name).await
}

/// The newest crash report, read for which mod broke — `None` when the game
/// has never crashed here.
#[tauri::command]
pub async fn instance_crash(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<crate::crash::Report>> {
    let inst = instance::load(&state.paths, &id).await?;
    crate::instance::logs::crash(&state.paths, &inst, &state.jars).await
}

/// A report about an instance, ready to paste to someone who can diagnose it.
///
/// `log_name` picks which log to include; without one it uses whatever the
/// caller is looking at, passed in as `live`. The console holds only what was
/// captured since the window opened, and the run that crashed is usually the
/// one nobody was watching — so a named file is the more useful input.
#[tauri::command]
pub async fn instance_report(
    state: State<'_, AppState>,
    id: String,
    log_name: Option<String>,
    live: Option<String>,
) -> Result<String> {
    let inst = instance::load(&state.paths, &id).await?;

    let mut facts = vec![("Minecraft".to_string(), inst.mc_version.clone())];
    facts.push((
        "Loader".to_string(),
        if inst.loader == crate::meta::Loader::Vanilla {
            "Vanilla".to_string()
        } else {
            format!("{} {}", inst.loader.as_str(), inst.loader_version)
        },
    ));
    if let Some(pack) = &inst.pack {
        facts.push(("From pack".to_string(), format!("{} {}", pack.name, pack.version)));
    }
    if let Some(mb) = inst.overrides.memory_mb {
        facts.push(("Memory".to_string(), format!("{mb} MB")));
    }
    if let Some(args) = &inst.overrides.java_args {
        facts.push(("Java arguments".to_string(), args.clone()));
    }

    let mods = instance::content::list(
        &state.paths,
        &inst,
        crate::instance::content::ContentKind::Mod,
        &state.jars,
    )
    .await
    .unwrap_or_default();

    let subject = crate::diagnostics::Subject {
        kind: "instance",
        name: inst.name.clone(),
        facts,
        content: mods
            .iter()
            .map(|m| describe_content(&m.name, &m.version, m.enabled))
            .collect(),
        crash_dir: Some(crate::instance::logs::crash_dir(&state.paths, &id)),
    };

    let log = pick_log(
        crate::instance::logs::path(&state.paths, &id, log_name.as_deref().unwrap_or("latest.log")),
        live,
    )
    .await;
    Ok(crate::diagnostics::report(&subject, &log).await)
}

/// The same, for a server.
#[tauri::command]
pub async fn server_report(
    state: State<'_, AppState>,
    id: String,
    log_name: Option<String>,
    live: Option<String>,
) -> Result<String> {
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

/// A disabled mod is still worth listing — "I disabled it and it still breaks"
/// is information, and a reader cannot infer it from a name.
fn describe_content(name: &str, version: &str, enabled: bool) -> String {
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
async fn pick_log(path: Result<std::path::PathBuf>, live: Option<String>) -> String {
    if let Ok(path) = path {
        if let Ok(text) = crate::diagnostics::tail_of(&path).await {
            if !text.trim().is_empty() {
                return text;
            }
        }
    }
    live.unwrap_or_default()
}

// ---------------------------------------------------------------------------
// Servers: software and lifecycle
// ---------------------------------------------------------------------------

/// Every command this server has, as the server itself reported them.
///
/// Written by the probe that rides along on the server's own JVM, so it covers
/// vanilla, every mod and every plugin alike, and needs nobody to join. Empty
/// until the server has run once — there is nowhere else this could be known
/// from, since a mod declares its commands nowhere but in its code.
#[tauri::command]
pub async fn server_commands(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<crate::server::probe::CommandNode>> {
    Ok(crate::server::probe::read(&state.paths, &id).await)
}

/// Whether this machine has the Git that compiling Spigot needs, and what
/// Geode would do about it if not.
///
/// Asked by the create dialog before Spigot is confirmed, so the answer arrives
/// while there is still something to do about it rather than ten minutes into a
/// build.
#[tauri::command]
pub async fn git_status(state: State<'_, AppState>) -> Result<crate::server::git::GitStatus> {
    Ok(crate::server::git::status(&state.paths).await)
}

/// Get Git, having been told to.
///
/// Only ever called from a confirmation, because on Linux and macOS this
/// installs software system-wide — which is also why the dialog shows the
/// exact command first.
#[tauri::command]
pub async fn install_git(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<crate::server::git::GitStatus> {
    let progress = Progress::new(crate::desktop::sink(app), "git".to_string());
    state.register_cancel(progress.id(), progress.cancel_flag());
    let result = crate::server::git::install(&state.http, &state.paths, &progress).await;
    state.clear_cancel(progress.id());
    match result {
        Ok(status) => {
            progress.finish().await;
            Ok(status)
        }
        Err(e) => {
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

fn parse_server_kind(s: &str) -> Result<crate::server::ServerKind> {
    crate::server::ServerKind::parse(s)
        .ok_or_else(|| Error::msg(format!("unknown server type '{s}'")))
}

#[tauri::command]
pub async fn server_versions(state: State<'_, AppState>, kind: String) -> Result<Vec<String>> {
    crate::server::meta::versions(&state.http, parse_server_kind(&kind)?).await
}

#[tauri::command]
pub async fn list_servers(state: State<'_, AppState>) -> Result<Vec<ServerView>> {
    let servers = crate::server::list(&state.paths).await?;
    let mut views = Vec::with_capacity(servers.len());
    for server in servers {
        views.push(server_view(server, &state).await);
    }
    Ok(views)
}

#[tauri::command]
pub async fn get_server(state: State<'_, AppState>, id: String) -> Result<ServerView> {
    Ok(server_view(crate::server::load(&state.paths, &id).await?, &state).await)
}

/// Create the server and put its jar in place.
#[tauri::command]
pub async fn create_server(
    app: AppHandle,
    state: State<'_, AppState>,
    name: String,
    kind: String,
    version: String,
) -> Result<ServerView> {
    let kind = parse_server_kind(&kind)?;
    let mut server = crate::server::create(&state.paths, name, kind, version).await?;

    let progress = Progress::new(crate::desktop::sink(app), format!("server:{}", server.id));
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
            Ok(server_view(server, &state).await)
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

#[tauri::command]
pub async fn delete_server(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<()> {
    let hold = state.servers.hold(&id, "stop the server before deleting it")?;
    let deleted = crate::server::delete(&state.paths, &id).await;
    drop(hold);
    state.manage.console.forget(&id);
    // Whichever way the delete went. If that was the last one shared, the pack
    // server and the router's port go too, rather than staying open for a
    // server that no longer exists.
    reconcile_sharing(&app, &state).await;
    deleted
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

#[tauri::command]
pub async fn update_server(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    patch: ServerPatch,
) -> Result<ServerView> {
    if let Some(new) = &patch.settings {
        let old = crate::server::load(&state.paths, &id).await?.settings;
        if let Some(about) = old.needs_a_yes(new) {
            crate::desktop::ask(&app, about).await?;
        }
    }
    // Read after the question, for the reason `update_instance` does.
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
    Ok(server_view(server, &state).await)
}

/// Record that the user accepted Mojang's EULA, and write `eula.txt`.
///
/// Its own command because it is the user's act: the UI asks, they answer, and
/// only then does the file exist.
#[tauri::command]
pub async fn accept_server_eula(state: State<'_, AppState>, id: String) -> Result<ServerView> {
    let mut server = crate::server::load(&state.paths, &id).await?;
    crate::server::accept_eula(&state.paths, &mut server).await?;
    Ok(server_view(server, &state).await)
}

/// Install Cardboard, which lets a Fabric server load Bukkit plugins.
///
/// Its own command rather than an ordinary mod install because of what it
/// changes: the `plugins` folder means nothing until Cardboard is there to read
/// it, and afterwards this server should be offered plugins it could not run
/// before.
#[tauri::command]
pub async fn add_cardboard(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<ServerView> {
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

    let progress = Progress::new(crate::desktop::sink(app), format!("server:{}", server.id));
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

    Ok(server_view(server, &state).await)
}

#[tauri::command]
pub async fn start_server(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<crate::server::run::ServerStart> {
    crate::server::run::start(
        &crate::desktop::sink(app),
        &state.paths,
        &state.http,
        &state.servers,
        &id,
        // The app starts a server with whatever it asks for. A heap ceiling is
        // a shared host's concern, and `geoded` is what has one.
        None,
    )
    .await
}

/// Ask the server to stop the way an operator would, so it saves first.
#[tauri::command]
pub async fn stop_server(state: State<'_, AppState>, id: String) -> Result<bool> {
    Ok(state.servers.stop(&id))
}

#[tauri::command]
pub async fn kill_server(state: State<'_, AppState>, id: String) -> Result<bool> {
    Ok(state.servers.kill(&id))
}

#[tauri::command]
pub async fn send_server_command(
    state: State<'_, AppState>,
    id: String,
    command: String,
) -> Result<bool> {
    Ok(state.servers.send(&id, &command))
}

#[tauri::command]
pub async fn running_servers(state: State<'_, AppState>) -> Result<Vec<String>> {
    Ok(state.servers.running_ids())
}

#[tauri::command]
pub async fn server_folder(state: State<'_, AppState>, id: String) -> Result<String> {
    Ok(state.paths.server_run(&id).to_string_lossy().to_string())
}

// ---------------------------------------------------------------------------
// Servers: content
// ---------------------------------------------------------------------------

/// Plugins or mods installed in a server, read from the folder itself.
#[tauri::command]
pub async fn list_server_content(
    state: State<'_, AppState>,
    id: String,
    kind: String,
) -> Result<Vec<ContentItem>> {
    let kind = parse_kind(&kind)?;
    let server = crate::server::load(&state.paths, &id).await?;
    let dir = crate::server::content_dir(&state.paths, &id, kind).await?;
    instance::content::list_in(&dir, &server.content, kind, &state.jars).await
}

#[tauri::command]
pub async fn remove_server_content(
    state: State<'_, AppState>,
    id: String,
    kind: String,
    file: String,
) -> Result<()> {
    let kind = parse_kind(&kind)?;
    let mut server = crate::server::load(&state.paths, &id).await?;
    let dir = crate::server::content_dir(&state.paths, &id, kind).await?;
    instance::content::remove_in(&dir, &mut server.content, kind, &file).await?;
    server.save(&state.paths).await?;
    crate::server::held_back::removed(&dir.join(&file)).await
}

#[tauri::command]
pub async fn set_server_content_enabled(
    state: State<'_, AppState>,
    id: String,
    kind: String,
    file: String,
    enabled: bool,
) -> Result<String> {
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
#[tauri::command]
pub async fn add_local_server_content(
    state: State<'_, AppState>,
    id: String,
    kind: String,
    files: Vec<String>,
) -> Result<usize> {
    let kind = parse_kind(&kind)?;
    let dir = crate::server::content_dir(&state.paths, &id, kind).await?;
    tokio::fs::create_dir_all(&dir).await?;
    let servers = tokio::fs::canonicalize(state.paths.servers()).await?;

    let mut added = 0;
    for file in files {
        let source = PathBuf::from(&file);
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

/// What this server put among its own mods and plugins while it ran, which it
/// does not load and players do not get until the admin says so.
#[tauri::command]
pub async fn list_server_held_back(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<crate::server::held_back::HeldBack>> {
    crate::server::held_back::list(&state.paths.server_run(&id)).await
}

/// Let some of those through, once the admin has said yes to each by name
/// outside the window.
#[tauri::command]
pub async fn allow_server_held_back(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    files: Vec<crate::server::held_back::HeldBack>,
) -> Result<()> {
    use crate::server::held_back;

    let server = crate::server::load(&state.paths, &id).await?;
    let run = state.paths.server_run(&id);
    let about = held_back::question(&run, &server.name, &files).await?;
    crate::desktop::ask_to(&app, "Allow this on your server?", about, "allowed", "").await?;
    held_back::allow(&run, files).await
}

/// Delete some of those.
#[tauri::command]
pub async fn delete_server_held_back(
    state: State<'_, AppState>,
    id: String,
    files: Vec<crate::server::held_back::HeldBack>,
) -> Result<()> {
    crate::server::held_back::delete(&state.paths.server_run(&id), &files).await
}

/// Newer versions available for what is installed in a server.
#[tauri::command]
pub async fn check_server_content_updates(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<crate::install::content::UpdateCandidate>> {
    let config = state.config().await;
    let server = crate::server::load(&state.paths, &id).await?;
    let progress = Progress::new(crate::desktop::sink(app), format!("updates:{id}"));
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
#[tauri::command]
pub async fn apply_server_content_update(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    provider: String,
    project_id: String,
    version_id: String,
    kind: String,
) -> Result<crate::install::content::InstallReport> {
    install_server_content(app, state, id, provider, project_id, Some(version_id), kind).await
}

/// Identify files dropped into a server's folders by hand, by their hashes.
#[tauri::command]
pub async fn link_untracked_server_content(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<crate::install::content::LinkReport> {
    let mut server = crate::server::load(&state.paths, &id).await?;
    let progress = Progress::new(crate::desktop::sink(app), format!("link:{id}"));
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
#[tauri::command]
pub async fn install_server_content(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    provider: String,
    project_id: String,
    version_id: Option<String>,
    kind: String,
) -> Result<crate::install::content::InstallReport> {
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
    let progress = Progress::new(crate::desktop::sink(app), format!("server-content:{id}:{project_id}"));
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

/// Which of a server's folders a new install goes into.
///
/// A mod Modrinth lists as not running on servers is kept for players in
/// Client mods rather than put where the server would load it. Only a fresh
/// install is routed: an update names its version and stays in the folder it
/// is in, and so does a project the server already has in Mods, where the
/// admin put it or kept it.
fn install_folder(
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

/// Move a server's mod between Mods and Client mods, record and all.
///
/// Refused while the server runs. The loader read `mods/` when it started, so
/// a move would change nothing until a restart, and the Content tab would
/// stop describing the server that is running.
#[tauri::command]
pub async fn move_server_mod(
    state: State<'_, AppState>,
    id: String,
    file: String,
    to_client: bool,
) -> Result<()> {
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
#[tauri::command]
pub async fn set_server_mod_side(
    state: State<'_, AppState>,
    id: String,
    file: String,
    side: Option<String>,
) -> Result<()> {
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
#[tauri::command]
pub async fn list_server_client_only_mods(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<crate::server::ListedClientOnly>> {
    let server = crate::server::load(&state.paths, &id).await?;
    crate::server::listed_client_only(&state.paths, &server, &state.jars).await
}

/// What a server's mods need and it does not have.
#[tauri::command]
pub async fn list_server_missing_mods(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<crate::install::content::Missing>> {
    let server = crate::server::load(&state.paths, &id).await?;
    crate::server::missing_mods(&state.paths, &server, &state.jars).await
}

/// Install what a server's mods need and it does not have.
#[tauri::command]
pub async fn add_server_missing_mods(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<crate::install::content::InstallReport> {
    let mut server = crate::server::load(&state.paths, &id).await?;
    let cf_key = state.cf_key().await;
    let progress = Progress::new(crate::desktop::sink(app), format!("server-missing:{id}"));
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
#[tauri::command]
pub async fn set_server_mod_kept(
    state: State<'_, AppState>,
    id: String,
    kind: String,
    file: String,
    keep: bool,
) -> Result<()> {
    let kind = parse_kind(&kind)?;
    let mut server = crate::server::load(&state.paths, &id).await?;
    crate::server::set_mod_kept(&state.paths, &mut server, kind, &file, keep).await?;
    server.save(&state.paths).await
}

// ---------------------------------------------------------------------------
// Servers: logs, backups and properties
// ---------------------------------------------------------------------------

/// The server's logs: the one it is writing now, and the ones it rotated.
#[tauri::command]
pub async fn list_server_logs(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<crate::server::logs::LogFile>> {
    crate::server::logs::list(&state.paths, &id).await
}

/// One log as text, decompressed if it has been rotated.
#[tauri::command]
pub async fn read_server_log(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<String> {
    crate::server::logs::read(&state.paths, &id, &name).await
}

#[tauri::command]
pub async fn delete_server_log(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<()> {
    crate::server::logs::delete(&state.paths, &id, &name).await
}

#[tauri::command]
pub async fn list_server_backups(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<crate::server::backup::BackupInfo>> {
    crate::server::backup::list(&state.paths, &id).await
}

#[tauri::command]
pub async fn create_server_backup(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<crate::server::backup::BackupInfo> {
    let server = crate::server::load(&state.paths, &id).await?;
    let progress = Progress::new(crate::desktop::sink(app), format!("server-backup:{id}"));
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

#[tauri::command]
pub async fn delete_server_backup(
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<()> {
    crate::server::backup::delete(&state.paths, &id, &name).await
}

/// Unpack a backup over the server's files. When that is refused is
/// [`crate::server::backup::restore`]'s to say.
#[tauri::command]
pub async fn restore_server_backup(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    name: String,
) -> Result<()> {
    let progress = Progress::new(crate::desktop::sink(app), format!("server-restore:{id}"));
    let result =
        crate::server::backup::restore(&state.paths, &state.servers, &id, &name, &progress).await;
    finish(&progress, result).await
}

// ---------------------------------------------------------------------------
// Moving and copying a server between machines
// ---------------------------------------------------------------------------

/// The hosts this machine knows how to reach. Never their tokens: see
/// [`crate::remote`].
#[tauri::command]
pub async fn remote_hosts(state: State<'_, AppState>) -> Result<Vec<crate::remote::HostView>> {
    Ok(crate::remote::Hosts::load(&state.paths).await?.views())
}

#[tauri::command]
pub async fn add_remote_host(
    state: State<'_, AppState>,
    name: String,
    address: String,
    token: String,
) -> Result<crate::remote::Added> {
    crate::remote::add(&state.paths, name, address, token).await
}

/// Forget how to reach a host. Nothing on it is touched.
#[tauri::command]
pub async fn forget_remote_host(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<crate::remote::HostView>> {
    crate::remote::forget(&state.paths, &id).await
}

/// Every server on one of those hosts, for picking one to bring back.
#[tauri::command]
pub async fn remote_host_servers(
    state: State<'_, AppState>,
    host: String,
) -> Result<Vec<crate::remote::RemoteServer>> {
    let hosts = crate::remote::Hosts::load(&state.paths).await?;
    crate::remote::servers(hosts.get(&host)?).await
}

/// How big a transfer would be, before anybody commits to it.
///
/// `host` is which machine the server is on now: `None` for this one, which is
/// a push, or a host's id, which is a pull. One command for both so the figure
/// the dialog shows is worked out the same way whichever direction it is going.
#[tauri::command]
pub async fn transfer_size(
    state: State<'_, AppState>,
    host: Option<String>,
    id: String,
    mode: crate::server::transfer::Mode,
) -> Result<crate::server::transfer::Measure> {
    match host {
        None => crate::server::transfer::measure(&state.paths, &id, mode).await,
        Some(host) => {
            let hosts = crate::remote::Hosts::load(&state.paths).await?;
            crate::remote::measure(hosts.get(&host)?, &id, mode).await
        }
    }
}

/// Send one of this machine's servers to a host.
///
/// A move deletes the local server, and only after the host has verified every
/// file it received. Nothing in between: a half-transferred world whose
/// original has already gone is the worst thing this feature could do, so the
/// delete is the last statement in the function and reachable only through a
/// host that answered with a complete arrival.
#[tauri::command]
pub async fn send_server_to_host(
    app: AppHandle,
    state: State<'_, AppState>,
    host: String,
    id: String,
    mode: crate::server::transfer::Mode,
) -> Result<crate::server::transfer::Arrived> {
    // Until the end, and so past a move's delete: a server that came up again
    // while it was being sent would have its world deleted from under it.
    let _hold = state.servers.hold(&id, crate::server::transfer::STOP_FIRST)?;
    let hosts = crate::remote::Hosts::load(&state.paths).await?;
    let host = hosts.get(&host)?;

    let progress = Progress::new(crate::desktop::sink(app.clone()), format!("server-transfer:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());
    let sent = crate::remote::push(&state.paths, host, &id, mode, &progress).await;
    state.clear_cancel(progress.id());

    let arrived = match sent {
        Ok(arrived) => arrived,
        Err(e) => {
            progress.fail(&e.to_string()).await;
            return Err(e);
        }
    };

    if mode == crate::server::transfer::Mode::Move {
        crate::server::delete(&state.paths, &id).await?;
        // Whichever way the delete went, as a delete from the Servers list
        // does: if that was the last shared server, the pack listener and the
        // router's port go with it.
        reconcile_sharing(&app, &state).await;
    }
    progress.finish().await;
    Ok(arrived)
}

/// Bring one of a host's servers here.
///
/// The mirror of the above, with the two sides swapped: this machine verifies
/// what arrives, and only then asks the host to delete its copy.
#[tauri::command]
pub async fn bring_server_from_host(
    app: AppHandle,
    state: State<'_, AppState>,
    host: String,
    id: String,
    mode: crate::server::transfer::Mode,
) -> Result<crate::server::transfer::Arrived> {
    let hosts = crate::remote::Hosts::load(&state.paths).await?;
    let host = hosts.get(&host)?;

    let progress = Progress::new(crate::desktop::sink(app), format!("server-transfer:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());
    let brought = crate::remote::pull(&state.paths, host, &id, mode, &progress).await;
    state.clear_cancel(progress.id());

    let arrived = match brought {
        Ok(arrived) => arrived,
        Err(e) => {
            progress.fail(&e.to_string()).await;
            return Err(e);
        }
    };

    if mode == crate::server::transfer::Mode::Move {
        // The server is here and proved whole. If the host will not delete its
        // copy — it was started there while this ran, say — that is worth
        // saying rather than swallowing: two copies of one server, both
        // startable, is exactly what a move is for avoiding.
        if let Err(e) = crate::remote::delete_server(host, &id).await {
            progress.finish().await;
            return Err(Error::msg(format!(
                "the server is here and complete, but {} still has its copy ({e}) — delete it \
                 there before starting either one",
                host.name
            )));
        }
    }
    progress.finish().await;
    Ok(arrived)
}

/// The server's own `server.properties`. Empty until it has been started once,
/// because the server writes that file rather than us.
#[tauri::command]
pub async fn read_server_properties(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<crate::server::properties::Property>> {
    crate::server::properties::read(&state.paths, &id).await
}

/// The other servers already set to this game port, by name.
///
/// Asked as the port is being set, so a clash is said then rather than when
/// the second server fails to start. Said, not enforced — see
/// [`crate::server::properties::clashes`] for why, and for what it cannot see.
/// `port` is what the admin has typed; without one, the port this server
/// already has.
#[tauri::command]
pub async fn game_port_clashes(
    state: State<'_, AppState>,
    id: String,
    port: Option<u16>,
) -> Result<Vec<String>> {
    crate::server::properties::clashes(&state.paths, &id, port).await
}

#[tauri::command]
pub async fn write_server_properties(
    state: State<'_, AppState>,
    id: String,
    properties: Vec<crate::server::properties::Property>,
) -> Result<()> {
    crate::server::properties::write(&state.paths, &id, &properties).await
}

// ---------------------------------------------------------------------------
// Servers: who may play
// ---------------------------------------------------------------------------

fn players(state: &AppState) -> crate::server::players::Manager<'_> {
    crate::server::players::Manager {
        paths: &state.paths,
        servers: &state.servers,
        http: &state.http,
    }
}

fn parse_player_list(s: &str) -> Result<crate::server::players::PlayerList> {
    crate::server::players::PlayerList::parse(s)
        .ok_or_else(|| Error::msg(format!("unknown player list '{s}'")))
}

/// The whitelist, the operators and both ban lists, read from the files
/// Minecraft itself writes, plus what this server's console can be asked.
///
/// Read from the files whether or not the server is running: it keeps them
/// current as it changes them. Only writing them depends on who is holding
/// them — see `server::players`.
#[tauri::command]
pub async fn server_player_lists(
    state: State<'_, AppState>,
    id: String,
) -> Result<crate::server::players::PlayerLists> {
    players(&state).lists(&id).await
}

/// Who is on the server right now, asked of the server itself.
#[tauri::command]
pub async fn server_online_players(
    state: State<'_, AppState>,
    id: String,
) -> Result<crate::server::players::Online> {
    players(&state).online(&id).await
}

/// Put somebody on one of those lists.
///
/// `level` is an operator's permission level and is only accepted while the
/// server is stopped, because `/op` has no level argument.
#[tauri::command]
pub async fn add_to_server_list(
    state: State<'_, AppState>,
    id: String,
    list: String,
    target: String,
    reason: Option<String>,
    level: Option<u8>,
) -> Result<crate::server::players::Change> {
    players(&state)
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
#[tauri::command]
pub async fn remove_from_server_list(
    state: State<'_, AppState>,
    id: String,
    list: String,
    target: String,
    uuid: Option<String>,
) -> Result<crate::server::players::Change> {
    players(&state)
        .remove(&id, parse_player_list(&list)?, &target, uuid.as_deref())
        .await
}

/// Put a player off the server now. Nothing is written: a kick lasts until they
/// reconnect.
#[tauri::command]
pub async fn kick_server_player(
    state: State<'_, AppState>,
    id: String,
    name: String,
    reason: Option<String>,
) -> Result<crate::server::players::Change> {
    players(&state).kick(&id, &name, reason.as_deref()).await
}

/// Turn the whitelist on or off — the `white-list` setting, next to the list it
/// governs rather than buried in the properties table.
#[tauri::command]
pub async fn set_server_whitelist(
    state: State<'_, AppState>,
    id: String,
    on: bool,
) -> Result<crate::server::players::Change> {
    players(&state).set_whitelist(&id, on).await
}

// ---------------------------------------------------------------------------
// Accounts
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_accounts(state: State<'_, AppState>) -> Result<Vec<AccountView>> {
    Ok(AccountsFile::load(&state.paths).await?.views())
}

#[tauri::command]
pub async fn begin_microsoft_login(
    state: State<'_, AppState>,
) -> Result<crate::auth::DeviceCodeStart> {
    let config = state.config().await;
    let client_id = config
        .effective_client_id()
        .ok_or_else(|| Error::msg("Microsoft sign-in is unavailable in this copy of Geode."))?;
    crate::auth::begin_device_code(&state.http, &client_id).await
}

/// Blocks until the user finishes signing in on Microsoft's page.
#[tauri::command]
pub async fn complete_microsoft_login(
    state: State<'_, AppState>,
    start: crate::auth::DeviceCodeStart,
) -> Result<AccountView> {
    let config = state.config().await;
    let client_id = config
        .effective_client_id()
        .ok_or_else(|| Error::msg("Microsoft sign-in is unavailable in this copy of Geode."))?;

    let msa = crate::auth::poll_device_code(&state.http, &client_id, &start).await?;
    let (token, expires_at, profile) =
        crate::auth::minecraft_session(&state.http, &msa.access_token).await?;

    let mut file = AccountsFile::load(&state.paths).await?;
    let account = Account {
        id: crate::auth::store::dash_uuid(&profile.id),
        username: profile.name,
        kind: crate::auth::store::AccountKind::Microsoft,
        mc_access_token: Some(token),
        mc_expires_at: expires_at,
        msa_refresh_token: msa.refresh_token,
        msa_rejected: false,
        added_at: chrono::Utc::now().timestamp(),
        source_path: None,
        source_label: None,
    };
    let id = account.id.clone();
    file.upsert(account);
    file.save(&state.paths).await?;

    file.views()
        .into_iter()
        .find(|v| v.id == id)
        .ok_or_else(|| Error::msg("account was not saved"))
}

#[tauri::command]
pub async fn add_offline_account(
    state: State<'_, AppState>,
    username: String,
) -> Result<AccountView> {
    let mut file = AccountsFile::load(&state.paths).await?;
    // Asked before the name is, because "pick a shorter name" is no use to
    // somebody who cannot add this account at all.
    if !file.owns_the_game() {
        return Err(Error::msg(crate::auth::store::NEEDS_OWNER));
    }

    let username = username.trim().to_string();
    // Mojang's own rules for a Java username; rejecting here beats a confusing
    // failure once the game is already running.
    if username.len() < 3 || username.len() > 16 {
        return Err(Error::msg("usernames are 3 to 16 characters"));
    }
    if !username
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '_')
    {
        return Err(Error::msg("usernames may only use letters, digits and _"));
    }

    let account = Account::offline(username);
    let id = account.id.clone();
    file.upsert(account);
    file.save(&state.paths).await?;

    file.views()
        .into_iter()
        .find(|v| v.id == id)
        .ok_or_else(|| Error::msg("account was not saved"))
}

#[tauri::command]
pub async fn remove_account(state: State<'_, AppState>, id: String) -> Result<Vec<AccountView>> {
    let mut file = AccountsFile::load(&state.paths).await?;
    file.remove(&id);
    file.save(&state.paths).await?;
    Ok(file.views())
}

#[tauri::command]
pub async fn set_active_account(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<AccountView>> {
    let mut file = AccountsFile::load(&state.paths).await?;
    if !file.accounts.iter().any(|a| a.id == id) {
        return Err(Error::msg("no such account"));
    }
    file.active = Some(id);
    file.save(&state.paths).await?;
    Ok(file.views())
}

/// The name this instance's account would play under offline, when its launch
/// just failed at the sign-in, and nothing otherwise.
///
/// Asked after a launch failed, so the choice is the player's rather than a
/// fallback Geode made quietly on their behalf. The answer comes from the
/// launch itself — [`launch_instance`] leaves it on the way out of the one step
/// playing offline is the way past, and this takes it. Nothing here reads error
/// text, and nothing here guesses from the account either: an instance that was
/// already running fails before a sign-in is attempted, and used to be told its
/// sign-in could not be renewed.
#[tauri::command]
pub async fn take_offline_play_offer(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<String>> {
    Ok(state.take_offline_play_offer(&id))
}

// ---------------------------------------------------------------------------
// Java
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn detect_java(state: State<'_, AppState>) -> Result<Vec<crate::java::JavaInstall>> {
    Ok(crate::java::detect(&state.paths).await)
}

#[tauri::command]
pub async fn install_java(
    app: AppHandle,
    state: State<'_, AppState>,
    major: u32,
) -> Result<crate::java::JavaInstall> {
    let progress = Progress::new(crate::desktop::sink(app), format!("java:{major}"));
    // No cancel flag is registered, so the dock's Cancel does nothing here on
    // purpose: whether a half-extracted JDK is safe to abandon is undecided.
    // Registering one would not be enough on its own either — `java::provision`
    // downloads through `net::fetch_one`, which never reads the flag, and
    // unpacks inside one `spawn_blocking`.
    let result = crate::java::provision(&state.http, &state.paths, major, &progress).await;
    match &result {
        Ok(_) => progress.finish().await,
        Err(e) => progress.fail(&e.to_string()).await,
    }
    result
}

// ---------------------------------------------------------------------------
// Launch
// ---------------------------------------------------------------------------

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LaunchResult {
    pub pid: u32,
    pub instance_id: String,
    /// What the player should hear about once the game is on its way: an
    /// update that could not be checked for, or one that changed something
    /// they had a say in.
    pub notices: Vec<String>,
}

/// Whether the server is offering a revision this instance does not hold.
///
/// A server that names none — an admin on a Geode from before revisions — is
/// never behind, because there is nothing to compare it with.
fn update_due(stored: Option<&str>, offered: &str) -> bool {
    !offered.is_empty() && stored != Some(offered)
}

/// Whether this instance has to fetch its server's pack before it plays.
///
/// A revision it does not hold, or a settings file a run before this one could
/// not write. The second is not an extra: the pack is the only place that
/// file's bytes are, so without this the notice telling the player to make it
/// writable and press Play would be a promise nothing keeps — the revision is
/// recorded, so [`update_due`] says no, for ever.
fn fetch_due(inst: &Instance, offered: &str) -> bool {
    // A server that names no revision is never behind, as [`update_due`] says,
    // and an owed file is no reason to ask it for a pack: a Geode old enough
    // to name no revision writes no settings half either, so the file would
    // come back as a failed import on every Play rather than as a retry.
    if offered.is_empty() {
        return false;
    }
    // And an owed file is no reason either while the player keeps the server's
    // settings off: nothing would write it, so fetching the pack for it would
    // be a download on every Play that could never finish the job.
    update_due(inst.joined_revision.as_deref(), offered)
        || (!inst.settings_owed.is_empty() && !inst.server_settings_off)
}

/// Bring a joined instance up to its server's current pack, before it plays.
///
/// Returned notices are for after the game starts; an error means it must not.
/// The difference is what the player can do about it. A server that cannot be
/// reached, or that no longer takes this instance's password, leaves them with
/// a working instance that may be a little behind, and telling them to wait
/// would be telling them not to play a single-player world either. An update
/// the server does say is due is different: a client that does not match its
/// server cannot join it, so a download or an import that does not finish
/// stops the launch, and the next Play runs it again.
///
/// An instance that holds the server's revision and is only fetching to retry
/// a settings file it could not write is on the first side of that line: it
/// matches its server and can join it, so a fetch that fails is one more
/// notice and the next Play tries again. Stopping the launch would be a
/// read-only config file costing the player their game, which is the thing
/// reporting it instead of failing was for.
async fn bring_up_to_date(
    state: &AppState,
    inst: &mut Instance,
    progress: &Progress,
) -> Result<Vec<String>> {
    let Some(link) = inst.joined.clone() else {
        return Ok(Vec::new());
    };
    let address = link.address.display();
    progress.stage("Checking the server for changes", 1).await;

    let info = match share::join::preview(link.clone()).await {
        Ok(preview) => preview.info,
        // Nothing was touched in either case, so the instance is as playable as
        // it was a moment ago.
        //
        // The refusal names both of its causes, because they read the same from
        // here: a server whose sharing is stopped knows none of its passwords
        // either, and answering a stranger differently for a server that exists
        // would be telling them it exists.
        Err(Error::PasswordRefused) => {
            return Ok(vec![format!(
                "{address} did not accept this instance's password, so Geode could not check it for changes: the password may have been replaced, or that server may not be shared right now. If the admin sends you a new link, open it — Geode will save the new password to this instance."
            )])
        }
        Err(e) => {
            return Ok(vec![format!(
                "Geode could not reach {address} to check for changes, so this instance may be out of date: {e}"
            )])
        }
    };

    // Learned from the first description a server new enough to send one gives,
    // so an instance joined before this can be found again under a new
    // password from here on.
    let learned_id = !info.server_id.is_empty()
        && inst.joined_server_id.as_deref() != Some(info.server_id.as_str());
    if learned_id {
        inst.joined_server_id = Some(info.server_id.clone());
    }

    // The player's multiplayer list, kept in step from the description just
    // read — before the early return below, and so on every Play rather than
    // only when a download is due. A rename or a move is not a content
    // change, and the listing is deliberately left out of the revision so
    // that renaming a server does not re-download its pack for every player.
    let mut notices = reconcile_listing(state, inst, &info).await;
    let memory = info.memory_mb.map(|mb| mb.min(half_of_the_memory()));
    if memory != inst.joined_memory_mb {
        inst.joined_memory_mb = memory;
        save_joined_memory(&state.paths, &inst.id, memory).await?;
    }

    // Why this instance is fetching, which is what a failure below costs it: a
    // revision it does not hold means it cannot join until it has the pack,
    // where a settings file it owes means it is playable already.
    let behind = update_due(inst.joined_revision.as_deref(), &info.revision);
    if !fetch_due(inst, &info.revision) {
        if learned_id {
            save_learned_id(&state.paths, &inst.id, &info.server_id).await?;
        }
        return Ok(notices);
    }

    let archive =
        share::join::incoming_dir(&state.paths).join(format!("{}.geodepack", uuid::Uuid::new_v4()));
    let config = state.config().await;
    if let Err(e) = share::join::download(&link, &archive, progress).await {
        let _ = tokio::fs::remove_file(&archive).await;
        // A pack that never arrived reached nothing of the instance, so there
        // is nothing of the update to write — only the server's id, when this
        // was the first description to name one.
        if learned_id {
            save_learned_id(&state.paths, &inst.id, &info.server_id).await?;
        }
        if !behind {
            notices.push(settings_not_retried(&address, &e));
            return Ok(notices);
        }
        return Err(e);
    }
    let updated = share::pack::update(
        &state.http,
        &state.paths,
        inst,
        &archive,
        config.effective_curseforge_key().as_deref(),
        progress,
    )
    .await;
    let _ = tokio::fs::remove_file(&archive).await;

    let report = match updated {
        Ok(report) => report,
        Err(e) => {
            // As far as it got is saved: what landed is the server's, and the
            // revision is untouched, so the next Play finishes the job. A save
            // that fails as well is not what to say here — what stopped the
            // update is, and a cancel has its own wording downstream.
            let _ = save_update(&state.paths, inst).await;
            if !behind {
                notices.push(settings_not_retried(&address, &e));
                return Ok(notices);
            }
            return Err(e);
        }
    };
    // What the pack itself carried, when it carried anything: the description
    // was worked out before the pack was built, so its revision can name a
    // moment this instance does not hold.
    inst.joined_revision = Some(report.revision.clone().unwrap_or(info.revision));
    save_update(&state.paths, inst).await?;

    if !report.turned_off.is_empty() {
        notices.push(own_copies_off(&report.turned_off));
    }
    if !report.banned.is_empty() {
        notices.push(not_allowed_here(&report.banned));
    }
    if !report.missing.is_empty() {
        notices.push(fetch_by_hand(&report.missing));
    }
    if !report.not_written.is_empty() {
        notices.push(settings_not_written(&report.not_written));
    }
    if let Some(settings) = &report.settings {
        notices.push(settings_changed(settings));
    }
    Ok(notices)
}

/// Write what an update decided onto the instance as it stands on disk now.
///
/// The launch loaded its copy before any of this ran, and an update takes as
/// long as a download and an import take, which on a big pack is minutes.
/// Saving that copy whole would put back a name, notes or a memory setting the
/// player changed while they waited — the same reason the launch reads the
/// instance again before recording it as played. Only what the update decides
/// crosses over; the rest of an instance is the player's, and theirs is the
/// newer copy.
async fn save_update(paths: &crate::paths::Paths, updated: &Instance) -> Result<()> {
    let mut inst = instance::load(paths, &updated.id).await?;
    inst.mc_version = updated.mc_version.clone();
    inst.loader = updated.loader;
    inst.loader_version = updated.loader_version.clone();
    inst.content = updated.content.clone();
    inst.pack = updated.pack.clone();
    inst.joined_server_id = updated.joined_server_id.clone();
    inst.joined_revision = updated.joined_revision.clone();
    // How far the update got through the server's settings pushes. The update
    // decided it, so it crosses over; left out, every synced file would be
    // written whole again on the next Play, over whatever the player had
    // changed in between — which is the thing this whole mechanism exists to
    // stop.
    inst.settings_at = updated.settings_at;
    // And which of them it could not write, for the same reason: left out, a
    // file the player has since made writable would never be tried again.
    inst.settings_owed = updated.settings_owed.clone();
    // Not `server_settings_off`: the player's switch is the player's, and the
    // copy on disk is the newer one if they flipped it while they waited.
    inst.save(paths).await
}

/// Keep this instance's row in the player's multiplayer list in step with the
/// server it was joined from.
///
/// The admin renaming the server, or moving it to a new address, edits the row
/// rather than adding a second one — `instance::multiplayer` spells out how
/// the row is recognised again and why it is remembered on this side. A server
/// with no listing set, or one on a Geode too old to send one, changes nothing
/// and says nothing.
///
/// Returns what the player should hear about once the game is on its way, so
/// nothing here stops a launch: a row that could not be written leaves them
/// with a playable instance and one address to type by hand.
async fn reconcile_listing(
    state: &AppState,
    inst: &mut Instance,
    info: &share::host::PackInfo,
) -> Vec<String> {
    // Checked rather than trusted. This came off the network, and a name that
    // would garble somebody's server list is better dropped than written.
    let Some(listing) = info.listing.as_ref().and_then(|l| l.checked().ok()) else {
        return Vec::new();
    };
    let settled = inst.joined_listing_address.as_deref() == Some(listing.address.as_str());

    // Nothing is written underneath a running game. Minecraft holds the list
    // in memory and rewrites `servers.dat` whole from it when the player
    // changes their servers, so a row added now is thrown away then.
    //
    // Play reconciles before it launches, so this can only be reached by
    // pressing Play on an instance that is already running. It is said only
    // when the address has moved — which includes the first time, when there
    // is no row yet — because that is the change worth interrupting somebody
    // for. A rename on its own waits for the next Play without a word: the
    // row is there and it works, it is only called what it was called before.
    if state.games.is_running(&inst.id) {
        if settled {
            return Vec::new();
        }
        return vec![format!(
            "Close Minecraft and press Play again to get {} into your multiplayer list — \
             the game rewrites that list when it closes, so adding it now would not last.",
            listing.name
        )];
    }

    let game_dir = state.paths.game_dir(&inst.id);
    let wrote = match instance::multiplayer::ensure(
        &game_dir,
        &listing.name,
        &listing.address,
        share::pack::our_row(inst),
    )
    .await
    {
        Ok(wrote) => wrote,
        Err(e) => {
            return vec![format!(
                "{} could not be added to this instance's multiplayer list, so add it by hand: {} at {}. {e}",
                listing.name, listing.name, listing.address
            )]
        }
    };

    // Only once the row is really there, and only when it has moved or changed
    // hands: pointing Play somewhere new is the player's business, and a server
    // that was merely renamed has not moved anywhere.
    let claimed = wrote == instance::multiplayer::Wrote::Claimed;
    if settled && claimed == inst.joined_listing_claimed {
        return Vec::new();
    }
    share::pack::listed(inst, &listing.address, wrote);
    // A save that fails leaves the row written and only the note of where it
    // stands missing. The next Play finds that row by its address and claims
    // it, so there is nothing here a player would ever see.
    let _ = save_listing(&state.paths, inst).await;
    Vec::new()
}

/// The most memory a server may ask this computer to give its game. Past half
/// the machine a game runs worse rather than better.
fn half_of_the_memory() -> u32 {
    (total_memory_mb() / 2) as u32
}

/// Record what the server says its pack needs, and nothing else, as
/// [`save_listing`] does.
async fn save_joined_memory(paths: &crate::paths::Paths, id: &str, mb: Option<u32>) -> Result<()> {
    let mut inst = instance::load(paths, id).await?;
    inst.joined_memory_mb = mb;
    inst.save(paths).await
}

/// Record where this instance's row stands, and nothing else.
///
/// Narrow for the same reason as [`save_learned_id`]: the launch loaded its
/// copy of the instance before any of this ran, and a name or a setting the
/// player changed since is not this command's to put back.
async fn save_listing(paths: &crate::paths::Paths, updated: &Instance) -> Result<()> {
    let mut inst = instance::load(paths, &updated.id).await?;
    inst.joined_listing_address = updated.joined_listing_address.clone();
    inst.joined_listing_claimed = updated.joined_listing_claimed;
    inst.overrides.quick_play_server = updated.overrides.quick_play_server.clone();
    inst.save(paths).await
}

/// Record the server's id on an instance joined before servers sent one, and
/// nothing else: no files were touched, so no other field of the launch's copy
/// has any business being written over what is on disk.
async fn save_learned_id(paths: &crate::paths::Paths, id: &str, server_id: &str) -> Result<()> {
    let mut inst = instance::load(paths, id).await?;
    inst.joined_server_id = Some(server_id.to_string());
    inst.save(paths).await
}

/// What to say about a player's own mods that are off because the server has
/// the same mod.
///
/// A state rather than something just done: some of these were already off
/// before this update, and an update that runs again after a failure says the
/// same thing again.
fn own_copies_off(names: &[String]) -> String {
    let (verb, it) = if names.len() == 1 {
        ("stays", "it")
    } else {
        ("stay", "them")
    };
    format!(
        "Your own {} {verb} off: the server provides {it}.",
        names.join(", ")
    )
}

/// What to say about the settings files the server sent that could not be
/// written, so the player's own are still there.
///
/// A notice rather than a failure: the update itself finished, and the only
/// thing left of it is the file named here. Before this the write failed the
/// import, which failed the update, which stopped the launch — and because the
/// revision was never recorded, it stopped the next one too.
///
/// What it promises at the end is kept by [`fetch_due`]: the file is owed
/// until it lands, so the next Play fetches the pack again however the
/// revision reads.
fn settings_not_written(files: &[String]) -> String {
    format!(
        "The server's copy of {} settings file(s) could not be written, so yours are still there: {}. Make them writable and Geode will apply the server's copies the next time you press Play.",
        files.len(),
        files.join(", ")
    )
}

/// What to say about the settings the server changed in files the player keeps
/// their own copy of.
///
/// One sentence, and the rest in the panel: a notice is one toast alive for
/// four and a half seconds with its sentences run together, which is nowhere
/// to read what each setting used to be. So this says how many moved, how many
/// of them were the player's own, and where to look.
///
/// The promise is in the sentence rather than left to be discovered, because
/// it is the whole mechanism: nothing in those files moved but the settings
/// named.
fn settings_changed(report: &crate::settings::report::LastSync) -> String {
    let moved = report.yours.len() + report.rest;
    // Nothing moved, which for a report worth saying at all means every
    // change was skipped: the server tried to change a setting and could not.
    // "Changed 0 setting(s)" is a count, and a count is read and believed —
    // so saying it is worse than saying nothing, because what happened is the
    // opposite of nothing.
    if moved == 0 {
        return format!(
            "The server's settings could not be applied to {} of your settings file(s), so what you had is still there: {}.",
            report.skipped.len(),
            report.skipped.join(", ")
        );
    }
    let mine = if report.yours.is_empty() {
        String::new()
    } else {
        format!(
            " {} of them you had changed yourself — see Settings → Server, where you can change {} back.",
            report.yours.len(),
            if report.yours.len() == 1 { "it" } else { "them" }
        )
    };
    let skipped = if report.skipped.is_empty() {
        String::new()
    } else {
        format!(
            " {} could not be written, so what you had is still there: {}.",
            report.skipped.len(),
            report.skipped.join(", ")
        )
    };
    format!(
        "The server changed {moved} setting(s) in your settings files, and nothing else in them.{mine}{skipped}"
    )
}

/// What to say when the pack fetched only to retry a settings file did not
/// arrive, or did not import.
///
/// A notice, because this instance holds the server's revision: it can join,
/// and the only thing it is short of is a file the player already has their
/// own copy of. The next Play tries again, since the path stays owed.
fn settings_not_retried(address: &str, e: &Error) -> String {
    format!(
        "Geode could not fetch {address}'s copy of the settings file(s) it could not write last \
         time, so yours are still there: {e}"
    )
}

/// What to say about a player's own mods the server does not allow.
///
/// Three things, and none of them optional. Which mod, because they have to
/// know what went off; the admin's own reason, because a mod that vanished
/// with no explanation is a bug report; and that the file is still theirs,
/// because the fear is that Geode deleted it. The last sentence says the rule
/// re-applies, which is the one way this differs from everything else an
/// update does — turning it back on does not last, and somebody should learn
/// that from a notice rather than from their next Play.
fn not_allowed_here(banned: &[share::pack::Banned]) -> String {
    let each: Vec<String> = banned
        .iter()
        .map(|mod_off| format!("{} ({})", mod_off.name, mod_off.reason))
        .collect();
    let (them, it) = if banned.len() == 1 {
        ("it", "It is")
    } else {
        ("them", "They are")
    };
    format!(
        "This server does not allow {}, so Geode turned {them} off. {it} still in your mods folder, and the server turns {them} off again on every update — if you want to play with {them}, you will have to play somewhere else.",
        each.join(", ")
    )
}

/// What to say about the files a server's pack pointed at that could not be
/// fetched — the same on an update as on the join that made the instance.
fn fetch_by_hand(missing: &[String]) -> String {
    format!(
        "{} file(s) in this server's pack have to be fetched by hand: {}",
        missing.len(),
        missing.join(", ")
    )
}

#[tauri::command]
pub async fn launch_instance(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    account_id: Option<String>,
    offline: bool,
    anyway: bool,
) -> Result<LaunchResult> {
    // Before the first thing that can refuse: whatever an earlier launch left
    // for the window to pick up is not an answer about this one.
    state.clear_offline_offer();

    // Held until this returns. Two launches preparing at once would update the
    // instance from its server twice over, each rewriting the other's files.
    let _claim = state.games.claim_launch(&id)?;

    let config = state.config().await;
    let progress = Progress::new(crate::desktop::sink(app.clone()), format!("launch:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    // Resolve the account first: a sign-in problem should surface before we
    // spend minutes downloading.
    //
    // `offline` is a choice the player made on a dialog, never something
    // reached by falling back: a launch that quietly played offline when a
    // renewal failed would tell somebody they are signed in when they are
    // not, and leave them wondering why no server will have them.
    let session = match if offline {
        crate::auth::store::offline_session_for(&state.paths, account_id.as_deref()).await
    } else {
        crate::auth::store::session_for(
            &state.http,
            &state.paths,
            config.effective_client_id().as_deref(),
            account_id.as_deref(),
        )
        .await
    } {
        Ok(session) => session,
        Err(e) => {
            // The one failure playing offline is the way past, so the offer is
            // left here rather than worked out afterwards from the account's
            // state: this is the step that could not reach Microsoft, and
            // every other way a launch fails is about something else. Not
            // offered to somebody who already chose to play offline — this is
            // where they chose it.
            if !offline {
                if let Ok(Some(username)) =
                    crate::auth::store::offline_offer(&state.paths, account_id.as_deref()).await
                {
                    state.offer_offline_play(id.clone(), username);
                }
            }
            progress.fail(&e.to_string()).await;
            return Err(e);
        }
    };

    // First of what changes the instance, and it may bring another version, other
    // mods and the server to update from.
    let newest = async {
        state.sync.before_play(&id, anyway, &progress).await?;
        instance::load(&state.paths, &id).await
    };
    let mut inst = match newest.await {
        Ok(newest) => newest,
        Err(e) => {
            state.clear_cancel(progress.id());
            progress.fail(&e.to_string()).await;
            return Err(e);
        }
    };

    // Before the Java and version work: an update can move the instance to
    // another Minecraft or loader version, and that is the one to install.
    let notices = match bring_up_to_date(&state, &mut inst, &progress).await {
        Ok(notices) => notices,
        Err(e) => {
            state.clear_cancel(progress.id());
            let msg = if matches!(e, Error::Cancelled) {
                "the update from its server was cancelled. It has to match its server before it can start — press Play to update it again.".to_string()
            } else {
                format!("updating from its server did not finish: {e}. It has to match its server before it can start — press Play to try again.")
            };
            progress.fail(&msg).await;
            return Err(Error::msg(msg));
        }
    };

    let java_override = inst
        .overrides
        .java_path
        .clone()
        .or_else(|| config.java_path.clone())
        .map(PathBuf::from);

    let installed = crate::install::install_version(
        &state.http,
        &state.paths,
        &state.manifests,
        &inst.mc_version,
        inst.loader,
        &inst.loader_version,
        java_override.as_deref(),
        &progress,
    )
    .await;

    state.clear_cancel(progress.id());
    let installed = match installed {
        Ok(i) => i,
        Err(e) => {
            progress.fail(&e.to_string()).await;
            return Err(e);
        }
    };

    let mut plan = crate::launch::build_plan(&state.paths, &config, &inst, &installed, &session)?;
    crate::launch::shield(&state.paths, &inst, &mut plan).await?;
    let pid = crate::launch::spawn(
        &crate::desktop::sink(app.clone()),
        &state.paths,
        &inst,
        plan,
        state.games.clone(),
    )
    .await?;

    // Read again, as the game's exit does, rather than saving the copy from
    // before preparing, which can take minutes: a setting changed meanwhile —
    // server-side mods turned off, their jars already renamed — would be put
    // back while the files stayed as they are.
    if let Ok(mut played) = instance::load(&state.paths, &id).await {
        played.last_played = Some(chrono::Utc::now().timestamp());
        played.save(&state.paths).await?;
    }

    if config.hide_on_launch {
        if let Some(window) = app.get_webview_window("main") {
            let _ = window.hide();
        }
    }

    Ok(LaunchResult {
        pid,
        instance_id: id,
        notices,
    })
}

/// Download everything without starting the game.
#[tauri::command]
pub async fn prepare_instance(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<()> {
    let config = state.config().await;
    let inst = instance::load(&state.paths, &id).await?;
    let progress = Progress::new(crate::desktop::sink(app), format!("launch:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    let java_override = inst
        .overrides
        .java_path
        .clone()
        .or_else(|| config.java_path.clone())
        .map(PathBuf::from);

    let result = crate::install::install_version(
        &state.http,
        &state.paths,
        &state.manifests,
        &inst.mc_version,
        inst.loader,
        &inst.loader_version,
        java_override.as_deref(),
        &progress,
    )
    .await;

    state.clear_cancel(progress.id());
    match result {
        Ok(_) => Ok(()),
        Err(e) => {
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

#[tauri::command]
pub async fn stop_instance(state: State<'_, AppState>, id: String) -> Result<bool> {
    Ok(state.games.stop(&id))
}

#[tauri::command]
pub async fn running_instances(state: State<'_, AppState>) -> Result<Vec<String>> {
    Ok(state.games.running_ids())
}

#[tauri::command]
pub async fn cancel_task(state: State<'_, AppState>, id: String) -> Result<bool> {
    Ok(state.cancel(&id))
}

// ---------------------------------------------------------------------------
// Modpacks
// ---------------------------------------------------------------------------

/// An import that got as far as creating the instance.
///
/// The same shape, and the same rule, as [`JoinOutcome`]: a pack that names a
/// mod this Geode cannot fetch — a CurseForge file with no key for it, or one
/// whose author turned third-party downloads off — still makes an instance,
/// and a list of what needs the user is beside it rather than instead of it.
///
/// [`apply_pack_update`] answers through this too, for the same reason: once
/// the files are moving, what did not land is a list beside an instance that
/// still launches.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackImport {
    pub instance: InstanceView,
    pub problems: Vec<String>,
}

#[tauri::command]
pub async fn preview_modpack(path: String) -> Result<instance::modpack::PackPreview> {
    share::pack::preview(&PathBuf::from(path)).await
}

/// The instances inside a folder that is not itself one, for the picker that
/// offers them. Empty when the folder is an instance or holds none, which both
/// leave the import to answer for the folder as it stands.
#[tauri::command]
pub async fn instances_in_folder(path: String) -> Result<Vec<instance::prism::Found>> {
    Ok(instance::prism::instances_inside(&PathBuf::from(path)).await)
}

/// Import a pack file, and report what it could not fetch *beside* the
/// instance rather than instead of it.
///
/// The same rule as a join: errors before the instance exists are errors, and
/// once it exists what went wrong is a list to act on — an import that came
/// back as a failure invited a retry, and a retry makes a second instance.
#[tauri::command]
pub async fn import_modpack(
    app: AppHandle,
    state: State<'_, AppState>,
    path: String,
    name: Option<String>,
) -> Result<PackImport> {
    let archive = PathBuf::from(&path);
    let preview = instance::modpack::preview(archive.clone()).await?;
    let config = state.config().await;

    let display_name = name
        .map(|n| n.trim().to_string())
        .filter(|n| !n.is_empty())
        .unwrap_or_else(|| preview.name.clone());

    let mut inst = instance::create(
        &state.paths,
        display_name,
        preview.mc_version,
        preview.loader,
        preview.loader_version,
    )
    .await?;

    let progress = Progress::new(crate::desktop::sink(app), format!("import:{}", inst.id));
    state.register_cancel(progress.id(), progress.cancel_flag());

    // Both halves: the mrpack reader, then the Geode half if the file has one —
    // settings, artwork, and the mods the pack named rather than carried.
    let missing = share::pack::import(
        &state.http,
        &state.paths,
        &mut inst,
        &archive,
        config.effective_curseforge_key().as_deref(),
        &progress,
    )
    .await;

    state.clear_cancel(progress.id());
    // Which files are the pack's rather than the player's. A `.geodepack`
    // exported from an instance that came from a provider carries that
    // provider's project, so a file import can produce an instance an update
    // is noticed for too.
    instance::pack_update::record_what_arrived(&state.paths, &mut inst, &archive, &preview.format)
        .await;
    // Save either way: a partially imported pack is more useful than a
    // directory the launcher refuses to acknowledge.
    inst.save(&state.paths).await?;

    match missing {
        Ok(missing) if missing.is_empty() => {
            progress.finish().await;
            Ok(PackImport {
                instance: view(inst, &state).await,
                problems: Vec::new(),
            })
        }
        // Named, not carried — so the import ends with a list to act on rather
        // than an instance that is quietly short of mods. "A hand" rather than
        // "fetched by hand" because not every line is a download: a world from
        // a CurseForge pack is on disk already and wants unzipping, and each
        // line says for itself what it needs.
        Ok(missing) => {
            let detail = format!(
                "{} of this pack's files need a hand: {}",
                missing.len(),
                missing.join(", ")
            );
            progress.fail(&detail).await;
            Ok(PackImport {
                instance: view(inst, &state).await,
                problems: vec![detail],
            })
        }
        Err(e) => {
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

/// What the instance holds, grouped the way its owner reads it.
///
/// One walk of the game directory, which is why the export dialog asks for
/// this once when it opens rather than per format: the groups are a fact about
/// the instance and nothing the sharer picks changes them. See
/// [`instance::export::tally`] for what the walk costs.
#[tauri::command]
pub async fn export_groups(
    state: State<'_, AppState>,
    id: String,
) -> Result<Vec<instance::export::GroupTally>> {
    let inst = instance::load(&state.paths, &id).await?;
    instance::export::tally(state.paths.game_dir(&inst.id)).await
}

/// What exporting this instance in this format would do, before it is done.
///
/// The same identify pass the export itself makes, through the same `Ask`, and
/// the same planning pass each writer makes — so the counts the sharer is shown
/// are the counts the export then reports. It costs what the export's identify
/// pass costs, a hash of every content file and a request per platform, which
/// is why the dialog holds on to the answer per format and selection instead of
/// asking again.
///
/// `groups` is what the sharer has ticked, because it is part of the question:
/// a group left out travels in no channel, so neither the list nor the counts
/// are the same plan as the one beside it.
#[tauri::command]
pub async fn export_plan(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    format: instance::export::PackFormat,
    groups: Vec<instance::export::Group>,
) -> Result<instance::export::ExportPlan> {
    let inst = instance::load(&state.paths, &id).await?;
    let progress = Progress::new(crate::desktop::sink(app), format!("plan:{id}"));
    state.register_cancel(progress.id(), progress.cancel_flag());
    let cf_key = state.cf_key().await;

    let plan = instance::export::plan(
        crate::install::identity::Ask::exporting(&state.http, cf_key.as_deref(), format.carry()),
        &state.paths,
        &inst,
        format,
        &instance::export::Selection::of(groups),
        &progress,
    )
    .await;
    state.clear_cancel(progress.id());

    // Failed or finished explicitly: the dock drops a job only when it hears
    // one is done, so a bar left unfinished stays there for the session.
    match &plan {
        Ok(_) => progress.finish().await,
        Err(e) => progress.fail(&e.to_string()).await,
    }
    plan
}

/// Write an instance out as a `.geodepack`.
///
/// The same `.mrpack` other launchers read, plus the Geode half: settings,
/// artwork, and a reference for every mod that came from a provider instead of
/// the jar itself.
#[tauri::command]
pub async fn export_geodepack(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    dest: String,
    groups: Vec<instance::export::Group>,
) -> Result<instance::modpack::ExportReport> {
    let inst = instance::load(&state.paths, &id).await?;
    let progress = Progress::new(crate::desktop::sink(app), format!("export:{id}"));
    let dest = PathBuf::from(dest);
    let cf_key = state.cf_key().await;

    // Failed explicitly rather than returned through `?`: the dock drops a job
    // only when it hears one is done, so a bar left unfinished stays there for
    // the rest of the session.
    let result = share::pack::export(
        crate::install::identity::Ask::exporting(
            &state.http,
            cf_key.as_deref(),
            instance::export::PackFormat::Geodepack.carry(),
        ),
        &state.paths,
        &inst,
        dest,
        &instance::export::Selection::of(groups),
        &progress,
    )
    .await;
    if let Err(e) = &result {
        progress.fail(&e.to_string()).await;
    }
    result
}

#[tauri::command]
pub async fn export_modpack(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    dest: String,
    groups: Vec<instance::export::Group>,
) -> Result<instance::modpack::ExportReport> {
    let inst = instance::load(&state.paths, &id).await?;
    let progress = Progress::new(crate::desktop::sink(app), format!("export:{id}"));
    let dest = PathBuf::from(dest);
    let cf_key = state.cf_key().await;

    let result = instance::modpack::export_mrpack(
        crate::install::identity::Ask::exporting(
            &state.http,
            cf_key.as_deref(),
            instance::export::PackFormat::Mrpack.carry(),
        ),
        &state.paths,
        &inst,
        dest,
        &instance::export::Selection::of(groups),
        &progress,
    )
    .await;
    if let Err(e) = &result {
        progress.fail(&e.to_string()).await;
    }
    result
}

/// Write an instance out as a CurseForge pack.
///
/// `author` is the one thing the format requires that an instance has nowhere
/// to keep, so the export flow asks for it. With nothing given, the signed-in
/// account's name stands in — the only answer Geode holds to the question of
/// whose pack this is.
#[tauri::command]
pub async fn export_curseforge_pack(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    dest: String,
    author: Option<String>,
    groups: Vec<instance::export::Group>,
) -> Result<instance::modpack::ExportReport> {
    let inst = instance::load(&state.paths, &id).await?;
    let progress = Progress::new(crate::desktop::sink(app), format!("export:{id}"));
    let dest = PathBuf::from(dest);
    let cf_key = state.cf_key().await;
    let author = match author {
        Some(author) => author,
        // Empty when nobody is signed in, which the writer turns into the
        // "Anonymous" a reader shows for a pack whose author it cannot find.
        // Nothing is invented here: the report says which name went into the
        // pack, because it is the sharer's own and it travels with the file.
        None => AccountsFile::load(&state.paths)
            .await
            .ok()
            .and_then(|file| file.active_account().map(|a| a.username.clone()))
            .unwrap_or_default(),
    };

    let result = instance::modpack::export_cfpack(
        crate::install::identity::Ask::exporting(
            &state.http,
            cf_key.as_deref(),
            instance::export::PackFormat::Curseforge.carry(),
        ),
        &state.paths,
        &inst,
        dest,
        &author,
        &instance::export::Selection::of(groups),
        &progress,
    )
    .await;
    if let Err(e) = &result {
        progress.fail(&e.to_string()).await;
    }
    result
}

/// Write an instance out as a zip Prism opens as an instance of its own.
///
/// Every jar travels inside it whatever any platform says about it: Prism's own
/// importer takes the tree as it finds it and fetches nothing, so there is no
/// way for this format to say "download this". The packwiz index written beside
/// the jars is what gives the recipient's Prism a name and an update path for
/// each one instead of a folder of anonymous files.
#[tauri::command]
pub async fn export_prism_instance(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
    dest: String,
    groups: Vec<instance::export::Group>,
) -> Result<instance::modpack::ExportReport> {
    let inst = instance::load(&state.paths, &id).await?;
    let progress = Progress::new(crate::desktop::sink(app), format!("export:{id}"));
    let dest = PathBuf::from(dest);
    let cf_key = state.cf_key().await;

    let result = instance::prism::export_instance(
        crate::install::identity::Ask::exporting(
            &state.http,
            cf_key.as_deref(),
            instance::export::PackFormat::Prism.carry(),
        ),
        &state.paths,
        &inst,
        dest,
        &instance::export::Selection::of(groups),
        &progress,
    )
    .await;
    if let Err(e) = &result {
        progress.fail(&e.to_string()).await;
    }
    result
}

// ---------------------------------------------------------------------------
// Sharing a server with players
// ---------------------------------------------------------------------------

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

async fn share_view(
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
#[tauri::command]
pub async fn set_server_forbidden(
    state: State<'_, AppState>,
    id: String,
    forbidden: Vec<share::manifest::Forbidden>,
) -> Result<ServerShareView> {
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
    Ok(share_view(&state, &server, &share).await)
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
#[tauri::command]
pub async fn set_server_listing(
    state: State<'_, AppState>,
    id: String,
    name: String,
    address: String,
) -> Result<ServerShareView> {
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
    Ok(share_view(&state, &server, &share).await)
}

/// Set how much memory this server's players start with, or `None` to leave it
/// to each of them. Players hear on their next Play, with nothing downloaded.
#[tauri::command]
pub async fn set_server_player_memory(
    state: State<'_, AppState>,
    id: String,
    memory_mb: Option<u32>,
) -> Result<ServerShareView> {
    let server = crate::server::load(&state.paths, &id).await?;
    let mut share = crate::server::share::load(&state.paths, &id)
        .await?
        .ok_or_else(|| Error::msg("this server has not been shared yet — share it first"))?;
    share.player_memory_mb = memory_mb;
    crate::server::share::save(&state.paths, &id, &share).await?;
    Ok(share_view(&state, &server, &share).await)
}

/// Start or stop the pack server to match what is shared now.
async fn reconcile_sharing(app: &AppHandle, state: &AppState) {
    state
        .share
        .reconcile(state, Some(crate::desktop::sink(app.clone())))
        .await;
}

/// The share state of a server that must be shared right now for the command
/// to mean anything.
async fn shared(state: &AppState, id: &str) -> Result<crate::server::share::ServerShare> {
    crate::server::share::load(&state.paths, id)
        .await?
        .filter(|share| share.shared)
        .ok_or_else(|| Error::msg("this server is not being shared"))
}

#[tauri::command]
pub async fn get_share_status(state: State<'_, AppState>) -> Result<share::service::ShareStatus> {
    let config = state.config().await;
    Ok(state.share.status(&state.paths, &config.share).await)
}

/// Ask the router again now, rather than when the mapping next renews.
///
/// The answer the Share tab shows is otherwise up to half an hour old, which
/// is no use to an admin who has just changed something on their router.
#[tauri::command]
pub async fn recheck_router(
    app: AppHandle,
    state: State<'_, AppState>,
) -> Result<share::service::ShareStatus> {
    let config = state.config().await;
    state
        .share
        .recheck_router(
            &state.paths,
            &config.share,
            Some(crate::desktop::sink(app.clone())),
        )
        .await
}

#[tauri::command]
pub async fn set_share_settings(
    app: AppHandle,
    state: State<'_, AppState>,
    settings: crate::config::ShareConfig,
) -> Result<share::service::ShareStatus> {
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

    reconcile_sharing(&app, &state).await;
    Ok(state.share.status(&state.paths, &config.share).await)
}

/// Refuse a public address that could only ever produce a link that does not
/// work, while the admin is still looking at the setting.
fn check_public_address(address: &str, port: u16) -> Result<()> {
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

/// The server's sharing, shared now or stopped; `None` only for a server that
/// has never been shared.
#[tauri::command]
pub async fn get_server_share(
    state: State<'_, AppState>,
    id: String,
) -> Result<Option<ServerShareView>> {
    let server = crate::server::load(&state.paths, &id).await?;
    Ok(match crate::server::share::load(&state.paths, &id).await? {
        Some(share) => Some(share_view(&state, &server, &share).await),
        None => None,
    })
}

#[tauri::command]
pub async fn share_server(
    app: AppHandle,
    state: State<'_, AppState>,
    id: String,
) -> Result<ServerShareView> {
    let server = crate::server::load(&state.paths, &id).await?;
    // Refused before a password exists rather than after: a share that can
    // only ever answer "not supported" would hand players a link that goes
    // nowhere.
    share::pack::client_loader(&server)?;
    let share = crate::server::share::start(&state.paths, &id).await?;
    reconcile_sharing(&app, &state).await;
    Ok(share_view(&state, &server, &share).await)
}

/// Stop sharing, keeping the server's password for when it is shared again.
#[tauri::command]
pub async fn unshare_server(app: AppHandle, state: State<'_, AppState>, id: String) -> Result<()> {
    crate::server::share::stop(&state.paths, &id).await?;
    reconcile_sharing(&app, &state).await;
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
#[tauri::command]
pub async fn set_server_share_config(
    state: State<'_, AppState>,
    id: String,
    include: bool,
    policy: Option<share::manifest::Policy>,
) -> Result<ServerShareView> {
    let server = crate::server::load(&state.paths, &id).await?;
    let mut share = shared(&state, &id).await?;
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
    Ok(share_view(&state, &server, &share).await)
}

/// Every settings file this server has, what each one would do, and every
/// path that will never travel — the listing the admin picks from.
///
/// Reads each file, because a format is what a file holds and never what it is
/// called, so saying whether a row can be kept in sync means looking inside
/// it. Asked for by the Share tab and by nothing on a player's path.
#[tauri::command]
pub async fn get_server_settings_picker(
    state: State<'_, AppState>,
    id: String,
) -> Result<share::pack::SettingsPicker> {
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
#[tauri::command]
pub async fn set_server_settings_picks(
    state: State<'_, AppState>,
    id: String,
    picks: Vec<share::pack::Pick>,
) -> Result<ServerShareView> {
    let server = crate::server::load(&state.paths, &id).await?;
    let mut share = shared(&state, &id).await?;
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
    Ok(share_view(&state, &server, &share).await)
}

/// Which settings have moved in this server's own config files since it last
/// published them, for the admin to look at before anything is sent.
///
/// Read-only for the admin's files, with one exception that is not an edit to
/// any of them: a file kept in sync that has appeared since the choice was
/// made has no published copy to compare with, and gets one taken now. What it
/// holds is what players who do not have it are sent, so it is the baseline by
/// definition.
#[tauri::command]
pub async fn review_server_settings(
    state: State<'_, AppState>,
    id: String,
) -> Result<crate::settings::push::Review> {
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
#[tauri::command]
pub async fn push_server_settings(
    state: State<'_, AppState>,
    id: String,
    settings: Vec<crate::settings::push::Wanted>,
) -> Result<ServerShareView> {
    let server = crate::server::load(&state.paths, &id).await?;
    crate::settings::push::push(&state.paths, &id, &settings).await?;
    let share = crate::server::share::load(&state.paths, &id)
        .await?
        .ok_or_else(|| Error::msg("this server has not been shared yet — share it first"))?;
    Ok(share_view(&state, &server, &share).await)
}

/// The admin has taken this server's link to send it: remember the address it
/// points at.
///
/// Called when a link is taken and at no other time, because that is when
/// there start to be links in other people's hands. Geode re-reads the public
/// address while it shares, and when what it sees is no longer this, the Share
/// tab says the links already sent lead nowhere and the link above the note is
/// the one to send now.
#[tauri::command]
pub async fn share_link_copied(state: State<'_, AppState>, id: String) -> Result<ServerShareView> {
    let server = crate::server::load(&state.paths, &id).await?;
    let share = shared(&state, &id).await?;
    let config = state.config().await;
    state
        .share
        .remember_link_address(&state.paths, &config.share, &id)
        .await?;
    Ok(share_view(&state, &server, &share).await)
}

/// Replace a server's password, whether it is shared now or stopped. Everyone
/// holding the old link is cut off at once: the pack server reads passwords
/// fresh on every request, a preview or download already under way with the
/// old one is cut as soon as the new one is saved, and nothing but sharing ever
/// writes the file the password lives in.
#[tauri::command]
pub async fn rotate_server_share_code(
    state: State<'_, AppState>,
    id: String,
) -> Result<ServerShareView> {
    let server = crate::server::load(&state.paths, &id).await?;
    let share = crate::server::share::replace_password(&state.paths, &id).await?;
    state.share.cut_revoked(&state.paths).await;
    Ok(share_view(&state, &server, &share).await)
}

// ---------------------------------------------------------------------------
// Joining a shared server
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn preview_join(
    state: State<'_, AppState>,
    input: share::join::JoinInput,
) -> Result<share::join::JoinPreview> {
    preview_join_at(&state.paths, input).await
}

async fn preview_join_at(
    paths: &crate::paths::Paths,
    input: share::join::JoinInput,
) -> Result<share::join::JoinPreview> {
    let typed = matches!(input, share::join::JoinInput::Parts { .. });
    // A typed address with no port means Geode's default sharing port — the
    // admin's, which is not necessarily the one this player has configured.
    let mut link = input.into_link(crate::config::ShareConfig::default().port)?;

    // A typed address this player has joined before is held to the certificate
    // it had then. That is what "trusted from now on" means; without it, every
    // typed join would be a first use again, and whoever answered would win.
    let remembered = if typed && link.pin.is_none() {
        link.pin = share::join::remembered_pin(paths, &link.address).await;
        link.pin.is_some()
    } else {
        false
    };
    let address = link.address.display();

    let mut preview = share::join::preview(link).await.map_err(|e| {
        // The generic message speaks of a link. Here there was none: the
        // certificate was the one remembered from joining this address
        // before, and a different one answered.
        if remembered && e.to_string().contains("did not prove") {
            Error::msg(format!(
                "{address} did not prove it is the server you joined there before, so nothing was downloaded — if its admin replaced its certificate, ask them for a new link"
            ))
        } else {
            e
        }
    })?;
    preview.existing =
        share::join::existing_instance(paths, &preview.link, &preview.info.server_id).await;
    Ok(preview)
}

/// Save a link onto the instances already joined from the server it names.
///
/// This is how a player given a new link after their server's password was
/// replaced keeps their instance updating, instead of joining again into a
/// second one. It is only ever a new password for the same server: the address
/// has to be the one the instance was joined at, and the server answering
/// there has to be the same server it was joined from, which is why this asks
/// it rather than believing the link.
async fn relink(
    paths: &crate::paths::Paths,
    id: &str,
    link: share::link::Link,
) -> Result<Instance> {
    // Back from the webview, so checked again by the same strict parser as a
    // link off the internet.
    let link = share::link::Link::parse(&link.to_url())?;
    let inst = instance::load(paths, id).await?;
    let Some(joined) = inst.joined.as_ref() else {
        return Err(Error::msg("this instance was not joined from a server"));
    };
    if joined.address != link.address {
        return Err(Error::msg(
            "that link is for a different address than this instance was joined from",
        ));
    }
    let server_id = inst.joined_server_id.clone();
    let preview = share::join::preview(link).await?;
    if preview.info.server_id.is_empty()
        || Some(preview.info.server_id.as_str()) != server_id.as_deref()
    {
        return Err(Error::msg(
            "that link is for a different server than this instance was joined from",
        ));
    }
    // The preview's link, not the one handed in: a typed address has the
    // fingerprint it just saw filled in.
    let link = preview.link;

    // Every copy joined from this server, and read again rather than saved
    // from the copy loaded before the server was asked — that answer takes up
    // to half a minute, and a name or a setting changed meanwhile is not this
    // command's to put back. A player who imported a second copy gets both:
    // the copy relinked here is the one every later link finds, so one left
    // behind would never be handed a password that works again.
    let mut relinked = Vec::new();
    for mut copy in instance::list(paths).await? {
        let same_server = copy
            .joined
            .as_ref()
            .is_some_and(|joined| joined.address == link.address)
            && copy.joined_server_id == server_id;
        if !same_server {
            continue;
        }
        copy.joined = Some(link.clone());
        copy.save(paths).await?;
        relinked.push(copy);
    }
    relinked
        .into_iter()
        .find(|copy| copy.id == id)
        .ok_or_else(|| Error::msg("that instance is no longer joined from this server"))
}

#[tauri::command]
pub async fn relink_joined_instance(
    state: State<'_, AppState>,
    id: String,
    link: share::link::Link,
) -> Result<InstanceView> {
    let inst = relink(&state.paths, &id, link).await?;
    Ok(view(inst, &state).await)
}

/// A join that got as far as creating the instance.
///
/// Anything that goes wrong after that is a problem to show, not a failure:
/// the instance exists either way, and reporting it as a failure would invite
/// a retry that makes a second one.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct JoinOutcome {
    pub instance: InstanceView,
    pub problems: Vec<String>,
}

#[tauri::command]
pub async fn join_server(
    app: AppHandle,
    state: State<'_, AppState>,
    link: share::link::Link,
    info: share::host::PackInfo,
    server_side_mods: bool,
    name: Option<String>,
) -> Result<JoinOutcome> {
    // Back from the webview, so checked again by the same strict parser as a
    // link off the internet — and a direct address must by now carry the
    // fingerprint the preview settled on.
    let link = share::link::Link::parse(&link.to_url())?;

    let run = uuid::Uuid::new_v4();
    let archive = share::join::incoming_dir(&state.paths).join(format!("{run}.geodepack"));
    let progress = Progress::new(crate::desktop::sink(app.clone()), format!("join:{run}"));
    state.register_cancel(progress.id(), progress.cancel_flag());

    let outcome = join_into_new_instance(
        &state,
        &link,
        &info,
        server_side_mods,
        name,
        &archive,
        &progress,
    )
    .await;

    state.clear_cancel(progress.id());
    let _ = tokio::fs::remove_file(&archive).await;

    match outcome {
        Ok((inst, problems)) => {
            if problems.is_empty() {
                progress.finish().await;
            } else {
                progress.fail(&problems.join("; ")).await;
            }
            Ok(JoinOutcome {
                instance: view(inst, &state).await,
                problems,
            })
        }
        Err(e) => {
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

/// Download, check, create, import.
///
/// Errors before the instance exists are errors. Once it exists, what goes
/// wrong is returned as problems beside it — and the instance is always saved,
/// the same rule as any other pack.
async fn join_into_new_instance(
    state: &AppState,
    link: &share::link::Link,
    approved: &share::host::PackInfo,
    server_side_mods: bool,
    name: Option<String>,
    archive: &std::path::Path,
    progress: &Progress,
) -> Result<(Instance, Vec<String>)> {
    share::join::download(link, archive, progress).await?;
    install_joined(
        state,
        link,
        approved,
        server_side_mods,
        name,
        archive,
        progress,
    )
    .await
}

/// Check a downloaded server pack against what the player approved, and
/// install it as a new instance, with its server-side mods on or off as the
/// player chose.
async fn install_joined(
    state: &AppState,
    link: &share::link::Link,
    approved: &share::host::PackInfo,
    server_side_mods: bool,
    name: Option<String>,
    archive: &std::path::Path,
    progress: &Progress,
) -> Result<(Instance, Vec<String>)> {
    let described = instance::modpack::preview(archive.to_path_buf()).await?;

    // A joined pack must be a server's. A personal pack's manifest may set the
    // player's memory and Java arguments; a server has no business doing that,
    // and only a server manifest is refused those settings on import.
    let probe = archive.to_path_buf();
    let (manifest, settings) = tokio::task::spawn_blocking(move || -> Result<_> {
        let manifest = share::pack::read_manifest(&probe)?
            .filter(|m| m.kind == share::manifest::Kind::Server)
            .ok_or_else(|| {
                Error::msg("that address did not send a server's pack, so nothing was installed")
            })?;
        let settings = share::pack::settings_brought(&probe, &manifest)?;
        Ok((manifest, settings))
    })
    .await
    .map_err(|e| Error::msg(format!("reading the pack's manifest panicked: {e}")))??;
    // What gets installed must be what the player said yes to.
    share::join::check_matches(approved, &described, settings)?;
    // The import checks this too; checked here as well so a refusal leaves no
    // empty instance behind.
    share::pack::check_server_downloads(archive).await?;

    let mut inst = instance::create(
        &state.paths,
        described.name.clone(),
        described.mc_version,
        described.loader,
        described.loader_version,
    )
    .await?;
    inst.joined = Some(link.clone());
    if !approved.server_id.is_empty() {
        inst.joined_server_id = Some(approved.server_id.clone());
    }
    // Before the import, which turns them off as they land.
    inst.server_side_mods_off = !server_side_mods;
    inst.save(&state.paths).await?;

    let config = state.config().await;
    let imported = share::pack::import(
        &state.http,
        &state.paths,
        &mut inst,
        archive,
        config.effective_curseforge_key().as_deref(),
        progress,
    )
    .await;

    // The pack's own name is applied by the import; a name the player chose
    // goes on after, so it wins.
    if let Some(chosen) = name.map(|n| n.trim().to_string()).filter(|n| !n.is_empty()) {
        inst.name = chosen;
    }
    // Only an import that finished has installed a revision; files left to
    // fetch by hand do not change what the server sent. What is kept is the
    // revision the pack itself carries, so it describes what this instance
    // actually holds: a server changed and changed back between the
    // description and the pack would otherwise leave the instance holding one
    // revision's content under another's name, and the next check would see
    // nothing to do. A pack from an admin's Geode that carries none falls back
    // to the description's, which is never newer than the pack built after it.
    let revision =
        share::pack::pack_revision(&manifest).unwrap_or_else(|| approved.revision.clone());
    if imported.is_ok() && !revision.is_empty() {
        inst.joined_revision = Some(revision);
    }
    inst.save(&state.paths).await?;

    let problems = match imported {
        Ok(missing) if missing.is_empty() => Vec::new(),
        Ok(missing) => vec![fetch_by_hand(&missing)],
        Err(e) => vec![format!("the import stopped partway: {e}")],
    };
    Ok((inst, problems))
}

// ---------------------------------------------------------------------------
// Managing this computer from the owner's other devices
// ---------------------------------------------------------------------------

/// Which instances are the same on another computer, and how that stands.
#[tauri::command]
pub async fn sync_status(state: State<'_, AppState>) -> Result<crate::sync::SyncStatus> {
    state.sync.status().await
}

/// Let a computer that manages this one have the same instances.
#[tauri::command]
pub async fn sync_allow(
    state: State<'_, AppState>,
    device: String,
    on: bool,
) -> Result<crate::sync::SyncStatus> {
    state.sync.allow(&device, on).await
}

/// Have the same instances as a computer this one manages.
#[tauri::command]
pub async fn sync_with(
    state: State<'_, AppState>,
    computer: String,
    on: bool,
) -> Result<crate::sync::SyncStatus> {
    state.sync.follow(&computer, on).await
}

#[tauri::command]
pub async fn manage_status(
    state: State<'_, AppState>,
) -> Result<crate::manage::service::ManageStatus> {
    state.manage.status().await
}

/// Turn it on or off, or change the password or the port. What is left out of
/// `change` stays as it is.
#[tauri::command]
pub async fn set_manage(
    state: State<'_, AppState>,
    change: crate::manage::door::Change,
) -> Result<crate::manage::service::ManageStatus> {
    state.manage.set(change).await
}

/// Let one more device be added, for ten minutes, and answer with the link and
/// the picture that do it.
#[tauri::command]
pub async fn start_pairing(
    state: State<'_, AppState>,
) -> Result<crate::manage::service::Pairing> {
    state.manage.pair().await
}

#[tauri::command]
pub async fn stop_pairing(state: State<'_, AppState>) -> Result<()> {
    state.manage.stop_pairing().await
}

/// Take a device off the list, and cut whatever it has open.
#[tauri::command]
pub async fn remove_paired_device(
    state: State<'_, AppState>,
    id: String,
) -> Result<crate::manage::service::ManageStatus> {
    let status = state.manage.remove(&id).await?;
    state.sync.forget(&id).await?;
    Ok(status)
}

#[cfg(test)]
mod tests {
    //! The command-layer rules around sharing that no module owns on its own:
    //! which public addresses are allowed, what a join may install, and holding
    //! a typed address to the certificate it had before.

    use super::*;
    use crate::instance::jar::tests::fabric_jar;

    /// An install is on the list `restart_would_interrupt` reads from when it is
    /// registered until it is cleared. A `?` between the two leaves it there,
    /// and Geode then refuses to update itself for an install that ended long
    /// ago. What may fail goes in a block whose result is looked at after.
    #[test]
    fn no_command_gives_up_with_its_install_still_listed() {
        // In two pieces, or this would find itself.
        let listing = concat!("state.register_", "cancel(");
        let mut seen = 0;
        for after in include_str!("commands.rs").split(listing).skip(1) {
            seen += 1;
            let command = after.split("\n}").next().unwrap();
            let (listed, _) = command.rsplit_once("state.clear_cancel(").expect("never cleared");
            for line in listed.lines() {
                let own = line.starts_with("    ") && !line.starts_with("     ");
                assert!(!(own && line.ends_with("?;")), "leaves its install listed: {line}");
            }
        }
        assert!(seen > 20, "found {seen}");
    }

    /// A re-target, a duplicate or a delete is a job of minutes on files the
    /// game would open, so it and a launch each keep the other out for as long
    /// as they last — not only at the moment either one asks.
    #[test]
    fn an_instance_being_rewritten_and_a_launch_keep_each_other_out() {
        let scratch = crate::paths::Scratch::new("commands-hold-instance");
        let state = AppState::new(scratch.paths.clone(), crate::config::Config::default());
        let hold = || hold_instance(&state, "survival", "Stop the game before doing that");

        let held = hold().expect("nothing is in its way");
        assert!(state.games.claim_launch("survival").is_err(), "launched mid-rewrite");
        let twice = hold().expect_err("one is under way");
        assert!(twice.to_string().contains("still copying or changing its files"), "{twice}");
        drop(held);

        // One of its worlds being backed up is a part of it being read.
        let world = state.games.hold("survival", Some("home")).unwrap();
        assert!(hold().is_err(), "rewritten around a world being copied");
        drop(world);

        // A mod on its way is written into the folder and the list when it
        // lands, whatever has been done to either by then.
        state.register_cancel("install:survival:sodium", Default::default());
        let adding = hold().expect_err("a mod is still arriving");
        assert_eq!(adding.to_string(), "Wait for the mods being installed to finish");
        assert!(hold_instance(&state, "survival-2", "Stop the game first").is_ok());
        state.clear_cancel("install:survival:sodium");

        let launch = state.games.claim_launch("survival").expect("it was let go");
        let starting = hold().expect_err("a launch is preparing");
        assert_eq!(starting.to_string(), "Wait for the game to finish starting");
        state
            .games
            .insert("survival".into(), crate::launch::RunningGame::none_really());
        drop(launch);
        let running = hold().expect_err("the game is open");
        assert_eq!(running.to_string(), "Stop the game before doing that");

        // And none of those refusals left the instance held behind it.
        assert!(!state.games.is_held("survival"));
    }

    /// And each of those commands is held to it, which nothing above can see:
    /// read here, the way the launch is below, because they take a `State` a
    /// unit test has no app to get one from.
    #[test]
    fn every_command_that_rewrites_an_instance_holds_it_first() {
        for command in [
            "delete_instance",
            "duplicate_instance",
            "retarget_instance",
            "set_server_side_mods",
            "change_setting_back",
            "apply_pack_update",
        ] {
            let body = body_of(&format!("pub async fn {command}("));
            // Bound to a name, because `let _ =` lets go on the same line.
            let held = body
                .find("let _held = hold_instance(")
                .unwrap_or_else(|| panic!("{command} does not hold the instance"));
            let works = body.find(".await").expect("it does something");
            assert!(held < works, "{command} starts work before it holds the instance");
        }
    }

    /// Changing one mod waits for a job that is on all of them, and for nothing
    /// else: people add mods while they play, and while a world is backed up.
    #[test]
    fn one_mod_is_not_changed_while_all_of_them_are() {
        let scratch = crate::paths::Scratch::new("commands-one-mod");
        let state = AppState::new(scratch.paths.clone(), crate::config::Config::default());
        let change = || not_while_held(&state, "survival");
        change().expect("nothing is in its way");

        let held = hold_instance(&state, "survival", "Stop the game first").unwrap();
        let refused = change().expect_err("a re-target is under way");
        assert!(refused.to_string().contains("still copying or changing its files"), "{refused}");
        assert!(not_while_held(&state, "creative").is_ok(), "another instance is not held");
        drop(held);

        let _world = state.games.hold("survival", Some("home")).unwrap();
        change().expect("a world being backed up has no mods in it");
        state
            .games
            .insert("survival".into(), crate::launch::RunningGame::none_really());
        change().expect("the game is open, which is when people add mods");
    }

    /// Read here for the reason the one above it is.
    #[test]
    fn every_command_that_changes_one_mod_asks_whether_all_of_them_are_being_changed() {
        for command in [
            "set_content_enabled",
            "set_content_ignore_game_version",
            "remove_content",
            "add_local_content",
            "install_content",
            "link_untracked_content",
        ] {
            let body = body_of(&format!("pub async fn {command}("));
            let asked = body
                .find("not_while_held(&state, &id)?")
                .unwrap_or_else(|| panic!("{command} changes a mod under a re-target"));
            let works = body.find(".await").expect("it does something");
            assert!(asked < works, "{command} starts work before it asks");
        }
        // And the two that download between loading the record and saving it
        // save their own part of it.
        for command in ["install_content", "link_untracked_content"] {
            let body = body_of(&format!("pub async fn {command}("));
            assert!(body.contains("inst.save_content_since("), "{command} saves nothing");
            assert!(!body.contains("inst.save("), "{command} saves the record it loaded");
        }
        // The seventh reads the record and leaves the rest to one of those.
        assert!(body_of("pub async fn apply_content_update(").contains("install_content("));
    }

    /// "Stop skipping this one" has to arrive as `Some(None)`, which a plain
    /// `Option<Option<String>>` never yields: serde answers a JSON `null` on
    /// the outer `Option` without recursing, so `null` and a field nobody sent
    /// are the same value, and the `if let Some(v)` in [`set_config`] runs for
    /// neither. That made "Stop skipping 0.2.0" a button that saved nothing
    /// and said nothing, with config.json the only way back out of a skip.
    #[test]
    fn clearing_a_skip_is_told_apart_from_not_mentioning_one() {
        let absent: ConfigPatch = serde_json::from_str("{}").expect("an empty patch");
        assert_eq!(
            absent.skipped_update, None,
            "a patch that does not mention the skip must leave it alone"
        );

        let cleared: ConfigPatch =
            serde_json::from_str(r#"{"skippedUpdate": null}"#).expect("a null patch");
        assert_eq!(
            cleared.skipped_update,
            Some(None),
            "null is Settings asking to stop skipping, not Settings staying quiet"
        );

        let set: ConfigPatch =
            serde_json::from_str(r#"{"skippedUpdate": "0.2.0"}"#).expect("a version patch");
        assert_eq!(set.skipped_update, Some(Some("0.2.0".to_string())));

        // The field is one of several, and widening it must not have changed
        // how the rest of a patch reads.
        let both: ConfigPatch =
            serde_json::from_str(r#"{"memoryMb": 4096, "skippedUpdate": null}"#)
                .expect("a mixed patch");
        assert_eq!(both.memory_mb, Some(4096));
        assert_eq!(both.skipped_update, Some(None));
    }

    /// A command has to be written in two places — here, and the
    /// `generate_handler!` list in `lib.rs` — and nothing made them agree, so a
    /// command left out of the list compiled, shipped, and failed only when a
    /// person pressed the button that called it. This reads both files at
    /// compile time and makes that a test failure instead.
    ///
    /// `deeplink::take_pending_join` is the one command that lives elsewhere on
    /// purpose, so the list is allowed to hold names this file does not have;
    /// what is never allowed is a command here that nothing can reach.
    #[test]
    fn every_command_in_this_file_is_reachable_from_the_handler_list() {
        let here = include_str!("commands.rs");
        let shell = include_str!("lib.rs");

        let listed: Vec<&str> = shell
            .split("generate_handler![")
            .nth(1)
            .expect("lib.rs has no generate_handler! list")
            .split(']')
            .next()
            .unwrap()
            .split("commands::")
            .skip(1)
            // Up to the first character a Rust name cannot hold: what follows
            // each entry is the rest of the list, not part of its name.
            .map(|rest| {
                let end = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_'))
                    .unwrap_or(rest.len());
                &rest[..end]
            })
            .collect();

        // The name is whatever follows the attribute: `pub async fn`, `pub fn`
        // or a bare `fn`, since all three shapes are commands.
        // Spelled in two halves so this test does not find its own source.
        let attribute = concat!("#[tauri::", "command]");
        let mut unreachable = Vec::new();
        for after in here.split(attribute).skip(1) {
            let name = after
                .split_whitespace()
                .find(|word| !matches!(*word, "pub" | "async" | "fn"))
                .and_then(|word| word.split('(').next())
                .unwrap_or_default();
            if !name.is_empty() && !listed.contains(&name) {
                unreachable.push(name.to_string());
            }
        }

        assert!(
            unreachable.is_empty(),
            "these commands are not in generate_handler! in lib.rs, so calling one \
             fails at runtime: {unreachable:?}"
        );
    }

    /// The text of one function in this file, for the two tests below.
    ///
    /// They hold a shape rather than a value, the way
    /// `every_command_in_this_file_is_reachable_from_the_handler_list` does
    /// and for the same reason: both update commands take an `AppHandle`, a
    /// unit test has no window to hand them, and what they must not do is
    /// worth more than nothing being able to check it. The first definition
    /// wins, so these read the real function rather than the literal in the
    /// test that asks for it.
    fn body_of(signature: &str) -> &'static str {
        let here = include_str!("commands.rs");
        let after = here
            .split(signature)
            .nth(1)
            .unwrap_or_else(|| panic!("{signature} is not in commands.rs"));
        &after[..after.find("\n}\n").unwrap_or(after.len())]
    }

    /// The offline-play dialog has to belong to the failure it appears beside.
    ///
    /// Two shapes, read the way the update tests below read theirs, because
    /// `launch_instance` takes an `AppHandle` a unit test has no window for.
    /// The offer slot is cleared before the first thing that can refuse, and
    /// filled only in the arm where resolving the account failed. Both halves
    /// matter: pressing Play on an instance that is already running fails
    /// above the sign-in entirely, and used to be answered with a dialog
    /// headed "Geode could not renew Notch's Microsoft sign-in" — two
    /// contradictory reasons on screen at once.
    #[test]
    fn a_launch_offers_offline_play_only_for_the_sign_in_it_could_not_renew() {
        let body = body_of("pub async fn launch_instance(");

        let cleared = body
            .find("clear_offline_offer()")
            .expect("launch_instance no longer clears an earlier launch's offer");
        let refuses = body
            .find("games.claim_launch(")
            .expect("launch_instance no longer refuses a running instance, or a held one");
        assert!(
            cleared < refuses,
            "a launch can refuse before clearing the offer, so a dialog about a sign-in can \
             appear next to an error about something else",
        );

        let signing_in = body
            .find("session_for(")
            .expect("launch_instance no longer resolves the account");
        let offered = body
            .find("offer_offline_play(")
            .expect("nothing leaves an offline-play offer, so the dialog can never be raised");
        let next_step = body
            .find("bring_up_to_date(")
            .expect("launch_instance no longer updates from the server");
        assert!(
            signing_in < offered && offered < next_step,
            "the offer is left somewhere other than the sign-in's own failure, so it answers \
             for failures that are about something else",
        );
    }

    /// A version this build cannot verify is a version it must not fetch, and
    /// the keyless half of the check is the half with nothing to verify: the
    /// releases API hands over a tag and some notes, and nobody signs either
    /// of them. So an install establishes that this build has a key before it
    /// reaches anything that downloads, writes or restarts — and the release
    /// read from that API is never in a position to name what gets installed.
    #[test]
    fn nothing_is_downloaded_or_installed_without_the_key_that_verifies_it() {
        let install = body_of("pub async fn install_update");

        let gate = install.find("updater(&app)?").expect(
            "install_update no longer asks for an updater, which is the only thing here \
             that establishes a public key was compiled in",
        );
        for reached in [".download(", ".install(", "app.restart()"] {
            let at = install
                .find(reached)
                .unwrap_or_else(|| panic!("install_update no longer reaches {reached}"));
            assert!(
                gate < at,
                "install_update reaches {reached} before it has established that this \
                 build has a key to verify a download against"
            );
        }
        assert!(
            !install.contains("latest_release"),
            "install_update reads the public releases API, which nobody signs: a release \
             from there must never be able to name what gets installed"
        );
    }

    /// A lookup that failed is not a lookup that found nothing. Swallowed, the
    /// status this command returns carries `available: null`, which Settings
    /// reads as "up to date" — so a rate-limited API, a 404 before the first
    /// release exists or no network at all would each come out as a green tick
    /// over an old build. This repository has fixed that mistake three times
    /// and this is the fourth place it could happen.
    #[test]
    fn a_release_lookup_that_fails_leaves_the_check_an_error() {
        let check = body_of("pub async fn check_for_update");
        let call = &check[check
            .find("latest_release")
            .expect("check_for_update no longer reads the public releases API")..];
        let call = &call[..call.find(';').unwrap_or(call.len())];
        assert!(
            call.contains("await?"),
            "the releases lookup's failure does not leave check_for_update, so Settings \
             will be told there is nothing newer: {call}"
        );
    }

    use crate::paths::{Paths, Scratch};
    use crate::server::share::ServerShare;
    use crate::server::{Server, ServerKind};
    use crate::share::code::Code;
    use crate::share::join::{JoinInput, Verified};
    use crate::share::link::{Address, Link, Pin};
    use std::io::{Read, Write};

    async fn shared_server(paths: &Paths) -> (Server, ServerShare) {
        shared_server_called(paths, "survival", "Survival").await
    }

    /// A shared server with an id and name of its own, for a machine sharing
    /// more than one.
    async fn shared_server_called(paths: &Paths, id: &str, name: &str) -> (Server, ServerShare) {
        let mut server = Server::new(name.into(), ServerKind::Fabric, "1.21.1".into());
        server.id = id.into();
        server.build = "0.16.9".into();
        server.save(paths).await.unwrap();
        let mods = paths.server_run(&server.id).join("mods");
        tokio::fs::create_dir_all(&mods).await.unwrap();
        tokio::fs::write(mods.join("homemade.jar"), fabric_jar("homemade", "*"))
            .await
            .unwrap();
        tokio::fs::write(
            mods.join("server-side.jar"),
            fabric_jar("serverside", "server"),
        )
        .await
        .unwrap();
        let share = ServerShare {
            code: Code::generate(),
            include_config: false,
            settings: Default::default(),
            picked: Vec::new(),
            listing: None,
            forbidden: Vec::new(),
            shared: true,
            player_memory_mb: None,
        };
        crate::server::share::save(paths, &server.id, &share).await.unwrap();
        (server, share)
    }

    /// Replace the pack's manifest kind, to make the pack a personal one.
    fn make_personal(archive: &std::path::Path) {
        rewrite_entry(archive, share::manifest::Manifest::PATH, |manifest| {
            manifest["kind"] = "instance".into();
        });
    }

    /// Edit one JSON entry of a pack in place.
    fn rewrite_entry(
        archive: &std::path::Path,
        entry_name: &str,
        edit: impl FnOnce(&mut serde_json::Value),
    ) {
        let mut edit = Some(edit);
        let mut entries = Vec::new();
        {
            let mut zip = zip::ZipArchive::new(std::fs::File::open(archive).unwrap()).unwrap();
            for i in 0..zip.len() {
                let mut entry = zip.by_index(i).unwrap();
                let mut bytes = Vec::new();
                entry.read_to_end(&mut bytes).unwrap();
                entries.push((entry.name().unwrap().to_string(), bytes));
            }
        }
        let mut zip = zip::ZipWriter::new(std::fs::File::create(archive).unwrap());
        let options: zip::write::SimpleFileOptions = zip::write::FileOptions::default();
        for (name, mut bytes) in entries {
            if name == entry_name {
                let mut value: serde_json::Value = serde_json::from_slice(&bytes).unwrap();
                (edit.take().unwrap())(&mut value);
                bytes = serde_json::to_vec(&value).unwrap();
            }
            zip.start_file(name, options).unwrap();
            zip.write_all(&bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    /// A link to a server shared on this machine, pinned to the certificate it
    /// actually presents.
    async fn loopback(paths: &Paths, port: u16, code: &Code) -> Link {
        let pin = share::identity::Identity::load_or_create(paths)
            .await
            .unwrap()
            .pin();
        Link {
            address: Address::Direct {
                host: "127.0.0.1".into(),
                port,
            },
            code: code.clone(),
            pin: Some(pin),
        }
    }

    /// Export `server` and install it as a joined instance, as a join does,
    /// and say which instance that made.
    async fn join_over(state: &AppState, admin: &Paths, server: &Server, link: &Link) -> String {
        let archive = admin.root.join(format!("join-{}.geodepack", server.id));
        share::pack::export_server(admin, server, archive.clone(), &Progress::silent("t"))
            .await
            .unwrap();
        let approved = share::pack::server_pack_info(admin, server).await.unwrap();
        let (inst, problems) = install_joined(
            state,
            link,
            &approved,
            true,
            None,
            &archive,
            &Progress::silent("t"),
        )
        .await
        .unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        inst.id
    }

    /// Put a jar in a shared server's mods folder, so it has something new to
    /// send.
    async fn add_jar(paths: &Paths, server: &Server, name: &str) {
        tokio::fs::write(
            paths.server_run(&server.id).join("mods").join(name),
            fabric_jar("new", "*"),
        )
        .await
        .unwrap();
    }

    async fn instance_count(paths: &Paths) -> usize {
        instance::list(paths).await.map(|l| l.len()).unwrap_or(0)
    }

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

    /// What a join installs must be a server's pack, and the one the player
    /// said yes to. Refused before an instance exists, so a refusal leaves
    /// nothing behind to retry into a duplicate.
    #[tokio::test]
    async fn a_joined_pack_installs_only_if_it_is_the_servers_and_what_was_approved() {
        let admin = Scratch::new("cmd-install-admin");
        let (server, share) = shared_server(&admin.paths).await;
        let archive = admin.paths.root.join("pack.geodepack");
        share::pack::export_server(&admin.paths, &server, archive.clone(), &Progress::silent("t")).await.unwrap();
        let approved = share::pack::server_pack_info(&admin.paths, &server).await.unwrap();
        let link = Link {
            address: Address::Direct { host: "127.0.0.1".into(), port: 25590 },
            code: share.code.clone(),
            pin: Some(Pin([1; 32])),
        };

        let player = Scratch::new("cmd-install-player");
        let state = AppState::new(player.paths.clone(), crate::config::Config::default());

        // Not what was approved: refused, and nothing created.
        let changed = share::host::PackInfo { loader: "forge".into(), ..approved.clone() };
        install_joined(
            &state,
            &link,
            &changed,
            true,
            None,
            &archive,
            &Progress::silent("t"),
        )
        .await
        .expect_err("a pack that is not what the player approved");
        assert_eq!(instance_count(&player.paths).await, 0, "a refused join left an instance behind");

        // What was approved: installed, remembered as joined, and the server's.
        let (inst, problems) = install_joined(
            &state,
            &link,
            &approved,
            true,
            None,
            &archive,
            &Progress::silent("t"),
        )
        .await
        .unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        let saved = instance::load(&player.paths, &inst.id).await.unwrap();
        assert_eq!(saved.joined.as_ref().map(|l| &l.code), Some(&share.code));
        assert!(saved
            .content
            .iter()
            .any(|r| r.file_name == "homemade.jar" && r.origin == instance::content::Origin::Server));
        assert!(saved.pack.is_none(), "a joined server is not a published modpack");
        assert!(!saved.server_side_mods_off);
        let mods = player.paths.game_dir(&inst.id).join("mods");
        assert!(
            mods.join("server-side.jar").is_file(),
            "a server-side mod the player kept is off"
        );

        // Without server-side mods: the choice is kept, and the server-side mod
        // arrives turned off while the rest are on.
        let (inst, _) = install_joined(
            &state,
            &link,
            &approved,
            false,
            None,
            &archive,
            &Progress::silent("t"),
        )
        .await
        .unwrap();
        let saved = instance::load(&player.paths, &inst.id).await.unwrap();
        assert!(saved.server_side_mods_off);
        let mods = player.paths.game_dir(&inst.id).join("mods");
        assert!(mods.join("server-side.jar.disabled").is_file());
        assert!(!mods.join("server-side.jar").exists());
        assert!(mods.join("homemade.jar").is_file());

        // A personal pack at that address: refused, and nothing more created.
        make_personal(&archive);
        let before = instance_count(&player.paths).await;
        let err = install_joined(
            &state,
            &link,
            &approved,
            true,
            None,
            &archive,
            &Progress::silent("t"),
        )
        .await
        .expect_err("a personal pack is not a server's");
        assert!(err.to_string().contains("server's pack"), "{err}");
        assert_eq!(instance_count(&player.paths).await, before);
    }

    /// A server brought here from another machine brings the picture name it
    /// had there. Taking its picture away must not take a file of this
    /// machine's instead, and showing it must not hand the webview one.
    #[tokio::test]
    async fn a_stored_picture_name_reaches_nothing_outside_the_media_folder() {
        let scratch = Scratch::new("cmd-picture-out");
        let media = scratch.paths.server_media("survival");
        tokio::fs::create_dir_all(&media).await.unwrap();
        let accounts = scratch.paths.root.join("accounts.json");
        tokio::fs::write(&accounts, b"sign-ins").await.unwrap();
        let out = "../../../accounts.json".to_string();
        assert!(media.join(&out).is_file(), "the name reaches nothing, so this proves nothing");

        assert_eq!(media_path(&media, &Some(out.clone())), None);
        drop_image(&media, Some(out), None).await;
        assert!(accounts.is_file(), "taking a picture away deleted the sign-ins");

        // One file in the folder itself, which is all Geode ever writes there:
        // anything deeper is not a picture of this server's either.
        tokio::fs::create_dir_all(media.join("sub")).await.unwrap();
        tokio::fs::write(media.join("sub/icon.png"), b"png").await.unwrap();
        assert_eq!(media_path(&media, &Some("sub/icon.png".into())), None);

        // Its own picture is still shown, kept when it is the one chosen
        // again, and removed when it is not.
        let name = "icon-1.png".to_string();
        tokio::fs::write(media.join(&name), b"png").await.unwrap();
        assert!(media_path(&media, &Some(name.clone())).is_some());
        drop_image(&media, Some(name.clone()), Some(&name)).await;
        assert!(media.join(&name).is_file());
        drop_image(&media, Some(name.clone()), None).await;
        assert!(!media.join(&name).exists());
    }

    /// The description a player says yes to and the pack that arrives are two
    /// requests, and the admin can turn settings files on, or add to them, in
    /// between. More of them than the player was told about is refused, in
    /// words, with nothing made — so they look again and decide on what is
    /// really coming.
    ///
    /// Only more. The ordinary join, where nothing moved, is never held up,
    /// and neither is a pack that turned out to hold fewer.
    #[tokio::test]
    async fn a_joined_pack_with_settings_files_nobody_mentioned_is_refused() {
        let admin = Scratch::new("cmd-consent-admin");
        let (server, mut share) = shared_server(&admin.paths).await;
        let config = admin.paths.server_run(&server.id).join("config");
        tokio::fs::create_dir_all(&config).await.unwrap();
        tokio::fs::write(config.join("a.toml"), b"a = 1\n").await.unwrap();
        let link = Link {
            address: Address::Direct { host: "127.0.0.1".into(), port: 25590 },
            code: share.code.clone(),
            pin: Some(Pin([1; 32])),
        };
        let player = Scratch::new("cmd-consent-player");
        let state = AppState::new(player.paths.clone(), crate::config::Config::default());
        let quiet = Progress::silent("t");
        let archive = admin.paths.root.join("pack.geodepack");

        let promised_none = share::pack::server_pack_info(&admin.paths, &server).await.unwrap();
        share.include_config = true;
        crate::server::share::save(&admin.paths, &server.id, &share).await.unwrap();
        share::pack::export_server(&admin.paths, &server, archive.clone(), &quiet).await.unwrap();
        let said = install_joined(&state, &link, &promised_none, true, None, &archive, &quiet)
            .await
            .expect_err("a player told there were no settings files was sent one")
            .to_string();
        assert!(
            said.contains("no settings files") && said.contains("1 settings file"),
            "{said}"
        );
        assert!(said.contains("look it up again"), "{said}");
        assert_eq!(instance_count(&player.paths).await, 0, "a refused join left an instance behind");

        // Looked up again, it is what they were told, and it goes in.
        let promised_one = share::pack::server_pack_info(&admin.paths, &server).await.unwrap();
        let (inst, problems) =
            install_joined(&state, &link, &promised_one, true, None, &archive, &quiet)
                .await
                .expect("the pack is what the second look described");
        assert!(problems.is_empty(), "{problems:?}");
        assert!(player.paths.game_dir(&inst.id).join("config/a.toml").is_file());

        // One more than was said is the same surprise in a smaller size.
        tokio::fs::write(config.join("b.toml"), b"b = 1\n").await.unwrap();
        let promised_two = share::pack::server_pack_info(&admin.paths, &server).await.unwrap();
        share::pack::export_server(&admin.paths, &server, archive.clone(), &quiet).await.unwrap();
        let said = install_joined(&state, &link, &promised_one, true, None, &archive, &quiet)
            .await
            .expect_err("a settings file nobody mentioned")
            .to_string();
        assert!(said.contains("1 settings file") && said.contains("2 settings files"), "{said}");

        // And one fewer is nobody's surprise.
        tokio::fs::remove_file(config.join("a.toml")).await.unwrap();
        share::pack::export_server(&admin.paths, &server, archive.clone(), &quiet).await.unwrap();
        install_joined(&state, &link, &promised_two, true, None, &archive, &quiet)
            .await
            .expect("a pack holding less than it said was refused");

        // A server whose Geode is too old to say how many it sends was never
        // held to an answer, and can still be joined.
        let unsaid = share::host::PackInfo { config_files: None, ..promised_none };
        install_joined(&state, &link, &unsaid, true, None, &archive, &quiet)
            .await
            .expect("a server on an older Geode could not be joined");
    }

    /// A joined instance remembers which server it came from, and which of
    /// that server's revisions it has — but only once the import finished, so
    /// one that stopped partway is updated next time.
    #[tokio::test]
    async fn a_joined_instance_records_the_revision_it_installed() {
        let admin = Scratch::new("cmd-revision-admin");
        let (mut server, share) = shared_server(&admin.paths).await;
        let archive = admin.paths.root.join("pack.geodepack");
        share::pack::export_server(&admin.paths, &server, archive.clone(), &Progress::silent("t"))
            .await
            .unwrap();
        let approved = share::pack::server_pack_info(&admin.paths, &server)
            .await
            .unwrap();
        assert!(!approved.revision.is_empty());
        let link = Link {
            address: Address::Direct {
                host: "127.0.0.1".into(),
                port: 25590,
            },
            code: share.code.clone(),
            pin: Some(Pin([1; 32])),
        };

        let player = Scratch::new("cmd-revision-player");
        let state = AppState::new(player.paths.clone(), crate::config::Config::default());
        let (inst, problems) = install_joined(
            &state,
            &link,
            &approved,
            true,
            None,
            &archive,
            &Progress::silent("t"),
        )
        .await
        .unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        let saved = instance::load(&player.paths, &inst.id).await.unwrap();
        assert_eq!(
            saved.joined_revision.as_deref(),
            Some(approved.revision.as_str())
        );
        assert_eq!(saved.joined_server_id.as_deref(), Some(server.id.as_str()));

        // The description a player was shown is worked out before the pack is
        // built, and the server can change — or change and change back — in
        // between. What is kept is the revision of the pack that was actually
        // installed, so it describes what this instance holds.
        let stale = share::host::PackInfo {
            revision: "a revision this pack is not".into(),
            ..approved.clone()
        };
        let (from_stale, problems) = install_joined(
            &state,
            &link,
            &stale,
            true,
            None,
            &archive,
            &Progress::silent("t"),
        )
        .await
        .unwrap();
        assert!(problems.is_empty(), "{problems:?}");
        let saved = instance::load(&player.paths, &from_stale.id).await.unwrap();
        assert_eq!(
            saved.joined_revision.as_deref(),
            Some(approved.revision.as_str())
        );

        // A reference, which the import resolves one at a time, looking for a
        // cancel before it asks anyone for anything.
        tokio::fs::write(
            admin.paths.server_run(&server.id).join("mods/create.jar"),
            b"from curseforge",
        )
        .await
        .unwrap();
        server.content.push(
            serde_json::from_value(serde_json::json!({
                "fileName": "create.jar", "kind": "mod", "provider": "curseforge",
                "projectId": "1", "versionId": "2", "name": "Create", "versionNumber": "1",
            }))
            .unwrap(),
        );
        share::pack::export_server(&admin.paths, &server, archive.clone(), &Progress::silent("t"))
            .await
            .unwrap();
        let approved = share::pack::server_pack_info(&admin.paths, &server)
            .await
            .unwrap();
        let cancelled = Progress::silent("t");
        cancelled
            .cancel_flag()
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let (inst, problems) =
            install_joined(&state, &link, &approved, true, None, &archive, &cancelled)
                .await
                .unwrap();
        assert!(
            problems.iter().any(|p| p.contains("stopped partway")),
            "{problems:?}"
        );
        let saved = instance::load(&player.paths, &inst.id).await.unwrap();
        assert_eq!(saved.joined_revision, None);
        assert_eq!(saved.joined_server_id.as_deref(), Some(server.id.as_str()));
    }

    /// A server's pack names Modrinth for the mods it does not carry. One that
    /// names anywhere else is refused before anything is fetched, whether it
    /// arrives by joining or as a file.
    #[tokio::test]
    async fn a_server_pack_that_would_download_from_elsewhere_fetches_nothing() {
        let admin = Scratch::new("cmd-elsewhere-admin");
        let (server, share) = shared_server(&admin.paths).await;
        let archive = admin.paths.root.join("pack.geodepack");
        share::pack::export_server(&admin.paths, &server, archive.clone(), &Progress::silent("t"))
            .await
            .unwrap();
        let approved = share::pack::server_pack_info(&admin.paths, &server)
            .await
            .unwrap();
        let link = Link {
            address: Address::Direct {
                host: "127.0.0.1".into(),
                port: 25590,
            },
            code: share.code.clone(),
            pin: Some(Pin([1; 32])),
        };

        // Somewhere on the player's own machine that notices being asked.
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        listener.set_nonblocking(true).unwrap();
        let elsewhere = format!(
            "http://127.0.0.1:{}/router/reboot",
            listener.local_addr().unwrap().port()
        );
        rewrite_entry(&archive, "modrinth.index.json", |index| {
            index["files"]
                .as_array_mut()
                .unwrap()
                .push(serde_json::json!({
                    "path": "mods/elsewhere.jar",
                    "hashes": { "sha1": "0000000000000000000000000000000000000000" },
                    "downloads": [elsewhere],
                    "fileSize": 1,
                }));
        });

        let player = Scratch::new("cmd-elsewhere-player");
        let state = AppState::new(player.paths.clone(), crate::config::Config::default());
        let err = install_joined(
            &state,
            &link,
            &approved,
            true,
            None,
            &archive,
            &Progress::silent("t"),
        )
        .await
        .expect_err("a pack downloading from elsewhere");
        assert!(
            err.to_string().contains("somewhere other than Modrinth"),
            "{err}"
        );
        assert_eq!(
            instance_count(&player.paths).await,
            0,
            "a refused join left an instance behind"
        );

        let mut inst = instance::create(
            &player.paths,
            "File".into(),
            "1.21.1".into(),
            crate::meta::Loader::Fabric,
            "0.16.9".into(),
        )
        .await
        .unwrap();
        // Were it fetched, a listener that never answers would hold it for the
        // client's whole timeout; a short one keeps that a failure, not a hang.
        let impatient = reqwest::Client::builder()
            .timeout(std::time::Duration::from_secs(2))
            .build()
            .unwrap();
        let err = share::pack::import(
            &impatient,
            &player.paths,
            &mut inst,
            &archive,
            None,
            &Progress::silent("t"),
        )
        .await
        .expect_err("the same pack imported from a file");
        assert!(
            err.to_string().contains("somewhere other than Modrinth"),
            "{err}"
        );

        assert_eq!(
            listener.accept().map_err(|e| e.kind()).err(),
            Some(std::io::ErrorKind::WouldBlock),
            "the pack's download was requested"
        );
    }

    /// "Trusted from now on" has to be true: a typed address this player has
    /// joined before is held to the certificate it had, and another machine
    /// answering there is refused.
    #[tokio::test]
    async fn a_typed_address_is_held_to_the_certificate_it_had_when_joined() {
        let admin = Scratch::new("cmd-typed-admin");
        let (_server, share) = shared_server(&admin.paths).await;
        let host = share::host::Host::start(admin.paths.clone(), 0, None).await.unwrap();
        let port = host.local_addr.port();
        let real = share::identity::Identity::load_or_create(&admin.paths).await.unwrap().pin();
        let typed = || JoinInput::Parts { address: format!("127.0.0.1:{port}"), code: share.code.display() };

        let player = Scratch::new("cmd-typed-player");
        let remember = |pin: Pin| {
            let paths = player.paths.clone();
            let code = share.code.clone();
            async move {
                let mut inst = Instance::new("Joined".into(), "1.21.1".into(), crate::meta::Loader::Fabric, "0.16.9".into());
                inst.id = "joined".into();
                inst.joined = Some(Link {
                    address: Address::Direct { host: "127.0.0.1".into(), port },
                    code,
                    pin: Some(pin),
                });
                inst.save(&paths).await.unwrap();
            }
        };

        // Never joined: the first certificate is trusted, and nothing exists yet.
        let first = preview_join_at(&player.paths, typed()).await.unwrap();
        assert_eq!(first.verified, Verified::FirstUse);
        assert!(first.existing.is_none());

        // Joined before, and the same machine answers: verified, and the earlier
        // instance is offered instead of a second one.
        remember(real).await;
        let again = preview_join_at(&player.paths, typed()).await.unwrap();
        assert_eq!(again.verified, Verified::Pinned);
        assert_eq!(again.existing.as_ref().map(|e| e.id.as_str()), Some("joined"));

        // Joined before, and a different machine answers there now: refused.
        remember(Pin([9; 32])).await;
        let err = preview_join_at(&player.paths, typed()).await.expect_err("a different certificate at a remembered address");
        assert!(err.to_string().contains("joined there before"), "{err}");

        host.stop().await;
    }

    /// Every Play asks the server what it holds, and only a revision this
    /// instance does not have is worth downloading for. A server that names
    /// none — an admin on a Geode from before revisions — never asks for one.
    #[test]
    fn an_update_is_due_only_when_the_server_names_a_different_revision() {
        assert!(update_due(None, "a"), "an instance that has installed none");
        assert!(update_due(Some("a"), "b"), "a server that has moved on");
        assert!(!update_due(Some("a"), "a"), "the revision already held");
        assert!(!update_due(None, ""), "a server that names no revision");
        assert!(
            !update_due(Some("a"), ""),
            "an admin's Geode from before this"
        );
    }

    /// Play on a joined instance brings it up to its server first: what the
    /// server added arrives as the server's, the revision it now holds is
    /// recorded, a server with nothing new is not downloaded from, and a
    /// server that cannot be reached is a notice rather than a refusal.
    #[tokio::test]
    async fn a_joined_instance_is_brought_up_to_date_before_it_plays() {
        let admin = Scratch::new("cmd-play-admin");
        let (server, share) = shared_server(&admin.paths).await;
        let host = share::host::Host::start(admin.paths.clone(), 0, None).await.unwrap();
        let link = loopback(&admin.paths, host.local_addr.port(), &share.code).await;

        let player = Scratch::new("cmd-play-player");
        let state = AppState::new(player.paths.clone(), crate::config::Config::default());
        let id = join_over(&state, &admin.paths, &server, &link).await;
        let mods = player.paths.game_dir(&id).join("mods");

        // The server has moved on since that join.
        add_jar(&admin.paths, &server, "new.jar").await;
        let mut inst = instance::load(&player.paths, &id).await.unwrap();
        let notices = bring_up_to_date(&state, &mut inst, &Progress::silent("t"))
            .await
            .unwrap();
        assert!(notices.is_empty(), "{notices:?}");
        assert!(
            mods.join("new.jar").is_file(),
            "the server's new mod did not arrive"
        );
        assert!(inst
            .content
            .iter()
            .any(|r| r.file_name == "new.jar" && r.origin == instance::content::Origin::Server));
        let now = share::pack::server_pack_info(&admin.paths, &server)
            .await
            .unwrap()
            .revision;
        let saved = instance::load(&player.paths, &id).await.unwrap();
        assert_eq!(saved.joined_revision.as_deref(), Some(now.as_str()));

        // And now there is nothing to do: the check happens, and no pack is
        // asked for.
        let recorder = std::sync::Arc::new(crate::events::Recorder::default());
        let progress = Progress::new(recorder.clone(), "launch:t");
        let mut inst = instance::load(&player.paths, &id).await.unwrap();
        let notices = bring_up_to_date(&state, &mut inst, &progress)
            .await
            .unwrap();
        assert!(notices.is_empty(), "{notices:?}");
        let stages: Vec<String> = recorder
            .events()
            .into_iter()
            .filter_map(|(_, e)| e["stage"].as_str().map(str::to_string))
            .collect();
        assert!(
            stages
                .iter()
                .any(|s| s == "Checking the server for changes"),
            "{stages:?}"
        );
        assert!(
            !stages.iter().any(|s| s == "Downloading the server's pack"),
            "a server with nothing new was downloaded from: {stages:?}"
        );

        // The admin's machine is off: the player still plays what they have.
        host.stop().await;
        let mut inst = instance::load(&player.paths, &id).await.unwrap();
        let notices = bring_up_to_date(&state, &mut inst, &Progress::silent("t"))
            .await
            .unwrap();
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].contains("could not reach"), "{}", notices[0]);
        let saved = instance::load(&player.paths, &id).await.unwrap();
        assert_eq!(saved.joined_revision.as_deref(), Some(now.as_str()));
        assert!(mods.join("new.jar").is_file());
    }

    /// A launch loads the instance before it asks the server anything, and the
    /// update that follows runs for as long as a download and an import take.
    /// What it writes back is what it decided, over the instance as it stands
    /// on disk — so a name, a memory setting or a note the player changed
    /// while they waited is still there afterwards.
    #[tokio::test]
    async fn an_update_keeps_what_the_player_changed_while_it_ran() {
        let admin = Scratch::new("cmd-meanwhile-admin");
        let (server, share) = shared_server(&admin.paths).await;
        let host = share::host::Host::start(admin.paths.clone(), 0, None).await.unwrap();
        let link = loopback(&admin.paths, host.local_addr.port(), &share.code).await;

        let player = Scratch::new("cmd-meanwhile-player");
        let state = AppState::new(player.paths.clone(), crate::config::Config::default());
        let id = join_over(&state, &admin.paths, &server, &link).await;

        // The copy a launch is holding, read before the server was asked.
        add_jar(&admin.paths, &server, "new.jar").await;
        let mut launching = instance::load(&player.paths, &id).await.unwrap();

        // The player, waiting for it, changes the instance on its own page.
        let mut meanwhile = instance::load(&player.paths, &id).await.unwrap();
        meanwhile.name = "Survival with Dad".into();
        meanwhile.overrides.memory_mb = Some(6144);
        meanwhile.save(&player.paths).await.unwrap();

        let notices = bring_up_to_date(&state, &mut launching, &Progress::silent("t"))
            .await
            .unwrap();
        assert!(notices.is_empty(), "{notices:?}");

        let saved = instance::load(&player.paths, &id).await.unwrap();
        assert_eq!(
            saved.name, "Survival with Dad",
            "the update put back the name from before it"
        );
        assert_eq!(saved.overrides.memory_mb, Some(6144));
        // And what the update decided is all there.
        let now = share::pack::server_pack_info(&admin.paths, &server)
            .await
            .unwrap()
            .revision;
        assert_eq!(saved.joined_revision.as_deref(), Some(now.as_str()));
        assert!(saved.content.iter().any(|r| r.file_name == "new.jar"));
        assert!(player.paths.game_dir(&id).join("mods/new.jar").is_file());

        // Nothing to download, and the server's id learned for the first time:
        // a save with no update behind it writes that id and nothing else.
        let mut older = instance::load(&player.paths, &id).await.unwrap();
        older.joined_server_id = None;
        older.save(&player.paths).await.unwrap();
        let mut launching = instance::load(&player.paths, &id).await.unwrap();
        let mut meanwhile = instance::load(&player.paths, &id).await.unwrap();
        meanwhile.notes = "Dad's seed: 12345".into();
        meanwhile.save(&player.paths).await.unwrap();

        let notices = bring_up_to_date(&state, &mut launching, &Progress::silent("t"))
            .await
            .unwrap();
        assert!(notices.is_empty(), "{notices:?}");
        let saved = instance::load(&player.paths, &id).await.unwrap();
        assert_eq!(
            saved.notes, "Dad's seed: 12345",
            "a note written while the server was being asked"
        );
        assert_eq!(saved.joined_server_id.as_deref(), Some(server.id.as_str()));

        host.stop().await;
    }

    /// A player's own copy of a mod the server also has is off, and may well
    /// have been off before this update: the notice says what is so, and reads
    /// for one mod as well as for several.
    #[test]
    fn the_notice_about_a_players_own_copies_reads_for_one_and_for_several() {
        assert_eq!(
            own_copies_off(&["Sodium".to_string()]),
            "Your own Sodium stays off: the server provides it."
        );
        assert_eq!(
            own_copies_off(&["Sodium".to_string(), "Lithium".to_string()]),
            "Your own Sodium, Lithium stay off: the server provides them."
        );
    }

    /// An update that only *failed* to change a setting changed nothing — and
    /// "changed 0 setting(s)" is a count, which a player reads and believes.
    /// What they have to be told is the file it could not be written to, and
    /// that what they had is still in it.
    #[test]
    fn the_notice_about_settings_that_could_not_be_applied_does_not_count_them_as_changed() {
        let nothing_landed = crate::settings::report::LastSync {
            at: 4,
            skipped: vec!["config/a.properties — this is not an ordinary file".into()],
            ..Default::default()
        };
        let said = settings_changed(&nothing_landed);
        assert!(!said.contains("0 setting"), "{said}");
        assert!(said.contains("could not be applied to 1"), "{said}");
        assert!(said.contains("config/a.properties"), "{said}");
        assert!(said.contains("still there"), "{said}");

        // One that did land is still counted, and still carries the promise
        // that nothing else in the file moved.
        let one_landed = crate::settings::report::LastSync {
            rest: 1,
            ..nothing_landed
        };
        let said = settings_changed(&one_landed);
        assert!(said.contains("changed 1 setting(s)"), "{said}");
        assert!(said.contains("nothing else in them"), "{said}");
        assert!(said.contains("config/a.properties"), "{said}");
    }

    /// A mod the server does not allow went off while the player was looking
    /// at a progress bar. The notice has to answer all three of the things
    /// they will wonder: which mod, why, and whether Geode deleted it. And it
    /// has to say the rule re-applies, because that is the one way this
    /// differs from everything else an update does.
    #[test]
    fn the_notice_about_a_mod_the_server_does_not_allow_says_why_and_that_it_is_kept() {
        let banned = |name: &str, reason: &str| share::pack::Banned {
            name: name.to_string(),
            reason: reason.to_string(),
        };
        let one = not_allowed_here(&[banned("X-ray Minimap", "no x-ray on this server")]);
        assert_eq!(
            one,
            "This server does not allow X-ray Minimap (no x-ray on this server), so Geode turned it off. It is still in your mods folder, and the server turns it off again on every update — if you want to play with it, you will have to play somewhere else."
        );

        let two = not_allowed_here(&[
            banned("X-ray Minimap", "no x-ray"),
            banned("Freecam", "no flying about"),
        ]);
        assert!(two.contains("X-ray Minimap (no x-ray), Freecam (no flying about)"));
        assert!(two.contains("turned them off"));
        assert!(two.contains("They are still in your mods folder"));
    }

    /// A password replaced while a player was away stops Geode checking for
    /// changes, and the player is told how to put it right — but the game
    /// still starts, and nothing is touched.
    #[tokio::test]
    async fn a_replaced_password_lets_the_player_play_and_says_how_to_fix_it() {
        let admin = Scratch::new("cmd-refused-admin");
        let (server, share) = shared_server(&admin.paths).await;
        let host = share::host::Host::start(admin.paths.clone(), 0, None).await.unwrap();
        let link = loopback(&admin.paths, host.local_addr.port(), &share.code).await;

        let player = Scratch::new("cmd-refused-player");
        let state = AppState::new(player.paths.clone(), crate::config::Config::default());
        let id = join_over(&state, &admin.paths, &server, &link).await;

        // Something to update to, so nothing but the password stands in the way.
        add_jar(&admin.paths, &server, "new.jar").await;
        crate::server::share::replace_password(&admin.paths, &server.id)
            .await
            .unwrap();

        let mut inst = instance::load(&player.paths, &id).await.unwrap();
        let held = inst.joined_revision.clone();
        let notices = bring_up_to_date(&state, &mut inst, &Progress::silent("t"))
            .await
            .unwrap();
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(
            notices[0].contains("did not accept this instance's password"),
            "{}",
            notices[0]
        );
        // Sharing a server that is stopped right now answers the same way, and
        // a player told only about a password would ask for a link they have.
        assert!(
            notices[0].contains("may not be shared right now"),
            "{}",
            notices[0]
        );
        let saved = instance::load(&player.paths, &id).await.unwrap();
        assert_eq!(saved.joined_revision, held);
        assert!(!player.paths.game_dir(&id).join("mods/new.jar").exists());

        host.stop().await;
    }

    /// An update the server says is due has to finish: one that does not stops
    /// the launch, leaves the revision it had, and runs again next time.
    #[tokio::test]
    async fn an_update_that_cannot_finish_refuses_to_start_and_retries_next_time() {
        let admin = Scratch::new("cmd-unfinished-admin");
        let (server, share) = shared_server(&admin.paths).await;
        let host = share::host::Host::start(admin.paths.clone(), 0, None).await.unwrap();
        let link = loopback(&admin.paths, host.local_addr.port(), &share.code).await;

        let player = Scratch::new("cmd-unfinished-player");
        let state = AppState::new(player.paths.clone(), crate::config::Config::default());
        let id = join_over(&state, &admin.paths, &server, &link).await;
        add_jar(&admin.paths, &server, "new.jar").await;

        let mut inst = instance::load(&player.paths, &id).await.unwrap();
        let held = inst.joined_revision.clone();
        let cancelled = Progress::silent("t");
        cancelled
            .cancel_flag()
            .store(true, std::sync::atomic::Ordering::Relaxed);
        let err = bring_up_to_date(&state, &mut inst, &cancelled)
            .await
            .expect_err("an update the player cancelled");
        assert!(matches!(err, Error::Cancelled), "{err}");
        let saved = instance::load(&player.paths, &id).await.unwrap();
        assert_eq!(
            saved.joined_revision, held,
            "a cancelled update recorded a revision it did not install"
        );

        let mut inst = instance::load(&player.paths, &id).await.unwrap();
        let notices = bring_up_to_date(&state, &mut inst, &Progress::silent("t"))
            .await
            .unwrap();
        assert!(notices.is_empty(), "{notices:?}");
        let saved = instance::load(&player.paths, &id).await.unwrap();
        assert_ne!(saved.joined_revision, held);
        assert!(player.paths.game_dir(&id).join("mods/new.jar").is_file());

        host.stop().await;
    }

    /// The link an admin hands out after replacing a password saves it onto
    /// the instance joined from that very server — and onto no other, however
    /// much of the link matches.
    #[tokio::test]
    async fn a_new_password_is_saved_only_for_the_same_server() {
        let admin = Scratch::new("cmd-relink-admin");
        let (one, share_one) = shared_server(&admin.paths).await;
        let (_two, share_two) = shared_server_called(&admin.paths, "creative", "Creative").await;
        let host = share::host::Host::start(admin.paths.clone(), 0, None).await.unwrap();
        let port = host.local_addr.port();

        let player = Scratch::new("cmd-relink-player");
        let state = AppState::new(player.paths.clone(), crate::config::Config::default());
        let joined = loopback(&admin.paths, port, &share_one.code).await;
        let id = join_over(&state, &admin.paths, &one, &joined).await;

        let replaced = crate::server::share::replace_password(&admin.paths, &one.id)
            .await
            .unwrap();
        let relinked = relink(
            &player.paths,
            &id,
            loopback(&admin.paths, port, &replaced.code).await,
        )
        .await
        .unwrap();
        assert_eq!(
            relinked.joined.as_ref().map(|l| &l.code),
            Some(&replaced.code)
        );
        assert_eq!(
            instance::load(&player.paths, &id)
                .await
                .unwrap()
                .joined
                .unwrap()
                .code,
            replaced.code
        );

        // The machine's other server, sharing the same address and certificate.
        let err = relink(
            &player.paths,
            &id,
            loopback(&admin.paths, port, &share_two.code).await,
        )
        .await
        .expect_err("another server on the same machine");
        assert!(err.to_string().contains("different server"), "{err}");

        // The right password, somewhere this instance was never joined from.
        let err = relink(
            &player.paths,
            &id,
            loopback(&admin.paths, 25591, &replaced.code).await,
        )
        .await
        .expect_err("another address");
        assert!(err.to_string().contains("different address"), "{err}");

        assert_eq!(
            instance::load(&player.paths, &id)
                .await
                .unwrap()
                .joined
                .unwrap()
                .code,
            replaced.code,
            "a refused link changed the instance"
        );

        host.stop().await;
    }

    /// A player who imported a second copy of a server keeps both when its
    /// password is replaced. A link names one instance, and that one is what
    /// every later link finds — so a copy left behind would be holding a
    /// password nothing can put right, and it is saved the new one too.
    #[tokio::test]
    async fn a_new_password_reaches_every_copy_joined_from_that_server() {
        let admin = Scratch::new("cmd-copies-admin");
        let (one, share_one) = shared_server(&admin.paths).await;
        let (two, share_two) = shared_server_called(&admin.paths, "creative", "Creative").await;
        let host = share::host::Host::start(admin.paths.clone(), 0, None).await.unwrap();
        let port = host.local_addr.port();

        let player = Scratch::new("cmd-copies-player");
        let state = AppState::new(player.paths.clone(), crate::config::Config::default());
        let joined = loopback(&admin.paths, port, &share_one.code).await;
        let first = join_over(&state, &admin.paths, &one, &joined).await;
        let second = join_over(&state, &admin.paths, &one, &joined).await;
        let elsewhere = {
            let link = loopback(&admin.paths, port, &share_two.code).await;
            join_over(&state, &admin.paths, &two, &link).await
        };
        assert_ne!(first, second, "a second copy is a second instance");

        let replaced = crate::server::share::replace_password(&admin.paths, &one.id)
            .await
            .unwrap();
        relink(
            &player.paths,
            &first,
            loopback(&admin.paths, port, &replaced.code).await,
        )
        .await
        .unwrap();

        let code_of = |id: &str| {
            let (paths, id) = (player.paths.clone(), id.to_string());
            async move {
                instance::load(&paths, &id)
                    .await
                    .unwrap()
                    .joined
                    .unwrap()
                    .code
            }
        };
        assert_eq!(code_of(&first).await, replaced.code);
        assert_eq!(
            code_of(&second).await,
            replaced.code,
            "the copy the link did not name was left unreachable"
        );
        assert_eq!(
            code_of(&elsewhere).await,
            share_two.code,
            "another server's instance took this server's password"
        );

        host.stop().await;
    }

    /// Add files is a way into the mods folder like any other, so it obeys the
    /// same rule: a server's mod is the server's, by whichever name it is on
    /// disk. The player is told, and nothing is copied.
    #[tokio::test]
    async fn add_files_refuses_to_copy_over_a_servers_mod() {
        let player = Scratch::new("cmd-add-local");
        let paths = &player.paths;

        let mut inst = Instance::new(
            "Joined".into(),
            "1.21.1".into(),
            Loader::Fabric,
            "0.16.9".into(),
        );
        inst.content = vec![serde_json::from_value(serde_json::json!({
            "fileName": "anticheat.jar", "kind": "mod", "provider": "modrinth",
            "projectId": "AC", "versionId": "v", "name": "Anti Cheat",
            "versionNumber": "1", "origin": "server",
        }))
        .unwrap()];
        inst.save(paths).await.unwrap();

        let mods = instance::content::content_dir(paths, &inst.id, ContentKind::Mod);
        tokio::fs::create_dir_all(&mods).await.unwrap();
        tokio::fs::write(mods.join("anticheat.jar"), b"the server's")
            .await
            .unwrap();

        let source_dir = paths.root.join("picked");
        tokio::fs::create_dir_all(&source_dir).await.unwrap();
        // The last two are the same mod as the record, spelled the way the
        // player's own copy happens to be spelled: on a case-insensitive disk
        // that name is the server's file.
        for spelling in [
            "anticheat.jar",
            "anticheat.jar.disabled",
            "AntiCheat.jar",
            "AntiCheat.JAR.disabled",
        ] {
            let source = source_dir.join(spelling);
            tokio::fs::write(&source, b"the player's").await.unwrap();
            let picked = vec![source.to_string_lossy().to_string()];
            let err = add_local_files(paths, &inst.id, ContentKind::Mod, &picked)
                .await
                .expect_err(spelling);
            assert!(
                err.to_string().contains("came from the server's pack"),
                "{spelling}: {err}"
            );
            assert_eq!(
                tokio::fs::read(mods.join("anticheat.jar")).await.unwrap(),
                b"the server's",
                "{spelling} was copied over the server's mod"
            );
            let mut left: Vec<String> = std::fs::read_dir(&mods)
                .unwrap()
                .map(|e| e.unwrap().file_name().to_string_lossy().to_string())
                .collect();
            left.sort();
            assert_eq!(
                left,
                ["anticheat.jar"],
                "{spelling} landed beside the server's mod"
            );
        }

        // A mod of the player's own still arrives, so the refusal is about
        // where the file came from and not about the route.
        let own = source_dir.join("minimap.jar");
        tokio::fs::write(&own, b"the player's").await.unwrap();
        let added = add_local_files(
            paths,
            &inst.id,
            ContentKind::Mod,
            &[own.to_string_lossy().into()],
        )
        .await
        .unwrap();
        assert_eq!(added, 1);
    }

    /// A delete that cannot finish leaves the server visible and not shared,
    /// rather than gone from the UI with its listener still up.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_server_that_will_not_delete_stops_being_shared() {
        use std::os::unix::fs::PermissionsExt;

        let admin = Scratch::new("cmd-delete-server");
        let paths = &admin.paths;
        let (server, share) = shared_server(paths).await;
        // Both files at once — the state `share::load` allows for, where an
        // older Geode shared this again after this one stopped it — so the
        // password cannot outlive the server by hiding in the stopped one.
        crate::server::share::save(
            paths,
            &server.id,
            &ServerShare {
                shared: false,
                ..share
            },
        )
        .await
        .unwrap();

        // A folder the delete cannot get through: `remove_dir_all` has to list
        // what is inside, and this one refuses to be read. Removing a file by
        // name still works, which is what makes the order the two happen in
        // visible at all.
        let dir = paths.server(&server.id);
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o300)).unwrap();

        let failed = crate::server::delete(paths, &server.id).await;
        std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
        let failed = failed.expect_err("a delete that cannot read the folder it is deleting");

        // What the admin is told has to match what they can see: the server is
        // still in their list, so "was not found" would send them looking for
        // something that is right there.
        let said = failed.to_string();
        assert!(!said.contains("was not found"), "{said}");
        assert!(said.contains("no longer shared"), "{said}");

        assert!(
            !crate::server::share::path(paths, &server.id).exists(),
            "a share left behind keeps the listener up for a server nobody can see"
        );
        assert!(
            !crate::server::share::stopped_path(paths, &server.id).exists(),
            "a password left behind for a server that is going away"
        );
        assert!(
            crate::server::share::list(paths)
                .await
                .unwrap()
                .servers
                .is_empty(),
            "the share service still wants to share it"
        );
    }

    /// The guard on where a delete may reach runs before any of it happens, so
    /// an id that points outside the servers tree costs nothing — not even the
    /// two files clearing the share would remove by name.
    ///
    /// `..` is in here because the guard this replaced let it through. It was
    /// `!dir.starts_with(paths.servers()) || dir == paths.servers()`, and
    /// `Path::starts_with` is a component-prefix test that resolves nothing:
    /// `servers/..` starts with `servers` and is not equal to it, so the
    /// delete went ahead and `remove_dir_all` was handed a path the operating
    /// system reads as `GEODE_HOME` — every server, every instance with its
    /// worlds, and `accounts.json` with its tokens.
    #[tokio::test]
    async fn a_delete_pointed_outside_the_tree_touches_nothing() {
        let admin = Scratch::new("cmd-delete-escape");
        let paths = &admin.paths;

        let elsewhere = paths.root.join("elsewhere");
        tokio::fs::create_dir_all(&elsewhere).await.unwrap();
        let share = elsewhere.join("share.json");
        tokio::fs::write(&share, b"somebody else's").await.unwrap();
        let accounts = paths.accounts_file();
        tokio::fs::write(&accounts, b"tokens").await.unwrap();
        tokio::fs::create_dir_all(paths.servers()).await.unwrap();

        for outside in [
            // Absolute, so `servers/<id>` is just `<id>` — the shape
            // `Path::join` lets through.
            elsewhere.to_string_lossy().to_string(),
            // And the shapes the operating system resolves above the tree.
            "..".to_string(),
            "../elsewhere".to_string(),
            "../../../../tmp".to_string(),
            "a/../..".to_string(),
        ] {
            let refused = crate::server::delete(paths, &outside)
                .await
                .expect_err("a delete outside the servers tree");
            assert!(
                refused.to_string().contains("not a name Geode can keep files under"),
                "{outside}: {refused}"
            );
            assert!(share.exists(), "the guard ran after something was removed");
            assert!(accounts.exists(), "{outside} took the whole of GEODE_HOME");
            assert!(paths.servers().exists(), "{outside} took servers/ with it");
        }
    }

    /// Everybody who opened it would be refused, and only the sharer can do
    /// anything about that. The file is a hole, so it takes no room.
    #[tokio::test]
    async fn a_pack_nobody_could_download_gets_no_link() {
        let scratch = Scratch::new("link-too-large");
        std::fs::create_dir_all(&scratch.paths.root).unwrap();
        let file = scratch.paths.root.join("big.geodepack");
        std::fs::File::create(&file)
            .unwrap()
            .set_len(share::join::MAX_PACK_BYTES + 1)
            .unwrap();

        let refused = build_pack_link(
            file.display().to_string(),
            "http://127.0.0.1:1/big.geodepack".into(),
        )
        .await
        .expect_err("a link was built for it")
        .to_string();
        assert!(refused.contains("Send the file itself"), "{refused}");
    }

    /// The webview is never the parser: a link goes through the same strict
    /// reader as one off the internet, and what comes back is what parsing
    /// proved rather than anything the link said about itself.
    #[tokio::test]
    async fn a_pack_link_is_read_by_the_parser_and_not_by_the_window() {
        let hash = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";

        let url = preview_pack_link(format!(
            "  geode://pack?url=https://files.example.com/a.geodepack&h={hash}  "
        ))
        .await
        .unwrap();
        assert_eq!(url.host, "files.example.com");
        assert_eq!(url.hash, hash);

        for junk in [
            // No hash, which is the whole of what makes an open-ended address
            // safe to accept.
            "geode://pack?url=https://files.example.com/a.geodepack".to_string(),
            // Cleartext, so the bytes could be replaced in flight.
            format!("geode://pack?url=http://files.example.com/a.geodepack&h={hash}"),
            format!("geode://join?addr=203.0.113.7:25590&code=7K2QF9XWMP&pin={hash}"),
            format!("geode://pack?url=https://files.example.com/a.geodepack&h={hash}&name=Survival"),
        ] {
            assert!(
                preview_pack_link(junk.clone()).await.is_err(),
                "{junk} was taken for a pack link"
            );
        }
    }

    /// A pack arriving from a link may not ask to start the game with extra
    /// Java arguments. `share/join.rs` gives the reason for a server's pack and
    /// it holds here too: "Java arguments are a way to run code
    /// (`-javaagent:`) that no mod count in the join preview would show". A
    /// file the user went and found is a different thing, and keeps the
    /// setting.
    #[tokio::test]
    async fn a_pack_from_a_link_may_not_ask_for_java_arguments() {
        let scratch = Scratch::new("pack-link-java-args");
        let paths = &scratch.paths;
        let inst = instance::create(
            paths,
            "Survival".into(),
            "1.21.1".into(),
            Loader::Fabric,
            "0.16.9".into(),
        )
        .await
        .unwrap();
        let archive = paths.root.join("survival.geodepack");
        share::pack::export(
            crate::install::identity::Ask::Nobody,
            paths,
            &inst,
            archive.clone(),
            &instance::export::Selection::default(),
            &Progress::silent("t"),
        )
        .await
        .unwrap();

        // As exported by an instance that never set any, nothing is asked.
        refuse_java_args(&archive).await.unwrap();

        rewrite_entry(&archive, share::manifest::Manifest::PATH, |manifest| {
            manifest["profile"]["javaArgs"] = "-javaagent:/tmp/anything.jar".into();
        });
        let said = refuse_java_args(&archive).await.unwrap_err().to_string();
        assert!(said.contains("extra Java arguments"), "{said}");
        assert!(said.contains("import it yourself"), "{said}");

        // Blank is not asking for anything, and must not read as a refusal.
        rewrite_entry(&archive, share::manifest::Manifest::PATH, |manifest| {
            manifest["profile"]["javaArgs"] = "   ".into();
        });
        refuse_java_args(&archive).await.unwrap();
    }

    /// The sidebar and the Servers screen badge a server whose links point at
    /// an address this machine no longer has, so the list's own payload has to
    /// carry the address they were taken at — and stop carrying it the moment
    /// sharing stops, which is when there is nothing left to re-send.
    #[tokio::test]
    async fn the_server_list_carries_the_address_links_were_taken_at() {
        let scratch = Scratch::new("list-link-address");
        let paths = scratch.paths.clone();
        let (server, _) = shared_server(&paths).await;
        let state = AppState::new(paths.clone(), crate::config::Config::default());

        let view = server_view(server.clone(), &state).await;
        assert_eq!(
            view.last_link_address, None,
            "a share nobody has taken a link from named an address"
        );

        crate::server::share::save_link_address(&paths, &server.id, "203.0.113.7:25590")
            .await
            .unwrap();
        let view = server_view(server.clone(), &state).await;
        assert_eq!(
            view.last_link_address,
            Some("203.0.113.7:25590".to_string())
        );

        crate::server::share::stop(&paths, &server.id).await.unwrap();
        let view = server_view(server, &state).await;
        assert_eq!(
            view.last_link_address, None,
            "a stopped share still offered the list an address to badge"
        );
    }

    /// A server's record can arrive whole from another machine, and its page
    /// is opened from a badge while its picture is loaded with the server's
    /// own. Neither is an address that machine gets to choose.
    #[tokio::test]
    async fn a_server_is_shown_only_the_links_its_packs_provider_could_have_given() {
        let scratch = Scratch::new("server-pack-links");
        let paths = scratch.paths.clone();
        let (mut server, _) = shared_server(&paths).await;
        let state = AppState::new(paths.clone(), crate::config::Config::default());
        let page = "https://modrinth.com/modpack/awesome";
        let mut pack =
            instance::PackSource::local("Awesome".into(), "1.0".into(), Some("modrinth".into()));
        pack.page_url = Some(page.into());
        pack.icon_url = Some("https://elsewhere.example/icon.png".into());
        pack.banner_url = Some("https://elsewhere.example/banner.png".into());
        server.pack = Some(pack);

        let shown = server_view(server, &state).await.server.pack.unwrap();

        assert_eq!(shown.name, "Awesome");
        assert_eq!(shown.page_url.as_deref(), Some(page));
        assert_eq!(shown.icon_url, None);
        assert_eq!(shown.banner_url, None);
    }

    /// An instance joined from a server, with a multiplayer list of the
    /// player's own already in it.
    async fn joined_instance(paths: &Paths, id: &str) -> Instance {
        let mut inst = instance::create(
            paths,
            id.into(),
            "1.21.1".into(),
            crate::meta::Loader::Fabric,
            "0.16.9".into(),
        )
        .await
        .unwrap();
        inst.id = id.to_string();
        inst.joined = Some(Link {
            address: Address::Direct { host: "127.0.0.1".into(), port: 25590 },
            code: Code::generate(),
            pin: Some(Pin([1; 32])),
        });
        inst.save(paths).await.unwrap();
        inst
    }

    fn described_with(listing: Option<share::manifest::Listing>) -> share::host::PackInfo {
        share::host::PackInfo {
            name: "Survival".into(),
            mc_version: "1.21.1".into(),
            loader: "fabric".into(),
            loader_version: "0.16.9".into(),
            mods: 1,
            server_mods: 0,
            server_kind: "fabric".into(),
            config_files: Some(0),
            config_kept: false,
            config_pushed: false,
            revision: "r1".into(),
            server_id: "survival".into(),
            listing,
            memory_mb: None,
        }
    }

    fn listing(name: &str, address: &str) -> share::manifest::Listing {
        share::manifest::Listing {
            name: name.into(),
            address: address.into(),
        }
    }

    fn list_text(paths: &Paths, id: &str) -> String {
        let file = instance::multiplayer::file(&paths.game_dir(id));
        String::from_utf8_lossy(&std::fs::read(file).unwrap_or_default()).to_string()
    }

    fn rows(paths: &Paths, id: &str) -> usize {
        let text = list_text(paths, id);
        text.matches("hidden").count()
    }

    /// The admin renaming the server, or moving it, edits the one row rather
    /// than adding another beside it — and a description with no listing in
    /// it, which is what an older admin's Geode sends, changes nothing.
    ///
    /// Reconcile only when an update is due — the obvious shortcut — and the
    /// row stays at the old address, because a rename deliberately does not
    /// move the revision.
    #[tokio::test]
    async fn a_renamed_server_moves_the_row_instead_of_adding_a_second() {
        let player = Scratch::new("cmd-listing-step");
        let paths = player.paths.clone();
        let state = AppState::new(paths.clone(), crate::config::Config::default());
        let mut inst = joined_instance(&paths, "joined").await;

        // A description from a Geode too old to carry one touches nothing.
        assert!(reconcile_listing(&state, &mut inst, &described_with(None)).await.is_empty());
        assert_eq!(inst.joined_listing_address, None);
        assert!(!instance::multiplayer::file(&paths.game_dir("joined")).exists());

        // The first description that carries one writes the row.
        let first = described_with(Some(listing("Survival", "play.example.com")));
        assert!(reconcile_listing(&state, &mut inst, &first).await.is_empty());
        assert_eq!(inst.joined_listing_address.as_deref(), Some("play.example.com"));
        assert_eq!(inst.overrides.quick_play_server, None);
        // As an older Geode left it, which pointed Play there as well.
        inst.overrides.quick_play_server = Some("play.example.com".into());
        assert_eq!(rows(&paths, "joined"), 1);
        assert!(list_text(&paths, "joined").contains("Survival"));
        // Written where the launch can read it back, not only onto the copy
        // the launch is holding.
        assert_eq!(
            instance::load(&paths, "joined").await.unwrap().joined_listing_address.as_deref(),
            Some("play.example.com")
        );

        // The same description again writes nothing and says nothing.
        let before = std::fs::read(instance::multiplayer::file(&paths.game_dir("joined"))).unwrap();
        assert!(reconcile_listing(&state, &mut inst, &first).await.is_empty());
        assert_eq!(
            std::fs::read(instance::multiplayer::file(&paths.game_dir("joined"))).unwrap(),
            before
        );

        // Renamed and moved: one row, at the new address, under the new name.
        let moved = described_with(Some(listing("Survival Reborn", "moved.example.com:25566")));
        assert!(reconcile_listing(&state, &mut inst, &moved).await.is_empty());
        assert_eq!(rows(&paths, "joined"), 1, "a move added a second row");
        let text = list_text(&paths, "joined");
        assert!(text.contains("Survival Reborn"), "{text}");
        assert!(text.contains("moved.example.com:25566"), "{text}");
        assert!(!text.contains("play.example.com"), "the old address is still there: {text}");
        assert_eq!(inst.overrides.quick_play_server, None, "Play goes where the server was");

        // A name a player's list could not show is dropped rather than
        // written, and nothing else moves with it.
        let garbled = described_with(Some(listing("Bad\nName", "moved.example.com:25566")));
        assert!(reconcile_listing(&state, &mut inst, &garbled).await.is_empty());
        assert!(list_text(&paths, "joined").contains("Survival Reborn"));
    }

    /// A row the player added by hand keeps the name they gave it on every
    /// Play, not only the first one.
    ///
    /// Break it by recording a claimed row as one of Geode's and the next Play
    /// cannot tell it from ours: it renames their row to the admin's name and
    /// rewrites the address they typed.
    #[tokio::test]
    async fn a_row_the_player_added_by_hand_keeps_their_name_on_every_play() {
        let player = Scratch::new("cmd-listing-claimed");
        let paths = player.paths.clone();
        let state = AppState::new(paths.clone(), crate::config::Config::default());
        let mut inst = joined_instance(&paths, "claimed").await;

        // Theirs, added before they ever joined: their own name for it, and
        // the address spelled the way they typed it.
        instance::multiplayer::ensure(
            &paths.game_dir("claimed"),
            "My Server",
            "play.example.com",
            None,
        )
        .await
        .unwrap();

        let info = described_with(Some(listing("Survival Club", "play.example.com")));
        for play in 1..=2 {
            assert!(reconcile_listing(&state, &mut inst, &info).await.is_empty());
            let text = list_text(&paths, "claimed");
            assert!(text.contains("My Server"), "play {play} took their name: {text}");
            assert!(!text.contains("Survival Club"), "play {play} took their name: {text}");
            assert_eq!(rows(&paths, "claimed"), 1, "play {play} added a second row");
        }

        // The row is remembered as theirs, which is what keeps the Play after
        // this one off it as well.
        assert!(inst.joined_listing_claimed);
        assert!(
            instance::load(&paths, "claimed").await.unwrap().joined_listing_claimed,
            "whose row it is was not written where the next launch reads it"
        );
    }

    /// Minecraft rewrites `servers.dat` whole from memory when it closes, so a
    /// row added underneath a running game is thrown away then. Nothing is
    /// written, and the player is told why.
    #[tokio::test]
    async fn the_row_is_not_written_while_the_game_is_running_and_the_player_is_told() {
        let player = Scratch::new("cmd-listing-running");
        let paths = player.paths.clone();
        let state = AppState::new(paths.clone(), crate::config::Config::default());
        let mut inst = joined_instance(&paths, "playing").await;
        state
            .games
            .insert("playing".into(), crate::launch::RunningGame::none_really());

        let info = described_with(Some(listing("Survival", "play.example.com")));
        let notices = reconcile_listing(&state, &mut inst, &info).await;
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].contains("Close Minecraft"), "{}", notices[0]);
        assert!(notices[0].contains("Survival"), "{}", notices[0]);
        assert!(
            !instance::multiplayer::file(&paths.game_dir("playing")).exists(),
            "a list was written under a running game"
        );
        assert_eq!(inst.joined_listing_address, None);

        // Once the game is closed, the next Play lands it.
        state.games.remove("playing");
        assert!(reconcile_listing(&state, &mut inst, &info).await.is_empty());
        assert_eq!(rows(&paths, "playing"), 1);

        // And with the row already where it should be, pressing Play on a
        // running instance says nothing: there is nothing waiting to land.
        state
            .games
            .insert("playing".into(), crate::launch::RunningGame::none_really());
        assert!(reconcile_listing(&state, &mut inst, &info).await.is_empty());
    }

    /// Through the whole of Play, over real TLS on loopback: the row lands
    /// **while no update is due and nothing is downloaded**, because the
    /// listing rides the description and is deliberately not part of the
    /// revision.
    ///
    /// This is the one that pins the ordering. Reconcile below the
    /// `update_due` early return instead of above it — the obvious shortcut —
    /// and an instance already holding the server's content never gets a row
    /// at all, because a listing does not move the revision.
    ///
    /// Only the first Play is here. A second would be answered from the
    /// description the host worked out for this one, which it reuses for
    /// `PREVIEW_FRESH`, so what a rename does to the row is pinned by
    /// `a_renamed_server_moves_the_row_instead_of_adding_a_second` instead —
    /// without five seconds of waiting in the suite.
    #[tokio::test]
    async fn the_row_lands_on_a_play_with_no_update_due_and_no_download() {
        let admin = Scratch::new("cmd-step-admin");
        let (server, mut share) = shared_server(&admin.paths).await;
        let listed = |name: &str, address: &str| share::manifest::Listing {
            name: name.into(),
            address: address.into(),
        };
        share.listing = Some(listed("Survival Club", "play.example.com"));
        // More than any computer this runs on has half of.
        share.player_memory_mb = Some(u32::MAX);
        crate::server::share::save(&admin.paths, &server.id, &share).await.unwrap();

        let host = share::host::Host::start(admin.paths.clone(), 0, None).await.unwrap();
        let pin = share::identity::Identity::load_or_create(&admin.paths)
            .await
            .unwrap()
            .pin();
        let written = Link {
            address: Address::Direct { host: "127.0.0.1".into(), port: host.local_addr.port() },
            code: share.code.clone(),
            pin: Some(pin),
        };
        // Through the real parser, as a player's Geode reads one.
        let link = Link::parse(&written.to_url()).unwrap();

        let player = Scratch::new("cmd-step-player");
        let paths = player.paths.clone();
        let state = AppState::new(paths.clone(), crate::config::Config::default());
        let mut inst = joined_instance(&paths, "stepping").await;
        inst.joined = Some(link);
        // Already holding the server's current content, so no update is due
        // and nothing should be downloaded by any of this.
        let current = share::pack::server_pack_info(&admin.paths, &server).await.unwrap();
        inst.joined_revision = Some(current.revision.clone());
        inst.save(&paths).await.unwrap();

        let notices = bring_up_to_date(&state, &mut inst, &Progress::silent("t"))
            .await
            .unwrap();
        assert!(notices.is_empty(), "{notices:?}");
        assert_eq!(rows(&paths, "stepping"), 1);
        assert!(list_text(&paths, "stepping").contains("Survival Club"));
        assert_eq!(
            inst.joined_revision.as_deref(),
            Some(current.revision.as_str()),
            "the pack was downloaded for a listing"
        );

        // Recorded where the launch can read it back, not only onto the copy
        // the launch is holding.
        let kept = instance::load(&paths, "stepping").await.unwrap();
        assert_eq!(kept.joined_listing_address.as_deref(), Some("play.example.com"));

        // The memory came the same way, held to what this computer can spare,
        // and it is a default: never less than the player's own, and nothing
        // once they have chosen for this instance.
        assert_eq!(kept.joined_memory_mb, Some(half_of_the_memory()));
        inst.joined_memory_mb = Some(8192);
        assert_eq!(inst.memory_mb(4096), 8192);
        assert_eq!(inst.memory_mb(10240), 10240);
        inst.overrides.memory_mb = Some(3072);
        assert_eq!(inst.memory_mb(4096), 3072);

        // And renaming or moving the server leaves the revision where it is,
        // so none of this ever costs a player a download.
        share.listing = Some(listed("Survival Reborn", "moved.example.com:25566"));
        crate::server::share::save(&admin.paths, &server.id, &share).await.unwrap();
        assert_eq!(
            share::pack::server_pack_info(&admin.paths, &server).await.unwrap().revision,
            current.revision,
            "a rename moved the revision, so every player re-downloads the pack"
        );

        host.stop().await;
    }

    /// A list Geode cannot read is left alone, and the player is given the
    /// server's name and address to add by hand rather than a failed launch.
    #[tokio::test]
    async fn a_list_that_cannot_be_read_stops_nothing_and_is_reported() {
        let player = Scratch::new("cmd-listing-broken");
        let paths = player.paths.clone();
        let state = AppState::new(paths.clone(), crate::config::Config::default());
        let mut inst = joined_instance(&paths, "broken").await;

        let file = instance::multiplayer::file(&paths.game_dir("broken"));
        tokio::fs::write(&file, b"this is not NBT at all").await.unwrap();

        let info = described_with(Some(listing("Survival", "play.example.com")));
        let notices = reconcile_listing(&state, &mut inst, &info).await;
        assert_eq!(notices.len(), 1, "{notices:?}");
        assert!(notices[0].contains("play.example.com"), "{}", notices[0]);
        assert!(notices[0].contains("by hand"), "{}", notices[0]);
        assert_eq!(
            std::fs::read(&file).unwrap(),
            b"this is not NBT at all",
            "a list Geode could not read was written over"
        );
        // Nothing recorded, so the next Play tries again.
        assert_eq!(inst.joined_listing_address, None);
    }

    /// The Share tab's three-way control reads one field, so it has to answer
    /// for a share that has chosen nothing as well as one that has: not
    /// sending the folder is no behaviour at all, and sending it without a
    /// choice is the behaviour sending a config folder has always had.
    #[tokio::test]
    async fn the_share_tab_is_told_what_happens_to_a_players_own_config_changes() {
        use crate::share::manifest::Policy;

        let admin = Scratch::new("cmd-config-policy");
        let paths = admin.paths.clone();
        let state = AppState::new(paths.clone(), crate::config::Config::default());
        let (server, mut share) = shared_server(&paths).await;

        assert_eq!(
            share_view(&state, &server, &share).await.config_policy,
            None,
            "a folder nobody is sent has no behaviour to report"
        );

        share.include_config = true;
        assert_eq!(
            share_view(&state, &server, &share).await.config_policy,
            Some(Policy::Enforce),
            "a share that chose nothing reads as something other than what it does"
        );

        share.settings.choose("config", Policy::Merge);
        assert_eq!(
            share_view(&state, &server, &share).await.config_policy,
            Some(Policy::Merge)
        );

        // And turning the folder off hides the choice without forgetting it,
        // which is what makes turning it back on the admin's own choice again.
        share.include_config = false;
        assert_eq!(share_view(&state, &server, &share).await.config_policy, None);
        assert_eq!(share.settings.policy_for(std::path::Path::new("config")), Policy::Merge);
    }

    /// A settings file the server could not write is the one thing that makes
    /// an update due while the revision says the instance is current. Without
    /// it the notice telling the player to make the file writable and press
    /// Play promises something nothing does: the revision was recorded, so no
    /// pack is ever fetched again, and the pack is the only place that file's
    /// bytes are.
    #[tokio::test]
    async fn a_settings_file_that_could_not_be_written_makes_the_next_play_fetch() {
        let player = Scratch::new("cmd-settings-owed");
        let paths = player.paths.clone();
        let mut inst = joined_instance(&paths, "owed").await;
        inst.joined_revision = Some("r1".into());

        assert!(!fetch_due(&inst, "r1"), "a current instance fetched for nothing");
        assert!(fetch_due(&inst, "r2"));

        inst.settings_owed = vec!["config/c.toml".into()];
        assert!(
            fetch_due(&inst, "r1"),
            "the file the player was told to make writable is never fetched again"
        );
        // And this instance is not behind its server: it holds the revision,
        // and is fetching only to retry that one file. That is the pair
        // `bring_up_to_date` reads to decide that a fetch which fails here is
        // a notice rather than a launch the player cannot have.
        assert!(!update_due(inst.joined_revision.as_deref(), "r1"));

        // And a server too old to name a revision still says nothing is due,
        // owed file or not: there is nothing to compare, and no pack to ask
        // for.
        assert!(!fetch_due(&inst, ""), "an older server was asked for a pack it cannot describe");
    }

    /// `save_update` copies only what an update decides, because the launch
    /// loaded its own copy minutes earlier and saving that whole would put
    /// back a name or a memory setting the player changed while they waited.
    /// So every new thing an update decides has to be added to it by hand —
    /// how far the update got through the server's settings pushes, and which
    /// of those files it could not write. Left out, every synced file would be
    /// written whole again on the next Play, over whatever the player had
    /// changed since, or the one that never landed would never be sent again.
    #[tokio::test]
    async fn an_update_saves_how_far_it_got_through_the_servers_settings() {
        let player = Scratch::new("cmd-settings-at");
        let paths = player.paths.clone();
        let mut inst = joined_instance(&paths, "caught-up").await;
        assert_eq!(inst.settings_at, None);

        // What the player changed while the update ran, which is the reason
        // this is not a whole save.
        let mut theirs = instance::load(&paths, "caught-up").await.unwrap();
        theirs.name = "Mine".into();
        theirs.overrides.memory_mb = Some(6144);
        // Including the switch that decides whether any of this reaches them
        // at all, which is theirs and not the update's.
        theirs.server_settings_off = true;
        theirs.save(&paths).await.unwrap();

        // What the update decided.
        inst.settings_at = Some(7);
        inst.settings_owed = vec!["config/c.toml".into()];
        inst.joined_revision = Some("r2".into());
        save_update(&paths, &inst).await.unwrap();

        let saved = instance::load(&paths, "caught-up").await.unwrap();
        assert_eq!(saved.settings_at, Some(7));
        // And which of those files it could not write, for the same reason:
        // left out, one the player has since made writable is never tried
        // again, whatever the notice told them.
        assert_eq!(saved.settings_owed, vec!["config/c.toml".to_string()]);
        assert_eq!(saved.joined_revision.as_deref(), Some("r2"));
        assert_eq!(saved.name, "Mine", "the player's own copy was overwritten");
        assert_eq!(saved.overrides.memory_mb, Some(6144));
        assert!(
            saved.server_settings_off,
            "the update put back the player's switch as it was when the launch loaded it"
        );
    }
}

// ---------------------------------------------------------------------------
// Pack links
// ---------------------------------------------------------------------------

/// A pack link as the strict parser read it, before anything is fetched.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackLinkView {
    /// The host the link's address names, as the parser read it. That host may
    /// pass the download on to another, which is how release assets are served;
    /// the fingerprint is what says the right pack arrived.
    pub host: String,
    pub hash: String,
}


/// A `geode://pack` link Geode built, and what the URL answered.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackLinkBuilt {
    pub link: String,
    pub check: share::fetch::PublicCheck,
}

/// Build a pack link for a file the sharer has already put somewhere.
///
/// Geode uploads nothing and holds no account anywhere, so where the bytes
/// live is the sharer's business — a chat attachment, a release asset, their
/// own web space. What Geode can do is the two things they cannot check by
/// eye.
///
/// It hashes the file **they exported**, so the hash in the link is of the
/// bytes they meant rather than of whatever the URL happens to serve today.
/// Then it fetches the URL the way the recipient will, with nothing signed in,
/// and reports what came back: the commonest mistake here is pasting the page
/// a file sits on instead of a link that downloads it, and that is invisible
/// to the person pasting because their own browser is signed in.
///
/// The URL goes through [`share::packlink::PackLink::parse`] rather than
/// being trusted — the webview is never the parser, and a link Geode writes
/// answers to the same rules as one off the internet.
#[tauri::command]
pub async fn build_pack_link(file: String, url: String) -> Result<PackLinkBuilt> {
    let size = tokio::fs::metadata(&file)
        .await
        .map_err(|e| Error::msg(format!("could not read the pack to fingerprint it: {e}")))?
        .len();
    if size > share::join::MAX_PACK_BYTES {
        return Err(Error::msg(format!(
            "Send the file itself instead. This pack is {} MB, and Geode downloads {} MB at most \
             from a link.",
            size >> 20,
            share::join::MAX_PACK_BYTES >> 20
        )));
    }
    let bytes = tokio::fs::read(&file)
        .await
        .map_err(|e| Error::msg(format!("could not read the pack to fingerprint it: {e}")))?;
    let digest = <sha2::Sha256 as sha2::Digest>::digest(&bytes);
    let hash = share::packlink::PackHash::from_hex(&hex::encode(digest))
        .ok_or_else(|| Error::msg("could not fingerprint the pack"))?;

    // Built, then re-read by the parser, so what is handed over is a link that
    // has been proved readable rather than one that was merely formatted.
    let built = share::packlink::PackLink {
        source: share::packlink::PackSource { url: url.trim().into() },
        hash,
    };
    let link = built.to_url();
    let parsed = share::packlink::PackLink::parse(&link)?;

    let check = share::fetch::probe(&parsed.source.download_urls()[0]).await;
    Ok(PackLinkBuilt { link: share::link::for_the_web(&link), check })
}

/// Read a pack link, as strictly as a join link is read, before anything is
/// fetched. The webview is never the parser.
#[tauri::command]
pub async fn preview_pack_link(link: String) -> Result<PackLinkView> {
    let parsed = share::packlink::PackLink::parse(link.trim())?;
    Ok(PackLinkView {
        host: parsed.source.host(),
        hash: parsed.hash.to_hex(),
    })
}

/// A pack downloaded from a link, waiting for the person to say yes.
#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PackArrival {
    pub stage: String,
    pub preview: instance::modpack::PackPreview,
}

/// Download the pack a link names, check it against the link's own
/// fingerprint, and read what is in it.
///
/// Re-parses the link, because a link is hostile until the parser accepts it
/// and one that came back out of the webview is no better than one that went
/// in. Nothing is imported here: the archive sits in the directory `lib.rs`
/// clears at startup until the person says yes.
#[tauri::command]
pub async fn fetch_pack_link(
    app: AppHandle,
    state: State<'_, AppState>,
    link: String,
) -> Result<PackArrival> {
    let parsed = share::packlink::PackLink::parse(link.trim())?;
    let stage = uuid::Uuid::new_v4().to_string();
    let archive = share::join::incoming_dir(&state.paths).join(format!("{stage}.geodepack"));

    // One pack arrives at a time, because there is one dialog — so the id is
    // fixed and the Cancel it offers is the `cancel_task` that already exists.
    let progress = Progress::new(crate::desktop::sink(app), "pack-link");
    state.register_cancel(progress.id(), progress.cancel_flag());
    let outcome = fetch_and_read(&parsed, &archive, &progress).await;
    state.clear_cancel(progress.id());

    match outcome {
        Ok(preview) => {
            progress.finish().await;
            Ok(PackArrival { stage, preview })
        }
        Err(e) => {
            let _ = tokio::fs::remove_file(&archive).await;
            progress.fail(&e.to_string()).await;
            Err(e)
        }
    }
}

async fn fetch_and_read(
    link: &share::packlink::PackLink,
    archive: &std::path::Path,
    progress: &Progress,
) -> Result<instance::modpack::PackPreview> {
    share::fetch::pack(&link.source, &link.hash, archive, progress).await?;
    share::pack::preview(archive).await
}

/// Import a pack that arrived from a link, through the ordinary importer.
///
/// One thing a pack from a link may not do that a file the user chose may: ask
/// for Java arguments. `share::pack::apply` lets a personal pack's manifest set
/// `memoryMb` and `javaArgs`, and `share/join.rs` already says why that matters
/// — "Java arguments are a way to run code (`-javaagent:`) that no mod count in
/// the join preview would show". A pack somebody sent a link to is in exactly
/// that position, where a file the user went and found is not. Memory is left
/// alone: a silly heap is a bad launch, not code execution.
///
/// The cleaner home for this is a parameter on `apply`, in `share/pack.rs`. It
/// is here so the rule exists now, and that move is a follow-up.
#[tauri::command]
pub async fn import_pack_stage(
    app: AppHandle,
    state: State<'_, AppState>,
    stage: String,
    name: Option<String>,
) -> Result<PackImport> {
    let stage = uuid::Uuid::parse_str(stage.trim())
        .map_err(|_| Error::msg("that is not a pack Geode downloaded"))?;
    let archive = share::join::incoming_dir(&state.paths).join(format!("{stage}.geodepack"));
    if !tokio::fs::try_exists(&archive).await.unwrap_or(false) {
        return Err(Error::msg(
            "that pack is not here any more — open the link again",
        ));
    }
    refuse_java_args(&archive).await?;

    let path = archive.to_string_lossy().to_string();
    let outcome = import_modpack(app, state, path, name).await;
    // Imported or not, the download has served its purpose.
    let _ = tokio::fs::remove_file(&archive).await;
    outcome
}

async fn refuse_java_args(archive: &std::path::Path) -> Result<()> {
    let probe = archive.to_path_buf();
    let manifest = tokio::task::spawn_blocking(move || share::pack::read_manifest(&probe))
        .await
        .map_err(|e| Error::msg(format!("reading the pack's manifest panicked: {e}")))??;
    let asks = manifest
        .and_then(|manifest| manifest.profile.java_args)
        .is_some_and(|args| !args.trim().is_empty());
    if asks {
        return Err(Error::msg(
            "this pack asks to start the game with extra Java arguments, which a pack from a \
             link is not allowed to do — download the file and import it yourself if you trust \
             whoever sent it",
        ));
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Other computers' servers, run from this one: `src/manage/api.ts`
// ---------------------------------------------------------------------------

#[tauri::command]
pub async fn list_computers(computers: State<'_, Computers>) -> Result<Vec<ComputerView>> {
    computers.list().await
}

#[tauri::command]
pub async fn add_computer(
    computers: State<'_, Computers>,
    link: String,
    password: String,
    name: String,
) -> Result<ComputerView> {
    computers.add(&link, &password, &name).await
}

#[tauri::command]
pub async fn forget_computer(
    state: State<'_, AppState>,
    computers: State<'_, Computers>,
    id: String,
) -> Result<()> {
    state.sync.follow(&id, false).await?;
    computers.forget(&id).await
}

#[tauri::command]
pub async fn ask_computer(
    computers: State<'_, Computers>,
    id: String,
    method: String,
    path: String,
    body: Option<serde_json::Value>,
) -> Result<serde_json::Value> {
    computers.ask(&id, &method, &path, body).await
}

/// This and the next are not `async`, so that a screen that opens one and
/// closes it straight away has that done in the order it asked.
#[tauri::command]
pub fn open_computer_console(
    computers: State<'_, Computers>,
    id: String,
    server_id: String,
) -> Result<()> {
    computers.open_console(&id, &server_id)
}

#[tauri::command]
pub fn close_computer_console(computers: State<'_, Computers>, id: String, server_id: String) {
    computers.close_console(&id, &server_id);
}

/// What to suggest this computer is called on another one.
#[tauri::command]
pub fn device_name() -> String {
    sysinfo::System::host_name().unwrap_or_default()
}
