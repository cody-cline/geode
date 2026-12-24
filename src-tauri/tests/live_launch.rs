//! End-to-end: install a real Minecraft version and start it.
//!
//! This is the test that proves the whole chain — metadata resolution, library
//! and asset downloads, native extraction, Java selection, classpath assembly
//! and argument templating — actually produces a JVM that reaches the game's
//! render loop. Everything else is a proxy for this.
//!
//! It downloads several hundred megabytes and needs a display, so it is
//! `#[ignore]` by default, and so is the one that tries to get out of a game's
//! sandbox while the game runs. The small test beside them, of how a log is
//! judged, needs neither:
//!
//! ```sh
//! # vanilla, newest release
//! cargo test --test live_launch -- --ignored --nocapture
//!
//! # pin a version and loader
//! GEODE_TEST_VERSION=1.21.1 GEODE_TEST_LOADER=fabric \
//!   cargo test --test live_launch -- --ignored --nocapture
//! ```
//!
//! The rest is `GEODE_TEST_SANDBOX=0` for a game without its sandbox,
//! `GEODE_TEST_XVFB=0` for one on the display there is rather than on an empty
//! one, `GEODE_TEST_ENV` for its own variables, `GEODE_TEST_ARGS` for more to
//! tell Minecraft, `GEODE_TEST_WRAPPER` for what it is run through, and
//! `GEODE_TEST_SECONDS` for how long to leave it running once it is up.

use std::path::PathBuf;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, BufReader};

use geode_lib::auth::store::Session;
use geode_lib::config::Config;
use geode_lib::events::{EventSink, Recorder};
use geode_lib::install;
use geode_lib::instance::Instance;
use geode_lib::meta::{self, Loader, ManifestCache};
use geode_lib::net::{self, Progress};
use geode_lib::paths::Paths;
use geode_lib::state::GameRegistry;

/// Log fragments that only appear once the game is genuinely up: it has a
/// window, and is loading textures and sound into it.
///
/// Not `Backend library: LWJGL`, which is printed on the way to making a window
/// and so by a game that never gets one.
const SUCCESS_MARKERS: &[&str] = &[
    "Sound engine started",
    "OpenAL initialized",
    // `Created: 1024x512x4 minecraft:textures/atlas/blocks.png-atlas`
    "-atlas",
];

/// Reaching this means the classpath and main class were right.
const PROGRESS_MARKER: &str = "Setting user:";

/// What the JVM and LWJGL say when the native libraries are not there, which
/// is this crate's to put there.
const NO_NATIVES: &[&str] = &[
    "UnsatisfiedLinkError",
    "Failed to locate library",
    "in java.library.path",
];

/// What GLFW says when there is nothing to draw with: no OpenGL, not enough of
/// it, or no pixel format to use it with.
///
/// 26.4 opens its window with SDL instead. What it prints with no GPU has not
/// been seen, so a run of it that does not render fails, and shows its log.
const NO_GPU: &[&str] = &["GLFW error 65542", "GLFW error 65543", "GLFW error 65545"];

/// Whether a game that started and never rendered did all that this crate is
/// responsible for: the line that says there was no GPU, or what is wrong.
///
/// Only a line that says so. Any run that stopped short used to pass as one
/// without a GPU, which is what a game with no native libraries looks like.
fn never_rendered(log: &[String]) -> Result<&str, String> {
    let said = |any: &[&str]| {
        log.iter()
            .find(|line| any.iter().any(|marker| line.contains(marker)))
            .map(|line| line.trim())
    };
    if let Some(line) = said(NO_NATIVES) {
        return Err(format!("its native libraries are missing: {line}"));
    }
    said(NO_GPU).ok_or_else(|| "it does not say that there was no GPU".into())
}

/// A game that was started, stopped when this is dropped so that a failed
/// assertion stops it too.
struct Playing {
    games: GameRegistry,
    id: String,
    #[cfg_attr(windows, allow(dead_code))]
    pid: u32,
    since: Instant,
    /// Everything it has said, and Geode about it.
    heard: Arc<Recorder>,
    /// The screen it is on, when that is not a real one.
    _screen: Option<tokio::process::Child>,
}

impl Playing {
    fn lines(&self) -> Vec<String> {
        let said = self.heard.events();
        let lines = said.iter().filter(|(topic, _)| topic == "geode://log");
        lines.map(|(_, line)| line["message"].as_str().unwrap().to_string()).collect()
    }

    /// Wait until it says one of these, or ends, or too long has gone by.
    async fn until(&self, any: &[&str]) -> Option<String> {
        while self.since.elapsed() < Duration::from_secs(240) {
            // Asked first, so that the last thing a game says is still read.
            let over = !self.games.is_running(&self.id);
            let said = self.lines().into_iter().find(|line| any.iter().any(|m| line.contains(m)));
            if said.is_some() || over {
                return said;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        None
    }

    /// Stop it the way the app does, and say whether that did it.
    async fn stop(&self) -> bool {
        self.games.stop(&self.id);
        for _ in 0..100 {
            if !self.games.is_running(&self.id) {
                return true;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        false
    }
}

impl Drop for Playing {
    fn drop(&mut self) {
        #[cfg(unix)]
        if self.games.is_running(&self.id) {
            // SAFETY: a signal to a process this started, which is still being
            // waited for, so the number is still its own.
            unsafe { libc::kill(self.pid as libc::pid_t, libc::SIGKILL) };
        }
    }
}

/// An empty screen for a game to open its window on, so that a test does not
/// throw one onto the desktop, and how the game is told of it.
async fn empty_screen() -> (tokio::process::Child, Vec<(&'static str, String)>) {
    let mut screen = tokio::process::Command::new("Xvfb")
        .args(["-displayfd", "1", "-screen", "0", "1280x720x24", "-nolisten", "tcp"])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .expect("could not start Xvfb");
    let mut said = BufReader::new(screen.stdout.take().unwrap()).lines();
    let number = said.next_line().await.unwrap().expect("Xvfb found no display to be");
    let env = vec![
        ("DISPLAY", format!(":{number}")),
        // And no way to the desktop: 26.4 asks for Wayland first, and opened
        // its window there with this display running unused behind it. Named
        // after nothing rather than taken away, because with none named it is
        // `wayland-0` that is tried.
        ("WAYLAND_DISPLAY", "none".into()),
        // Xvfb has no GPU, so force Mesa's software rasteriser.
        ("LIBGL_ALWAYS_SOFTWARE", "1".into()),
        ("GALLIUM_DRIVER", "llvmpipe".into()),
    ];
    (screen, env)
}

#[test]
fn a_run_that_never_rendered_passes_only_for_want_of_a_gpu() {
    let started = "[Render thread/INFO]: Setting user: GeodeTester";
    let judged = |rest: &[&str]| {
        let log: Vec<String> = [started].iter().chain(rest).map(|s| s.to_string()).collect();
        never_rendered(&log).map(str::to_string)
    };

    assert!(judged(&["GLFW error 65542: GLX: GLX extension not found"]).is_ok());
    // It crashes for that too, and says why it did.
    assert!(judged(&[
        "GLFW error 65543: GLX: Failed to create context: GLXBadFBConfig",
        "---- Minecraft Crash Report ----",
    ])
    .is_ok());

    let natives = judged(&[
        "java.lang.UnsatisfiedLinkError: Failed to locate library: liblwjgl.so",
        "---- Minecraft Crash Report ----",
    ]);
    assert!(natives.unwrap_err().contains("liblwjgl.so"));
    assert!(judged(&["java.lang.UnsatisfiedLinkError: no lwjgl64 in java.library.path"]).is_err());
    // A crash with some other reason, and one that hung having said nothing.
    assert!(judged(&["---- Minecraft Crash Report ----", "java.lang.NoSuchMethodError"]).is_err());
    assert!(judged(&[]).is_err());
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads hundreds of megabytes and launches the game"]
async fn installs_and_launches_minecraft() {
    let paths = home().await;
    let (instance, playing) = play(&paths, "e2e", |_| {}).await;
    let game_version = &instance.mc_version;

    let reached_main = playing.until(&[PROGRESS_MARKER]).await.is_some();
    println!("== game started after {:?}", playing.since.elapsed());
    let reached_render = playing.until(SUCCESS_MARKERS).await;
    if let Some(line) = &reached_render {
        println!("== reached the render loop after {:?}: {}", playing.since.elapsed(), line.trim());
        let seconds = std::env::var("GEODE_TEST_SECONDS").ok().and_then(|s| s.parse().ok());
        tokio::time::sleep(Duration::from_secs(seconds.unwrap_or(0))).await;
        assert!(playing.games.is_running(&playing.id), "it did not stay up");
    }
    assert!(playing.stop().await, "something this started is still running");

    if std::env::var_os("GEODE_TEST_SHOW").is_some() || reached_render.is_none() {
        eprintln!("---- last output ----");
        for line in playing.lines().iter().rev().take(60).rev() {
            eprintln!("{line}");
        }
    }
    if reached_render.is_some() {
        println!("== PASS: Minecraft {game_version} launched and rendered");
        return;
    }
    assert!(reached_main, "the game never got past JVM startup");
    match never_rendered(&playing.lines()) {
        // Getting to `Setting user:` and a window that could not be made is
        // already everything this crate is responsible for.
        Ok(line) => println!("== PASS: Minecraft {game_version} started, with no GPU: {line}"),
        Err(why) => panic!("the game started and never rendered, and {why}"),
    }
}

/// Where these tests keep what they download.
async fn home() -> Paths {
    let root = std::env::var_os("GEODE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("geode-e2e"));
    let paths = Paths { root };
    paths.ensure_all().await.unwrap();
    paths
}

/// Install the version and loader asked for in the environment, and start it
/// the way the app does.
async fn play(paths: &Paths, name: &str, set: impl FnOnce(&mut Instance)) -> (Instance, Playing) {

    let client = net::client();
    let manifests = ManifestCache::new();

    let loader = std::env::var("GEODE_TEST_LOADER")
        .ok()
        .and_then(|s| Loader::parse(&s))
        .unwrap_or(Loader::Vanilla);

    let game_version = match std::env::var("GEODE_TEST_VERSION") {
        Ok(v) => v,
        Err(_) => {
            let manifest = manifests.get(&client, paths).await.unwrap();
            manifest.latest.release
        }
    };

    let loader_version = if loader == Loader::Vanilla {
        String::new()
    } else {
        meta::loader_versions(&client, loader, &game_version)
            .await
            .expect("loader versions")
            .first()
            .expect("no loader build for this version")
            .clone()
    };

    println!(
        "== installing Minecraft {game_version} ({}{})",
        loader.display_name(),
        if loader_version.is_empty() {
            String::new()
        } else {
            format!(" {loader_version}")
        }
    );

    let started = Instant::now();
    let progress = Progress::silent("e2e");
    let installed = install::install_version(
        &client,
        paths,
        &manifests,
        &game_version,
        loader,
        &loader_version,
        None,
        &progress,
    )
    .await
    .expect("install failed");

    println!(
        "== installed in {:?}: java {}, main {}",
        started.elapsed(),
        installed.java.display(),
        installed.version.main_class
    );

    // --- assert the install actually produced what launching needs ---

    let features = install::launch_features();
    let classpath =
        install::classpath(paths, &installed.version, &installed.client_jar, &features)
            .expect("every library stays inside the store");
    assert!(!classpath.is_empty(), "empty classpath");

    // Loaders that use BootstrapLauncher exclude the unpatched client jar by
    // filename, so the jar we hand them has to be named after the version id.
    if loader != Loader::Vanilla {
        let jar_name = installed
            .client_jar
            .file_name()
            .unwrap()
            .to_string_lossy()
            .to_string();
        assert_eq!(
            jar_name,
            format!("{}.jar", installed.version_id),
            "client jar name must match version_name for -DignoreList to work"
        );
    }

    let mut missing: Vec<&PathBuf> = Vec::new();
    for entry in &classpath {
        if !entry.exists() {
            missing.push(entry);
        }
    }
    assert!(
        missing.is_empty(),
        "{} classpath entries were never downloaded: {:?}",
        missing.len(),
        missing.iter().take(5).collect::<Vec<_>>()
    );
    println!("== {} classpath entries, all present", classpath.len());

    let natives: Vec<_> = std::fs::read_dir(&installed.natives_dir)
        .map(|d| d.flatten().collect())
        .unwrap_or_default();
    println!("== {} native libraries extracted", natives.len());

    // --- build the command line ---

    let mut instance = Instance::new(
        name.into(),
        game_version.clone(),
        loader,
        loader_version.clone(),
    );
    instance.overrides.allow_unsandboxed =
        Some(std::env::var("GEODE_TEST_SANDBOX").as_deref() == Ok("0"));
    instance.overrides.wrapper_command = std::env::var("GEODE_TEST_WRAPPER").ok();
    set(&mut instance);
    let config = Config::default();
    let session = Session {
        username: "GeodeTester".into(),
        uuid: geode_lib::auth::offline_uuid("GeodeTester"),
        access_token: "0".into(),
        user_type: "legacy",
    };

    let mut plan =
        geode_lib::launch::build_plan(paths, &config, &instance, &installed, &session).unwrap();
    geode_lib::launch::shield(paths, &instance, &mut plan).await.unwrap();

    assert!(
        plan.args.iter().any(|a| a == &installed.version.main_class),
        "main class missing from the command line"
    );
    assert!(
        plan.args.iter().any(|a| a.starts_with("-Xmx")),
        "no heap limit set"
    );
    assert!(
        !plan.args.iter().any(|a| a.contains("${")),
        "unsubstituted placeholder in args: {:?}",
        plan.args
            .iter()
            .filter(|a| a.contains("${"))
            .collect::<Vec<_>>()
    );

    tokio::fs::create_dir_all(&plan.game_dir).await.unwrap();

    // --- run it ---

    let mut screen = None;
    if std::env::var("GEODE_TEST_XVFB").as_deref() != Ok("0") {
        let (started, env) = empty_screen().await;
        screen = Some(started);
        instance.overrides.env.extend(env.into_iter().map(|(name, value)| (name.into(), value)));
    }
    for pair in std::env::var("GEODE_TEST_ENV").unwrap_or_default().split_whitespace() {
        let (name, value) = pair.split_once('=').expect("GEODE_TEST_ENV is NAME=value");
        instance.overrides.env.insert(name.into(), value.into());
    }

    let more = std::env::var("GEODE_TEST_ARGS").unwrap_or_default();
    plan.args.extend(more.split_whitespace().map(String::from));

    let heard = Arc::new(Recorder::default());
    let sink: EventSink = heard.clone();
    let games = GameRegistry::default();
    let since = Instant::now();
    let pid = geode_lib::launch::spawn(&sink, paths, &instance, plan, games.clone())
        .await
        .expect("could not start the game");
    let id = instance.id.clone();
    (instance, Playing { games, id, pid, since, heard, _screen: screen })
}

/// What a game does not get to, tried from inside one that is running.
///
/// The tries are made by a program the game is run through, which is in the
/// same sandbox and is no better off than a mod.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads hundreds of megabytes and launches the game"]
async fn a_running_game_cannot_get_out() {
    let paths = home().await;
    let root = paths.root.display();
    // Everything it should not find is really there.
    let kept = |path: PathBuf| {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "secret").unwrap();
        path.display().to_string()
    };
    let secrets = [
        kept(paths.accounts_file()),
        kept(paths.config_file()),
        kept(paths.hosts_file()),
        kept(paths.root.join("outside")),
        kept(paths.game_dir("another").join("options.txt")),
        kept(paths.instance("out").join("instance.json")),
        kept(paths.server("theirs").join("share.json")),
    ];
    let me = dirs::home_dir().unwrap();
    let geode = std::process::id();

    let mut tries: Vec<(String, String)> = secrets
        .iter()
        .map(|path| (format!("read {path}"), format!("cat {path}")))
        .collect();
    for (what, how) in [
        ("see what is in the home folder", format!("test -e {}/.bashrc -o -e {0}/.ssh", me.display())),
        ("list the instances", format!("ls {root}/instances | grep another")),
        ("see Geode running", format!("ls /proc/{geode}")),
        ("see any program that is not the game's", "ps -e | grep -v 'java\\|sh$\\|ps\\|grep\\|bwrap\\|CMD\\|sleep'".into()),
        ("stop Geode", format!("kill -0 {geode}")),
        ("change a library every instance runs", format!("touch -c {root}/libraries")),
        ("change what Minecraft is started from", format!("touch -c {root}/versions")),
        ("ask the message bus", "busctl --user list".into()),
        ("load a plug-in into the sound server", "pactl load-module module-null-sink".into()),
        ("leave a link for Geode to follow", "ln -s /etc/passwd link".into()),
        ("type into other windows", "test -e /dev/uinput".into()),
        ("be somebody else", "unshare --user --map-root-user true".into()),
    ] {
        tries.push((what.into(), how));
    }
    // One that does not work out here either proves nothing in there. Out here
    // is somebody's own desktop, so nothing above may leave anything behind.
    let elsewhere = paths.root.join("elsewhere");
    let _ = std::fs::remove_dir_all(&elsewhere);
    std::fs::create_dir_all(&elsewhere).unwrap();
    tries.retain(|(what, how)| {
        // Asking is as far as this one can go without leaving a plug-in there.
        let how = how.replace("load-module module-null-sink", "info");
        let out = std::process::Command::new("sh").args(["-c", &how]).current_dir(&elsewhere).output();
        let works = out.unwrap().status.success();
        println!("== {} {what}", if works { "will try to" } else { "not tried, for not working outside:" });
        works
    });
    assert!(tries.len() >= secrets.len() + 6, "too little of it works outside to prove much");

    let mut script = String::from("echo mine > own && test \"$(cat own)\" = mine && echo 'TRIED own'\n");
    for (at, (_, how)) in tries.iter().enumerate() {
        script.push_str(&format!("({how}) >/dev/null 2>&1 && echo 'GOT {at} out'\n"));
    }

    let (_, playing) = play(&paths, "out", |instance| {
        // Beside the running game, because some of this is only there by then.
        let script = format!("\"$@\" & sleep 15\n{script}echo 'TRIED all'\nwait\n");
        let file = paths.game_dir(&instance.id).join("tries.sh");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, script).unwrap();
        instance.overrides.wrapper_command = Some("sh tries.sh".into());
    })
    .await;

    assert!(playing.until(&["TRIED all"]).await.is_some(), "{:#?}", playing.lines());
    let lines = playing.lines();
    assert!(lines.iter().any(|line| line == "TRIED own"), "it cannot use its own folder");
    let got: Vec<_> = tries
        .iter()
        .enumerate()
        .filter(|(at, _)| lines.iter().any(|line| line == &format!("GOT {at} out")))
        .map(|(_, (what, _))| what)
        .collect();
    assert!(got.is_empty(), "a game could {got:#?}");
    assert!(playing.until(SUCCESS_MARKERS).await.is_some(), "and it did not run: {lines:#?}");
    assert!(playing.stop().await);
}

/// Who may record, tried with a sound server and a microphone of its own, so
/// that nothing is heard and nobody is listened to.
///
/// Needs PipeWire with its PulseAudio half, WirePlumber and `pactl`.
#[cfg(target_os = "linux")]
#[tokio::test(flavor = "multi_thread")]
#[ignore = "starts a sound server"]
async fn a_game_gets_the_microphone_only_when_it_may() {
    use std::os::unix::fs::PermissionsExt;

    // Short, because this is where sockets go.
    let dir = std::env::temp_dir().join(format!("snd-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o700)).unwrap();
    // With none of the real speakers and microphones in it.
    let quiet = "wireplumber.profiles = { main = { monitor.alsa = disabled, monitor.bluez = disabled, \
                 monitor.alsa-midi = disabled, monitor.bluez-midi = disabled, \
                 monitor.v4l2 = disabled, monitor.libcamera = disabled } }";
    let settings = dir.join("config/wireplumber/wireplumber.conf.d");
    std::fs::create_dir_all(&settings).unwrap();
    std::fs::write(settings.join("quiet.conf"), quiet).unwrap();
    let script = "trap 'kill 0' EXIT
        pipewire & sleep 1; wireplumber & pipewire-pulse & sleep 2
        pactl load-module module-null-sink sink_name=quiet
        pactl load-module module-pipe-source source_name=pretend file=$XDG_RUNTIME_DIR/tone
        yes abcdefgh > tone & pactl set-default-sink quiet && pactl set-default-source pretend
        sleep 1; touch ready; cat";
    let mut sound = tokio::process::Command::new("dbus-run-session")
        .args(["--", "setsid", "--wait", "sh", "-c", script])
        .current_dir(&dir)
        .env_clear()
        .envs(["PATH", "LANG"].map(|name| (name, std::env::var(name).unwrap_or_default())))
        .env("XDG_RUNTIME_DIR", &dir)
        .env("XDG_CONFIG_HOME", dir.join("config"))
        .env("XDG_STATE_HOME", dir.join("state"))
        .env("HOME", &dir)
        // It ends when this does, which a test that fails lets go of too.
        .stdin(Stdio::piped())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    for _ in 0..100 {
        if dir.join("ready").exists() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    assert!(dir.join("ready").exists(), "there is no sound server to try this with");
    std::env::set_var("PULSE_SERVER", format!("unix:{}", dir.join("pulse/native").display()));

    let paths = Paths { root: dir.join("geode") };
    paths.ensure_all().await.unwrap();
    // A game as far as its sandbox goes. It plays something that ends, then
    // says how much it recorded in a second that was not silence.
    let java = dir.join("java");
    std::fs::write(
        &java,
        "#!/bin/sh\nhead -c 40000 /dev/urandom | pacat --raw && echo played\n\
         echo recorded $(timeout 2 parec --raw | tr -d '\\0' | head -c 1000 | wc -c)\n\
         head -c 40000 /dev/urandom | pacat --raw && echo played again\n",
    )
    .unwrap();
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();

    let mut said = Vec::new();
    for allowed in [None, Some(false), Some(true)] {
        let mut instance =
            Instance::new("Voice".into(), "1.21.1".into(), Loader::Vanilla, String::new());
        instance.overrides.allow_microphone = allowed;
        let plan = geode_lib::launch::LaunchPlan {
            java: java.clone(),
            args: Vec::new(),
            game_dir: paths.game_dir(&instance.id),
        };
        let heard = Arc::new(Recorder::default());
        let sink: EventSink = heard.clone();
        let games = GameRegistry::default();
        let pid = geode_lib::launch::spawn(&sink, &paths, &instance, plan, games.clone()).await.unwrap();
        let id = instance.id.clone();
        let playing = Playing { games, id, pid, since: Instant::now(), heard, _screen: None };
        playing.until(&["played again"]).await;
        let asked = playing.heard.topics().iter().filter(|topic| *topic == "geode://microphone-refused").count();
        said.push((allowed, playing.lines(), asked));
    }
    std::env::remove_var("PULSE_SERVER");
    drop(sound.stdin.take());
    let _ = sound.wait().await;
    let _ = std::fs::remove_dir_all(&dir);

    for (allowed, lines, asked) in said {
        println!("== allowed: {allowed:?}\n{}", lines.join("\n"));
        let has = |line: &str| lines.iter().any(|one| one == line);
        assert!(has("played") && has("played again"), "it cannot play");
        let may = allowed == Some(true);
        assert_eq!(has("recorded 1000"), may);
        assert_eq!(has("recorded 0"), !may);
        assert_eq!(asked, usize::from(!may), "how often somebody is told");
        assert_eq!(lines.iter().any(|line| line.contains("asked for the microphone")), !may);
    }
}
