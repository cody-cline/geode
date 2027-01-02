//! Geode's library: everything the app does, with nothing about how it is
//! driven.
//!
//! Two front ends share it. The desktop app — `commands`, `desktop`,
//! `deeplink` and [`run`] below — is behind the `desktop` feature, which is on
//! by default and is the only thing that pulls in Tauri. The server host,
//! [`daemon`], is built without it, so a container image compiles with no
//! webview toolchain anywhere near it.

// A line printed straight to stderr goes nowhere in an app that was started
// from a desktop entry. `ownlog::say` puts it on stderr and in the log.
#![warn(clippy::print_stderr)]
// The phone app in `mobile/` starts nothing, so much of what starts things has
// no caller in it.
#![cfg_attr(not(any(target_os = "linux", target_os = "macos", windows)), allow(dead_code))]

pub mod auth;
pub mod childenv;
#[cfg(feature = "desktop")]
pub mod commands;
pub mod config;
pub mod connector;
pub mod crash;
pub mod daemon;
#[cfg(feature = "desktop")]
pub mod deeplink;
pub mod diagnostics;
#[cfg(feature = "desktop")]
pub mod desktop;
pub mod error;
pub mod events;
#[cfg(windows)]
pub mod firewall;
pub mod install;
pub mod hosts;
pub mod instance;
pub mod java;
pub mod launch;
pub mod logs;
/// This computer's servers, run from the owner's laptop or phone.
pub mod manage;
pub mod meta;
pub mod net;
pub mod ownlog;
pub mod paths;
pub mod plan;
pub mod providers;
/// The `geoded` hosts this app can send a server to, or bring one back from.
pub mod remote;
pub mod rt;
pub mod sandbox;
pub mod server;
pub mod settings;
pub mod share;
pub mod state;
/// The same instances on two of the owner's computers.
pub mod sync;
/// Geode in the system tray, and the dialogs before a real exit. App shell,
/// like `deeplink`: it is allowed to know a window exists.
#[cfg(feature = "desktop")]
pub mod tray;
pub mod update;

#[cfg(feature = "desktop")]
use tauri::Manager;

#[cfg(feature = "desktop")]
use crate::config::Config;
#[cfg(feature = "desktop")]
use crate::paths::Paths;
#[cfg(feature = "desktop")]
use crate::state::AppState;

/// The files the window may load straight off this machine: the pictures
/// people gave their instances and servers, and nothing beside them.
///
/// The asset protocol serves anything its scope allows, whatever it is, and
/// for a long time that was all of `GEODE_HOME`: `accounts.json` and
/// `hosts.json` with their tokens, and `config.json` with the key that
/// `Config::redacted` takes such care never to send. Only the CSP's
/// `connect-src` stood between those and a script in the window. A folder
/// beside `media/` is no better a thing to open, since a server's holds the
/// password it is shared with, so this names the pictures themselves. That
/// takes a glob, and `Scope::allow_directory` only takes a folder, so it goes
/// in through the config.
///
/// Written over `tauri.conf.json`'s own list rather than added to it: that
/// file cannot know about `GEODE_HOME`, and what it said was a guess.
#[cfg(feature = "desktop")]
fn picture_scope(paths: &Paths) -> tauri::utils::config::FsScope {
    // Escaped, or a data folder with a bracket in its name is a pattern
    // that matches some other folder.
    let paths = Paths {
        root: tauri::scope::fs::Pattern::escape(&paths.root.to_string_lossy()).into(),
    };
    tauri::utils::config::FsScope::AllowedPaths(vec![
        paths.instance_media("*").join("*"),
        paths.server_media("*").join("*"),
        paths.host_pictures("*", "*").join("*"),
    ])
}

#[cfg(feature = "desktop")]
#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    let paths = Paths::new();
    // Before anything that can panic, and building the app can.
    ownlog::start(&paths, "geode");
    let mut context = tauri::generate_context!();
    context.config_mut().app.security.asset_protocol.scope = picture_scope(&paths);

    let mut builder = tauri::Builder::default()
        // First, before any other plugin starts anything: a second Geode, run
        // by the OS to open a `geode://` link, hands its arguments to this one
        // and exits instead of becoming a second launcher. The `deep-link`
        // feature passes the link on to the plugin below; this callback brings
        // the window forward, which is all a plain second launch needs, and
        // says where the window went when that launch was somebody looking for
        // it.
        .plugin(tauri_plugin_single_instance::init(|app, argv, _cwd| {
            deeplink::bring_forward(app);
            // And the one place the tray notice belongs. Somebody whose window
            // went into a tray they cannot see gets back in by launching Geode
            // again, which is exactly this callback; every other way the window
            // comes forward — the tray's own menu, a `geode://` link — is
            // somebody who plainly reached it another way, and telling them
            // their tray icon might be invisible is advice about a problem they
            // have not got. A forwarded link arrives through this callback too,
            // because the `deep-link` feature triggers the link plugin and then
            // calls this, and the link plugin's own handler runs as a Tauri
            // event listener rather than inline — so the argument is read here
            // rather than waiting to see whether the flag was cleared in time.
            if !argv.iter().any(|arg| arg.starts_with("geode://")) {
                tray::said_where_the_window_went(app);
            }
        }))
        .plugin(tauri_plugin_deep_link::init())
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init());

    // Registered only in a build that was compiled with a public key to verify
    // an update against. Without one there is no plugin at all, so nothing can
    // reach a manifest and nothing can be downloaded — which is the whole point
    // of the feature: an update Geode cannot prove came from the same place
    // this build did is worse than no updater. The key overrides the
    // deliberately empty `pubkey` in tauri.conf.json; see `update.rs` for why
    // it is read from the environment rather than committed.
    //
    // It goes here rather than at the top of the chain because single-instance
    // has to be first, for the reason given above.
    if let Some(pubkey) = update::public_key() {
        builder = builder.plugin(tauri_plugin_updater::Builder::new().pubkey(pubkey).build());
    }

    builder
        .setup(move |app| {
            // Not a second copy handing its link over: those have exited.
            ownlog::running();
            // Config has to exist before the first command lands, and `setup`
            // is synchronous, so block just for this one read.
            let config = tauri::async_runtime::block_on(async {
                if let Err(e) = paths.ensure_all().await {
                    ownlog::say(format!("could not create {}: {e}", paths.root.display()));
                }
                Config::load(&paths).await.unwrap_or_else(|e| {
                    ownlog::say(format!("starting with default settings: {e}"));
                    Config::default()
                })
            });

            let state = AppState::new(paths.clone(), config);
            // Cloned out before the state is handed over, so the ticker owns
            // what it needs rather than reaching back through app state on
            // every pass.
            let servers = state.servers.clone();
            app.manage(state);
            let computers = manage::client::Computers::new(
                paths.clone(),
                Some(crate::desktop::sink(app.handle().clone())),
            );
            app.manage(computers.clone());
            // Heard from while this is open, so a server on a host is as up to
            // date in the window as one here.
            let hosts = hosts::Hosts::new(
                paths.clone(),
                crate::desktop::sink(app.handle().clone()),
            );
            app.manage(hosts.clone());
            tauri::async_runtime::spawn(async move {
                if let Err(e) = hosts.listen().await {
                    ownlog::say(format!("could not read the list of hosts: {e}"));
                }
            });
            // Tauri's own spawn, because `setup` runs before any Tokio
            // runtime context exists and `tokio::spawn` would panic here.
            tauri::async_runtime::spawn(crate::server::schedule::ticker(
                crate::desktop::sink(app.handle().clone()),
                paths,
                servers,
            ));
            // A join interrupted by the last exit left its download behind.
            // Cleared to completion here, before any link can start a new
            // join whose archive a slower sweep would then delete mid-download.
            tauri::async_runtime::block_on(crate::share::join::clear_incoming(
                &app.state::<AppState>().paths,
            ));
            // And a server that was arriving when Geode last died. The host
            // has swept this since it gained the route; the app drives every
            // pull and never did, so a transfer whose process was killed
            // part-way left up to the bundle ceiling sitting under
            // `transfers/` for ever. Nothing can be arriving yet, for the
            // same reason as the two above.
            tauri::async_runtime::block_on(crate::server::transfer::sweep(
                &app.state::<AppState>().paths,
            ));
            // Only once the state is managed: links are parked in it.
            deeplink::start(app);
            // And after that, because the tray's Show item brings the same
            // window forward. A tray that cannot be created leaves closing the
            // window meaning exactly what it meant before — see `tray::start`.
            tray::start(app);
            // Managed from the owner's other devices again, if it was when Geode
            // last closed.
            let state = app.state::<AppState>();
            state.manage.begin(
                crate::daemon::Shared::of(&state),
                state.share.clone(),
                state.sync.clone(),
                crate::desktop::sink(app.handle().clone()),
            );
            // After that, whose list of devices it goes by.
            state.sync.begin(sync::App::of(
                &state,
                computers,
                crate::desktop::sink(app.handle().clone()),
            ));
            // A server shared when Geode last closed is shared again now,
            // without anyone having to reopen it — its players' links point
            // here and should keep working.
            let handle = app.handle().clone();
            tauri::async_runtime::spawn(async move {
                let state = handle.state::<AppState>();
                state
                    .share
                    .reconcile(&state, Some(crate::desktop::sink(handle.clone())))
                    .await;
            });
            Ok(())
        })
        .on_window_event(|window, event| {
            // `CloseRequested` and not `Destroyed`, because a close can now be
            // turned into a hide — and because the stopping that used to live
            // here has moved to the exit path, which every exit reaches and
            // `Destroyed` does not. See `tray`.
            if let tauri::WindowEvent::CloseRequested { api, .. } = event {
                tray::on_close_requested(window, api);
            }
        })
        .invoke_handler(tauri::generate_handler![
            commands::get_config,
            commands::set_config,
            commands::app_info,
            commands::log_window_failure,
            commands::check_for_update,
            commands::install_update,
            commands::system_memory_mb,
            commands::list_game_versions,
            commands::list_loader_versions,
            commands::list_instances,
            commands::get_instance,
            commands::create_instance,
            commands::update_instance,
            commands::delete_instance,
            commands::duplicate_instance,
            commands::retarget_instance,
            commands::instance_folder,
            commands::list_content,
            commands::set_content_enabled,
            commands::set_content_ignore_game_version,
            commands::set_server_side_mods,
            commands::set_server_settings_allowed,
            commands::last_server_sync,
            commands::change_setting_back,
            commands::remove_content,
            commands::add_local_content,
            commands::install_content,
            commands::connector_support,
            commands::install_modpack,
            commands::check_pack_update,
            commands::plan_pack_update,
            commands::apply_pack_update,
            commands::link_untracked_content,
            commands::check_content_updates,
            commands::apply_content_update,
            commands::search_projects,
            commands::get_project,
            commands::get_project_description,
            commands::get_project_versions,
            commands::get_categories,
            commands::list_plans,
            commands::get_plan,
            commands::create_plan,
            commands::save_plan,
            commands::delete_plan,
            commands::resolve_plan,
            commands::resolve_instance,
            commands::build_plan,
            commands::pack_contents,
            commands::server_kinds,
            commands::server_versions,
            commands::list_servers,
            commands::get_server,
            commands::create_server,
            commands::delete_server,
            commands::update_server,
            commands::accept_server_eula,
            commands::start_server,
            commands::stop_server,
            commands::kill_server,
            commands::send_server_command,
            commands::running_servers,
            commands::server_folder,
            commands::list_server_content,
            commands::install_server_content,
            commands::remove_server_content,
            commands::set_server_content_enabled,
            commands::move_server_mod,
            commands::set_server_mod_side,
            commands::set_server_mod_kept,
            commands::list_server_client_only_mods,
            commands::list_server_missing_mods,
            commands::add_server_missing_mods,
            commands::add_cardboard,
            commands::set_instance_image,
            commands::set_server_image,
            commands::add_local_server_content,
            commands::list_server_refused,
            commands::server_refused_seen,
            commands::list_server_held_back,
            commands::allow_server_held_back,
            commands::delete_server_held_back,
            commands::check_server_content_updates,
            commands::apply_server_content_update,
            commands::link_untracked_server_content,
            commands::create_server_from_plan,
            commands::server_kinds_for_pack,
            commands::create_server_from_modpack,
            commands::server_commands,
            commands::list_worlds,
            commands::rename_world,
            commands::copy_world,
            commands::import_world,
            commands::delete_world,
            commands::list_world_backups,
            commands::back_up_world,
            commands::restore_world,
            commands::delete_world_backup,
            commands::list_instance_logs,
            commands::read_instance_log,
            commands::delete_instance_log,
            commands::instance_crash,
            commands::instance_report,
            commands::server_report,
            commands::git_status,
            commands::install_git,
            commands::list_server_logs,
            commands::read_server_log,
            commands::delete_server_log,
            commands::list_server_backups,
            commands::create_server_backup,
            commands::delete_server_backup,
            commands::restore_server_backup,
            commands::remote_hosts,
            commands::add_remote_host,
            commands::forget_remote_host,
            commands::remote_host_servers,
            commands::list_servers_on_host,
            commands::do_on_host,
            commands::add_files_on_host,
            commands::set_picture_on_host,
            commands::transfer_size,
            commands::send_server_to_host,
            commands::bring_server_from_host,
            commands::read_server_properties,
            commands::write_server_properties,
            commands::server_player_lists,
            commands::server_online_players,
            commands::add_to_server_list,
            commands::remove_from_server_list,
            commands::kick_server_player,
            commands::set_server_whitelist,
            commands::game_port_clashes,
            commands::list_accounts,
            commands::begin_microsoft_login,
            commands::complete_microsoft_login,
            commands::add_offline_account,
            commands::remove_account,
            commands::set_active_account,
            commands::take_offline_play_offer,
            commands::detect_java,
            commands::install_java,
            commands::launch_instance,
            commands::prepare_instance,
            commands::stop_instance,
            commands::running_instances,
            commands::cancel_task,
            commands::preview_modpack,
            commands::instances_in_folder,
            commands::import_modpack,
            commands::export_groups,
            commands::export_plan,
            commands::export_modpack,
            commands::export_geodepack,
            commands::export_curseforge_pack,
            commands::export_prism_instance,
            commands::get_share_status,
            commands::recheck_router,
            commands::set_share_settings,
            commands::get_server_share,
            commands::share_server,
            commands::unshare_server,
            commands::set_server_share_config,
            commands::get_server_settings_picker,
            commands::set_server_settings_picks,
            commands::review_server_settings,
            commands::push_server_settings,
            commands::share_link_copied,
            commands::set_server_listing,
            commands::set_server_player_memory,
            commands::set_server_forbidden,
            commands::rotate_server_share_code,
            commands::preview_join,
            commands::join_server,
            commands::relink_joined_instance,
            commands::preview_pack_link,
            commands::build_pack_link,
            commands::fetch_pack_link,
            commands::import_pack_stage,
            commands::list_computers,
            commands::add_computer,
            commands::forget_computer,
            commands::ask_computer,
            commands::open_computer_console,
            commands::close_computer_console,
            commands::device_name,
            commands::sync_status,
            commands::sync_allow,
            commands::sync_with,
            commands::manage_status,
            commands::set_manage,
            commands::start_pairing,
            commands::stop_pairing,
            commands::remove_paired_device,
            deeplink::take_pending_join,
        ])
        .build(context)
        .expect("error while building Geode")
        .run(|app, event| {
            if let tauri::RunEvent::Exit = event {
                // The one place everything is stopped: games, servers and the
                // pack host. Every exit path arrives here, and only here.
                tray::teardown(app);
                // So that a copy which died without a word can be told apart
                // from one that was closed.
                ownlog::record("closed");
            }
        });
}

#[cfg(all(test, feature = "desktop"))]
mod tests {
    use super::*;
    use tauri::scope::fs::Pattern;

    /// Whether the window could load this file. More willing than Tauri, which
    /// also stops `*` at a separator, so a refusal here is a refusal there.
    fn served(paths: &Paths, file: std::path::PathBuf) -> bool {
        picture_scope(paths)
            .allowed_paths()
            .iter()
            .any(|glob| Pattern::new(&glob.to_string_lossy()).unwrap().matches_path(&file))
    }

    #[test]
    fn the_window_can_load_pictures_and_no_secret() {
        // The brackets are a real folder name and a character class at once.
        for root in ["/home/me/.local/share/geode", "/mnt/games [old]/geode"] {
            let paths = Paths { root: root.into() };

            for picture in [
                paths.instance_media("survival").join("icon.png"),
                paths.server_media("smp").join("banner.webp"),
            ] {
                assert!(served(&paths, picture.clone()), "{} is not shown", picture.display());
            }

            for secret in [
                paths.accounts_file(),
                paths.hosts_file(),
                paths.config_file(),
                paths.share_dir().join("key.pem"),
                paths.manage_file(),
                paths.instance("survival").join("instance.json"),
                paths.server("smp").join("share.json"),
                paths.server("smp").join("run").join("server.properties"),
            ] {
                assert!(!served(&paths, secret.clone()), "{} is served", secret.display());
            }
        }
    }
}
