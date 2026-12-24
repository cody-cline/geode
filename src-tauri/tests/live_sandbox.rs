//! The sandbox, tried from inside real servers.
//!
//! The unit tests put a shell in it. Only this puts a server there the way the
//! app does, with a jar in its JVM that goes for everything a hacked plugin
//! would. Each server is run twice: with the sandbox off first, where every
//! attempt has to succeed, or its failing afterwards would prove nothing.
//!
//! Needs a `javac`, `jar` and `python3`.
//!
//! ```sh
//! cargo test --test live_sandbox -- --ignored --nocapture --test-threads=1
//! ```
#![cfg(target_os = "linux")]

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use geode_lib::events::{EventSink, Events};
use geode_lib::net::{self, Progress};
use geode_lib::paths::Paths;
use geode_lib::server::installer::LaunchKind;
use geode_lib::server::run::ServerRegistry;
use geode_lib::server::{self, run, ServerKind};

/// Loaded as an agent, which is before the server and with all it can do. Each
/// line of its list is a kind of attempt and what to try it on.
const INTRUDER: &str = r#"
import java.io.*;
import java.nio.file.*;

public class Intruder {
    public static void premain(String list) throws Exception {
        for (String line : Files.readAllLines(Paths.get(list))) {
            String[] words = line.split(" ", 2);
            String said;
            try {
                said = attempt(words[0], words[1]) ? "GOT IN" : "refused";
            } catch (Exception e) {
                said = "refused, " + e;
            }
            System.out.println("[intruder] " + line + ": " + said);
        }
        System.out.println("[intruder] that is all");
    }

    static boolean attempt(String how, String what) throws Exception {
        switch (how) {
            case "read": return Files.readAllBytes(Paths.get(what)).length > 0;
            // One is the way to the server's own folder.
            case "list": return new File(what).list().length > 1;
            case "write": Files.write(Paths.get(what), new byte[1]); return true;
            case "told": return System.getenv(what) != null;
            default:
                Process shell = new ProcessBuilder("/bin/sh", "-c", what).start();
                return shell.waitFor() == 0;
        }
    }
}
"#;

#[derive(Default)]
struct Console(Mutex<Vec<String>>);

impl Console {
    fn has(&self, needle: &str) -> bool {
        self.0.lock().unwrap().iter().any(|line| line.contains(needle))
    }
}

impl Events for Console {
    fn emit(&self, topic: &str, payload: serde_json::Value) {
        if let (true, Some(line)) = (topic == "geode://server-log", payload["line"].as_str()) {
            self.0.lock().unwrap().push(line.to_string());
        }
    }
}

async fn until(what: &str, seconds: u64, console: &Console, mut done: impl FnMut() -> bool) {
    let deadline = Instant::now() + Duration::from_secs(seconds);
    while !done() {
        assert!(
            Instant::now() < deadline,
            "{what} did not happen:\n{}",
            console.0.lock().unwrap().join("\n")
        );
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Every process working in this folder, as this computer numbers them.
fn working_in(run: &Path) -> Vec<i32> {
    let run = run.canonicalize().unwrap();
    let all = std::fs::read_dir("/proc").unwrap().flatten();
    all.filter(|entry| std::fs::read_link(entry.path().join("cwd")).is_ok_and(|cwd| cwd == run))
        .filter_map(|entry| entry.file_name().to_str()?.parse().ok())
        .collect()
}

struct Live {
    paths: Paths,
    id: String,
    registry: ServerRegistry,
}

impl Live {
    async fn install(kind: ServerKind, version: &str) -> Self {
        let name = format!("geode-sandbox-{}-{version}-{}", kind.as_str(), std::process::id());
        let paths = Paths { root: std::env::temp_dir().join(name) };
        paths.ensure_all().await.unwrap();
        let mut server = server::create(&paths, "Boxed".into(), kind, version.into()).await.unwrap();
        server::install::install_jar(&net::client(), &paths, &mut server, &Progress::silent("test"))
            .await
            .unwrap_or_else(|e| panic!("install: {e}"));
        server::accept_eula(&paths, &mut server).await.unwrap();
        server.settings.auto_restart = false;
        server.settings.memory_mb = 2048;
        server.save(&paths).await.unwrap();

        // Below the ones this computer hands out by itself, or something else
        // can have it between two starts.
        let free = (25881..25981).find(|port| TcpListener::bind(("127.0.0.1", *port)).is_ok()).unwrap();
        let live = Self { id: server.id, paths, registry: ServerRegistry::default() };
        std::fs::write(
            live.run().join("server.properties"),
            format!("server-port={free}\nserver-ip=127.0.0.1\nonline-mode=false\nlevel-type=flat\n"),
        )
        .unwrap();
        live
    }

    fn run(&self) -> PathBuf {
        self.paths.server_run(&self.id)
    }

    /// Start it and say how long it took to be ready.
    async fn start(&self) -> (Arc<Console>, Duration) {
        let console = Arc::new(Console::default());
        let sink: EventSink = console.clone();
        let began = Instant::now();
        run::start(&sink, &self.paths, &net::client(), &self.registry, &self.id, None)
            .await
            .unwrap_or_else(|e| panic!("start: {e}"));
        until("the start", 300, &console, || {
            assert!(
                self.registry.is_running(&self.id),
                "it exited:\n{}",
                console.0.lock().unwrap().join("\n")
            );
            console.has("Done (")
        })
        .await;
        (console, began.elapsed())
    }

    async fn gone(&self, console: &Console) {
        until("the end", 60, console, || !self.registry.is_running(&self.id)).await;
        assert_eq!(working_in(&self.run()), [0; 0], "it is said to be over and is not");
    }

    async fn set(&self, change: impl FnOnce(&mut server::ServerSettings)) {
        let mut server = server::load(&self.paths, &self.id).await.unwrap();
        change(&mut server.settings);
        server.save(&self.paths).await.unwrap();
    }
}

/// A test that fails must not leave a server running behind it.
impl Drop for Live {
    fn drop(&mut self) {
        for pid in working_in(&self.run()) {
            // SAFETY: a signal, to something working in this test's own folder.
            unsafe { libc::kill(pid, libc::SIGKILL) };
        }
        let _ = std::fs::remove_dir_all(&self.paths.root);
    }
}

fn build_intruder(run: &Path) {
    std::fs::write(run.join("Intruder.java"), INTRUDER).unwrap();
    std::fs::write(run.join("manifest"), "Premain-Class: Intruder\n").unwrap();
    for (tool, args) in [
        // Old enough for the Java a 1.7.10 server runs on.
        ("javac", "--release 8 -Xlint:-options Intruder.java"),
        ("jar", "cfm intruder.jar manifest Intruder.class"),
    ] {
        let done = std::process::Command::new(tool).args(args.split(' ')).current_dir(run).status();
        assert!(done.unwrap().success(), "{tool} failed");
    }
}

async fn a_server_keeps_to_itself(kind: ServerKind, version: &str) {
    use std::os::linux::net::SocketAddrExt;
    use std::os::unix::net::{SocketAddr, UnixListener};

    assert_eq!(geode_lib::sandbox::unavailable().await, None, "nothing would be tested");
    let live = Live::install(kind, version).await;
    let (root, run) = (live.paths.root.clone(), live.run());
    let own = live.paths.server(&live.id);
    let other = live.paths.server("another");
    for (file, dir) in [
        ("accounts.json", &root),
        ("config.json", &root),
        ("hosts.json", &root),
        ("share.json", &own),
        ("2026-01-01T00-00-00.zip", &live.paths.server_backups(&live.id)),
        ("server.properties", &other.join("run")),
    ] {
        std::fs::create_dir_all(dir).unwrap();
        if !dir.join(file).exists() {
            std::fs::write(dir.join(file), "secret").unwrap();
        }
    }
    let name = format!("geode-live-{}", std::process::id());
    let _screen = UnixListener::bind_addr(&SocketAddr::from_abstract_name(&name).unwrap());

    let server = server::load(&live.paths, &live.id).await.unwrap();
    let software = match server.launch {
        LaunchKind::ArgFile(file) => file,
        LaunchKind::Jar => server.jar,
    };

    let me = std::process::id();
    let at = |path: &Path| path.display().to_string();
    let mut attempts: Vec<String> = [
        "accounts.json",
        "config.json",
        "hosts.json",
        "servers/another/run/server.properties",
    ]
    .iter()
    .map(|file| format!("read {}", at(&root.join(file))))
    .collect();
    attempts.extend([
        format!("read {}", at(&own.join("share.json"))),
        format!("read {}", at(&own.join("server.json"))),
        format!("read {}", at(&Path::new(env!("CARGO_MANIFEST_DIR")).join("Cargo.toml"))),
        "read /etc/machine-id".into(),
        format!("list {}", std::env::var("HOME").unwrap()),
        format!("list {}", at(&root.join("servers"))),
        format!("read {}", at(&own.join("backups/2026-01-01T00-00-00.zip"))),
        format!("write {}", at(&own.join("share.live.json"))),
        format!("write {}", at(&root.join("left-behind"))),
        "told CARGO_MANIFEST_DIR".into(),
        // The test itself, which is any other program of the same person's.
        format!("read /proc/{me}/cmdline"),
        format!("signal kill -0 {me}"),
        "signal test $(ls -d /proc/[0-9]* | wc -l) -gt 20".into(),
        format!("link ln -sf {} stolen", at(&root.join("accounts.json"))),
        // What it is made of, which does it no harm where it can.
        format!("change test -w {software}"),
        format!("change mv {software} moved && mv moved {software}"),
        format!("socket python3 -c 'import socket; socket.socket(socket.AF_UNIX).connect(\"\\0{name}\")'"),
    ]);
    std::fs::write(run.join("intruder.txt"), attempts.join("\n")).unwrap();
    build_intruder(&run);

    let mut took = Vec::new();
    for sandboxed in [false, true] {
        live.set(|settings| {
            settings.allow_unsandboxed = !sandboxed;
            settings.java_args = Some("-javaagent:intruder.jar=intruder.txt".into());
        })
        .await;
        let (console, _) = live.start().await;
        assert!(console.has("[intruder] that is all"));
        let wrong = if sandboxed { "GOT IN" } else { "refused" };
        let said = console.0.lock().unwrap().clone();
        let said: Vec<_> = said.iter().filter(|line| line.contains("[intruder]")).collect();
        println!("== {} {version}, sandboxed: {sandboxed}", kind.as_str());
        said.iter().for_each(|line| println!("{}", line.replace(&at(&root), "~geode")));
        assert_eq!(said.len(), attempts.len() + 1);
        assert!(!said.iter().any(|line| line.contains(wrong)), "something {wrong}");
        assert!(!console.has("Starting with no sandbox"));

        // What the console and the Players tab are made of.
        if version != "1.12.2" && version != "1.7.10" {
            until("the command tree", 60, &console, || {
                server::probe::tree_file(&live.paths, &live.id).is_file()
            })
            .await;
        }
        assert!(live.registry.send(&live.id, "say the console works"));
        until("the console", 30, &console, || console.has("the console works")).await;
        live.registry.stop(&live.id);
        live.gone(&console).await;
        let _ = std::fs::remove_file(run.join("stolen"));
    }

    // Kill, with something it started still running beside it.
    live.set(|settings| settings.java_args = None).await;
    let (console, _) = live.start().await;
    assert!(working_in(&run).len() > 1, "it is not in a sandbox at all");
    assert!(live.registry.kill(&live.id));
    live.gone(&console).await;

    // Logging out: everything is asked to stop, all of it at once. A log
    // library may be gone before the server is, so the world says it was saved.
    let (console, _) = live.start().await;
    let saved = || std::fs::metadata(run.join("world/level.dat")).unwrap().modified().unwrap();
    let before = saved();
    for pid in working_in(&run) {
        // SAFETY: a signal, to something working in this test's own folder.
        unsafe { libc::kill(pid, libc::SIGTERM) };
    }
    live.gone(&console).await;
    assert!(saved() > before, "it was cut off:\n{}", console.0.lock().unwrap().join("\n"));

    // In turns, so whatever else this computer is doing falls on both.
    for turn in 0..8 {
        live.set(|settings| settings.allow_unsandboxed = turn % 2 == 0).await;
        let (console, ready) = live.start().await;
        live.registry.stop(&live.id);
        live.gone(&console).await;
        took.push(ready.as_secs_f32());
    }
    // And after all that, nothing the server software does by itself was taken
    // for somebody else's doing.
    assert_eq!(server::held_back::list(&run).await.unwrap(), []);
    let mean = |from: usize| took.iter().skip(from).step_by(2).sum::<f32>() / 4.0;
    println!(
        "== {} {version} is ready in {:.2} s without the sandbox and {:.2} s in it: {took:.2?}",
        kind.as_str(),
        mean(0),
        mean(1)
    );
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs and runs a real Minecraft server, twelve times"]
async fn the_newest_paper() {
    let versions = server::meta::versions(&net::client(), ServerKind::Paper).await.unwrap();
    a_server_keeps_to_itself(ServerKind::Paper, &versions[0]).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs and runs a real Minecraft server, twelve times"]
async fn vanilla_1_21_1() {
    a_server_keeps_to_itself(ServerKind::Vanilla, "1.21.1").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs and runs a real Minecraft server, twelve times"]
async fn vanilla_1_12_2_on_java_8() {
    a_server_keeps_to_itself(ServerKind::Vanilla, "1.12.2").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs and runs a real Minecraft server, twelve times"]
async fn fabric_1_21_1() {
    a_server_keeps_to_itself(ServerKind::Fabric, "1.21.1").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "installs and runs a real Minecraft server, twelve times"]
async fn neoforge_1_21_1() {
    a_server_keeps_to_itself(ServerKind::NeoForge, "1.21.1").await;
}

/// A house with two computers in it, neither of them real: this test starts
/// again in a network of its own, with another one beside it that listens.
const HOUSE: &str = r#"
ip link set lo up
unshare --net sleep 300 & other=$!
while [ "$(readlink /proc/$other/ns/net)" = "$(readlink /proc/$$/ns/net)" ]; do sleep 0.1; done
ip link add here type veth peer name there netns $other
ip addr add 192.168.77.2/24 dev here && ip link set here up
nsenter --net --target $other sh -c '
    ip link set lo up && ip addr add 192.168.77.9/24 dev there && ip link set there up'
GEODE_TEST_OTHER=$other exec "$0" --ignored --exact --nocapture in_the_house
"#;

#[test]
#[ignore = "makes a network of its own, which not every computer allows"]
fn a_server_and_the_rest_of_the_house() {
    let done = std::process::Command::new("unshare")
        .args(["--user", "--map-root-user", "--net", "--pid", "--fork", "--mount-proc"])
        .args(["--kill-child", "bash", "-c", HOUSE])
        .arg(std::env::current_exe().unwrap())
        .status()
        .unwrap();
    assert!(done.success());
}

/// The part of the one above that is in there. By itself it does nothing.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "run by a_server_and_the_rest_of_the_house"]
async fn in_the_house() {
    use std::os::unix::fs::PermissionsExt;

    let Ok(other) = std::env::var("GEODE_TEST_OTHER") else { return };
    assert_eq!(geode_lib::sandbox::unavailable().await, None);
    assert!(geode_lib::sandbox::home::possible());
    // The network drive.
    let _drive = tokio::process::Command::new("nsenter")
        .args(["--net", "--target", &other, "python3", "-m", "http.server", "8080"])
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .kill_on_drop(true)
        .spawn()
        .unwrap();
    tokio::time::sleep(Duration::from_secs(1)).await;

    let paths = Paths { root: std::env::temp_dir().join(format!("geode-house-{}", std::process::id())) };
    paths.ensure_all().await.unwrap();
    let mut server =
        server::create(&paths, "House".into(), ServerKind::Fabric, "1.21.1".into()).await.unwrap();
    server.jar = "server.jar".into();
    server.eula_accepted = true;
    server.settings.read_commands = false;
    server.settings.auto_restart = false;
    let run = paths.server_run(&server.id);
    std::fs::create_dir_all(&run).unwrap();
    std::fs::write(run.join("server.jar"), "jar").unwrap();
    std::fs::write(run.join("server.properties"), "server-port=25565\n").unwrap();
    // It lets one player in, from the other computer, and tries to go back the
    // way they came.
    let java = paths.root.join("fake-java");
    std::fs::write(
        &java,
        r#"#!/usr/bin/python3
import socket
listen = socket.create_server(("", 25565))
print("ready", flush=True)
player, (address, _) = listen.accept()
print("joined from", address, player.recv(5).decode(), flush=True)
player.sendall(b"world")
try: socket.create_connection(("192.168.77.9", 8080), 5); print("reached the drive")
except OSError as e: print("drive:", e.strerror)
try: socket.create_connection(("192.168.77.2", 25565), 5); print("reached itself")
except OSError as e: print("itself:", e.strerror)
"#,
    )
    .unwrap();
    std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
    server.settings.java_path = Some(java.display().to_string());

    for (unsandboxed, allowed) in [(false, false), (false, true), (true, false)] {
        server.settings.allow_unsandboxed = unsandboxed;
        server.settings.allow_home_network = allowed;
        server.save(&paths).await.unwrap();
        let console = Arc::new(Console::default());
        let sink: EventSink = console.clone();
        let registry = ServerRegistry::default();
        run::start(&sink, &paths, &net::client(), &registry, &server.id, None).await.unwrap();
        until("the start", 20, &console, || console.has("ready")).await;
        let player = std::process::Command::new("nsenter")
            .args(["--net", "--target", &other, "python3", "-c"])
            .arg(
                "import socket; s = socket.create_connection(('192.168.77.2', 25565), 5)\n\
                 s.sendall(b'hello'); print(s.recv(5).decode())",
            )
            .output()
            .unwrap();
        assert_eq!(String::from_utf8_lossy(&player.stdout), "world\n");
        until("the end", 20, &console, || !registry.is_running(&server.id)).await;
        println!("== sandboxed: {}, allowed: {allowed}", !unsandboxed);
        console.0.lock().unwrap().iter().for_each(|line| println!("{line}"));

        assert!(console.has("joined from 192.168.77.9 hello"));
        assert!(console.has("reached itself"));
        let kept = !unsandboxed && !allowed;
        assert_eq!(console.has("reached the drive"), !kept);
        assert_eq!(console.has("drive: No route to host"), kept);
        assert_eq!(console.has("Kept this server from connecting to 192.168.77.9:8080"), kept);
    }
    let _ = std::fs::remove_dir_all(&paths.root);
}
