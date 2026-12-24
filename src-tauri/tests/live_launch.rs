//! End-to-end: install a real Minecraft version and start it.
//!
//! This is the test that proves the whole chain — metadata resolution, library
//! and asset downloads, native extraction, Java selection, classpath assembly
//! and argument templating — actually produces a JVM that reaches the game's
//! render loop. Everything else is a proxy for this.
//!
//! It downloads several hundred megabytes and needs a display, so it is
//! `#[ignore]` by default. The two small tests beside it, of how it judges a
//! log and of how it stops what it started, need neither:
//!
//! ```sh
//! # vanilla, newest release
//! cargo test --test live_launch -- --ignored --nocapture
//!
//! # pin a version and loader
//! GEODE_TEST_VERSION=1.21.1 GEODE_TEST_LOADER=fabric \
//!   cargo test --test live_launch -- --ignored --nocapture
//! ```

use std::path::PathBuf;
use std::process::Stdio;
use std::time::{Duration, Instant};

use tokio::io::{AsyncBufReadExt, BufReader};

use geode_lib::auth::store::Session;
use geode_lib::config::Config;
use geode_lib::install;
use geode_lib::instance::Instance;
use geode_lib::meta::{self, Loader, ManifestCache};
use geode_lib::net::{self, Progress};
use geode_lib::paths::Paths;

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

/// The game and whatever it was started inside, stopped when this is dropped so
/// that a failed assertion stops them too.
struct Run {
    child: tokio::process::Child,
    /// The process group all of it is in. `xvfb-run` is a script that starts
    /// the X server and then the game, and killing it leaves both behind.
    #[cfg(unix)]
    group: libc::pid_t,
}

impl Run {
    fn start(mut command: tokio::process::Command) -> Self {
        #[cfg(unix)]
        command.process_group(0);
        let child = command.spawn().expect("could not start the JVM");
        Self {
            #[cfg(unix)]
            group: child.id().expect("it has only just started") as libc::pid_t,
            child,
        }
    }

    /// Stop all of it, and say whether nothing is left.
    #[cfg(unix)]
    fn stop(&mut self) -> bool {
        // Asked before it is made to, so the X server takes its lock file away.
        for signal in [libc::SIGTERM, libc::SIGKILL] {
            // SAFETY: a signal to a group this process made and nothing else
            // is in.
            unsafe { libc::kill(-self.group, signal) };
            for _ in 0..100 {
                // One that has ended is still in the group until it is waited
                // for, and only this one is ours to wait for.
                let _ = self.child.try_wait();
                // SAFETY: as above, and signal 0 only asks who is there.
                if unsafe { libc::kill(-self.group, 0) } != 0 {
                    return true;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
        }
        false
    }

    /// Stop it. Nothing starts it inside anything else here: `xvfb-run` is for
    /// where there is an X server to run.
    #[cfg(not(unix))]
    fn stop(&mut self) -> bool {
        self.child.start_kill().is_ok()
    }
}

impl Drop for Run {
    fn drop(&mut self) {
        self.stop();
    }
}

/// One line for each the process prints, whatever encoding it is in.
fn read_lines(
    from: impl tokio::io::AsyncRead + Send + Unpin + 'static,
    front: &'static str,
    to: tokio::sync::mpsc::Sender<String>,
) {
    tokio::spawn(async move {
        let mut lines = BufReader::new(from).split(b'\n');
        while let Ok(Some(line)) = lines.next_segment().await {
            let _ = to.send(format!("{front}{}", String::from_utf8_lossy(&line))).await;
        }
    });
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

/// As `xvfb-run` is: a script with the display running behind it and the game
/// in front.
#[cfg(unix)]
#[tokio::test]
async fn stopping_a_run_stops_what_it_started() {
    let mut script = tokio::process::Command::new("sh");
    script
        .args(["-c", "sleep 30 & echo $!; sleep 30; echo over"])
        .stdout(Stdio::piped());
    let mut run = Run::start(script);
    let mut said = BufReader::new(run.child.stdout.take().unwrap()).lines();
    let behind: libc::pid_t = said.next_line().await.unwrap().unwrap().parse().unwrap();
    let alive = |pid| unsafe { libc::kill(pid, 0) } == 0;
    assert!(alive(behind));

    assert!(run.stop());
    assert!(!alive(-run.group), "something in it is still running");
    assert!(!alive(behind), "what it started in the background is still running");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads hundreds of megabytes and launches the game"]
async fn installs_and_launches_minecraft() {
    let root = std::env::var_os("GEODE_HOME")
        .map(PathBuf::from)
        .unwrap_or_else(|| std::env::temp_dir().join("geode-e2e"));
    let paths = Paths { root };
    paths.ensure_all().await.unwrap();

    let client = net::client();
    let manifests = ManifestCache::new();

    let loader = std::env::var("GEODE_TEST_LOADER")
        .ok()
        .and_then(|s| Loader::parse(&s))
        .unwrap_or(Loader::Vanilla);

    let game_version = match std::env::var("GEODE_TEST_VERSION") {
        Ok(v) => v,
        Err(_) => {
            let manifest = manifests.get(&client, &paths).await.unwrap();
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
        &paths,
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
        install::classpath(&paths, &installed.version, &installed.client_jar, &features)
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

    let instance = Instance::new(
        "e2e".into(),
        game_version.clone(),
        loader,
        loader_version.clone(),
    );
    let config = Config::default();
    let session = Session {
        username: "GeodeTester".into(),
        uuid: geode_lib::auth::offline_uuid("GeodeTester"),
        access_token: "0".into(),
        user_type: "legacy",
    };

    let mut plan =
        geode_lib::launch::build_plan(&paths, &config, &instance, &installed, &session).unwrap();
    geode_lib::launch::shield(&paths, &instance, &mut plan).await.unwrap();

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

    let use_xvfb = std::env::var("GEODE_TEST_XVFB").as_deref() != Ok("0");
    let mut command = if use_xvfb {
        // Run offscreen so the test does not throw a window onto the desktop.
        let mut c = tokio::process::Command::new("xvfb-run");
        c.arg("-a")
            .arg("-s")
            .arg("-screen 0 1280x720x24")
            .arg(&plan.java)
            .args(&plan.args);
        // Where the script keeps the display's password, which it does not live
        // to take away again.
        c.env("TMPDIR", &paths.root);
        // And no way to the desktop: 26.4 asks for Wayland first, and opened
        // its window there with this display running unused behind it. Named
        // after nothing rather than taken away, because with none named it is
        // `wayland-0` that is tried.
        c.env("WAYLAND_DISPLAY", "none");
        // Xvfb has no GPU, so force Mesa's software rasteriser.
        c.env("LIBGL_ALWAYS_SOFTWARE", "1");
        c.env("GALLIUM_DRIVER", "llvmpipe");
        c
    } else {
        let mut c = tokio::process::Command::new(&plan.java);
        c.args(&plan.args);
        c
    };

    command
        .current_dir(&plan.game_dir)
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .stdin(Stdio::null());
    let mut run = Run::start(command);

    let (tx, mut rx) = tokio::sync::mpsc::channel::<String>(512);
    read_lines(run.child.stdout.take().unwrap(), "", tx.clone());
    read_lines(run.child.stderr.take().unwrap(), "[stderr] ", tx);

    let mut reached_main = false;
    let mut reached_render = false;
    let mut transcript: Vec<String> = Vec::new();
    let deadline = tokio::time::Instant::now() + Duration::from_secs(240);

    loop {
        let line = tokio::select! {
            line = rx.recv() => line,
            _ = tokio::time::sleep_until(deadline) => None,
            // In a group of its own the game does not get the terminal's
            // Ctrl-C, and dying of it here would leave the game behind.
            _ = tokio::signal::ctrl_c() => None,
        };
        let Some(line) = line else { break };

        transcript.push(line.clone());
        if line.contains(PROGRESS_MARKER) {
            reached_main = true;
            println!("== game started: {}", line.trim());
        }
        if SUCCESS_MARKERS.iter().any(|m| line.contains(m)) {
            reached_render = true;
            println!("== reached the render loop: {}", line.trim());
            break;
        }
    }

    assert!(run.stop(), "something this started is still running");

    if reached_render {
        println!("== PASS: Minecraft {game_version} launched and rendered");
        return;
    }

    eprintln!("---- last output ----");
    for line in transcript.iter().rev().take(40).rev() {
        eprintln!("{line}");
    }
    assert!(reached_main, "the game never got past JVM startup");
    match never_rendered(&transcript) {
        // Getting to `Setting user:` and a window that could not be made is
        // already everything this crate is responsible for.
        Ok(line) => println!("== PASS: Minecraft {game_version} started, with no GPU: {line}"),
        Err(why) => panic!("the game started and never rendered, and {why}"),
    }
}
