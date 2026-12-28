//! The pack host as it really runs: a process of its own, started from one of
//! Geode's own programs.
//!
//! The tests in `share::host` run the same code on a thread, because a unit
//! test is not a program that can be started again. So this is where the
//! process itself is proved: that it is what answers, that it can reach nothing
//! a player should not have, and that it neither outlives Geode nor takes
//! Geode with it.
//!
//! Offline, and part of a normal `cargo test`.

use std::time::{Duration, Instant};

use geode_lib::paths::Paths;
use geode_lib::server::share::ServerShare;
use geode_lib::server::{Server, ServerKind};
use geode_lib::share::code::Code;
use geode_lib::share::host::{Host, INFO_PATH, PACK_PATH};
use geode_lib::share::identity::Identity;
use geode_lib::share::trust::{Trust, TrustedClient};

/// A `GEODE_HOME` that goes when the test does.
struct Scratch(Paths);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0.root);
    }
}

/// A home with a shared server in it, one that is not shared, and an account.
async fn a_home(tag: &str) -> (Scratch, Code) {
    // The process is `geoded`, because this one is a test.
    geode_lib::share::answers::start_as(env!("CARGO_BIN_EXE_geoded"));
    let root = std::env::temp_dir().join(format!("geode-pack-host-{tag}-{}", uuid::Uuid::new_v4()));
    let home = Scratch(Paths { root });
    let paths = &home.0;
    let code = Code::generate();
    for id in ["survival", "private"] {
        let mut server = Server::new(id.into(), ServerKind::Fabric, "1.21.1".into());
        server.id = id.into();
        server.build = "0.16.9".into();
        let run = paths.server_run(id);
        std::fs::create_dir_all(run.join("world")).unwrap();
        std::fs::write(run.join("world/level.dat"), "a world").unwrap();
        std::fs::write(run.join("ops.json"), "[]").unwrap();
        std::fs::create_dir_all(run.join("mods")).unwrap();
        let mut filler = vec![0u8; 4 << 20];
        getrandom::fill(&mut filler).unwrap();
        std::fs::write(run.join("mods/filler.jar"), filler).unwrap();
        server.save(paths).await.unwrap();
    }
    let share = ServerShare {
        code: code.clone(),
        include_config: false,
        settings: Default::default(),
        picked: Vec::new(),
        listing: None,
        forbidden: Vec::new(),
        shared: true,
        player_memory_mb: None,
    };
    geode_lib::server::share::save(paths, "survival", &share).await.unwrap();
    for secret in [paths.accounts_file(), paths.config_file(), paths.hosts_file()] {
        std::fs::write(secret, "a secret").unwrap();
    }
    (home, code)
}

async fn get(paths: &Paths, port: u16, path: &str, code: &Code) -> reqwest::Response {
    let pin = Identity::load_or_create(paths).await.unwrap().pin();
    TrustedClient::new(Trust::Pinned(pin))
        .unwrap()
        .client
        .get(format!("https://127.0.0.1:{port}{path}"))
        .bearer_auth(code.raw())
        .timeout(Duration::from_secs(20))
        .send()
        .await
        .unwrap()
}

async fn until(what: &str, mut is_so: impl FnMut() -> bool) {
    let waiting = Instant::now();
    while !is_so() {
        assert!(waiting.elapsed() < Duration::from_secs(20), "{what}");
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
}

/// Asked by knocking. Windows lets a port be opened for IPv4 beside a listener
/// that already has it for both, so opening it would say nothing.
fn is_free(port: u16) -> bool {
    std::net::TcpStream::connect(("127.0.0.1", port)).is_err()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_player_is_answered_and_the_port_goes_when_sharing_stops() {
    let (home, code) = a_home("answered").await;
    let host = Host::start(home.0.clone(), 0, None).await.unwrap();
    let port = host.local_addr.port();

    let info: serde_json::Value = get(&home.0, port, INFO_PATH, &code).await.json().await.unwrap();
    assert_eq!(info["name"], "survival");
    let pack = get(&home.0, port, PACK_PATH, &code).await;
    assert_eq!(pack.status(), 200);
    let said = pack.content_length();
    let pack = pack.bytes().await.unwrap();
    assert_eq!(said, Some(pack.len() as u64));
    assert!(pack.len() > 4 << 20 && pack.starts_with(b"PK"), "that was not the pack");
    let refused = get(&home.0, port, PACK_PATH, &Code::generate()).await;
    assert_eq!(refused.status(), 401);

    host.stop().await;
    assert!(is_free(port), "the port was still held once stopping was done");
}

/// Where Geode is killed there is nobody to tell the pack host to stop, and a
/// port left answering for nobody would keep the next Geode off it.
#[tokio::test(flavor = "multi_thread")]
async fn killing_geode_takes_the_pack_host_with_it() {
    use std::io::BufRead;

    let mut geode = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "a_geode_to_kill", "--ignored", "--nocapture"])
        .stdout(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let said = std::io::BufReader::new(geode.stdout.take().unwrap());
    let port = said
        .lines()
        .map_while(Result::ok)
        .find_map(|line| line.split_once("sharing on ")?.1.trim().parse::<u16>().ok())
        .expect("it never started sharing");
    assert!(!is_free(port));

    geode.kill().unwrap();
    geode.wait().unwrap();
    until("the pack host outlived Geode", || is_free(port)).await;
}

/// Not a test: the Geode the one above kills.
#[tokio::test(flavor = "multi_thread")]
#[ignore]
async fn a_geode_to_kill() {
    let (home, _) = a_home("to-kill").await;
    let host = Host::start(home.0.clone(), 0, None).await.unwrap();
    // Gone from the disk now, since nothing will run once it is killed.
    drop(home);
    println!("\nsharing on {}", host.local_addr.port());
    tokio::time::sleep(Duration::from_secs(60)).await;
}

/// What only Linux can be asked: `/proc` shows every process as it is, down to
/// the files it would find if it looked.
#[cfg(target_os = "linux")]
mod seen_from_outside {
    use std::path::{Path, PathBuf};

    use super::*;

    /// The inodes of the sockets listening on `port`, whoever they belong to.
    fn listening(port: u16) -> Vec<String> {
        let mut found = Vec::new();
        for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
            for line in std::fs::read_to_string(table).unwrap_or_default().lines().skip(1) {
                let fields: Vec<&str> = line.split_whitespace().collect();
                if fields[3] == "0A" && fields[1].ends_with(&format!(":{port:04X}")) {
                    found.push(fields[9].to_string());
                }
            }
        }
        found
    }

    fn holds(process: &Path, inodes: &[String]) -> bool {
        let open = std::fs::read_dir(process.join("fd")).into_iter().flatten().flatten();
        open.filter_map(|fd| std::fs::read_link(fd.path()).ok())
            .any(|to| inodes.iter().any(|inode| to == Path::new(&format!("socket:[{inode}]"))))
    }

    /// The one process that has `port`, as its folder in `/proc`.
    fn holder(port: u16) -> PathBuf {
        let inodes = listening(port);
        assert_eq!(inodes.len(), 1, "one socket listens on {port}");
        let processes = std::fs::read_dir("/proc").unwrap().flatten().map(|entry| entry.path());
        let holders: Vec<PathBuf> = processes.filter(|process| holds(process, &inodes)).collect();
        assert_eq!(holders.len(), 1, "one process has port {port}: {holders:?}");
        holders.into_iter().next().unwrap()
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_port_belongs_to_a_process_that_can_reach_only_the_packs() {
        let (home, code) = a_home("reach").await;
        let paths = &home.0;
        let host = Host::start(paths.clone(), 0, None).await.unwrap();
        let port = host.local_addr.port();
        let process = holder(port);
        assert!(!holds(Path::new("/proc/self"), &listening(port)), "Geode has the port itself");
        let runs = std::fs::read_to_string(process.join("cmdline")).unwrap();
        assert!(runs.contains("answer-players"), "{runs}");

        // Its environment is no place to find a token either.
        let told = std::fs::read(process.join("environ")).unwrap();
        for name in told.split(|b| *b == 0).filter_map(|var| var.split(|b| *b == b'=').next()) {
            let name = String::from_utf8_lossy(name);
            assert!(["", "PATH", "LD_LIBRARY_PATH", "PWD"].contains(&&*name), "it was told {name}");
        }

        if let Some(why) = host.unsandboxed {
            assert!(std::env::var_os("CI").is_none(), "the rest was not tested: {why}");
            return host.stop().await;
        }

        // The filesystem as that process has it.
        let inside = |path: &Path| process.join("root").join(path.strip_prefix("/").unwrap());
        assert!(inside(&paths.share_dir().join("outgoing")).is_dir(), "it cannot see the packs");
        for out_of_reach in [
            paths.accounts_file(),
            paths.config_file(),
            paths.hosts_file(),
            paths.share_dir().join("identity.key"),
            paths.server("private"),
            paths.server("survival"),
            PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src"),
            dirs::home_dir().unwrap().join(".ssh"),
            PathBuf::from("/run"),
            PathBuf::from("/var"),
        ] {
            assert!(!inside(&out_of_reach).exists(), "it can reach {}", out_of_reach.display());
        }
        let mounts = std::fs::read_to_string(process.join("mountinfo")).unwrap();
        let packs = mounts.lines().find(|line| line.contains("/share/outgoing ")).unwrap();
        assert!(packs.contains(" ro,"), "it can change the packs: {packs}");

        // And the network: a port handed to it, and nothing else. The filter is
        // what keeps the port from being made into a way out, which
        // `share::offline` tests.
        let status = std::fs::read_to_string(process.join("status")).unwrap();
        assert!(status.contains("Seccomp:\t2\n"), "{status}");
        let network = std::fs::read_to_string(process.join("net/dev")).unwrap();
        let cards: Vec<&str> =
            network.lines().skip(2).filter_map(|line| line.split_once(':')).map(|l| l.0.trim()).collect();
        assert_eq!(cards, ["lo"], "it is on a network");
        assert_ne!(
            std::fs::read_link(process.join("ns/net")).unwrap(),
            std::fs::read_link("/proc/self/ns/net").unwrap(),
            "it can reach what else listens on this computer"
        );

        // Seen through all of that, it still does its job.
        assert_eq!(get(paths, port, PACK_PATH, &code).await.status(), 200);
        host.stop().await;
    }

    /// It is the part most likely to be crashed by somebody, so Geode has to
    /// notice, which is what `ShareService` starts another one on.
    #[tokio::test(flavor = "multi_thread")]
    async fn geode_is_told_when_it_dies() {
        let (home, _) = a_home("dies").await;
        let host = Host::start(home.0.clone(), 0, None).await.unwrap();
        let port = host.local_addr.port();
        let pid = holder(port).file_name().unwrap().to_str().unwrap().parse().unwrap();
        assert!(!host.has_ended());

        // SAFETY: one signal, to the process this test started.
        unsafe { libc::kill(pid, libc::SIGKILL) };
        tokio::time::timeout(Duration::from_secs(10), host.ended())
            .await
            .expect("nobody noticed");
        assert!(host.has_ended() && is_free(port));
    }
}
