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
use std::path::{Component, Path, PathBuf};
use std::process::Stdio;

use tokio::net::unix::pipe;
use tokio::process::Command;
use tokio::task::JoinSet;

use super::{next_line, split_words, LaunchPlan};
use crate::error::{Context, Error, Result};
use crate::instance::Instance;
use crate::paths::Paths;
use crate::sandbox::{is_java, Reach};

/// What runs beside a game for as long as it does. Dropping it stops them.
pub type Beside = JoinSet<()>;

/// What a graphics driver reads to find the card, and what sound and graphics
/// have for settings.
const SYSTEM: [&str; 17] = [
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
/// has to go on beside it.
pub async fn command(
    paths: &Paths,
    instance: &Instance,
    plan: &LaunchPlan,
) -> Result<(Command, Beside)> {
    let home = paths.instance_home(&instance.id);
    tokio::fs::create_dir_all(&home).await?;
    // Where the game keeps the skins it has downloaded, in the middle of what
    // every instance reads. Somewhere to put them has to be there already.
    let skins = paths.assets().join("skins");
    tokio::fs::create_dir_all(&skins).await?;

    // What the instance sets wins over what Geode was started with, here as in
    // the game.
    let env = |name: &str| {
        let own = instance.overrides.env.get(name).map(OsString::from);
        own.or_else(|| std::env::var_os(name)).filter(|value| !value.is_empty())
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
        .read(paths.root.join("natives"))
        .read(paths.tools())
        .write(&home)
        .write(&plan.game_dir)
        .option([OsStr::new("--tmpfs"), skins.as_os_str()])
        .option([OsStr::new("--chdir"), plan.game_dir.as_os_str()]);
    for (link, real) in links(&plan.game_dir, &paths.root) {
        reach = reach.option([OsStr::new("--bind"), real.as_os_str(), link.as_os_str()]);
    }
    for path in SYSTEM {
        reach = reach.option(["--ro-bind-try", path, path]);
    }
    for path in devices() {
        reach = reach.option([OsStr::new("--dev-bind"), path.as_os_str(), path.as_os_str()]);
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
    if let Some(number) = env("DISPLAY").as_deref().and_then(x11_number) {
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

    match sound_server(env("PULSE_SERVER"), runtime.as_deref()) {
        Some(server) if server.exists() => {
            // Beside the real one, because a socket's path has to be short.
            let own = server.with_file_name(format!("geode-{}", uuid::Uuid::new_v4().simple()));
            let listener = tokio::net::UnixListener::bind(&own)?;
            reach = set(socket(reach, &own), "PULSE_SERVER", &prefixed("unix:", &own));
            beside.spawn(async move {
                let _gone_with_the_game = RemoveOnDrop(own);
                super::sound::pass_on(listener, server).await;
            });
        }
        // A sound server on another computer, reached as the game reaches
        // anything else there.
        _ if env("PULSE_SERVER").is_some() => {}
        _ => reach = reach.option(["--dev-bind-try", "/dev/snd", "/dev/snd"]),
    }

    let asks = paths.instance(&instance.id).join("asks");
    let tools = put_tools(paths).await?;
    let (reading, writing) = (listen(&asks)?, asks);
    reach = reach.write(&writing);
    reach = set(reach, "GEODE_OPEN", writing.as_os_str());
    beside.spawn(open_what_it_asks(reading, plan.game_dir.clone()));
    // Ours first: the program that opens links, and for a Minecraft that asks
    // the desktop's own library instead, what that library looks through.
    let data = env("XDG_DATA_DIRS").unwrap_or_else(|| "/usr/local/share:/usr/share".into());
    for (name, rest) in [
        ("PATH", env("PATH").unwrap_or_else(|| "/usr/bin:/bin".into())),
        ("XDG_DATA_DIRS", data),
        ("XDG_CONFIG_DIRS", "/etc/xdg".into()),
    ] {
        reach = set(reach, name, &[tools.as_os_str(), &rest].join(OsStr::new(":")));
    }

    let mut words = split_words(instance.overrides.wrapper_command.as_deref().unwrap_or_default());
    // GameMode is asked over the message bus, so what asks it is bubblewrap,
    // which is the game as far as anybody outside can see. This is all that
    // the script by that name does.
    let gamemode = words.first().is_some_and(|word| word == "gamemoderun");
    if gamemode {
        words.remove(0);
    }
    let mut words = words.into_iter().map(OsString::from);
    let program = match words.next() {
        None => java.clone(),
        Some(word) => {
            let program = find(&word, &env("PATH").unwrap_or_default(), &plan.game_dir)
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
    if hud.is_file() && env("MANGOHUD_CONFIGFILE").is_none() {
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
        .args(plan.args.iter().map(unpacks_in_its_own))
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
fn unpacks_in_its_own(arg: &String) -> String {
    let names = [
        "-Djna.tmpdir=",
        "-Dorg.lwjgl.system.SharedLibraryExtractPath=",
        "-Dio.netty.native.workdir=",
    ];
    match names.iter().find(|name| arg.starts_with(**name)) {
        Some(name) => format!("{name}/tmp"),
        None => arg.clone(),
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
    let mut keys = Vec::new();
    let mut rest = file;
    // What kind of address, then the address, the number, what kind of key and
    // the key, each with how long it is in front.
    while let Some((kind, mut after)) = rest.split_at_checked(2) {
        let mut parts = [&[][..]; 4];
        for part in &mut parts {
            let Some((length, more)) = after.split_first_chunk() else {
                return keys;
            };
            let Some((this, more)) = more.split_at_checked(u16::from_be_bytes(*length).into()) else {
                return keys;
            };
            (*part, after) = (this, more);
        }
        rest = after;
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
fn sound_server(named: Option<OsString>, runtime: Option<&Path>) -> Option<PathBuf> {
    match named {
        Some(named) => named.to_str()?.strip_prefix("unix:").map(PathBuf::from),
        None => Some(runtime?.join("pulse/native")),
    }
}

/// The graphics card, and the controllers.
fn devices() -> Vec<PathBuf> {
    let named = |dir: &str, starts: &[&str]| -> Vec<PathBuf> {
        let all = std::fs::read_dir(dir).into_iter().flatten().flatten();
        all.filter(|entry| {
            let name = entry.file_name();
            starts.iter().any(|start| name.to_string_lossy().starts_with(start))
        })
        .map(|entry| entry.path())
        .collect()
    };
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

/// What a player has put somewhere else and linked to from the game's folder,
/// as (where the link leads, what is really there).
///
/// Followed without asking, because the link is the asking: whoever made it was
/// not in here, where [`crate::sandbox`] lets nothing make one. Less anything
/// with Geode's own files in it, which would be the accounts.
fn links(game_dir: &Path, geode: &Path) -> Vec<(PathBuf, PathBuf)> {
    let inside = |dir: &Path| -> Vec<std::fs::DirEntry> {
        std::fs::read_dir(dir).into_iter().flatten().flatten().collect()
    };
    let is = |entry: &std::fs::DirEntry, what: fn(&std::fs::FileType) -> bool| {
        entry.file_type().is_ok_and(|kind| what(&kind))
    };
    let own = std::fs::canonicalize(game_dir).unwrap_or_else(|_| game_dir.to_path_buf());
    let geode = std::fs::canonicalize(geode).unwrap_or_else(|_| geode.to_path_buf());

    let mut entries = inside(game_dir);
    for at in 0..entries.len() {
        if is(&entries[at], std::fs::FileType::is_dir) {
            let more = inside(&entries[at].path());
            entries.extend(more);
        }
    }
    entries.retain(|entry| is(entry, std::fs::FileType::is_symlink));
    entries
        .iter()
        .filter_map(|entry| {
            let link = entry.path();
            let real = std::fs::canonicalize(&link).ok()?;
            let leads = plain(&link.parent()?.join(std::fs::read_link(&link).ok()?));
            let another_instances = real
                .strip_prefix(geode.join("instances"))
                .is_ok_and(|rest| rest.components().nth(1) == Some(Component::Normal(".minecraft".as_ref())));
            let geodes = geode.starts_with(&real) || real.starts_with(&geode) && !another_instances;
            let is_here = real.starts_with(&own) || leads.starts_with(game_dir);
            (!geodes && !is_here).then_some((leads, real))
        })
        .collect()
}

/// A path with each `..` worked out by the words of it alone, which is how it
/// is followed inside, where no folder on the way is a link.
fn plain(path: &Path) -> PathBuf {
    path.components().fold(PathBuf::new(), |mut whole, part| {
        match part {
            Component::ParentDir => {
                whole.pop();
            }
            Component::CurDir => {}
            part => whole.push(part),
        }
        whole
    })
}

/// The program somebody named, the way a shell would find it.
fn find(word: &OsStr, path: &OsStr, from: &Path) -> Option<PathBuf> {
    if word.to_str().is_some_and(|word| word.contains('/')) {
        return Some(plain(&from.join(word))).filter(|program| program.is_file());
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

/// Open what a game asks for, for as long as it asks.
async fn open_what_it_asks(asks: pipe::Receiver, game_dir: PathBuf) {
    let mut asks = tokio::io::BufReader::new(asks);
    while let Some(asked) = next_line(&mut asks).await {
        let Some(what) = may_open(&asked, &game_dir) else {
            continue;
        };
        let mut command = Command::new("xdg-open");
        command.arg(what).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
        crate::childenv::keep_geodes_own_out(&mut command);
        let _ = command.spawn();
        // Or a mod could open a thousand.
        tokio::time::sleep(std::time::Duration::from_secs(1)).await;
    }
}

/// What to open for a game that asked for `asked`: a web page, or a folder of
/// its own, which for a file is the one it is in. A file itself is never
/// opened, because what opens it could run it.
fn may_open(asked: &str, game_dir: &Path) -> Option<OsString> {
    let path = match url::Url::parse(asked) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => return Some(url.as_str().into()),
        Ok(url) if url.scheme() == "file" => url.to_file_path().ok()?,
        Ok(_) => return None,
        Err(_) => PathBuf::from(asked),
    };
    let real = std::fs::canonicalize(game_dir.join(path)).ok()?;
    let folder = if real.is_dir() { &real } else { real.parent()? };
    let own = std::fs::canonicalize(game_dir).ok()?;
    folder.starts_with(own).then(|| folder.into())
}
