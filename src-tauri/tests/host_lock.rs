//! `geoded` as it really runs: started once by a person, and again by itself in
//! a sandbox.
//!
//! What it can reach is asked of `/proc`, which shows a process's files as that
//! process would find them. Offline, and part of a normal `cargo test`.
#![cfg(target_os = "linux")]

use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

use geode_lib::paths::Paths;
use geode_lib::remote::{self, Added, Hosts};
use geode_lib::share::link::Pin;
use geode_lib::share::trust::{Trust, TrustedClient};

const TOKEN: &str = "a-token-that-is-long-enough-to-be-one-0123456789";

/// A host that was started, and what it said. Gone when the test is.
struct Host {
    outside: Child,
    port: u16,
    /// The certificate it said it has, or `None` when it encrypts nothing.
    pin: Option<Pin>,
    root: PathBuf,
}

impl Drop for Host {
    fn drop(&mut self) {
        let _ = self.outside.kill();
        let _ = self.outside.wait();
        until("the host did not go", || is_free(self.port));
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn until(what: &str, is_so: impl Fn() -> bool) {
    let waiting = Instant::now();
    while !is_so() {
        assert!(waiting.elapsed() < Duration::from_secs(20), "{what}");
        std::thread::sleep(Duration::from_millis(20));
    }
}

fn waited_for<T>(work: impl std::future::Future<Output = T>) -> T {
    tokio::runtime::Runtime::new().unwrap().block_on(work)
}

fn is_free(port: u16) -> bool {
    TcpListener::bind(("127.0.0.1", port)).is_ok()
}

impl Host {
    /// A folder with a `home` for the host in it, a `token`, and something that
    /// is none of the host's business.
    fn folder(tag: &str) -> PathBuf {
        let root = std::env::temp_dir().join(format!("geode-lock-{tag}-{}", uuid::Uuid::new_v4()));
        std::fs::create_dir_all(root.join("home")).unwrap();
        std::fs::write(root.join("token"), TOKEN).unwrap();
        std::fs::write(root.join("secret"), "a secret").unwrap();
        root
    }

    fn start(root: PathBuf, change: impl FnOnce(&mut Command)) -> Self {
        let mut command = Command::new(env!("CARGO_BIN_EXE_geoded"));
        command
            .current_dir(&root)
            // Both as somebody may write them, from where they are.
            .env("GEODE_HOME", "home")
            .env("GEODE_TOKEN_FILE", "token")
            // Any that is free, which it says when it has one.
            .env("GEODE_LISTEN", "127.0.0.1:0")
            .env("SOMEBODY_ELSES", "a secret")
            .env_remove("GEODE_TOKEN")
            .stdin(Stdio::null())
            .stdout(std::fs::File::create(root.join("said")).unwrap());
        change(&mut command);
        let mut host = Self { outside: command.spawn().unwrap(), port: 0, pin: None, root };
        let port = |said: String| said.split("listening on 127.0.0.1:").nth(1)?.split(',').next()?.parse().ok();
        until("the host never listened", || port(host.said()).is_some());
        host.port = port(host.said()).unwrap();
        let pin = |said: String| Pin::from_hex(said.split("about this host: ").nth(1)?.get(..64)?);
        let plain = |said: String| said.contains("encrypts nothing");
        until("it never said who it is", || pin(host.said()).is_some() || plain(host.said()));
        host.pin = pin(host.said());
        host
    }

    fn said(&self) -> String {
        std::fs::read_to_string(self.root.join("said")).unwrap()
    }

    fn address(&self) -> String {
        format!("127.0.0.1:{}", self.port)
    }

    /// Asked over TLS, and only of the certificate it said it has.
    fn get(&self, path: &str) -> String {
        let trust = Trust::Pinned(self.pin.expect("a host that encrypts"));
        let url = format!("https://{}{path}", self.address());
        waited_for(async {
            let client = TrustedClient::new(trust).unwrap().client;
            client.get(url).bearer_auth(TOKEN).send().await.unwrap().text().await.unwrap()
        })
    }

    /// Ask it to stop the way a system or a container does.
    fn stops_when_asked(&mut self) {
        // SAFETY: one signal, to the process this test started.
        unsafe { libc::kill(self.outside.id() as i32, libc::SIGTERM) };
        assert!(self.outside.wait().unwrap().success());
        assert!(self.said().contains("stopped"), "{}", self.said());
        assert!(is_free(self.port));
    }

    /// The host that answers, as its folder in `/proc`, or `None` when this
    /// machine cannot sandbox. CI must be able to.
    fn inside(&self) -> Option<PathBuf> {
        if self.get("/v1/host").contains(r#""unsandboxed":null"#) {
            let children = |of: &Path| {
                let tasks = std::fs::read_dir(of.join("task")).unwrap().flatten();
                let ids = tasks.filter_map(|t| std::fs::read_to_string(t.path().join("children")).ok());
                let ids: Vec<String> = ids.collect();
                ids.join(" ").split_whitespace().map(|id| Path::new("/proc").join(id)).next()
            };
            let mut process = Path::new("/proc").join(self.outside.id().to_string());
            while let Some(child) = children(&process) {
                process = child;
            }
            let runs = std::fs::read_to_string(process.join("cmdline")).unwrap();
            assert!(runs.contains("geoded\0locked-up"), "{runs}");
            return Some(process);
        }
        assert!(std::env::var_os("CI").is_none(), "nothing was tested: {}", self.said());
        None
    }
}

#[test]
fn a_host_reaches_its_own_folder_and_nothing_else_of_the_accounts() {
    let mut host = Host::start(Host::folder("reach"), |_| {});
    assert!(host.get("/health").contains(r#"{"ok":true}"#));
    let Some(process) = host.inside() else {
        return;
    };

    let sees = |path: &Path| process.join("root").join(path.strip_prefix("/").unwrap());
    assert!(sees(&host.root.join("home/servers")).is_dir());
    assert!(sees(&host.root.join("token")).is_file());
    std::fs::write(sees(&host.root.join("home/new")), "x").expect("it cannot change its own folder");
    for out_of_reach in [
        host.root.join("secret"),
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("src"),
        dirs::home_dir().unwrap().join(".ssh"),
        PathBuf::from("/run"),
        PathBuf::from("/var"),
        PathBuf::from("/etc/machine-id"),
    ] {
        assert!(!sees(&out_of_reach).exists(), "it can reach {}", out_of_reach.display());
    }
    // Its session is not the one of the terminal it may have been started in,
    // or on an older Linux it could type there.
    // SAFETY: only looks a number up.
    let session = |id: u32| unsafe { libc::getsid(id as i32) };
    let id = process.file_name().unwrap().to_str().unwrap().parse().unwrap();
    assert_ne!(session(id), session(host.outside.id()));
    let told = std::fs::read(process.join("environ")).unwrap();
    assert!(!String::from_utf8_lossy(&told).contains("SOMEBODY_ELSES"), "it was told more than it needs");

    host.stops_when_asked();
}

/// The one outside is all a person sees, and all a system kills.
#[test]
fn killing_the_one_outside_stops_the_one_inside() {
    let mut host = Host::start(Host::folder("killed"), |_| {});
    if host.inside().is_none() {
        return;
    }
    host.outside.kill().unwrap();
    host.outside.wait().unwrap();
    until("the host went on with nobody to stop it", || is_free(host.port));
    until("it did not stop properly", || host.said().contains("\"stopped\""));
}

/// Whoever broke in can change everything in `GEODE_HOME`, so what is found
/// there the next time is not to be believed.
#[test]
fn a_link_left_in_its_folder_does_not_lead_out_the_next_time() {
    let root = Host::folder("link");
    let token = root.join("home/token");
    std::fs::write(&token, TOKEN).unwrap();
    // As far as whoever left it could make this look like a Java.
    for folder in ["home/java", "not-a-java/bin"] {
        std::fs::create_dir_all(root.join(folder)).unwrap();
    }
    std::fs::write(root.join("not-a-java/bin/java"), "").unwrap();
    for (left, to) in [("home/found", "secret"), ("home/java/21", "not-a-java")] {
        std::os::unix::fs::symlink(root.join(to), root.join(left)).unwrap();
    }
    let host = Host::start(root.clone(), |command| {
        command.env("GEODE_TOKEN_FILE", &token);
    });
    if let Some(process) = host.inside() {
        for to in ["secret", "not-a-java"] {
            let at = process.join("root").join(root.join(to).strip_prefix("/").unwrap());
            assert!(!at.exists(), "it can reach {to}");
        }
        // Which is no use to somebody who put it there themselves, unless they
        // are told.
        let log = std::fs::read_to_string(root.join("home/logs/geode.log")).unwrap();
        assert!(log.contains("home/found is a link to"), "{log}");
    }
}

/// As in a container, or on a system that forbids it: it runs all the same,
/// and says what is missing.
#[test]
fn a_host_that_cannot_have_a_sandbox_runs_and_says_so() {
    let root = Host::folder("without");
    let nothing = root.join("no-programs");
    let mut host = Host::start(root, |command| {
        command.env("PATH", nothing);
    });
    assert!(host.said().contains("not in a sandbox"), "{}", host.said());
    let log = std::fs::read_to_string(host.root.join("home/logs/geode.log")).unwrap();
    assert!(log.contains("not in a sandbox"), "{log}");
    assert!(!host.get("/v1/host").contains(r#""unsandboxed":null"#));
    host.stops_when_asked();
}

#[test]
fn a_host_in_the_apps_own_folder_says_so() {
    for (tag, file, warns) in [("alone", "config.json", false), ("shared", "accounts.json", true)] {
        let root = Host::folder(tag);
        std::fs::write(root.join("home").join(file), "{}").unwrap();
        let mut host = Host::start(root, |_| {});
        assert_eq!(host.said().contains("Set GEODE_HOME"), warns, "{}", host.said());
        host.stops_when_asked();
    }
}

/// What a person does in the app, against a host that is really running: it is
/// added by the fingerprint it printed, and is the same host after a restart
/// and another one after its folder has gone.
#[test]
fn the_app_adds_a_host_by_the_fingerprint_it_printed() {
    use std::os::unix::fs::PermissionsExt;

    let root = Host::folder("tls");
    let app = Paths { root: root.join("app") };
    let add = |address: String| {
        waited_for(remote::add(&app, "the cupboard".into(), address, TOKEN.into()))
    };
    let listed = || {
        waited_for(async { remote::servers(&Hosts::load(&app).await.unwrap().hosts[0]).await })
    };

    // The same port each time, because the address is what a host is known by.
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let start = || {
        // A folder for what each says, since the end of one takes its own away.
        let kept = root.join("runs").join(uuid::Uuid::new_v4().to_string());
        std::fs::create_dir_all(&kept).unwrap();
        Host::start(kept, |command| {
            command
                .env("GEODE_HOME", root.join("home"))
                .env("GEODE_TOKEN_FILE", root.join("token"))
                .env("GEODE_LISTEN", format!("127.0.0.1:{port}"));
        })
    };

    let mut host = start();
    let pin = host.pin.unwrap();
    assert!(!host.said().contains(TOKEN));
    let key = root.join("home/host/identity.key");
    assert_eq!(std::fs::metadata(key).unwrap().permissions().mode() & 0o777, 0o600);

    match add(host.address()).unwrap() {
        Added::Unproven { fingerprint } => assert_eq!(fingerprint, pin),
        Added::Saved { .. } => panic!("nobody was asked about it"),
    }
    let added = add(format!("{} {}", host.address(), pin.to_hex())).unwrap();
    assert!(matches!(added, Added::Saved { .. }));
    assert!(listed().unwrap().is_empty());
    host.stops_when_asked();
    drop(host);

    let host = start();
    assert_eq!(host.pin, Some(pin), "a restart made it another host");
    assert!(listed().unwrap().is_empty());
    drop(host);

    std::fs::remove_dir_all(root.join("home/host")).unwrap();
    let host = start();
    assert_ne!(host.pin, Some(pin));
    let refused = listed().expect_err("it is not the host that was added").to_string();
    assert!(refused.contains("not sent the token"), "{refused}");
    drop(host);
    let _ = std::fs::remove_dir_all(root);
}

/// For somebody whose own proxy does the encrypting.
#[test]
fn a_host_told_to_serve_plain_http_does_and_says_so() {
    let mut host = Host::start(Host::folder("plain"), |command| {
        command.env("GEODE_PLAIN_HTTP", "1");
    });
    assert_eq!(host.pin, None);
    let health = waited_for(async {
        reqwest::get(format!("http://{}/health", host.address())).await.unwrap().text().await
    });
    assert!(health.unwrap().contains(r#"{"ok":true}"#));
    assert!(!host.root.join("home/host").exists());
    host.stops_when_asked();
}

#[test]
fn an_argument_somebody_typed_is_refused() {
    let out = Command::new(env!("CARGO_BIN_EXE_geoded")).arg("--data").output().unwrap();
    assert!(!out.status.success());
    assert!(String::from_utf8_lossy(&out.stderr).contains("takes no arguments"));
}
