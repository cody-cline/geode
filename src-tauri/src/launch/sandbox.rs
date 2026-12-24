//! What a game can reach while somebody is playing it.
//!
//! Every mod is a program by a stranger, and so is a server that found a hole
//! in the game. In here either has this one instance: its `.minecraft` to
//! change, what the game is made of to read, and a home folder of its own. The
//! screen, the sound, the controllers and the network are there because a game
//! is made of them. Nothing else of the person playing is: not their files, not
//! their accounts, not their other instances.
//!
//! What that leaves open is written down where somebody would look for it, in
//! `docs/architecture.md`. The main one is X11, where any program can watch
//! the others.

use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Stdio;

use tokio::io::AsyncReadExt;
use tokio::net::unix::pipe;
use tokio::process::Command;
use tokio::task::JoinSet;

use super::{split_words, LaunchPlan};
use crate::error::{Context, Error, Result};
use crate::instance::content::ContentKind;
use crate::instance::Instance;
use crate::paths::Paths;
use crate::sandbox::{is_java, Reach};

/// What runs beside a game for as long as it does. Dropping it stops them.
pub type Beside = JoinSet<()>;

/// What a graphics driver reads to find the card, and what sound and graphics
/// have for settings.
const SYSTEM: [&str; 18] = [
    "/sys/bus/pci",
    "/sys/class/drm",
    "/sys/class/input",
    "/sys/dev/char",
    "/sys/devices",
    "/sys/module/nvidia",
    "/sys/module/nvidia_drm",
    "/sys/module/nvidia_modeset",
    "/run/opengl-driver",
    "/etc/alsa",
    "/etc/asound.conf",
    "/etc/drirc",
    "/etc/egl",
    "/etc/glvnd",
    "/etc/nvidia",
    "/etc/openal",
    "/etc/os-release",
    "/etc/vulkan",
];

/// What a game is told about this computer. The rest of what Geode was started
/// with can be anything, and for some people it is passwords.
const TOLD: [&str; 19] = [
    "DESKTOP_SESSION",
    "DISPLAY",
    "DRI_PRIME",
    "JAVA_TOOL_OPTIONS",
    "JDK_JAVA_OPTIONS",
    "LANG",
    "LANGUAGE",
    "LD_LIBRARY_PATH",
    "LD_PRELOAD",
    "LOGNAME",
    "PATH",
    "TZ",
    "USER",
    "WAYLAND_DISPLAY",
    "XDG_CURRENT_DESKTOP",
    "XDG_RUNTIME_DIR",
    "XDG_SESSION_TYPE",
    "XMODIFIERS",
    "vblank_mode",
];

/// And every name that starts like one of these: the language, the graphics
/// drivers, the sound, the window, and MangoHud.
const TOLD_IF_IT_STARTS: [&str; 26] = [
    "ALSOFT_", "AMD_", "DRIRC", "EGL_", "GALLIUM_", "GBM_", "GLFW_", "INTEL_", "LC_", "LIBGL_",
    "MANGOHUD", "MESA_", "NOUVEAU_", "NVIDIA_", "NV_", "PULSE_", "RADV_", "SDL_", "VK_", "XCURSOR_",
    "ZINK_", "_JAVA_", "__EGL_", "__GL", "__NV_", "__VK_",
];

fn is_told(name: &OsStr) -> bool {
    name.to_str().is_some_and(|name| {
        TOLD.contains(&name) || TOLD_IF_IT_STARTS.iter().any(|start| name.starts_with(start))
    })
}

/// The game, set up to run with nothing but this instance to reach, and what
/// has to go on beside it. `microphone_refused` is called the first time it
/// asks for the microphone, if it may not have it.
pub async fn command(
    paths: &Paths,
    instance: &Instance,
    plan: &LaunchPlan,
    say: impl Fn(String, &str),
    microphone_refused: impl Fn() + Send + Sync + 'static,
) -> Result<(Command, Beside)> {
    let home = paths.instance_home(&instance.id);
    let natives = paths.root.join("natives");
    for dir in [&home, &natives] {
        tokio::fs::create_dir_all(dir).await?;
    }
    // Where the game keeps the skins it has downloaded, in the middle of what
    // every instance reads. Somewhere to put them has to be there already.
    let told = plan.args.iter().skip_while(|arg| *arg != "--assetsDir").nth(1);
    let skins = told.map_or_else(|| paths.assets(), PathBuf::from).join("skins");
    if skins.starts_with(paths.assets()) {
        tokio::fs::create_dir_all(&skins).await?;
    }

    // What Geode was started with, and never what the instance sets, because
    // a pack can bring that: one naming the message bus as its screen would
    // be given it.
    let env = |name: &str| std::env::var_os(name).filter(|value| !value.is_empty());
    // The few where the instance can choose, because it chooses nothing it
    // could not have had.
    let chosen = |name: &str| {
        instance.overrides.env.get(name).map(OsString::from).or_else(|| env(name))
    };
    let your_home = dirs::home_dir().unwrap_or_default();

    let java = std::fs::canonicalize(&plan.java)
        .ctx(format!("looking for the Java at {}", plan.java.display()))?;
    let java_home = java.parent().and_then(Path::parent).filter(|dir| is_java(dir));
    let mut reach = Reach::default()
        .read(java_home.unwrap_or(&java))
        .read(paths.libraries())
        .read(paths.versions())
        .read(paths.assets())
        .read(natives)
        .read(paths.tools())
        .write(&home)
        .write(&plan.game_dir)
        // One mod cannot rewrite the others, or itself. The folder stays open,
        // because mods keep caches in it.
        .fixed_jars(plan.game_dir.join(ContentKind::Mod.folder()))
        .through_links(&plan.game_dir, &paths.root, "the game", |line| say(line, "INFO"))?
        .option([OsStr::new("--chdir"), plan.game_dir.as_os_str()]);
    if skins.is_dir() {
        reach = reach.option([OsStr::new("--tmpfs"), skins.as_os_str()]);
    }
    for path in SYSTEM {
        reach = reach.option(["--ro-bind-try", path, path]);
    }
    for path in devices() {
        reach = reach.option([OsStr::new("--dev-bind"), path.as_os_str(), path.as_os_str()]);
    }

    let mut words = split_words(instance.overrides.wrapper_command.as_deref().unwrap_or_default());
    // GameMode is asked over the message bus, so what asks it is bubblewrap,
    // which is the game as far as anybody outside can see. This is all that
    // the script by that name does.
    let gamemode = words.first().is_some_and(|word| word == "gamemoderun");
    if gamemode {
        words.remove(0);
        reach = reach.option(["--unsetenv", "LD_PRELOAD"]);
    }

    // Set inside and nowhere before: a pack can bring variables with it, and
    // `LD_PRELOAD` is one, which bubblewrap would act on before there is a
    // sandbox.
    for (name, value) in &instance.overrides.env {
        reach = reach.option(["--setenv", name, value]);
    }
    let set = |reach: Reach, name: &str, value: &OsStr| {
        reach.option([OsStr::new("--setenv"), OsStr::new(name), value])
    };
    reach = set(reach, "HOME", home.as_os_str());
    // Or it waits to be told of a controller plugged in later by a system
    // service that it cannot hear, instead of looking in the folder.
    reach = set(reach, "SDL_JOYSTICK_DISABLE_UDEV", "1".as_ref());

    let mut beside = Beside::new();
    let runtime = env("XDG_RUNTIME_DIR").map(PathBuf::from).filter(|dir| dir.is_absolute());
    if let Some(runtime) = &runtime {
        // Its own, with nothing from the real one but what is named below: the
        // message bus is in there, and that starts programs for whoever asks.
        reach = reach
            .option(["--perms", "0700", "--tmpfs"])
            .option([runtime])
            .option(["--perms", "1777", "--dir", "/tmp/.X11-unix"]);
        // Where Discord listens for what is being played.
        for name in ["discord-ipc-0", "app/com.discordapp.Discord/discord-ipc-0"] {
            reach = socket(reach, &runtime.join(name));
        }
        if let Some(screen) = env("WAYLAND_DISPLAY") {
            reach = socket(reach, &runtime.join(screen));
        }
    }
    if let Some(number) = chosen("DISPLAY").as_deref().and_then(x11_number) {
        let inside = unused_x11_number(&std::fs::read_to_string("/proc/net/unix")?);
        let at = |number: u32| format!("/tmp/.X11-unix/X{number}");
        reach = reach.option(["--ro-bind-try", &at(number), &at(inside)]);
        reach = set(reach, "DISPLAY", format!(":{inside}").as_ref());
        let theirs = env("XAUTHORITY").map_or_else(|| your_home.join(".Xauthority"), PathBuf::from);
        if let Ok(theirs) = tokio::fs::read(theirs).await {
            let own = paths.instance(&instance.id).join("screen-key");
            crate::server::write_atomic_private(&own, &x11_keys(&theirs, number)).await?;
            reach = set(reach.read(&own), "XAUTHORITY", own.as_os_str());
        }
    }

    let microphone = instance.overrides.allow_microphone.unwrap_or_default();
    match sound_server(env("PULSE_SERVER"), runtime.as_deref()) {
        Some(server) if server.exists() => {
            // Beside the real one, because a socket's path has to be short.
            let own = server.with_file_name(format!("geode-{}", uuid::Uuid::new_v4().simple()));
            let listener = tokio::net::UnixListener::bind(&own)?;
            reach = socket(reach, &own);
            // One it was given for itself is on another computer, if anywhere.
            if !instance.overrides.env.contains_key("PULSE_SERVER") {
                reach = set(reach, "PULSE_SERVER", &prefixed("unix:", &own));
            }
            let once = std::sync::Once::new();
            let refuse = move || once.call_once(&microphone_refused);
            beside.spawn(async move {
                let _gone_with_the_game = RemoveOnDrop(own);
                super::sound::pass_on(listener, server, (!microphone).then_some(refuse)).await;
            });
        }
        // A sound server on another computer, reached as the game reaches
        // anything else there.
        _ if env("PULSE_SERVER").is_some() => {}
        _ if microphone => reach = reach.option(["--dev-bind-try", "/dev/snd", "/dev/snd"]),
        _ => {
            for path in named("/dev/snd", &[""]).iter().filter(|path| !records(path)) {
                let bind = [OsStr::new("--dev-bind-try"), path.as_os_str(), path.as_os_str()];
                reach = reach.option(bind);
            }
        }
    }

    let asks = paths.instance(&instance.id).join("asks");
    let tools = put_tools(paths).await?;
    let reading = listen(&asks)?;
    reach = set(reach.write(&asks), "GEODE_OPEN", asks.as_os_str());
    beside.spawn(open_what_it_asks(reading, plan.game_dir.clone(), open));
    // Ours first: the program that opens links, and for a Minecraft that asks
    // the desktop's own library instead, what that library looks through.
    let data = env("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    for (name, rest) in [
        ("PATH", chosen("PATH").unwrap_or_else(|| "/usr/bin:/bin".into())),
        ("XDG_DATA_DIRS", data),
        ("XDG_CONFIG_DIRS", "/etc/xdg".into()),
    ] {
        reach = set(reach, name, &[tools.as_os_str(), &rest].join(OsStr::new(":")));
    }

    let mut words = words.into_iter().map(OsString::from);
    let program = match words.next() {
        None => java.clone(),
        Some(word) => {
            let program = find(&word, &chosen("PATH").unwrap_or_default(), &plan.game_dir)
                .ok_or_else(|| {
                    Error::msg(format!(
                        "there is no {} to run the game through",
                        Path::new(&word).display()
                    ))
                })?;
            reach = reach.read(&program);
            program
        }
    };
    let through_java = program != java;
    let hud = your_home.join(".config/MangoHud/MangoHud.conf");
    if hud.is_file() && chosen("MANGOHUD_CONFIGFILE").is_none() {
        reach = set(reach.read(&hud), "MANGOHUD_CONFIGFILE", hud.as_os_str());
    }

    let mut command = crate::sandbox::command(&program, &reach);
    command.args(words);
    if through_java {
        command.arg(&java);
    }
    command
        // Java asks the system where home is and not the environment.
        .arg(prefixed("-Duser.home=", &home))
        .args(plan.args.iter().map(|arg| unpacks_in_its_own(arg)))
        .current_dir(&plan.game_dir)
        .env_clear()
        .envs(std::env::vars_os().filter(|(name, _)| is_told(name)));
    if gamemode {
        let bus = "DBUS_SESSION_BUS_ADDRESS";
        command.env("LD_PRELOAD", "libgamemodeauto.so.0").envs(env(bus).map(|at| (bus, at)));
    }
    crate::childenv::keep_geodes_own_out(&mut command);
    Ok((command, beside))
}

/// Minecraft since 1.19 has the libraries it carries unpacked where every
/// instance of that version would load them from. In here they go where only
/// this game does, and are gone with it.
fn unpacks_in_its_own(arg: &str) -> String {
    let names = [
        "-Djna.tmpdir=",
        "-Dorg.lwjgl.system.SharedLibraryExtractPath=",
        "-Dio.netty.native.workdir=",
    ];
    match names.iter().find(|name| arg.starts_with(**name)) {
        Some(name) => format!("{name}/tmp"),
        None => arg.into(),
    }
}

fn prefixed(front: &str, path: &Path) -> OsString {
    let mut whole = OsString::from(front);
    whole.push(path);
    whole
}

/// Let it use this socket, or this key to one, if it is there.
fn socket(reach: Reach, path: &Path) -> Reach {
    reach.option([OsStr::new("--ro-bind-try"), path.as_os_str(), path.as_os_str()])
}

struct RemoveOnDrop(PathBuf);

impl Drop for RemoveOnDrop {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// `:0`, `:0.0` and `unix:0` are all the first screen of this computer. One
/// with a name in front is another computer's, and has no socket here.
fn x11_number(display: &OsStr) -> Option<u32> {
    let number = display.to_str()?.trim_start_matches("unix").strip_prefix(':')?;
    number.split('.').next()?.parse().ok()
}

/// What to call the screen inside, given every unix socket there is.
///
/// X11 listens twice, at a file and at a name that is in no folder, and
/// [`crate::sandbox`] forbids those names. A program tries the name first, and
/// goes on to the file when nothing is there but not when it is forbidden. So
/// in here the screen is one that nothing out there has the name of.
fn unused_x11_number(sockets: &str) -> u32 {
    let taken = |number| sockets.lines().any(|line| line.ends_with(&format!("/X{number}")));
    (100..).find(|number| !taken(*number)).unwrap_or(100)
}

/// The keys to screen `number` out of an `.Xauthority`, made to fit whatever
/// number it goes by inside. The same file can hold those to other computers.
fn x11_keys(file: &[u8], number: u32) -> Vec<u8> {
    fn take<'a>(rest: &mut &'a [u8], length: usize) -> Option<&'a [u8]> {
        let taken = rest.get(..length)?;
        *rest = &rest[length..];
        Some(taken)
    }
    let mut keys = Vec::new();
    let mut rest = file;
    // What kind of address, then the address, the number, what kind of key and
    // the key, each with how long it is in front.
    while let Some(kind) = take(&mut rest, 2) {
        let mut parts = [&[][..]; 4];
        for part in &mut parts {
            let length = take(&mut rest, 2).map(|two| u16::from_be_bytes([two[0], two[1]]));
            let Some(this) = length.and_then(|length| take(&mut rest, length.into())) else {
                return keys;
            };
            *part = this;
        }
        if parts[1].is_empty() || parts[1] == number.to_string().as_bytes() {
            parts[1] = &[];
            keys.extend(kind);
            for part in parts {
                keys.extend((part.len() as u16).to_be_bytes());
                keys.extend(part);
            }
        }
    }
    keys
}

/// Where the sound server of this computer listens, if that is the one to use.
///
/// Missing it is worse than silence: with nothing to speak through, what
/// Minecraft's narrator speaks with ends the whole game.
fn sound_server(named: Option<OsString>, runtime: Option<&Path>) -> Option<PathBuf> {
    let Some(named) = named else {
        return Some(runtime?.join("pulse/native"));
    };
    let named = named.to_str()?;
    let path = Path::new(named.strip_prefix("unix:").unwrap_or(named));
    path.is_absolute().then(|| path.into())
}

/// Whether this is the half of a sound card that sound comes in at, which is
/// named like `pcmC0D0c`. The other half ends in a `p`.
fn records(device: &Path) -> bool {
    let name = device.file_name().and_then(OsStr::to_str).unwrap_or_default();
    name.starts_with("pcm") && name.ends_with('c')
}

/// What is in `dir` by a name that starts like one of these.
fn named(dir: &str, starts: &[&str]) -> Vec<PathBuf> {
    let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
    all.filter(|entry| {
        let name = entry.file_name();
        starts.iter().any(|start| name.to_string_lossy().starts_with(start))
    })
    .map(|entry| entry.path())
    .collect()
}

/// The graphics card, and the controllers.
fn devices() -> Vec<PathBuf> {
    let mut devices = named("/dev", &["dri", "nvidia"]);
    let inputs = named("/dev/input", &["event", "js"]);
    let (controllers, others): (Vec<_>, Vec<_>) =
        inputs.into_iter().partition(|path| is_controller(path, Path::new("/sys/class/input")));
    // Few computers let a program read a keyboard this way, and on those the
    // folder can go in whole, so that a controller plugged in later is found.
    if others.iter().all(|path| std::fs::File::open(path).is_err()) {
        devices.extend([PathBuf::from("/dev/input")].into_iter().filter(|dir| dir.is_dir()));
    } else {
        devices.extend(controllers);
    }
    devices
}

/// Whether this has a controller's buttons and no letters.
fn is_controller(device: &Path, class: &Path) -> bool {
    let Some(name) = device.file_name().and_then(OsStr::to_str) else {
        return false;
    };
    // One of these gives away buttons and sticks and never a key.
    if name.starts_with("js") {
        return true;
    }
    // Every button it has, as 64-bit numbers with the last ones first.
    let keys = std::fs::read_to_string(class.join(name).join("device/capabilities/key"));
    let keys: Vec<u64> = keys
        .unwrap_or_default()
        .split_whitespace()
        .rev()
        .map_while(|word| u64::from_str_radix(word, 16).ok())
        .collect();
    let has = |from: usize, to: usize| {
        (from..to).any(|key| keys.get(key / 64).is_some_and(|word| word >> (key % 64) & 1 == 1))
    };
    // BTN_JOYSTICK up to BTN_DIGI, and KEY_Q up to KEY_M.
    has(0x120, 0x140) && !has(16, 51)
}

/// The program somebody named, the way a shell would find it.
fn find(word: &OsStr, path: &OsStr, from: &Path) -> Option<PathBuf> {
    if word.to_str().is_some_and(|word| word.contains('/')) {
        return Some(from.join(word)).filter(|program| program.is_file());
    }
    std::env::split_paths(path)
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(word))
        .find(|program| program.is_file())
}

/// Put what stands in for a desktop where the game will look for one, and say
/// where that is.
async fn put_tools(paths: &Paths) -> Result<PathBuf> {
    use std::os::unix::fs::PermissionsExt;

    let dir = paths.tools().join("game");
    tokio::fs::create_dir_all(dir.join("applications")).await?;
    for (name, text) in [
        ("xdg-open", include_str!("../../resources/game/xdg-open")),
        ("mimeapps.list", include_str!("../../resources/game/mimeapps.list")),
        (
            "applications/geode-open.desktop",
            include_str!("../../resources/game/applications/geode-open.desktop"),
        ),
    ] {
        let file = dir.join(name);
        if !tokio::fs::read(&file).await.is_ok_and(|there| there == text.as_bytes()) {
            crate::server::write_atomic(&file, text.as_bytes()).await?;
        }
    }
    let script = std::fs::Permissions::from_mode(0o755);
    tokio::fs::set_permissions(dir.join("xdg-open"), script).await?;
    Ok(dir)
}

/// A pipe at `at` for the game to write to, and the end that is read.
fn listen(at: &Path) -> Result<pipe::Receiver> {
    use std::os::unix::ffi::OsStrExt;

    let _ = std::fs::remove_file(at);
    let name = std::ffi::CString::new(at.as_os_str().as_bytes())
        .map_err(|_| Error::msg("this instance's folder has a name nothing can open"))?;
    // SAFETY: a name that ends where it should, and nothing is kept of it.
    if unsafe { libc::mkfifo(name.as_ptr(), 0o600) } != 0 {
        return Err(std::io::Error::last_os_error().into());
    }
    // Held open for writing too, or it would end with the first thing asked.
    Ok(pipe::OpenOptions::new().read_write(true).open_receiver(at)?)
}

/// How long after one thing a game asked for until it can ask for another.
const BETWEEN_ASKS: std::time::Duration = std::time::Duration::from_secs(2);

/// Hand what a game asks for to `open`, for as long as it asks.
async fn open_what_it_asks(mut asks: pipe::Receiver, game_dir: PathBuf, open: impl Fn(OsString)) {
    // As much as a pipe takes in one piece, so one ask is one read.
    let mut asked = [0; 4096];
    while let Ok(length) = asks.read(&mut asked).await {
        // Cut short is not what was asked for.
        let line = asked[..length].split_inclusive(|byte| *byte == b'\n').next();
        let line = line.and_then(|line| std::str::from_utf8(line).ok()?.strip_suffix('\n'));
        if let Some(what) = line.and_then(|line| may_open(line, &game_dir)) {
            open(what);
        }
        // Or a mod could open a thousand. The rest of what it asked for by now
        // is thrown away, all that a pipe holds, and not kept for later.
        tokio::time::sleep(BETWEEN_ASKS).await;
        for _ in 0..16 {
            if asks.try_read(&mut asked).is_err() {
                break;
            }
        }
    }
}

fn open(what: OsString) {
    let mut command = Command::new("xdg-open");
    command.arg(what).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    crate::childenv::keep_geodes_own_out(&mut command);
    let _ = command.spawn();
}

/// What to open for a game that asked for `asked`: a web page, or for anything
/// in its own `.minecraft`, that folder.
///
/// Never what it named in there. This is opened outside the sandbox, where a
/// `.desktop`, a `.jar` or a page of its own making would run as the person
/// playing, and a folder that was looked at a moment ago can be a file by the
/// time it is opened. The `.minecraft` is the one a game cannot put anything
/// else in the place of.
fn may_open(asked: &str, game_dir: &Path) -> Option<OsString> {
    let path = match url::Url::parse(asked) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => return Some(url.as_str().into()),
        Ok(url) if url.scheme() == "file" => url.to_file_path().ok()?,
        Ok(_) => return None,
        Err(_) => PathBuf::from(asked),
    };
    // Both with every link followed, so one that leads out of there is out.
    let own = std::fs::canonicalize(game_dir).ok()?;
    let real = std::fs::canonicalize(own.join(path)).ok()?;
    real.starts_with(&own).then(|| own.into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::meta::Loader;
    use crate::paths::Scratch;

    /// Start `script` in place of a Java, as the game of an instance called
    /// "own" with `set` done to it. What it printed, or `None` where this
    /// computer cannot sandbox.
    async fn play(scratch: &Scratch, script: &str, set: impl FnOnce(&mut Instance)) -> Option<String> {
        use std::os::unix::fs::PermissionsExt;

        if let Some(why) = crate::sandbox::unavailable().await {
            assert!(std::env::var_os("CI").is_none(), "nothing was tested: {why}");
            return None;
        }
        let paths = &scratch.paths;
        let mut instance = Instance::new("own".into(), "1.21.1".into(), Loader::Vanilla, String::new());
        set(&mut instance);
        for dir in [paths.libraries(), paths.versions(), paths.assets()] {
            std::fs::create_dir_all(dir).unwrap();
        }
        let game_dir = paths.game_dir(&instance.id);
        std::fs::create_dir_all(&game_dir).unwrap();
        let java = paths.root.join("java");
        std::fs::write(&java, format!("#!/bin/sh\n{script}")).unwrap();
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        let args = vec!["--assetsDir".into(), paths.assets().display().to_string()];
        let plan = LaunchPlan { java, args, game_dir };
        let (mut command, _beside) =
            command(paths, &instance, &plan, |_, _| {}, || {}).await.unwrap();
        let out = command.output().await.unwrap();
        Some(String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned())
    }

    fn put(path: PathBuf) -> String {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "secret").unwrap();
        path.display().to_string()
    }

    #[tokio::test]
    async fn a_game_has_its_instance_and_nothing_else() {
        let scratch = Scratch::new("game-reach");
        let paths = &scratch.paths;
        let mut script = String::new();
        for path in [
            paths.accounts_file(),
            paths.config_file(),
            paths.hosts_file(),
            paths.instance("own").join("instance.json"),
            paths.game_dir("another").join("options.txt"),
            paths.server("theirs").join("share.json"),
        ] {
            script.push_str(&format!("cat {}\n", put(path)));
        }
        let library = put(paths.libraries().join("library"));
        let one = put(paths.game_dir("own").join("mods/one.jar"));
        script.push_str(&format!(
            "echo x > {one} && echo changed a mod\n\
             rm {one} && echo changed a mod\n\
             mv mods others && echo changed a mod\n\
             mkdir mods/.cache && echo x > mods/.cache/two.jar && echo has its cache\n"
        ));
        script.push_str(&format!(
            "echo x > {library} && echo changed a library\n\
             ls {} && echo saw the home folder\n\
             test -S \"$XDG_RUNTIME_DIR/bus\" && echo has the message bus\n\
             test -e /dev/uinput && echo can type\n\
             echo x > kept && echo x > ~/kept && echo x > {}/skins/kept && echo done $* $HOME\n",
            env!("CARGO_MANIFEST_DIR"),
            paths.assets().display(),
        ));
        let Some(said) = play(&scratch, &script, |_| {}).await else {
            return;
        };
        assert!(said.contains("has its cache"), "{said}");
        for bad in ["secret", "changed a mod", "changed a library", "saw the home", "message bus", "can type"] {
            assert!(!said.contains(bad), "{bad}: {said}");
        }
        let home = paths.instance_home("own");
        assert!(said.contains(&format!("done -Duser.home={} --assetsDir", home.display())), "{said}");
        assert!(paths.game_dir("own").join("kept").exists() && home.join("kept").exists());
        assert!(!paths.assets().join("skins/kept").exists(), "it changed what every game shares");
        assert!(!said.contains("CARGO"), "{said}");
    }

    /// An imported pack can bring variables and a command to run the game
    /// through. They are for the game, and choose nothing that is outside.
    #[tokio::test]
    async fn what_a_pack_can_set_opens_nothing() {
        let scratch = Scratch::new("game-pack");
        let root = scratch.paths.root.clone();
        let secret = put(root.join("secret"));
        let script = format!("cat {secret} $XAUTHORITY\necho $LD_PRELOAD $OWN; env | grep CARGO");
        let said = play(&scratch, &script, |instance| {
            instance.overrides.wrapper_command = Some("env WRAPPED=1".into());
            for (name, value) in [
                ("XDG_RUNTIME_DIR", root.to_str().unwrap()),
                ("WAYLAND_DISPLAY", "secret"),
                ("XAUTHORITY", &secret),
                ("PULSE_SERVER", &format!("unix:{secret}")),
                ("LD_PRELOAD", "/nowhere/pack.so"),
                ("OWN", "own"),
            ] {
                instance.overrides.env.insert(name.into(), value.into());
            }
        })
        .await;
        let Some(said) = said else {
            return;
        };
        assert!(said.contains("/nowhere/pack.so own"), "the game is not told: {said}");
        // Which is what whatever loaded it says when it is not there. Outside,
        // that would have been bubblewrap before anything else.
        assert!(!said.contains("bwrap"), "{said}");
        assert!(!said.contains("secret\n") && !said.contains("secretsecret"), "{said}");
        assert!(!said.contains("CARGO"), "it is told everything Geode is: {said}");
    }

    #[test]
    fn a_screen_goes_by_a_number_that_is_nobody_elses() {
        for (display, number) in [
            (":0", Some(0)),
            (":1.0", Some(1)),
            ("unix:12", Some(12)),
            ("elsewhere:10.0", None),
            ("", None),
            (":../../run/user/1000/bus", None),
        ] {
            assert_eq!(x11_number(display.as_ref()), number, "{display}");
        }
        let sockets = "0: 1 @/tmp/.X11-unix/X0\n1: 1 /tmp/.X11-unix/X100\n2: 1 @/tmp/.X11-unix/X101\n";
        assert_eq!(unused_x11_number(sockets), 102);
        assert_eq!(unused_x11_number("0: 1 /tmp/.X11-unix/X1000\n"), 100);
    }

    #[test]
    fn the_sound_server_is_found_however_it_is_named() {
        let runtime = Some(Path::new("/run/user/1"));
        for (named, server) in [
            (None, Some("/run/user/1/pulse/native")),
            (Some("unix:/a/socket"), Some("/a/socket")),
            (Some("/a/socket"), Some("/a/socket")),
            (Some("tcp:elsewhere:4713"), None),
            (Some("elsewhere"), None),
        ] {
            assert_eq!(sound_server(named.map(OsString::from), runtime), server.map(PathBuf::from));
        }
    }

    #[test]
    fn the_half_of_a_sound_card_that_records_is_told_from_the_rest() {
        let is = |name: &str| records(&Path::new("/dev/snd").join(name));
        assert!(is("pcmC0D0c") && is("pcmC1D12c"));
        assert!(!is("pcmC0D0p") && !is("controlC0") && !is("seq") && !is("timer"));
    }

    #[test]
    fn a_game_gets_the_key_to_its_own_screen_and_no_other() {
        let key = |address: &str, number: &str, key: &str| {
            let mut whole = vec![1, 0];
            for part in [address, number, "MIT-MAGIC-COOKIE-1", key] {
                whole.extend((part.len() as u16).to_be_bytes());
                whole.extend(part.as_bytes());
            }
            whole
        };
        let file = [key("here", "0", "mine"), key("work", "10", "theirs"), key("here", "", "any")].concat();
        assert_eq!(x11_keys(&file, 0), [key("here", "", "mine"), key("here", "", "any")].concat());
        // Anything else that somebody calls a key file gives nothing away.
        assert_eq!(x11_keys(b"-----BEGIN OPENSSH PRIVATE KEY-----", 0), b"");
        assert_eq!(x11_keys(&file[..file.len() - 1], 10), key("work", "", "theirs"));
    }

    #[test]
    fn a_keyboard_is_not_a_controller() {
        let scratch = Scratch::new("game-input");
        let class = &scratch.paths.root;
        // An Xbox pad, a keyboard, a keyboard that claims every button there
        // is, and a mouse.
        for (name, keys) in [
            ("event0", "7cdb000000000000 0 0 0 0"),
            ("event1", "1000000000007 ff9f207ac14057ff febeffdfffefffff fffffffffffffffe"),
            ("event2", "ffffffffffffffff ffffffffffffffff ffffffffffffffff ffffffffffffffff fffffffffffffffe"),
            ("event3", "1f0000 0 0 0 0"),
        ] {
            let dir = class.join(name).join("device/capabilities");
            std::fs::create_dir_all(&dir).unwrap();
            std::fs::write(dir.join("key"), format!("{keys}\n")).unwrap();
        }
        let is = |name: &str| is_controller(&Path::new("/dev/input").join(name), class);
        assert!(is("event0") && is("js0"));
        assert!(!is("event1") && !is("event2") && !is("event3") && !is("event4"));
    }

    #[test]
    fn a_game_opens_web_pages_and_its_own_folder_and_never_a_file() {
        let scratch = Scratch::new("game-open");
        let game_dir = scratch.paths.game_dir("own");
        let at = game_dir.display();
        for name in ["screenshots/one two.png", "evil.desktop", "evil.jar", "evil.sh", "evil.html", "-h"] {
            put(game_dir.join(name));
        }
        let accounts = put(scratch.paths.accounts_file());
        put(scratch.paths.game_dir("own-2").join("options.txt"));
        let link = |to: &str, name: &str| std::os::unix::fs::symlink(to, game_dir.join(name)).unwrap();
        link(&accounts, "accounts");
        link("/usr", "usr");
        link("screenshots", "pictures");

        let own = || Some(std::fs::canonicalize(&game_dir).unwrap().into_os_string());
        for (asked, opened) in [
            ("https://modrinth.com/mod/sodium?a=b", Some("https://modrinth.com/mod/sodium?a=b".into())),
            ("HTTP://Example.com", Some("http://example.com/".into())),
            // Anything in there is the folder itself and not what was named.
            ("", own()),
            ("screenshots", own()),
            ("pictures", own()),
            (&format!("file://{at}/screenshots/one%20two.png"), own()),
            (&format!("file://{at}/evil.desktop"), own()),
            (&format!("{at}/evil.jar"), own()),
            ("evil.sh", own()),
            ("evil.html", own()),
            ("-h", own()),
            // Out of it, by any road.
            ("accounts", None),
            ("usr", None),
            ("usr/bin/true", None),
            ("/usr/bin/true", None),
            ("..", None),
            ("../../own-2/.minecraft", None),
            (&format!("file://{at}/../../../accounts.json"), None),
            (&format!("file://{at}/%2e%2e/%2e%2e/%2e%2e/accounts.json"), None),
            ("file:///etc", None),
            ("file://elsewhere/share", None),
            // And anything that some other program would answer to.
            ("steam://run/1", None),
            ("javascript:alert(1)", None),
            ("data:text/html,x", None),
            ("mailto:somebody@example.com", None),
            ("smb://elsewhere/share", None),
            ("--help", None),
            ("-https://example.com", None),
            ("nowhere", None),
        ] {
            let what = may_open(asked, &game_dir);
            assert_eq!(what, opened, "{asked}");
            // So it can be nothing else to the program it is handed to.
            let what = what.map(|what| what.into_string().unwrap()).unwrap_or("/".into());
            assert!(what.starts_with("http") || Path::new(&what).is_dir() && what.starts_with('/'), "{asked}");
        }
    }

    /// Through the pipe a game has, with something else in the place of what
    /// opens it.
    #[tokio::test]
    async fn a_game_that_asks_for_a_thousand_things_gets_one() {
        use std::io::Write;

        let scratch = Scratch::new("game-asks");
        std::fs::create_dir_all(&scratch.paths.root).unwrap();
        let at = scratch.paths.root.join("asks");
        let opened = std::sync::Arc::new(std::sync::Mutex::new(Vec::new()));
        let kept = opened.clone();
        let ask = |what: &str| {
            let pipe = std::fs::OpenOptions::new().write(true).open(&at);
            pipe.unwrap().write_all(what.as_bytes()).unwrap();
        };
        let mut beside = Beside::new();
        beside.spawn(open_what_it_asks(listen(&at).unwrap(), scratch.paths.root.clone(), move |what| {
            kept.lock().unwrap().push(what.into_string().unwrap())
        }));
        let soon = || tokio::time::sleep(std::time::Duration::from_millis(100));

        ask("https://example.com/first\n--help\n");
        soon().await;
        for number in 0..1000 {
            ask(&format!("https://example.com/{number}\n"));
        }
        tokio::time::sleep(BETWEEN_ASKS).await;
        // One that was cut short is another address than the one asked for.
        ask(&format!("https://example.com/{}", "a".repeat(4000)));
        soon().await;
        assert_eq!(*opened.lock().unwrap(), ["https://example.com/first"]);
        tokio::time::sleep(BETWEEN_ASKS).await;
        ask("https://example.com/later\n");
        soon().await;
        assert_eq!(opened.lock().unwrap()[1..], ["https://example.com/later"]);
    }
}
