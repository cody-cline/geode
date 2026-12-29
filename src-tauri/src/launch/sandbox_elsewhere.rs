//! The game in its sandbox on Windows and macOS.
//!
//! It gets what it gets on Linux: this instance's folder to change, a home of
//! its own, what every instance shares to read, the screen, sound, and the
//! internet. How each system keeps it to that is in [`crate::sandbox`]. What it
//! asks of the computer around it goes through `Outside` in `agent/`.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::process::Command;
use tokio::task::JoinSet;

use super::boxed::{BETWEEN_ASKS, UNPACKS};
use super::files::Outside;
use super::{split_words, LaunchPlan};
use crate::error::{Context, Error, Result};
use crate::events::EventSink;
use crate::instance::content::ContentKind;
use crate::instance::Instance;
use crate::paths::Paths;
use crate::sandbox::Reach;

/// What runs beside a game for as long as it does. Dropping it stops them.
pub type Beside = JoinSet<()>;

/// The game, set up to run with nothing but this instance to reach, and what
/// has to go on beside it. `say` puts a line in the game's log, also later on.
/// When it may not have the microphone, `Outside` is what refuses it and says so.
pub async fn command(
    paths: &Paths,
    instance: &Instance,
    plan: &LaunchPlan,
    window: &EventSink,
    say: impl Fn(String, &str) + Clone + Send + Sync + 'static,
) -> Result<(Command, Beside)> {
    // It would have to be let in there with the game, and nobody can say what
    // it needs. Leaving it out would be a launch that is not what was asked for.
    if !split_words(instance.overrides.wrapper_command.as_deref().unwrap_or_default()).is_empty() {
        return Err(Error::msg(
            "Clear this instance's wrapper command, or turn its sandbox off. Geode cannot use \
             both on this system.",
        ));
    }
    let home = paths.instance_home(&instance.id);
    let natives = paths.root.join("natives");
    for dir in [&home, &natives] {
        tokio::fs::create_dir_all(dir).await?;
    }
    let own_assets = assets(paths, &paths.instance(&instance.id).join("assets")).await?;
    let asks = paths.instance(&instance.id).join("asks");
    tokio::fs::write(&asks, "").await?;
    let outside = Outside::new(paths, &instance.id, &plan.game_dir, window)?;
    let may_record = instance.overrides.may_record();
    let asked = if may_record { "playing" } else { "playing,unheard" };
    let (agent, playing) = crate::server::probe::boxed_arg(paths, asked).await?;

    let mut reach = Reach::default()
        .write(&plan.game_dir)
        .write(&home)
        .write(own_assets.join("skins"))
        .write(&asks)
        .read(&own_assets)
        .read(outside.picked())
        .read(paths.libraries())
        .read(paths.versions())
        .read(paths.assets())
        .read(natives)
        .read(agent)
        // As on Linux: the jars stay what they are, and the folder open.
        .fixed_jars(plan.game_dir.join(ContentKind::Mod.folder()))
        .through_links(&plan.game_dir, &paths.root, "the game", |line| say(line, "INFO"))?
        .plays();
    #[cfg(target_os = "macos")]
    if may_record {
        reach = reach.records();
    }
    for (name, value) in &instance.overrides.env {
        reach = reach.told(name, value);
    }
    // Of the ways SDL has to find a controller on Windows, only the newest works
    // in a container, and it is off unless somebody asks. The older one would
    // take some of them for itself and then not hear from them.
    #[cfg(windows)]
    for (name, value) in [("SDL_JOYSTICK_WGI", "1"), ("SDL_XINPUT_ENABLED", "0")] {
        let set = |theirs: &String| theirs.eq_ignore_ascii_case(name);
        if std::env::var_os(name).is_none() && !instance.overrides.env.keys().any(set) {
            reach = reach.told(name, value);
        }
    }
    let mut beside = Beside::new();
    #[cfg(target_os = "macos")]
    let discord = super::discord::Listener::at(&crate::sandbox::temporary(&reach).join("discord-ipc-0"));
    #[cfg(windows)]
    let listener = |reach| Ok::<_, Error>(super::discord::Listener::open(&crate::sandbox::who(reach)?)?);
    #[cfg(windows)]
    let discord = listener(&reach);
    #[cfg(windows)]
    if let Ok(pads) = listener(&reach) {
        reach = reach.told("GEODE_PADS", &pads.start);
        beside.spawn(super::pads::hand_in(pads));
    }
    #[cfg(any(target_os = "macos", windows))]
    if let Ok(discord) = discord {
        #[cfg(windows)]
        {
            reach = reach.told("GEODE_DISCORD", &discord.start);
        }
        beside.spawn(super::discord::stand_in(discord));
    }
    reach = reach.told("GEODE_OPEN", &asks);
    if cfg!(unix) {
        reach = reach.told("HOME", &home);
    }

    let mut command = crate::sandbox::java(paths, &plan.java, Some(reach)).await?;
    // Java asks the system where home is and not the environment.
    let mut own_home = OsString::from("-Duser.home=");
    own_home.push(&home);
    command.arg(playing).arg(own_home).current_dir(&plan.game_dir);
    // Where some mods keep what is for every instance, or look for it.
    #[cfg(windows)]
    {
        let own = home.join("AppData").join("Roaming");
        tokio::fs::create_dir_all(&own).await?;
        command.env("APPDATA", own);
    }
    let shared = paths.assets();
    // Without these a library is unpacked in the folder for temporary files,
    // which in there is the game's own.
    for arg in plan.args.iter().filter(|arg| !UNPACKS.iter().any(|name| arg.starts_with(name))) {
        match Path::new(arg) == shared {
            true => command.arg(&own_assets),
            false => command.arg(arg),
        };
    }
    beside.spawn(open_what_it_asks(asks, outside, open, say));
    Ok((command, beside))
}

/// The assets, at `own`: links to what every instance reads, and beside them a
/// folder for the skins that the game downloads, which it wants in there.
async fn assets(paths: &Paths, own: &Path) -> Result<PathBuf> {
    tokio::fs::create_dir_all(own.join("skins")).await?;
    for (name, shared) in [("indexes", paths.asset_indexes()), ("objects", paths.asset_objects())] {
        tokio::fs::create_dir_all(&shared).await?;
        let link = own.join(name);
        let leads = |link: &Path| std::fs::canonicalize(link).ok();
        if leads(&link).is_some_and(|at| Some(at) == leads(&shared)) {
            continue;
        }
        // One from before Geode's own folder was moved.
        #[cfg(windows)]
        let _ = tokio::fs::remove_dir(&link).await;
        #[cfg(unix)]
        let _ = tokio::fs::remove_file(&link).await;
        link_folder(&shared, &link).await.ctx(format!("linking to {}", shared.display()))?;
    }
    Ok(own.to_path_buf())
}

#[cfg(unix)]
async fn link_folder(to: &Path, at: &Path) -> std::io::Result<()> {
    tokio::fs::symlink(to, at).await
}

/// A junction, which is the kind of link anybody can make on Windows. The two
/// paths are handed over beside the command, where nothing in them can be read
/// as a part of it.
#[cfg(windows)]
async fn link_folder(to: &Path, at: &Path) -> std::io::Result<()> {
    let mut command = Command::new(r"C:\Windows\System32\cmd.exe");
    crate::childenv::keep_geodes_own_out(&mut command);
    let out = command
        .raw_arg(r#"/d /v:on /c mklink /J "!GEODE_AT!" "!GEODE_TO!""#)
        .env("GEODE_AT", at)
        .env("GEODE_TO", to)
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .output()
        .await?;
    match out.status.success() {
        true => Ok(()),
        false => Err(std::io::Error::other(String::from_utf8_lossy(&out.stderr).trim().to_string())),
    }
}

/// Hand what a game writes to `asks` to `open`, for as long as it asks.
async fn open_what_it_asks(
    asks: PathBuf,
    mut outside: Outside,
    open: impl Fn(OsString),
    say: impl Fn(String, &str) + Clone + Send + 'static,
) {
    loop {
        tokio::time::sleep(Duration::from_millis(250)).await;
        // Something else in its place is nothing this has any business with.
        if !tokio::fs::symlink_metadata(&asks).await.is_ok_and(|it| it.is_file() && it.len() > 0) {
            continue;
        }
        let Ok(asked) = read_some(&asks).await else { continue };
        // A line that has no end yet is one that is still being written.
        let Some((line, _)) = asked.split_once('\n') else { continue };
        #[cfg(windows)]
        if let Some(size) = super::picture::size(line) {
            let Ok(Some(picture)) = super::picture::read(&asks, line, size).await else { continue };
            let _ = tokio::fs::write(&asks, "").await;
            let left = tokio::task::spawn_blocking(move || super::picture::leave(&picture)).await;
            if let Ok(Err(why)) = left {
                crate::ownlog::say(format!("A picture that the game copied was lost: {why}"));
            }
            continue;
        }
        let _ = tokio::fs::write(&asks, "").await;
        if let Some(what) = outside.answer(line, &say).await {
            open(what);
        }
        tokio::time::sleep(BETWEEN_ASKS).await;
    }
}

/// As much of `file` as an address could be long.
async fn read_some(file: &Path) -> std::io::Result<String> {
    use tokio::io::AsyncReadExt;
    let mut some = Vec::new();
    tokio::fs::File::open(file).await?.take(4096).read_to_end(&mut some).await?;
    Ok(String::from_utf8_lossy(&some).into_owned())
}

/// Open a page or a folder the way the system does for anything else.
#[cfg(target_os = "macos")]
fn open(what: OsString) {
    let mut command = Command::new("/usr/bin/open");
    crate::childenv::keep_geodes_own_out(&mut command);
    let _ = command.arg(what).spawn();
}

#[cfg(windows)]
fn open(what: OsString) {
    use std::os::windows::ffi::OsStrExt;
    use windows_sys::Win32::UI::{Shell::ShellExecuteW, WindowsAndMessaging::SW_SHOWNORMAL};
    let what: Vec<u16> = what.encode_wide().chain([0]).collect();
    // It can wait for the program it starts to answer.
    tokio::task::spawn_blocking(move || {
        let (nobody, none) = (std::ptr::null_mut(), std::ptr::null());
        // SAFETY: a string that ends in a NUL, and nothing for the rest.
        unsafe { ShellExecuteW(nobody, none, what.as_ptr(), none, none, SW_SHOWNORMAL) };
    });
}

/// Nothing asks on any other system, because no game starts there: see
/// [`crate::sandbox::unavailable`].
#[cfg(not(any(target_os = "macos", windows)))]
fn open(_: OsString) {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Scratch;

    fn nobody() -> EventSink {
        std::sync::Arc::new(crate::events::Recorder::default())
    }

    /// Through the file a game has, with something else in the place of what
    /// opens it.
    #[tokio::test]
    async fn a_game_asks_through_its_file() {
        let scratch = Scratch::new("game-asks");
        let game_dir = scratch.paths.game_dir("own");
        std::fs::create_dir_all(&game_dir).unwrap();
        let asks = scratch.paths.instance("own").join("asks");
        std::fs::write(&asks, "").unwrap();
        let (opened, mut seen) = tokio::sync::mpsc::unbounded_channel();
        let outside = Outside::new(&scratch.paths, "own", &game_dir, &nobody()).unwrap();
        let beside = tokio::spawn(open_what_it_asks(asks.clone(), outside, move |what| {
            opened.send(what).unwrap();
        }, |_, _| {}));

        for (asked, answer) in [
            ("https://example.com/?a=b&c\n", "https://example.com/?a=b&c".into()),
            // Nothing comes of this one, and the next is answered all the same.
            ("file:///etc/passwd\n", OsString::new()),
            ("\n", crate::launch::boxed::may_open("", &game_dir).unwrap()),
        ] {
            std::fs::write(&asks, asked).unwrap();
            let next = tokio::time::timeout(Duration::from_secs(4), seen.recv()).await;
            assert_eq!(next.ok().flatten().unwrap_or_default(), answer, "{asked}");
            assert_eq!(std::fs::read_to_string(&asks).unwrap(), "", "{asked}");
        }
        beside.abort();
    }

    /// On a Mac the switch is all that decides whether a game can ask macOS for
    /// the microphone, and a server cannot whatever is asked for.
    #[cfg(target_os = "macos")]
    #[tokio::test]
    async fn only_a_game_with_its_microphone_on_can_ask_macos_about_it() {
        let scratch = Scratch::new("game-microphone");
        let paths = &scratch.paths;
        let asks = |command: &Command| {
            let rules = format!("{:?}", command.as_std());
            let (hears, asks) = (rules.contains("device-microphone"), rules.contains("com.apple.tccd"));
            assert_eq!(hears, asks, "{rules}");
            asks
        };
        let java = PathBuf::from("/usr/bin/true");
        for (switch, may) in [(None, true), (Some(true), true), (Some(false), false)] {
            let mut instance = Instance::new(
                "own".into(),
                "1.21.1".into(),
                crate::meta::Loader::Vanilla,
                String::new(),
            );
            instance.overrides.allow_microphone = switch;
            let game_dir = paths.game_dir(&instance.id);
            std::fs::create_dir_all(&game_dir).unwrap();
            let plan = LaunchPlan { java: java.clone(), args: Vec::new(), game_dir };
            let (command, _beside) = command(paths, &instance, &plan, &nobody(), |_, _| {}).await.unwrap();
            assert_eq!(asks(&command), may, "{switch:?}");
        }
        for server in [Reach::default(), Reach::default().records()] {
            assert!(!asks(&crate::sandbox::java(paths, &java, Some(server)).await.unwrap()));
        }
    }

    /// The links are there on the first launch and the next, and lead to where
    /// the shared ones are now.
    #[tokio::test]
    async fn the_assets_are_the_shared_ones_with_skins_of_its_own() {
        let scratch = Scratch::new("game assets & 100%");
        let paths = &scratch.paths;
        let own = paths.instance("own").join("assets");
        std::fs::create_dir_all(paths.asset_objects().join("ab")).unwrap();
        std::fs::write(paths.asset_objects().join("ab/abc"), "sound").unwrap();
        for _ in 0..2 {
            assets(paths, &own).await.unwrap();
            assert_eq!(std::fs::read_to_string(own.join("objects/ab/abc")).unwrap(), "sound");
        }
        std::fs::write(own.join("skins/one"), "skin").unwrap();
        assert!(!paths.assets().join("skins").exists());
        assert!(std::fs::read_link(own.join("indexes")).is_ok());

        let elsewhere = Paths { root: scratch.paths.root.join("moved") };
        std::fs::create_dir_all(elsewhere.asset_objects()).unwrap();
        std::fs::write(elsewhere.asset_objects().join("new"), "new").unwrap();
        assets(&elsewhere, &own).await.unwrap();
        assert_eq!(std::fs::read_to_string(own.join("objects/new")).unwrap(), "new");
        assert_eq!(std::fs::read_to_string(paths.asset_objects().join("ab/abc")).unwrap(), "sound");
    }
}
