//! Geode on a phone: it looks after the servers on a computer with Geode, and
//! runs nothing itself.
//!
//! All of the work is in `geode_lib::manage::client`, which the desktop app
//! does the same with, and the screens are the ones in `../../src/manage`. What
//! is here is the commands they ask for by name, and the camera's half of
//! reading the picture a computer pairs with.

use std::sync::Arc;

use base64::Engine;
use geode_lib::error::{Error, Result};
use geode_lib::events::Events;
use geode_lib::manage::client::{ComputerView, Computers};
use geode_lib::paths::Paths;
use serde_json::Value;
use tauri::{AppHandle, Emitter, Manager, State};

/// What the library reports, on its way to the screen.
struct Window(AppHandle);

impl Events for Window {
    fn emit(&self, topic: &str, payload: Value) {
        let _ = self.0.emit(topic, payload);
    }
}

#[tauri::command]
async fn list_computers(computers: State<'_, Computers>) -> Result<Vec<ComputerView>> {
    computers.list().await
}

#[tauri::command]
async fn add_computer(
    computers: State<'_, Computers>,
    link: String,
    password: String,
    name: String,
) -> Result<ComputerView> {
    computers.add(&link, &password, &name).await
}

#[tauri::command]
async fn forget_computer(computers: State<'_, Computers>, id: String) -> Result<()> {
    computers.forget(&id).await
}

#[tauri::command]
async fn ask_computer(
    computers: State<'_, Computers>,
    id: String,
    method: String,
    path: String,
    body: Option<Value>,
) -> Result<Value> {
    computers.ask(&id, &method, &path, body).await
}

// These two in the order they were asked for, so not `async`.
#[tauri::command]
fn open_computer_console(computers: State<'_, Computers>, id: String, server_id: String) -> Result<()> {
    computers.open_console(&id, &server_id)
}

#[tauri::command]
fn close_computer_console(computers: State<'_, Computers>, id: String, server_id: String) {
    computers.close_console(&id, &server_id);
}

/// What the picture in front of the camera says, or nothing while there is none
/// to read. `grey` is one byte for each dot, in base64.
#[tauri::command(async)]
fn read_picture(grey: String, width: usize) -> Result<Option<String>> {
    let grey = base64::engine::general_purpose::STANDARD
        .decode(grey)
        .map_err(|_| Error::msg("the camera's picture did not arrive whole"))?;
    Ok(text_in(&grey, width))
}

fn text_in(grey: &[u8], width: usize) -> Option<String> {
    let height = grey.len().checked_div(width)?;
    let mut picture =
        rqrr::PreparedImage::prepare_from_greyscale(width, height, |x, y| grey[y * width + x]);
    picture.detect_grids().iter().find_map(|grid| Some(grid.decode().ok()?.1))
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    tauri::Builder::default()
        .plugin(tauri_plugin_deep_link::init())
        .setup(|app| {
            // The app's own folder, which no other app can read.
            let paths = Paths { root: app.path().app_data_dir()? };
            app.manage(Computers::new(paths, Some(Arc::new(Window(app.handle().clone())))));
            Ok(())
        })
        .invoke_handler(tauri::generate_handler![
            list_computers,
            add_computer,
            forget_computer,
            ask_computer,
            open_computer_console,
            close_computer_console,
            read_picture,
        ])
        .run(tauri::generate_context!())
        .expect("the phone starts its one window");
}
