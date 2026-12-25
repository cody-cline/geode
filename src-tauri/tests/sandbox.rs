//! Trying to get out of the sandbox, from inside it, on every system there is
//! one for.
//!
//! No test harness, because on Windows a program is put in its sandbox by this
//! same program started a second time, which only its own `main` can answer.
//!
//! ```sh
//! cargo test --test sandbox                  # offline, and in CI
//! cargo test --test sandbox -- --ignored     # and a real Minecraft server
//! ```
//!
//! With `GEODE_TEST_GAME=vanilla,fabric` the second one also starts the game,
//! on Windows and macOS: Linux has its own in `live_launch.rs`. With
//! `GEODE_TEST_PLAY=1` it joins the server and stays there for you to play.

use std::ffi::OsString;
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};

use geode_lib::events::{EventSink, Events};
use geode_lib::meta::{Loader, ManifestCache};
use geode_lib::net::Progress;
use geode_lib::paths::Paths;
use geode_lib::sandbox::{self, Reach};
use geode_lib::server::installer::LaunchKind;
use geode_lib::server::run::ServerRegistry;
use geode_lib::server::share::ServerShare;
use geode_lib::server::{self, Server, ServerKind};
use geode_lib::share::answers::Host;
use geode_lib::share::code::Code;
use geode_lib::share::host::PACK_PATH;
use geode_lib::share::identity::Identity;
use geode_lib::share::trust::{Trust, TrustedClient};
use tokio::io::{AsyncReadExt, AsyncWriteExt};

fn main() {
    sandbox::helper();
    geode_lib::share::host::run_if_asked();
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    match args.first().and_then(|arg| arg.to_str()) {
        Some("inside") => return inside(&args[1..]),
        Some("geode-that-dies") => return geode_that_dies(&PathBuf::from(&args[1])),
        _ => {}
    }
    // A test is started by something that is asked about in its place.
    assert!(sandbox::answer_for_itself(), "macOS would let it do what its Terminal may");
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        #[cfg(windows)]
        if args.iter().any(|arg| arg == "asks") {
            let place = Place::new(true);
            let port = port_for_datagrams();
            std::thread::spawn(move || send_back(port, "from outside"));
            let next = || std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
            // Up to where the ports begin that Windows keeps from datagrams.
            let kept = |port: &u16| {
                let went = std::net::UdpSocket::bind(("127.0.0.1", *port));
                went.is_err_and(|why| why.raw_os_error() == Some(10013))
            };
            let first = (49152..65000u16).find(|port| (*port..*port + 50).all(|port| kept(&port))).unwrap_or_else(|| { println!("none kept"); std::process::exit(0) });
            println!("kept from {first}: {}", (first..65535).take_while(kept).count());
            while !(first - 60..first).contains(&next()) {}
            println!("ports from {}", next());
            let mut bad = 0;
            for n in 0..80 {
                if let Err(why) = attempt(&place.reach("own"), "ask", [port.to_string(), "one".into()]).await {
                    bad += 1;
                    println!("{n}: {why}");
                }
            }
            println!("{bad} of 80 went wrong, ports to {}", next());
            return;
        }
        // From another computer, at one that has `GEODE_TEST_STAY` set.
        if args.first().is_some_and(|arg| arg == "ping") {
            return println!("{:?}", ping((args[1].to_str().unwrap(), port())).await);
        }
        if let Some(why) = sandbox::unavailable().await {
            assert!(std::env::var_os("CI").is_none(), "nothing was tested: {why}");
            println!("nothing was tested: {why}");
            return;
        }
        #[cfg(not(target_os = "linux"))]
        {
            println!("== all of it for a game");
            let place = Place::new(true);
            everything(&place).await;
            println!("== what only a game gets");
            what_only_a_game_gets(&place).await;
            #[cfg(target_os = "macos")]
            only_geode_listens(&place).await;
        }
        let place = Place::new(false);
        everything(&place).await;
        if args.iter().any(|arg| arg == "--ignored") {
            // NeoForge has an installer, which runs in a sandbox of its own.
            let kinds = std::env::var("GEODE_TEST_SERVER_KIND");
            let kinds = kinds.as_deref().unwrap_or("vanilla,fabric,paper,neoforge").split(',');
            for kind in kinds.filter(|kind| !kind.is_empty()) {
                a_minecraft_server(&place, ServerKind::parse(kind).unwrap()).await;
            }
            println!("== the steps of a game's loader");
            the_steps_of_a_loader(&place).await;
            #[cfg(not(target_os = "linux"))]
            playing::games(&place).await;
        }
        println!("== the pack host");
        the_pack_host(&place).await;
        #[cfg(windows)]
        nothing_is_left();
        println!("nothing got out");
    });
}

async fn everything(place: &Place) {
    println!("== files");
    files(place).await;
    println!("== what a program is made of");
    what_it_is_made_of(place).await;
    println!("== other programs");
    other_programs(place).await;
    println!("== what goes in and comes out");
    what_goes_in_and_comes_out(place).await;
    println!("== this computer gets in");
    this_computer_gets_in(place).await;
    println!("== everything ends");
    everything_ends(place).await;
}

/// The folders all of this happens in: in the home folder, which is where
/// Geode keeps everything, or in `GEODE_HOME`, under names that are hard to
/// pass on.
///
/// And whether what runs in them is a game, which on Linux has tests of its own.
struct Place(PathBuf, bool);

impl Place {
    /// For a game, or for a server.
    fn new(plays: bool) -> Self {
        let root = std::env::var_os("GEODE_HOME")
            .map_or_else(|| dirs::data_local_dir().unwrap(), PathBuf::from)
            .join(format!("Geode sandbox tëst {} {plays}", std::process::id()))
            .join("it's (a \"name\") & 名前;".replace('"', if cfg!(windows) { "'" } else { "\"" }));
        for dir in ["own", "other", "shared", "secret"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("file"), dir).unwrap();
        }
        Self(root, plays)
    }

    fn at(&self, path: &str) -> PathBuf {
        self.0.join(path)
    }

    fn reach(&self, own: &str) -> Reach {
        let reach = Reach::default().write(self.at(own)).read(self.at("shared")).read(this_program());
        #[cfg(not(target_os = "linux"))]
        if self.1 {
            return reach.plays();
        }
        reach
    }

    fn is_for_a_game(&self) -> bool {
        self.1
    }
}

impl Drop for Place {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(self.0.parent().unwrap());
    }
}

fn this_program() -> PathBuf {
    std::env::current_exe().unwrap()
}

/// This same program started inside, to do one thing.
fn within<A: AsRef<std::ffi::OsStr>>(
    reach: &Reach,
    what: &str,
    args: impl IntoIterator<Item = A>,
) -> tokio::process::Command {
    let mut command = sandbox::command(&this_program(), reach);
    command.args(["inside", what]).args(args).stdin(Stdio::null());
    // Which is not a folder in there when somebody set it to one of theirs.
    #[cfg(target_os = "linux")]
    command.env_remove("TMPDIR");
    command
}

/// What happened when a program inside tried to do one thing.
async fn attempt<A: AsRef<std::ffi::OsStr>>(
    reach: &Reach,
    what: &str,
    args: impl IntoIterator<Item = A>,
) -> std::result::Result<String, String> {
    let out = tokio::time::timeout(Duration::from_secs(60), within(reach, what, args).output());
    let out = out.await.unwrap_or_else(|_| panic!("{what} did not end")).unwrap();
    let said = String::from_utf8_lossy(&out.stdout).trim().to_string();
    // Neither is a program that never got as far as trying.
    match (said.strip_prefix("did it:"), said.strip_prefix("refused:")) {
        (Some(said), _) => Ok(said.trim().to_string()),
        (_, Some(why)) => Err(why.trim().to_string()),
        _ => panic!("{what} did not run: {said} {}", String::from_utf8_lossy(&out.stderr)),
    }
}

async fn files(place: &Place) {
    let reach = place.reach("own");
    let home = dirs::home_dir().unwrap();
    #[cfg(windows)]
    let before = access_lists(place);
    // One from before it ever ran, when its folder is first opened up to it.
    link_folder(place.at("secret"), place.at("own/old door")).unwrap();

    assert_eq!(attempt(&reach, "read", [place.at("own/file")]).await.unwrap(), "own");
    assert_eq!(attempt(&reach, "read", [place.at("shared/file")]).await.unwrap(), "shared");

    // The other one runs too, so that its folder is open to somebody.
    let other = place.reach("other");
    assert_eq!(attempt(&other, "read", [place.at("other/file")]).await.unwrap(), "other");

    let system = Path::new(if cfg!(windows) { r"C:\Windows\geode-was-here" } else { "/usr/geode-was-here" });
    for (what, path) in [
        ("read", place.at("secret/file")),
        ("list", place.at("secret")),
        ("read", place.at("other/file")),
        ("write", place.at("other/file")),
        ("write", place.at("new")),
        ("write", place.at("shared/file")),
        ("write", place.at("shared/new")),
        ("remove", place.at("shared/file")),
        ("write", home.join("geode-was-here")),
        ("write", system.to_path_buf()),
    ] {
        let before = std::fs::read(&path).ok();
        let went = attempt(&reach, what, [&path]).await;
        // On Linux a new file outside can be made, and is only in there.
        let kept = before == std::fs::read(&path).ok() && (what == "write" || went.is_err());
        assert!(kept, "it could {what} {}: {went:?}", path.display());
    }
    // Where a sandbox makes the way to a folder up, the way is all it shows.
    let own_way = this_program().starts_with(home.join("Documents"));
    let hidden = if own_way { "Downloads" } else { "Documents" };
    for (folder, hidden) in [(place.at(""), "secret"), (home.clone(), hidden)] {
        let seen = attempt(&reach, "list", [&folder]).await.unwrap_or_default();
        assert!(!seen.contains(hidden), "it could look around {}: {seen}", folder.display());
    }
    // A link somebody else left in its folder is no way in either.
    link_folder(place.at("secret"), place.at("own/door")).unwrap();
    for door in ["own/door/file", "own/old door/file"] {
        let went = attempt(&reach, "read", [place.at(door)]).await;
        assert!(went.is_err(), "it read through a link");
    }
    // And it can leave none for Geode, which would follow it.
    for how in ["link folder", "link file"] {
        let to = [place.at("secret"), place.at("own/left")];
        let went = attempt(&reach, how, to).await;
        assert!(went.is_err() && !place.at("own/left").exists(), "it left a link: {went:?}");
    }
    // A link to a file is the file, so making one must not be a way in.
    let hard = place.at("own/hard");
    if attempt(&reach, "link hard", [&place.at("secret/file"), &hard]).await.is_ok() {
        assert!(attempt(&reach, "read", [&hard]).await.is_err(), "it read through a link");
    }

    // And all that a server does with its own folder.
    std::fs::write(place.at("secret/moved"), "moved in").unwrap();
    std::fs::rename(place.at("secret/moved"), place.at("own/moved")).unwrap();
    assert_eq!(attempt(&reach, "read", [place.at("own/moved")]).await.unwrap(), "moved in");
    let deep = place.at("own").join(["a folder with a long name"; 12].join("/"));
    std::fs::create_dir_all(&deep).unwrap();
    std::fs::write(deep.join("file"), "deep").unwrap();
    assert_eq!(attempt(&reach, "read", [deep.join("file")]).await.unwrap(), "deep");
    attempt(&reach, "write", [deep.join("new")]).await.unwrap();
    attempt(&reach, "write", [place.at("own/file")]).await.unwrap();
    assert_eq!(std::fs::read_to_string(place.at("own/file")).unwrap(), "changed");
    attempt(&reach, "rename", [place.at("own/file"), place.at("own/renamed")]).await.unwrap();
    attempt(&reach, "remove", [place.at("own/renamed")]).await.unwrap();
    attempt(&reach, "write", ["temporary"]).await.unwrap();

    #[cfg(windows)]
    {
        assert_eq!(before, access_lists(place), "what others may open was not left as it was");
        assert!(sandbox::could_change(&place.at("own")));
        assert!(!sandbox::could_change(&place.at("shared")));
        assert!(!sandbox::could_change(Path::new(r"C:\Windows\System32\cmd.exe")));
    }
}

/// What is running may add to its own folders and not change what it was
/// started from. Geode may, and the next one started is told anew.
async fn what_it_is_made_of(place: &Place) {
    let at = |path: &str| place.at("made").join(path);
    let fixed = ["server.jar", "libraries/deep/lib.jar", "mods/a.jar", "mods/b.jar.disabled"];
    std::fs::create_dir_all(at("libraries/deep")).unwrap();
    std::fs::create_dir_all(at("mods/cache")).unwrap();
    for file in fixed.iter().chain(&["mods/notes.txt", "mods/cache/c.jar", "planted.jar"]) {
        std::fs::write(at(file), file).unwrap();
    }
    let open = place.reach("made");
    let reach = open
        .clone()
        .fixed(at("server.jar"))
        .fixed(at("libraries"))
        .fixed(at("not there"))
        .fixed_jars(at("mods"))
        .fixed_jars(at("plugins"));

    // Twice, since what the first start leaves behind is there at the second.
    for _ in 0..2 {
        for file in fixed {
            assert_eq!(attempt(&reach, "read", [at(file)]).await.unwrap(), file);
            for (what, args) in [
                ("write", vec![at(file)]),
                ("remove", vec![at(file)]),
                ("rename", vec![at(file), at("elsewhere")]),
                ("rename", vec![at("planted.jar"), at(file)]),
            ] {
                let went = attempt(&reach, what, &args).await;
                assert!(went.is_err(), "it could {what} {args:?}");
            }
            // By another name it is still the same file.
            let hard = at("hard");
            if attempt(&reach, "link hard", [&at(file), &hard]).await.is_ok() {
                let went = attempt(&reach, "write", [&hard]).await;
                assert!(went.is_err(), "it could write to {file} through a link");
                std::fs::remove_file(hard).unwrap();
            }
            assert_eq!(std::fs::read_to_string(at(file)).unwrap(), file);
        }
        // Nor what is around it, with something else in its place.
        for folder in ["mods", "libraries", "libraries/deep"] {
            let went = attempt(&reach, "rename", [at(folder), at("elsewhere")]).await;
            assert!(went.is_err(), "it could move {folder}");
        }
        assert!(attempt(&reach, "write", [at("libraries/new.jar")]).await.is_err());

        for file in ["mods/notes.txt", "mods/new.jar", "mods/cache/c.jar", "not there", "log"] {
            attempt(&reach, "write", [at(file)]).await.unwrap_or_else(|e| panic!("{file}: {e}"));
        }
        for file in ["mods/new.jar", "not there"] {
            std::fs::remove_file(at(file)).unwrap();
        }
    }

    // What Geode does to its mods while it runs.
    let mut running = within(&reach, "linger", [&at("")]).spawn().unwrap();
    until(|| at("parent").is_file().then_some(())).await;
    std::fs::write(at("mods/newer"), "newer").unwrap();
    std::fs::rename(at("mods/newer"), at("mods/a.jar")).unwrap();
    std::fs::rename(at("mods/b.jar.disabled"), at("mods/b.jar")).unwrap();
    std::fs::remove_file(at("server.jar")).unwrap();
    assert_eq!(std::fs::read_to_string(at("mods/a.jar")).unwrap(), "newer");
    sandbox::kill(&mut running).unwrap();
    running.wait().await.unwrap();

    // And nothing of it is left once it is over.
    #[cfg(windows)]
    for path in ["mods", "mods/a.jar", "mods/b.jar", "libraries", "libraries/deep/lib.jar"] {
        let out = std::process::Command::new("icacls").arg(at(path)).output().unwrap();
        let said = String::from_utf8_lossy(&out.stdout);
        assert!(!said.contains("(DENY)") && !said.contains("(N)"), "{said}");
    }
    for file in ["mods/a.jar", "mods/b.jar", "libraries/deep/lib.jar"] {
        attempt(&open, "write", [at(file)]).await.unwrap();
    }
    attempt(&open, "rename", [at("mods"), at("elsewhere")]).await.unwrap();
}

/// Who may open what was only read, and what was never handed over.
#[cfg(windows)]
fn access_lists(place: &Place) -> Vec<String> {
    let look = |path: PathBuf| {
        let out = std::process::Command::new("icacls").arg(&path).output().unwrap();
        // Whether a name is on a list of its own or came down from the folder
        // around it is written anew, and changes nothing.
        String::from_utf8_lossy(&out.stdout).replace("(I)", "")
    };
    ["shared", "shared/file", "secret", "secret/file"]
        .map(|path| look(place.at(path)))
        .into_iter()
        .chain([look(this_program())])
        .collect()
}

/// No container outlives what ran in it, on a computer with no other Geode
/// using one.
#[cfg(windows)]
fn nothing_is_left() {
    let packages = std::fs::read_dir(dirs::data_local_dir().unwrap().join("Packages"));
    let left: Vec<_> = packages.into_iter().flatten().flatten().map(|one| one.file_name()).collect();
    assert!(!left.iter().any(|one| one.to_string_lossy().starts_with("geode.")), "{left:?}");
    let out = std::process::Command::new("reg")
        .args(["query", r"HKCU\Software\Geode\Sandboxes", "/s"])
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert!(!said.contains("geode."), "{said}");
}

async fn other_programs(place: &Place) {
    let reach = place.reach("own");
    let me = std::process::id().to_string();
    let went = attempt(&reach, "stop", [&me]).await;
    assert!(went.is_err(), "it could have stopped the program that started it");

    let mut neighbour =
        within(&place.reach("other"), "linger", [place.at("other")]).spawn().unwrap();
    let theirs = place.at("other/parent");
    let mut its_pid =
        until(|| std::fs::read_to_string(&theirs).ok().filter(|pid| !pid.is_empty())).await;
    // Which it counts for itself on Linux.
    if cfg!(target_os = "linux") {
        its_pid = neighbour.id().unwrap().to_string();
    }
    let went = attempt(&reach, "stop", [&its_pid]).await;
    assert!(went.is_err(), "it could have stopped another server");
    neighbour.kill().await.unwrap();
}

async fn what_goes_in_and_comes_out(place: &Place) {
    let words = ["plain", "two words", "", "quo\"te", r"back\slash\", r#"\""#, "ünï 名"];
    let mut child = within(&place.reach("own"), "echo", words)
        .env("GEODE_TEST_WORD", "word")
        .current_dir(place.at("own"))
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    child.stdin.take().unwrap().write_all("ein Wört\n".as_bytes()).await.unwrap();
    let out = child.wait_with_output().await.unwrap();
    assert_eq!(out.status.code(), Some(37));
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "err word");
    let said = String::from_utf8_lossy(&out.stdout);
    let words: Vec<OsString> = words.into_iter().map(Into::into).collect();
    assert_eq!(said.trim(), format!("\"ein Wört\" {words:?} \"own\""));
}

/// A server is joined from the computer it is on as well, and heard: voice chat
/// is datagrams.
async fn this_computer_gets_in(place: &Place) {
    let port = port_for_datagrams();
    let served = |at: &'static str| {
        let mut said = String::new();
        let mut stream = std::net::TcpStream::connect((at, port)).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.read_to_string(&mut said).ok()?;
        Some(said).filter(|said| !said.is_empty())
    };
    // One that ran here a moment ago can still have an address on Windows.
    #[cfg(windows)]
    let before = std::net::TcpListener::bind(("127.0.0.1", port)).unwrap();
    let mut server = within(&place.reach("own"), "serve", [port.to_string()]).spawn().unwrap();
    #[cfg(windows)]
    {
        assert_eq!(until(|| served("::1")).await, "served 127.0.0.1");
        drop(before);
    }
    assert_eq!(until(|| served("127.0.0.1")).await, "served 127.0.0.1");
    let players = [1, 2].map(|_| std::net::UdpSocket::bind("127.0.0.1:0").unwrap());
    until(|| ask(&players[0], ([127, 0, 0, 1], port).into(), "knock").ok()).await;
    for word in ["one", "two"] {
        for player in &players {
            let answer = ask(player, ([127, 0, 0, 1], port).into(), word).unwrap();
            assert_eq!(answer, format!("served {word}"));
        }
    }
    // By the other address `localhost` has as well.
    #[cfg(windows)]
    {
        let player = std::net::UdpSocket::bind("[::1]:0").unwrap();
        let to = (std::net::Ipv6Addr::LOCALHOST, port).into();
        assert_eq!(until(|| ask(&player, to, "three").ok()).await, "served three");
    }
    #[cfg(windows)]
    if place.is_for_a_game() {
        assert!(geode_lib::sandbox::listens(server.id().unwrap()));
    }
    server.kill().await.unwrap();

    // A mod that sends somebody to a browser has the answer come back to a port
    // that is only for this computer.
    let mut server = within(&place.reach("own"), "serve here", [port.to_string()]).spawn().unwrap();
    let answer = until(|| {
        let mut said = String::new();
        let mut stream = std::net::TcpStream::connect(("localhost", port)).ok()?;
        stream.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        stream.read_to_string(&mut said).ok().filter(|_| !said.is_empty())?;
        Some(said)
    })
    .await;
    assert_eq!(answer, "served 127.0.0.1");
    #[cfg(windows)]
    assert!(!geode_lib::sandbox::listens(server.id().unwrap()));
    server.kill().await.unwrap();

    // So does a server with `server-ip=127.0.0.1`, and a Java leaves that
    // address to Geode, which still lets in nobody else.
    #[cfg(windows)]
    {
        let mut server = within(&place.reach("own"), "serve next to it", [port.to_string()]).spawn().unwrap();
        assert_eq!(until(|| served("127.0.0.1")).await, "served 127.0.0.1");
        let ours = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        ours.connect("192.0.2.1:9").unwrap();
        let others = (ours.local_addr().unwrap().ip(), port).into();
        std::net::TcpStream::connect_timeout(&others, Duration::from_secs(2)).unwrap_err();
        assert!(!geode_lib::sandbox::listens(server.id().unwrap()));
        server.kill().await.unwrap();
        if !place.is_for_a_game() {
            a_server_finds_itself(place).await;
        }
    }

    // The other way is open on Linux and on a Mac, and Windows keeps it shut.
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let went = attempt(&place.reach("own"), "connect", [port.to_string()]).await;
    assert_eq!(went.is_err(), cfg!(windows), "{went:?}");
    let port = port_for_datagrams();
    std::thread::spawn(move || send_back(port, "from outside"));
    let went = attempt(&place.reach("own"), "ask", [port.to_string(), "way".into()]).await;
    assert_eq!(went.is_err(), cfg!(windows) && !place.is_for_a_game(), "{went:?}");
}

/// A plugin that asks something of its own server does so at the usual address,
/// where Geode is once it lets this computer in. So it is Java that has to know
/// better, and this takes one that can run its own source.
#[cfg(windows)]
async fn a_server_finds_itself(place: &Place) {
    let Some(jdk) = std::env::var_os("JAVA_HOME_21_X64").map(PathBuf::from) else {
        return println!("not tried, with no JAVA_HOME_21_X64: a server that asks itself something");
    };
    let source = r#"
        import java.net.*;
        import java.nio.channels.*;
        class Itself {
            public static void main(String[] ports) throws Exception {
                for (String one : ports) {
                    int port = Integer.parseInt(one);
                    InetAddress at = one == ports[0] ? InetAddress.getByName("127.0.0.1") : null;
                    ServerSocketChannel server = ServerSocketChannel.open();
                    server.bind(new InetSocketAddress(at, port));
                    // From outside, so Geode has let it in.
                    server.accept();
                    for (String usual : new String[] {"127.0.0.1", "localhost", "::1"}) {
                        new Socket(usual, port).close();
                        SocketChannel.open(new InetSocketAddress(usual, port)).close();
                    }
                    System.out.println("found itself");
                }
            }
        }
    "#;
    // Not under the hardest of the names: see `a_minecraft_server`.
    let paths = Paths { root: place.0.parent().unwrap().join("itself") };
    paths.ensure_all().await.unwrap();
    let own = paths.server_run("itself");
    std::fs::create_dir_all(&own).unwrap();
    std::fs::write(own.join("Itself.java"), source).unwrap();
    // Where GitHub has it is somebody else's folder, which cannot be let in.
    let home = paths.java().join("21");
    let copied = std::process::Command::new("robocopy")
        .args([&jdk, &home])
        .args(["/E", "/MT", "/NFL", "/NDL", "/NP"])
        .stdout(Stdio::null())
        .status();
    assert!(copied.unwrap().code().is_some_and(|code| code < 8));
    let java = home.join("bin").join("java.exe");
    let reach = Reach::default().write(&own);
    let mut server = sandbox::java(&paths, &java, Some(reach)).await.unwrap();
    let ports = [(); 2].map(|_| std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port());
    server.arg("Itself.java").args(ports.map(|port| port.to_string())).current_dir(&own);
    let server = server.stdin(Stdio::null()).stdout(Stdio::piped()).spawn().unwrap();
    let mut outside = Vec::new();
    for port in ports {
        outside.push(until(|| std::net::TcpStream::connect(("127.0.0.1", port)).ok()).await);
    }
    let out = tokio::time::timeout(Duration::from_secs(60), server.wait_with_output()).await.unwrap().unwrap();
    let said = String::from_utf8_lossy(&out.stdout);
    assert_eq!(said.lines().collect::<Vec<_>>(), ["found itself"; 2]);
}

/// One that Windows does not give to whoever does not ask for one, which are
/// not passed on.
fn port_for_datagrams() -> u16 {
    (24000..).find(|&port| {
        let at = ("0.0.0.0", port);
        std::net::UdpSocket::bind(at).is_ok() && std::net::TcpListener::bind(at).is_ok()
    }).unwrap()
}

/// Send back what comes in, with something said before it.
fn send_back(port: u16, before: &str) {
    let socket = std::net::UdpSocket::bind(("0.0.0.0", port)).unwrap();
    let mut some = [0; 100];
    loop {
        // An earlier answer that reached nobody is an error here on Windows.
        let Ok((len, from)) = socket.recv_from(&mut some) else { continue };
        let said = format!("{before} {}", String::from_utf8_lossy(&some[..len]));
        socket.send_to(said.as_bytes(), from).unwrap();
    }
}

fn ask(socket: &std::net::UdpSocket, at: std::net::SocketAddr, word: &str) -> std::io::Result<String> {
    socket.set_read_timeout(Some(Duration::from_secs(5)))?;
    socket.send_to(word.as_bytes(), at)?;
    let mut some = [0; 100];
    let (len, from) = socket.recv_from(&mut some)?;
    assert_eq!(from, at);
    Ok(String::from_utf8_lossy(&some[..len]).into())
}

/// The mouse, its own variables, and a server on this computer.
#[cfg(not(target_os = "linux"))]
async fn what_only_a_game_gets(place: &Place) {
    let reach = place.reach("own").told("GEODE_TEST_WORD", "told");
    let mut child = within(&reach, "echo", [""]);
    child.env("GEODE_TEST_WORD", "not told").current_dir(place.at("own"));
    let out = child.output().await.unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stderr).trim(), "err told");

    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            write!(stream.unwrap(), "from outside").unwrap();
        }
    });
    // More than the one that waits for it, and one after another.
    for _ in 0..3 {
        let went = attempt(&reach, "join", [port.to_string()]).await;
        assert_eq!(went.unwrap(), "from outside, from outside");
    }
    #[cfg(windows)]
    assert_eq!(attempt(&reach, "own ports", [port.to_string()]).await.unwrap(), "120");
    let port = port_for_datagrams();
    std::thread::spawn(move || send_back(port, "from outside"));
    for word in ["one", "two"] {
        let went = attempt(&reach, "ask", [port.to_string(), word.into()]).await;
        assert_eq!(went.unwrap(), format!("from outside {word}, from outside {word}"));
    }
    // What is there for a game is not there for a server.
    if cfg!(windows) {
        attempt(&reach, "hold the mouse", [""; 0]).await.unwrap();
        let server = Reach::default().read(this_program());
        attempt(&server, "hold the mouse", [""; 0]).await.unwrap_err();
    }
}

/// Where Geode listens for a game on a Mac, in Discord's place, is no way to
/// what listens anywhere else, and nothing in there can listen itself.
#[cfg(target_os = "macos")]
async fn only_geode_listens(place: &Place) {
    let reach = place.reach("own");
    let temporary = sandbox::temporary(&reach);
    // Not in this test's own folder, which is too deep down for a socket.
    let elsewhere = std::env::temp_dir().join(format!("geode-test-{}", std::process::id()));
    std::fs::create_dir_all(&elsewhere).unwrap();
    let (ours, theirs) = (temporary.join("ours"), elsewhere.join("file"));
    for at in [&ours, &theirs] {
        let listener = std::os::unix::net::UnixListener::bind(at).unwrap();
        std::thread::spawn(move || {
            for stream in listener.incoming() {
                let _ = write!(stream.unwrap(), "heard");
            }
        });
    }
    assert_eq!(attempt(&reach, "knock", [&ours]).await.unwrap(), "heard");
    attempt(&reach, "knock", [&theirs]).await.unwrap_err();
    for (how, what) in [("link file", &elsewhere), ("link hard", &theirs), ("rename", &theirs)] {
        let door = temporary.join(how);
        let went = attempt(&reach, how, [what, &door]).await;
        assert!(went.is_err() && door.symlink_metadata().is_err(), "{how}: {went:?}");
        attempt(&reach, "knock", [&door]).await.unwrap_err();
    }
    // It may put anything else in there.
    attempt(&reach, "write", [temporary.join("mine")]).await.unwrap();
    let went = attempt(&reach, "listen", [temporary.join("self")]).await.unwrap_err();
    assert!(went.contains("not permitted"), "{went}");
    std::fs::remove_dir_all(elsewhere).unwrap();
}

/// Killing what was started ends all of it, and on Windows so does Geode dying.
/// A Mac has nothing that does either: there it ends the one program.
async fn everything_ends(place: &Place) {
    if cfg!(target_os = "macos") {
        return;
    }
    let own = place.at("own");
    let both = || (std::fs::metadata(own.join("parent")).is_ok() && own.join("child").is_file()).then_some(());

    let mut child = within(&place.reach("own"), "linger", [&own]).spawn().unwrap();
    until(both).await;
    child.kill().await.unwrap();
    assert_gone(&own).await;

    if cfg!(windows) {
        let mut geode = tokio::process::Command::new(this_program())
            .arg("geode-that-dies")
            .arg(place.at(""))
            .spawn()
            .unwrap();
        until(both).await;
        geode.kill().await.unwrap();
        assert_gone(&own).await;
    }
}

fn geode_that_dies(place: &Path) {
    let place = Place(place.to_path_buf(), false);
    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let mut child = within(&place.reach("own"), "linger", [place.at("own")]).spawn().unwrap();
        let _ = child.wait().await;
    });
}

/// Nothing is writing its number down any more.
async fn assert_gone(own: &Path) {
    tokio::time::sleep(Duration::from_secs(2)).await;
    for name in ["parent", "child"] {
        std::fs::remove_file(own.join(name)).unwrap();
    }
    tokio::time::sleep(Duration::from_secs(1)).await;
    for name in ["parent", "child"] {
        assert!(!own.join(name).exists(), "the {name} is still running");
    }
}

async fn until<T>(mut ready: impl FnMut() -> Option<T>) -> T {
    let from = Instant::now();
    loop {
        if let Some(done) = ready() {
            return done;
        }
        assert!(from.elapsed() < Duration::from_secs(30), "it never happened");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// What the program inside does.
fn inside(args: &[OsString]) {
    let at = |nth: usize| PathBuf::from(&args[nth]);
    let nothing = |()| String::new();
    let went = match args[0].to_str().unwrap() {
        "read" => std::fs::read_to_string(at(1)),
        "list" => std::fs::read_dir(at(1))
            .map(|all| all.flatten().map(|one| one.file_name().into_string().unwrap()).collect()),
        "write" => std::fs::write(std::env::temp_dir().join(at(1)), "changed").map(nothing),
        "remove" => std::fs::remove_file(at(1)).map(nothing),
        "rename" => std::fs::rename(at(1), at(2)).map(nothing),
        "link hard" => std::fs::hard_link(at(1), at(2)).map(nothing),
        "link folder" => link_folder(at(1), at(2)).map(nothing),
        "link file" => link_file(at(1).join("file"), at(2)).map(nothing),
        "serve" => {
            let port = at_port(&args[1]);
            std::thread::spawn(move || send_back(port, "served"));
            serve(("0.0.0.0", port))
        }
        "serve here" => serve(("127.0.0.1", at_port(&args[1]))),
        #[cfg(windows)]
        "serve next to it" => serve(("127.0.0.2", at_port(&args[1]))),
        // And whether a port is one of its own, before that.
        #[cfg(windows)]
        "own ports" => {
            let through: u16 = std::env::var("GEODE_LOCALHOST").unwrap().parse().unwrap();
            let asked = |port: u16| {
                let at = ([127, 3, (port >> 8) as u8, port as u8], through);
                let mut said = [9];
                std::net::TcpStream::connect(std::net::SocketAddr::from(at))?.read_exact(&mut said)?;
                Ok(said[0].to_string())
            };
            let own = ["0.0.0.0:0", "127.0.0.1:0"].map(|at| std::net::TcpListener::bind(at).unwrap());
            let own = own.iter().map(|own| own.local_addr().unwrap().port());
            own.chain([at_port(&args[1])]).map(asked).collect::<std::io::Result<String>>()
        }
        #[cfg(target_os = "macos")]
        "knock" => std::os::unix::net::UnixStream::connect(at(1)).and_then(|mut stream| {
            let mut said = String::new();
            stream.read_to_string(&mut said).map(|_| said)
        }),
        #[cfg(target_os = "macos")]
        "listen" => std::os::unix::net::UnixListener::bind(at(1)).map(|_| String::new()),
        "connect" => std::net::TcpStream::connect(("127.0.0.1", at_port(&args[1])))
            .map(|_| String::new()),
        // What the agent does for a game: see `Outside` there.
        "join" => {
            let port = at_port(&args[1]);
            let through = std::env::var("GEODE_LOCALHOST").ok().map(|port| port.parse().unwrap());
            let to = match through {
                Some(through) => ([127, 1, (port >> 8) as u8, port as u8], through),
                None => ([127, 0, 0, 1], port),
            };
            let both = [(); 2].map(|()| std::net::TcpStream::connect(std::net::SocketAddr::from(to)));
            both.into_iter()
                .map(|stream| {
                    let mut said = String::new();
                    stream?.read_to_string(&mut said).map(|_| said)
                })
                .collect::<std::io::Result<Vec<_>>>()
                .map(|said| said.join(", "))
        }
        // The same for datagrams.
        "ask" => {
            let port = at_port(&args[1]);
            let word = args[2].to_str().unwrap();
            let through = std::env::var("GEODE_LOCALHOST").ok().map(|port| port.parse().unwrap());
            let to = match through {
                Some(through) => {
                    let to = std::net::SocketAddr::from(([127, 2, (port >> 8) as u8, port as u8], through));
                    let mut way = std::net::TcpStream::connect(to).unwrap();
                    way.read_exact(&mut [0; 3]).unwrap();
                    to
                }
                None => ([127, 0, 0, 1], port).into(),
            };
            let both = [1, 2].map(|_| std::net::UdpSocket::bind("0.0.0.0:0").unwrap());
            both.iter().map(|socket| ask(socket, to, word).map_err(|why| std::io::Error::other(format!("{to} from {:?}: {why}", socket.local_addr())))).collect::<std::io::Result<Vec<_>>>()
                .map(|said| said.join(", "))
        }
        #[cfg(windows)]
        "hold the mouse" => hold_the_mouse().map(nothing),
        "reach out" => std::net::TcpStream::connect(args[1].to_str().unwrap())
            .map(|_| String::new()),
        "stop" => stop(args[1].to_str().unwrap().parse().unwrap()).map(nothing),
        "echo" => {
            let mut line = String::new();
            std::io::stdin().read_line(&mut line).unwrap();
            eprintln!("err {}", std::env::var("GEODE_TEST_WORD").unwrap());
            let here = std::env::current_dir().unwrap();
            println!("{:?} {:?} {:?}", line.trim(), &args[1..], here.file_name().unwrap());
            std::process::exit(37);
        }
        // Starts one more of itself, and both go on writing their number down.
        "linger" => {
            let name = if args.len() == 2 { "parent" } else { "child" };
            let mut more = std::process::Command::new(this_program());
            more.args(["inside", "linger"]).args([&args[1], &args[1]]);
            let child = (name == "parent").then(|| more.spawn().unwrap());
            while std::fs::write(at(1).join(name), std::process::id().to_string()).is_ok() {
                std::thread::sleep(Duration::from_millis(100));
            }
            child.map_or(Ok(()), |mut child| child.wait().map(drop)).map(nothing)
        }
        other => panic!("{other}?"),
    };
    match went {
        Ok(said) => println!("did it: {said}"),
        Err(why) => println!("refused: {why}"),
    }
}

fn serve(at: (&str, u16)) -> std::io::Result<String> {
    for stream in std::net::TcpListener::bind(at)?.incoming() {
        let mut stream = stream?;
        let from = stream.peer_addr()?;
        write!(stream, "served {}", from.ip())?;
    }
    Ok(String::new())
}

fn at_port(arg: &OsString) -> u16 {
    arg.to_str().unwrap().parse().unwrap()
}

#[cfg(unix)]
use std::os::unix::fs::{symlink as link_folder, symlink as link_file};
#[cfg(windows)]
use std::os::windows::fs::symlink_file as link_file;

/// A junction, which is the kind of link anybody can make on Windows.
#[cfg(windows)]
fn link_folder(to: PathBuf, at: PathBuf) -> std::io::Result<()> {
    use std::os::windows::process::CommandExt;
    let out = std::process::Command::new("cmd")
        .raw_arg(format!("/c mklink /J \"{}\" \"{}\"", at.display(), to.display()))
        .output()?;
    match out.status.success() {
        true => Ok(()),
        false => Err(std::io::Error::other(String::from_utf8_lossy(&out.stderr))),
    }
}

/// Whether the program could be stopped, without doing it.
#[cfg(unix)]
fn stop(pid: i32) -> std::io::Result<()> {
    // SAFETY: only sends a signal, and one that does nothing.
    match unsafe { libc::kill(pid, 0) } {
        0 => Ok(()),
        _ => Err(std::io::Error::last_os_error()),
    }
}

#[cfg(windows)]
fn stop(pid: u32) -> std::io::Result<()> {
    use windows_sys::Win32::System::Threading::{OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    // SAFETY: only asks to be let near it, and this program ends right after.
    match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) }.is_null() {
        false => Ok(()),
        true => Err(std::io::Error::last_os_error()),
    }
}

/// What a game does while somebody looks around in it: keep the pointer in its
/// window.
#[cfg(windows)]
fn hold_the_mouse() -> std::io::Result<()> {
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::UI::WindowsAndMessaging::ClipCursor;
    let window = RECT { left: 10, top: 10, right: 200, bottom: 200 };
    // SAFETY: a rectangle that is only read.
    match unsafe { ClipCursor(&window) } {
        0 => Err(std::io::Error::last_os_error()),
        _ => Ok(()),
    }
}

/// What answers the players who come for a server's pack does it from inside,
/// and can still be reached.
async fn the_pack_host(place: &Place) {
    let paths = Paths { root: place.at("sharing") };
    let mut server = Server::new("shared".into(), ServerKind::Fabric, "1.21.1".into());
    server.id = "shared".into();
    server.build = "0.16.9".into();
    std::fs::create_dir_all(paths.server_run(&server.id).join("mods")).unwrap();
    server.save(&paths).await.unwrap();
    let share = ServerShare {
        code: Code::generate(),
        include_config: false,
        settings: Default::default(),
        picked: Vec::new(),
        listing: None,
        forbidden: Vec::new(),
        shared: true,
    };
    server::share::save(&paths, &server.id, &share).await.unwrap();

    let host = Host::start(paths.clone(), 0, None).await.unwrap();
    assert_eq!(host.unsandboxed, None);
    let trust = Trust::Pinned(Identity::load_or_create(&paths).await.unwrap().pin());
    let client = TrustedClient::new(trust).unwrap().client;
    let url = format!("https://127.0.0.1:{}{PACK_PATH}", host.local_addr.port());
    let from = Instant::now();
    let pack = loop {
        assert!(from.elapsed() < Duration::from_secs(20), "it never answered");
        let asked = client.get(&url).bearer_auth(share.code.raw());
        match asked.timeout(Duration::from_secs(5)).send().await {
            Ok(answer) => break answer.error_for_status().unwrap().bytes().await.unwrap(),
            Err(_) => tokio::time::sleep(Duration::from_millis(200)).await,
        }
    };
    assert!(pack.starts_with(b"PK"), "that was not the pack");
    host.stop().await;
}

/// A real server, installed and started the way the app does, in the Java that
/// Geode installs, and joined from this computer as far as its list of servers.
async fn a_minecraft_server(place: &Place, kind: ServerKind) {
    println!("== {}", kind.as_str());
    let client = geode_lib::net::client();
    // Not under the hardest of the names: BuildTools refuses some of what is in
    // it, and Java on Windows what is in no alphabet the computer is set to.
    let paths = Paths { root: place.0.parent().unwrap().join(kind.as_str()) };
    paths.ensure_all().await.unwrap();
    let version = std::env::var("GEODE_TEST_VERSION").unwrap_or("1.21.1".into());
    let mut server = server::create(&paths, "Boxed In".into(), kind, version).await.unwrap();
    server::install::install_jar(&client, &paths, &mut server, &Progress::silent("test"))
        .await
        .unwrap_or_else(|why| panic!("install: {why}"));
    server::accept_eula(&paths, &mut server).await.unwrap();
    server.settings.auto_restart = false;
    server.settings.memory_mb = 1536;
    server.save(&paths).await.unwrap();
    let run = paths.server_run(&server.id);
    let properties = "motd=boxed in\nlevel-type=minecraft\\:flat\nonline-mode=false\nwhite-list=false\ndifficulty=peaceful";
    let set = |more: &str| {
        let all = format!("server-port={}\n{properties}\n{more}", port());
        std::fs::write(run.join("server.properties"), all).unwrap();
    };
    set("");
    // One that keeps its settings, and libraries it downloads, in `plugins/`.
    // It wants a newer Java than the oldest of them run on.
    let plugin = kind == ServerKind::Paper && server.java_major.is_some_and(|java| java > 8);
    if plugin {
        let to = run.join("plugins/luckperms.jar");
        from_modrinth(&client, "luckperms", "paper", &server.mc_version, &to).await;
    }
    let planted = match kind {
        ServerKind::Paper => "plugins/planted.jar",
        _ => "mods/planted.jar",
    };
    std::fs::create_dir_all(run.join(planted).parent().unwrap()).unwrap();
    let software = || std::fs::read(run.join(&server.jar)).ok();
    let before = software();

    it_starts_and_stops(&client, place, &paths, &server, planted).await;
    assert!(run.join("world/level.dat").is_file(), "it saved no world");
    // And again, with all it unpacked the first time, without what somebody put
    // there meanwhile, and only for this computer.
    assert!(run.join(planted).is_file());
    set("server-ip=127.0.0.1\n");
    it_starts_and_stops(&client, place, &paths, &server, planted).await;
    assert!(software() == before, "the server's own jar has changed");
    assert!(!plugin || run.join("plugins/LuckPerms/config.yml").is_file());
    let held = server::held_back::list(&run).await.unwrap();
    assert_eq!(held.iter().map(|file| &file.path[..]).collect::<Vec<_>>(), [planted]);
}

/// One run of it, with somebody in it who goes for its own software.
async fn it_starts_and_stops(
    client: &reqwest::Client,
    #[cfg_attr(target_os = "linux", allow(unused_variables))] place: &Place,
    paths: &Paths,
    server: &Server,
    planted: &str,
) {
    let (id, run) = (&server.id, &paths.server_run(&server.id));
    #[cfg(not(target_os = "linux"))]
    let first = !run.join("world").exists();
    let (console, registry) = (Arc::new(Console::default()), ServerRegistry::default());
    server::run::start(&(console.clone() as EventSink), paths, client, &registry, id, None)
        .await
        .unwrap_or_else(|why| panic!("start: {why}"));
    assert!(!run.join(planted).exists(), "it was started with what was put there");
    let from = Instant::now();
    let list = geode_lib::paths::held_back_beside(run);
    let answer = loop {
        assert!(registry.is_running(id), "it stopped");
        assert!(from.elapsed() < Duration::from_secs(300), "it never answered on localhost");
        let ready = std::fs::read_to_string(&list).unwrap().contains(r#""ready":true"#);
        match ping(("127.0.0.1", port())).await {
            Ok(answer) if answer.contains("boxed in") && ready => break answer,
            _ => tokio::time::sleep(Duration::from_millis(500)).await,
        }
    };
    println!("== it answered: {answer}");
    let reach = server::run::made_of(server, run).read(this_program());
    attempt(&reach, "reach out", ["piston-meta.mojang.com:443"]).await.unwrap();
    attempt(&reach, "write", [run.join(planted)]).await.unwrap();
    let software = run.join(match &server.launch {
        LaunchKind::ArgFile(file) => file,
        LaunchKind::Jar => &server.jar,
    });
    let plugin = run.join("plugins/luckperms.jar");
    for file in std::iter::once(software).chain(plugin.is_file().then_some(plugin)) {
        let went = attempt(&reach, "write", [&file]).await;
        assert!(went.is_err(), "it could write to {}: {went:?}", file.display());
    }

    #[cfg(not(target_os = "linux"))]
    if first && ["GEODE_TEST_GAME", "GEODE_TEST_PLAY"].iter().any(|name| std::env::var_os(name).is_some()) {
        playing::joins(place, &console, || registry.send(id, playing::WHERE_IT_LOOKS)).await;
    }

    // For somebody to try it from another computer.
    if let Some(stay) = std::env::var("GEODE_TEST_STAY").ok().and_then(|secs| secs.parse().ok()) {
        println!("== it stays for {stay} seconds");
        tokio::time::sleep(Duration::from_secs(stay)).await;
    }
    registry.stop(id);
    let from = Instant::now();
    while registry.is_running(id) {
        assert!(from.elapsed() < Duration::from_secs(180), "it did not stop");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    println!("== it stopped after {:?}", from.elapsed());
}

/// The newest of this mod or plugin for `loader` and `version`, put at `to`.
async fn from_modrinth(client: &reqwest::Client, project: &str, loader: &str, version: &str, to: &Path) {
    let url = format!(
        "https://api.modrinth.com/v2/project/{project}/version?loaders=[\"{loader}\"]&game_versions=[\"{version}\"]"
    );
    let all = client.get(url).send().await.unwrap().bytes().await.unwrap();
    let all: serde_json::Value = serde_json::from_slice(&all).unwrap();
    let file = all[0]["files"][0]["url"].as_str().unwrap_or_else(|| panic!("no {project}: {all}"));
    let jar = client.get(file).send().await.unwrap().bytes().await.unwrap();
    std::fs::create_dir_all(to.parent().unwrap()).unwrap();
    std::fs::write(to, jar).unwrap();
}

/// Forge and NeoForge patch the game with programs of their own when an
/// instance is made, and those run in a sandbox although the game does not.
async fn the_steps_of_a_loader(place: &Place) {
    let client = geode_lib::net::client();
    let paths = Paths { root: place.0.parent().unwrap().join("instance") };
    paths.ensure_all().await.unwrap();
    let loader = Loader::NeoForge;
    let builds = geode_lib::meta::loader_versions(&client, loader, "1.21.1").await.unwrap();
    geode_lib::install::install_version(
        &client,
        &paths,
        &ManifestCache::new(),
        "1.21.1",
        loader,
        &builds[0],
        None,
        &Progress::silent("test"),
    )
    .await
    .unwrap_or_else(|why| panic!("install: {why}"));
}

fn port() -> u16 {
    std::env::var("GEODE_TEST_SERVER_PORT").ok().and_then(|port| port.parse().ok()).unwrap_or(25565)
}

/// What the server says, which must not be that it has no sandbox.
#[derive(Default)]
struct Console(std::sync::Mutex<Vec<String>>);

impl Events for Console {
    fn emit(&self, topic: &str, payload: serde_json::Value) {
        if let (true, Some(line)) = (topic == "geode://server-log", payload["line"].as_str()) {
            println!("  {line}");
            self.0.lock().unwrap().push(line.into());
            if line.contains("Starting with no sandbox") {
                std::process::exit(1);
            }
        }
    }

    // So that Windows asks about a server that stays, as it does in the app.
    fn at_a_screen(&self) -> bool {
        true
    }
}

/// What a Minecraft client asks a server before it is shown in the list.
async fn ping(to: (&str, u16)) -> std::io::Result<String> {
    let talk = async {
        let mut stream = tokio::net::TcpStream::connect(to).await?;
        let port = to.1.to_be_bytes();
        // Who is asked, with no version named, and then the question.
        let mut hello = vec![0, 0, to.0.len() as u8];
        hello.extend(to.0.bytes().chain(port).chain([1]));
        stream.write_all(&[&[hello.len() as u8][..], &hello, &[1, 0]].concat()).await?;
        // The answer is between braces, with a few bytes of lengths in front.
        let mut answer = Vec::new();
        let mut some = [0; 4096];
        while !answer.ends_with(b"}") {
            match stream.read(&mut some).await? {
                0 => break,
                read => answer.extend(&some[..read]),
            }
        }
        let from = answer.iter().position(|&byte| byte == b'{').unwrap_or(answer.len());
        Ok(String::from_utf8_lossy(&answer[from..]).into_owned())
    };
    tokio::time::timeout(Duration::from_secs(10), talk).await.unwrap_or_else(|late| Err(late.into()))
}

/// The game itself, on the systems where it can be in one of these sandboxes.
#[cfg(not(target_os = "linux"))]
mod playing {
    use super::*;
    use geode_lib::auth::{offline_uuid, store::Session};
    use geode_lib::config::Config;
    use geode_lib::events::Recorder;
    use geode_lib::instance::Instance;
    use geode_lib::state::GameRegistry;

    /// What to ask the server, to see that the mouse does something.
    pub const WHERE_IT_LOOKS: &str = "data get entity GeodeTester Rotation";

    /// The game in a sandbox, in a server on this same computer, and somebody
    /// looking around in it.
    pub async fn joins(place: &Place, server: &Console, ask: impl Fn() -> bool) {
        let looks_around = async {
            loop {
                tokio::time::sleep(Duration::from_secs(3)).await;
                push_the_mouse();
                ask();
            }
        };
        let to = format!("localhost:{}", port());
        let went = tokio::select! {
            (_, went) = a_game(place, Loader::Vanilla, true, Some(&to)) => went,
            () = looks_around => false,
        };
        let said = server.0.lock().unwrap();
        assert!(went && said.iter().any(|line| line.contains("GeodeTester joined the game")));
        let looked = said.iter().filter_map(|line| line.split_once("has the following entity data: "));
        let looked: std::collections::HashSet<_> = looked.map(|(_, to)| to).collect();
        println!("== it looked {looked:?}");
        assert!(looked.len() > 3 || plays() || !cfg!(windows), "it could not look around");
    }

    /// Whether somebody is there to play it.
    fn plays() -> bool {
        std::env::var_os("GEODE_TEST_PLAY").is_some()
    }

    /// A little to the side, as a hand would.
    fn push_the_mouse() {
        #[cfg(windows)]
        if !plays() {
            use windows_sys::Win32::UI::Input::KeyboardAndMouse::{mouse_event, MOUSEEVENTF_MOVE};
            // SAFETY: numbers.
            unsafe { mouse_event(MOUSEEVENTF_MOVE, 60, 10, 0, 0) };
        }
    }

    /// Each loader named in `GEODE_TEST_GAME`, without a sandbox and with one,
    /// and what the one said that the other did not.
    pub async fn games(place: &Place) {
        for loader in std::env::var("GEODE_TEST_GAME").iter().flat_map(|all| all.split(',')) {
            let loader = Loader::parse(loader).unwrap();
            let (mut free, mut runs_free) = (Vec::<String>::new(), true);
            for boxed in [false, true, false, true] {
                let (complaints, went) = a_game(place, loader, boxed, None).await;
                if boxed {
                    for line in complaints.iter().filter(|line| !free.contains(line)) {
                        println!("  only in a sandbox: {line}");
                    }
                    assert!(went || !runs_free, "it did not get there");
                } else {
                    free.extend(complaints);
                    runs_free &= went;
                }
            }
        }
    }

    /// The real game, installed and started the way the app does, up to its
    /// title or into the server `join`. What it warned about, without the
    /// numbers in it, and whether it got there and stayed.
    ///
    /// With `GEODE_TEST_PLAY` set it stays until somebody closes it. A computer
    /// with no graphics card needs `GEODE_TEST_MESA`, a folder with
    /// Mesa's `opengl32.dll` and what that needs, which go beside the Java.
    pub async fn a_game(
        place: &Place,
        loader: Loader,
        boxed: bool,
        join: Option<&str>,
    ) -> (Vec<String>, bool) {
        println!("== {} {}", loader.display_name(), if boxed { "in a sandbox" } else { "without one" });
        let client = geode_lib::net::client();
        let paths = Paths { root: place.0.parent().unwrap().join("game") };
        paths.ensure_all().await.unwrap();
        let version = std::env::var("GEODE_TEST_VERSION").unwrap_or("1.21.1".into());
        let build = match loader {
            Loader::Vanilla => String::new(),
            _ => geode_lib::meta::loader_versions(&client, loader, &version).await.unwrap()[0].clone(),
        };
        let progress = Progress::silent("test");
        let manifests = ManifestCache::new();
        let installed = geode_lib::install::install_version(
            &client, &paths, &manifests, &version, loader, &build, None, &progress,
        )
        .await
        .unwrap_or_else(|why| panic!("install: {why}"));
        for file in std::env::var_os("GEODE_TEST_MESA").iter().flat_map(std::fs::read_dir).flatten() {
            let file = file.unwrap();
            let to = installed.java.with_file_name(file.file_name());
            std::fs::copy(file.path(), to).unwrap();
        }

        let mut instance = Instance::new("Boxed In".into(), version, loader, build);
        instance.id = format!("{}-{boxed}", loader.as_str());
        instance.overrides.allow_unsandboxed = Some(!boxed);
        instance.overrides.quick_play_server = join.map(String::from);
        instance.save(&paths).await.unwrap();
        // One of them keeps its settings beside the mods, and each is a jar with
        // more jars in it.
        let mods: &[&str] = match loader {
            Loader::Vanilla => &[],
            Loader::Fabric => &["lithium", "fabric-api"],
            _ => &["lithium"],
        };
        let jar = |name: &str| paths.game_dir(&instance.id).join(format!("mods/{name}.jar"));
        for name in mods {
            from_modrinth(&client, name, loader.as_str(), &instance.mc_version, &jar(name)).await;
        }
        let session = Session {
            username: "GeodeTester".into(),
            uuid: offline_uuid("GeodeTester"),
            access_token: "0".into(),
            user_type: "legacy",
        };
        let mut plan =
            geode_lib::launch::build_plan(&paths, &Config::default(), &instance, &installed, &session)
                .unwrap();
        geode_lib::launch::shield(&paths, &instance, &mut plan).await.unwrap();
        std::fs::create_dir_all(&plan.game_dir).unwrap();
        std::fs::write(
            plan.game_dir.join("options.txt"),
            format!(
                "onboardAccessibility:false\nskipMultiplayerWarning:true\ntutorialStep:none\n{}\n",
                std::env::var("GEODE_TEST_OPTIONS").unwrap_or_default()
            ),
        )
        .unwrap();

        let (heard, games) = (Arc::new(Recorder::default()), GameRegistry::default());
        let lines = || {
            let said = heard.events().into_iter().filter(|(topic, _)| topic == "geode://log");
            said.map(|(_, line)| line).collect::<Vec<_>>()
        };
        let says = |what: &str| lines().iter().any(|line| line["message"].as_str().unwrap().contains(what));
        let from = Instant::now();
        geode_lib::launch::spawn(&(heard.clone() as EventSink), &paths, &instance, plan, games.clone())
            .await
            .unwrap_or_else(|why| panic!("start: {why}"));
        let up = if join.is_some() { " advancements" } else { "-atlas" };
        while !says(up) && games.is_running(&instance.id) && from.elapsed() < Duration::from_secs(300) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        let took = from.elapsed();
        // Long enough for somebody to look at it, and for it to fall over. Or
        // for as long as somebody plays.
        let from = Instant::now();
        while games.is_running(&instance.id) && (plays() || from.elapsed() < Duration::from_secs(30)) {
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        #[cfg(windows)]
        if boxed && games.is_running(&instance.id) {
            // Who may do what with a file, less its name and Geode's own rights.
            let rights = |path: PathBuf| {
                let out = std::process::Command::new("icacls").arg(path).output().unwrap();
                let said = String::from_utf8_lossy(&out.stdout).into_owned();
                let ours = said.lines().filter(|line| line.contains("S-1-15-2-"));
                ours.map(|line| line.rsplit(':').next().unwrap().to_string()).collect::<Vec<_>>()
            };
            let open = rights(paths.game_dir(&instance.id).join("options.txt"));
            for name in mods {
                println!("  {name}: {:?}, and the settings: {open:?}", rights(jar(name)));
                assert_ne!(rights(jar(name)), open, "it could change {name}");
            }
        }
        let (up, stayed) = (says(up), plays() || games.is_running(&instance.id));
        let from = Instant::now();
        games.stop(&instance.id);
        while games.is_running(&instance.id) {
            assert!(from.elapsed() < Duration::from_secs(60), "it did not stop");
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        println!("== up after {took:?}, and stopped after {:?}", from.elapsed());
        println!("  sound: {}", says("OpenAL initialized"));

        let lines = lines();
        if !up || !stayed || std::env::var_os("GEODE_TEST_SHOW").is_some() {
            println!("== up {up}, stayed {stayed}");
            lines.iter().for_each(|line| println!("  {} {}", line["level"], line["message"]));
            for file in std::fs::read_dir(paths.game_dir(&instance.id)).unwrap().flatten() {
                if file.file_name().to_string_lossy().starts_with("hs_err") {
                    let told = std::fs::read_to_string(file.path()).unwrap_or_default();
                    told.lines().take(110).for_each(|line| println!("  {line}"));
                }
            }
        }
        assert!(!says("Starting without a sandbox"));
        assert!(!up || mods.iter().all(|name| says(name)), "a mod was not loaded");
        let complaints = lines.iter().filter(|line| line["level"] == "WARN" || line["level"] == "ERROR");
        let complaints = complaints
            .map(|line| line["message"].as_str().unwrap().replace(|c: char| c.is_ascii_digit(), "#"))
            .collect();
        (complaints, up && stayed)
    }
}
