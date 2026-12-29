//! The desktop app's end of [`crate::events`], and the one question its window
//! may not answer.
//!
//! One adapter, in the only part of the crate that is allowed to know a window
//! exists. It is also where everything is passed on to the owner's other devices
//! ([`crate::manage`]), because every event in the app comes through here. Everything else takes an `EventSink` and does not care whether the
//! other end is a webview, a WebSocket, or nothing at all.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

use tauri::{AppHandle, Emitter, Manager};
#[cfg(not(target_os = "macos"))]
use tauri_plugin_dialog::{DialogExt, FilePath};
use tauri_plugin_dialog::{MessageDialogButtons, MessageDialogKind};
use tokio::sync::oneshot;

use crate::error::{Error, Result};
use crate::events::{EventSink, Events, FileWindow};
use crate::state::AppState;
use crate::tray;

/// Whether a window is up that a game asked for, of which there is never a second.
/// Not `tray::DIALOG_UP`: a mod asks for these, and must not be what keeps
/// somebody from Geode's own.
static PICKING: AtomicBool = AtomicBool::new(false);

pub struct Desktop(AppHandle);

impl Events for Desktop {
    /// To the window, and to whichever of the owner's devices are watching.
    fn emit(&self, topic: &str, payload: serde_json::Value) {
        if let Some(state) = self.0.try_state::<AppState>() {
            state.manage.console.pass_on(topic, &payload);
        }
        // A failed emit means the window has gone. Nothing upstream can act on
        // that, and a job in flight should finish rather than unwind.
        let _ = self.0.emit(topic, payload);
    }

    fn at_a_screen(&self) -> bool {
        true
    }

    /// With no window of ours behind it, because the one it is asked from is a
    /// game's, and Geode's own may well be hidden.
    fn pick(&self, window: FileWindow, picked: oneshot::Sender<Vec<PathBuf>>) {
        if PICKING.swap(true, Ordering::SeqCst) {
            return;
        }
        #[cfg(not(target_os = "macos"))]
        let dialog = self.0.dialog().file();
        // The plugin hangs its window on Geode's own there, behind the game.
        #[cfg(target_os = "macos")]
        let dialog = rfd::FileDialog::new();
        let mut dialog = dialog.set_title(window.title);
        if let Some(folder) = window.folder {
            dialog = dialog.set_directory(folder);
        }
        if let Some(name) = window.name {
            dialog = dialog.set_file_name(name);
        }
        if !window.kinds.is_empty() {
            let kinds: Vec<_> = window.kinds.iter().map(String::as_str).collect();
            dialog = dialog.add_filter(window.label, &kinds);
        }
        let done = move |files: Vec<PathBuf>| {
            PICKING.store(false, Ordering::SeqCst);
            let _ = picked.send(files);
        };
        #[cfg(target_os = "macos")]
        std::thread::spawn(move || {
            use objc2_app_kit::{NSApplicationActivationOptions, NSWorkspace};
            let game = NSWorkspace::sharedWorkspace().frontmostApplication();
            done(match (window.save, window.many) {
                (true, _) => dialog.save_file().into_iter().collect(),
                (false, true) => dialog.pick_files().unwrap_or_default(),
                (false, false) => dialog.pick_file().into_iter().collect(),
            });
            // A Mac leaves Geode in front otherwise.
            game.map(|game| game.activateWithOptions(NSApplicationActivationOptions::empty()));
        });
        #[cfg(not(target_os = "macos"))]
        {
            let path = |file: FilePath| file.into_path().ok();
            #[cfg(windows)]
            may_come_to_the_front();
            match (window.save, window.many) {
                (true, _) => {
                    dialog.save_file(move |file| done(file.and_then(path).into_iter().collect()));
                }
                (false, true) => dialog.pick_files(move |files| {
                    done(files.into_iter().flatten().filter_map(path).collect());
                }),
                (false, false) => {
                    dialog.pick_file(move |file| done(file.and_then(path).into_iter().collect()));
                }
            }
        }
    }

    /// The answer to Enter and to Space is no, because a game had the keyboard
    /// until now, and somebody may still be pressing its keys. The plugin can do
    /// that on Linux only. `launch/files.rs` says in the text which button is no.
    fn ask(&self, title: &str, text: &str, question: bool, said: oneshot::Sender<bool>) {
        if PICKING.swap(true, Ordering::SeqCst) {
            return;
        }
        let done = move |yes| {
            PICKING.store(false, Ordering::SeqCst);
            let _ = said.send(yes);
        };
        #[cfg(target_os = "linux")]
        {
            // As in `ask_to`.
            let buttons = if question { MessageDialogButtons::YesNo } else { MessageDialogButtons::Ok };
            self.0.dialog().message(tray::as_it_is(text)).title(title).buttons(buttons).show(done);
        }
        #[cfg(target_os = "macos")]
        {
            // The first of them is the one that Enter presses.
            let yes = "Give a copy";
            let buttons = if question {
                rfd::MessageButtons::OkCancelCustom("Cancel".into(), yes.into())
            } else {
                rfd::MessageButtons::Ok
            };
            let dialog = rfd::AsyncMessageDialog::new().set_title(title).set_description(text).set_buttons(buttons);
            let said = dialog.show();
            tauri::async_runtime::spawn(async move {
                done(said.await == rfd::MessageDialogResult::Custom(yes.into()));
            });
        }
        #[cfg(windows)]
        {
            use windows_sys::Win32::UI::WindowsAndMessaging::{
                MessageBoxW, IDOK, MB_DEFBUTTON2, MB_ICONINFORMATION, MB_OK, MB_OKCANCEL, MB_SETFOREGROUND,
            };
            may_come_to_the_front();
            // Not Yes and No, which Escape does not close and a Y answers.
            let buttons = if question { MB_OKCANCEL | MB_DEFBUTTON2 } else { MB_OK };
            let how = buttons | MB_ICONINFORMATION | MB_SETFOREGROUND;
            let [title, text] = [title, text].map(|it| it.encode_utf16().chain([0]).collect::<Vec<_>>());
            std::thread::spawn(move || {
                // SAFETY: two strings that end in a NUL, and no window behind it.
                let said = unsafe { MessageBoxW(std::ptr::null_mut(), text.as_ptr(), title.as_ptr(), how) };
                done(said == IDOK);
            });
        }
    }
}

/// Windows opens a window behind the others for a program that is not in front,
/// and in front is the game that asked for this one. It makes an exception for
/// whoever had the last input, which can be one that does nothing.
#[cfg(windows)]
fn may_come_to_the_front() {
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::{SendInput, INPUT, INPUT_MOUSE};
    // SAFETY: a mouse that neither moves nor clicks, which is all zeroes.
    unsafe {
        let nothing = INPUT { r#type: INPUT_MOUSE, ..std::mem::zeroed() };
        SendInput(1, &nothing, std::mem::size_of::<INPUT>() as i32);
    }
}

/// Wrap an app handle so the library can report to it.
pub fn sink(app: AppHandle) -> EventSink {
    Arc::new(Desktop(app))
}

/// Ask whether to save what `about` describes, and return only for a yes.
pub async fn ask(app: &AppHandle, about: String) -> Result<()> {
    let kept = " What you changed is still on this screen.";
    ask_to(app, "Save these settings?", about, "saved", kept).await
}

/// Ask `title`, and return only for a yes. Any other answer is an error that
/// says nothing was `done`, with `kept` after it.
///
/// A dialog of the system's own, because the window shows text from strangers
/// and must not be able to say yes for the person looking at it. It can start
/// a save and so bring this up, but the answer never passes through it. One at
/// a time, so it cannot bury somebody in them either.
///
/// Yes and No rather than two labels of our own: on Linux that is what puts No
/// first, so an Enter meant for the window says no.
pub async fn ask_to(
    app: &AppHandle,
    title: &str,
    about: String,
    done: &str,
    kept: &str,
) -> Result<()> {
    if !tray::claim_the_dialog(app) {
        return Err(Error::msg(format!(
            "Geode is already asking you something, so nothing was {done}. Answer that first."
        )));
    }
    let (answer, answered) = tokio::sync::oneshot::channel();
    tray::dialog(
        app,
        title,
        format!("{about}\n\nIf you did not just ask for this, say no."),
    )
    .kind(MessageDialogKind::Warning)
    .buttons(MessageDialogButtons::YesNo)
    .show(move |yes| {
        let _ = answer.send(yes);
    });
    // A dialog that could not be shown drops `answer` with nothing sent.
    let answered = answered.await;
    tray::DIALOG_UP.store(false, Ordering::SeqCst);
    match answered {
        Ok(true) => Ok(()),
        Ok(false) => Err(Error::msg(format!("You said no, so nothing was {done}.{kept}"))),
        Err(_) => Err(Error::msg(format!(
            "Geode could not ask you about this, so nothing was {done}.{kept}"
        ))),
    }
}

#[cfg(test)]
mod tests {
    /// The app's identifier is the installed app's identity, not a URL, and
    /// moving it is a decision rather than a rename.
    ///
    /// It keys the single-instance lock on all three platforms, the webview's
    /// profile directory, the description Windows stores for the `geode://`
    /// registration, the NSIS manufacturer key that remembers where the last
    /// install went, and on macOS the `CFBundleIdentifier` — which is the
    /// LaunchServices identity carrying `CFBundleURLTypes`, and what signing
    /// and notarization are keyed to. Its second segment is also the publisher:
    /// `bundle.publisher` is unset, so tauri takes `cody-cline` from here for
    /// the Win32 `CompanyName` on both exes, the Apps & Features publisher and
    /// the `.deb` maintainer.
    ///
    /// What it does *not* key is Geode's own data. `paths.rs` roots instances,
    /// servers and `accounts.json` at `GEODE_HOME`, else `dirs::data_dir()`
    /// joined with a literal `geode`, and nothing in this crate reads the
    /// identifier or a Tauri app-directory helper — which is the whole reason
    /// this was cheap to move when the owner's GitHub account was renamed from
    /// `littlesquirt1` to `cody-cline`. The other half of why it was cheap is
    /// timing: it moved while the only install in existence was the owner's
    /// own. After a release the same move costs every install an abandoned
    /// webview profile, a forgotten install directory, and a fresh macOS app
    /// identity that re-registers the `geode://` handler as a different
    /// application. So this test is not here to forbid the next move, only to
    /// make it a decision and not a grep.
    #[test]
    fn the_app_identifier_moves_only_on_purpose() {
        let config: serde_json::Value =
            serde_json::from_str(include_str!("../tauri.conf.json"))
                .expect("tauri.conf.json is not valid JSON");
        assert_eq!(
            config["identifier"], "dev.cody-cline.geode",
            "the identifier is the installed app's identity: moving it \
             abandons each existing install's webview profile and, on macOS, \
             its registered app identity"
        );
    }

    /// The window can pick a file and nothing else. The dialog plugin's own
    /// message command would let it put up a copy of what [`super::ask`] shows,
    /// and `dialog:default` brings that along.
    #[test]
    fn the_window_cannot_open_a_message_dialog() {
        let capability = include_str!("../capabilities/default.json");
        let granted: Vec<&str> = capability
            .split('"')
            .filter(|word| word.starts_with("dialog:"))
            .collect();
        assert_eq!(granted, ["dialog:allow-open", "dialog:allow-save"]);
    }

    /// `opener:allow-open-url` grants the command and nothing more. The
    /// plugin decides each URL with `self.allowed.iter().any(..)`, which is
    /// `false` for an empty list, so the bare permission refuses every URL
    /// with `ForbiddenUrl` — and the frontend calls `openUrl` without
    /// awaiting it, so nothing is logged and nothing is shown. Every external
    /// link in the app did nothing at all, and the only way to find out was
    /// to click one.
    #[test]
    fn opening_a_url_is_granted_a_scope_and_not_only_the_command() {
        let capability: serde_json::Value =
            serde_json::from_str(include_str!("../capabilities/default.json"))
                .expect("capabilities/default.json is not valid JSON");

        let granted = capability["permissions"]
            .as_array()
            .expect("the capability grants no permissions at all");

        let open_url = granted
            .iter()
            .find(|p| p["identifier"] == "opener:allow-open-url")
            .expect(
                "opener:allow-open-url is granted as a bare string, which carries \
                 no scope — every openUrl call is refused and no link works",
            );

        let urls: Vec<&str> = open_url["allow"]
            .as_array()
            .map(|entries| entries.iter().filter_map(|e| e["url"].as_str()).collect())
            .unwrap_or_default();

        assert!(
            !urls.is_empty(),
            "opener:allow-open-url has no url in its allow list, so the scope \
             refuses everything just as a missing scope does"
        );
        // Naming the scheme is the point: it is what keeps `file://`,
        // `javascript:` and cleartext `http://` out of a browser launch.
        assert!(
            urls.iter().all(|u| u.starts_with("https://")),
            "a scope entry allows more than https, so a crafted url could \
             reach the browser as a local file or a script: {urls:?}"
        );
    }
}
