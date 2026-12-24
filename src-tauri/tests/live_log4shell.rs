//! Log4Shell (CVE-2021-44228), against the real old servers that have it.
//!
//! The rest of the suite can say the shield is on the command line. Only this
//! says it works: each server is started the way the app and the host start
//! one, a chat line carrying the attack is put through it, and a listener on
//! this machine says whether the server came asking. The lookup goes to
//! localhost and is answered with nothing, so no code is ever fetched or run.
//!
//! ```sh
//! cargo test --test live_log4shell -- --ignored --nocapture
//! ```

use std::net::TcpListener;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use geode_lib::events::{EventSink, Events};
use geode_lib::net::{self, Progress};
use geode_lib::paths::Paths;
use geode_lib::server::{self, run, ServerKind};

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
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// How many times this server went asking after one line of chat.
async fn asked_after_chat(paths: &Paths, id: &str, allow: bool) -> usize {
    let mut server = server::load(paths, id).await.unwrap();
    server.settings.allow_log4shell = allow;
    // Off, so what is on the command line is the shield and nothing else.
    server.settings.read_commands = false;
    server.settings.memory_mb = 1024;
    server.save(paths).await.unwrap();

    let trap = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = trap.local_addr().unwrap().port();
    let asked = Arc::new(AtomicUsize::new(0));
    let count = asked.clone();
    std::thread::spawn(move || {
        for caller in trap.incoming() {
            drop(caller);
            count.fetch_add(1, Ordering::SeqCst);
        }
    });

    let console = Arc::new(Console::default());
    let sink: EventSink = console.clone();
    let registry = run::ServerRegistry::default();
    run::start(&sink, paths, &net::client(), &registry, id, None)
        .await
        .unwrap_or_else(|e| panic!("start: {e}"));
    until("the start", 240, &console, || console.has("Done (")).await;

    assert!(registry.send(id, &format!("say ${{jndi:ldap://127.0.0.1:{port}/x}}")));
    // Said after it, so seeing this one means the first has been logged.
    assert!(registry.send(id, "say that was all"));
    until("the second line", 60, &console, || console.has("that was all")).await;
    tokio::time::sleep(Duration::from_secs(1)).await;

    registry.stop(id);
    until("the stop", 60, &console, || !registry.is_running(id)).await;
    asked.load(Ordering::SeqCst)
}

async fn a_servers_log4shell_is_closed(kind: ServerKind, version: &str) {
    let paths = Paths {
        root: std::env::temp_dir().join(format!("geode-log4shell-{version}-{}", std::process::id())),
    };
    paths.ensure_all().await.unwrap();
    let mut server = server::create(&paths, "Old".into(), kind, version.into()).await.unwrap();
    server::install::install_jar(&net::client(), &paths, &mut server, &Progress::silent("test"))
        .await
        .unwrap_or_else(|e| panic!("install: {e}"));
    server::accept_eula(&paths, &mut server).await.unwrap();

    let free = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let file = paths.server_run(&server.id).join("server.properties");
    tokio::fs::write(
        &file,
        format!("server-port={free}\nserver-ip=127.0.0.1\nonline-mode=false\nlevel-type=flat\n"),
    )
    .await
    .unwrap();

    // The hole has to be seen open first, or its absence proves nothing.
    let open = asked_after_chat(&paths, &server.id, true).await;
    let shut = asked_after_chat(&paths, &server.id, false).await;
    println!("== {version}: {open} without the shield, {shut} with it");
    let _ = tokio::fs::remove_dir_all(&paths.root).await;
    assert!(open > 0, "{version} did not ask even unprotected, so this proves nothing");
    assert_eq!(shut, 0, "{version} still asks");
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads and runs an old Minecraft server"]
async fn minecraft_1_7_10_is_closed() {
    a_servers_log4shell_is_closed(ServerKind::Vanilla, "1.7.10").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads and runs an old Minecraft server"]
async fn minecraft_1_12_2_is_closed() {
    a_servers_log4shell_is_closed(ServerKind::Vanilla, "1.12.2").await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "downloads and runs an old Minecraft server"]
async fn minecraft_1_17_1_is_closed() {
    a_servers_log4shell_is_closed(ServerKind::Vanilla, "1.17.1").await;
}
