//! Temporary. Plays the real game by a script, in a sandbox and without one.
//!
//! game_try <script> <folder for the logs>
//!
//! Lines of the script, in order:
//!   prop level-seed=1                       for the next server
//!   server fabric 1.21.1 25590 mod mod      a mod is a Modrinth slug, slug@version, or ./file.jar
//!   option guiScale:2 | file path|text | env A=b | arg --x | mic off | join localhost:25590 | memory 2048
//!   game A fabric 1.21.1 boxed mod mod      with what was said above, which is then forgotten
//!   game A pack cobbleverse boxed           a pack from Modrinth
//!   wait A 300 text | sleep 5 | say <to the server> | count A text | tail A 20
//!   front | key f11 | type text | click 100 200 | move 60 10 | hold w 3 | rect | windows | shake 20
//!   run <something for the shell>
//!   play A 1.21.1 links                     looks, walks, F11, F2, and clicks on links; says PASS or FAIL
//!   stop A | stopserver | echo text

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use geode_lib::auth::{offline_uuid, store::Session};
use geode_lib::config::Config;
use geode_lib::events::{EventSink, Events};
use geode_lib::instance::Instance;
use geode_lib::meta::{Loader, ManifestCache};
use geode_lib::net::Progress;
use geode_lib::paths::Paths;
use geode_lib::server::{self, run::ServerRegistry, ServerKind};
use geode_lib::state::GameRegistry;

/// What a game or a server says, kept and written down as it comes.
struct Said {
    lines: Mutex<Vec<String>>,
    file: Mutex<std::fs::File>,
    from: Instant,
}

impl Said {
    fn new(out: &Path, name: &str) -> Arc<Self> {
        let file = std::fs::File::create(out.join(format!("{name}.log"))).unwrap();
        Arc::new(Self { lines: Mutex::default(), file: Mutex::new(file), from: Instant::now() })
    }
    fn has(&self, what: &str) -> Vec<String> {
        self.lines.lock().unwrap().iter().filter(|line| line.contains(what)).cloned().collect()
    }
}

/// Whether nobody is there to answer what Windows asks about a server.
static ALONE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

impl Events for Said {
    fn emit(&self, topic: &str, payload: serde_json::Value) {
        use std::io::Write;
        let line = match topic {
            "geode://log" => format!("{} {}", payload["level"].as_str().unwrap_or(""), payload["message"].as_str().unwrap_or("")),
            "geode://server-log" => payload["line"].as_str().unwrap_or("").into(),
            "geode://progress" => return,
            _ => format!("{topic} {payload}"),
        };
        let _ = writeln!(self.file.lock().unwrap(), "{:8.1} {line}", self.from.elapsed().as_secs_f32());
        self.lines.lock().unwrap().push(line);
    }
    fn at_a_screen(&self) -> bool {
        !ALONE.load(std::sync::atomic::Ordering::Relaxed)
    }
    // PICK
    fn pick(&self, window: geode_lib::events::FileWindow, picked: tokio::sync::oneshot::Sender<Vec<PathBuf>>) {
        println!("         asked for {window:?}");
        let next = PICKS.lock().unwrap().pop_front().unwrap_or_default();
        println!("         and gets {next:?}");
        if next == [PathBuf::from("real")] {
            let folder = window.folder.unwrap_or_default().display().to_string();
            // Nothing is sent, as when somebody closes it.
            std::thread::spawn(move || drop((real(&["open", &window.title, &folder], &["esc"], "picked []", "the window for a mod's file"), picked)));
            return;
        }
        if !next.is_empty() {
            let _ = picked.send(next);
        }
    }
    // PICKED
    // ASK
    fn ask(&self, title: &str, text: &str, question: bool, said: tokio::sync::oneshot::Sender<bool>) {
        let next = if question { ANSWERS.lock().unwrap().pop_front().unwrap_or_default() } else { String::new() };
        if let Some(how) = next.strip_prefix("real ") {
            println!("         asked {title:?} {text:?}");
            let (title, text, yes) = (title.to_string(), text.to_string(), how == "yes");
            let keys: &[&str] = if yes { &["left", "enter"] } else { &["enter"] };
            std::thread::spawn(move || {
                let well = real(&["ask", &title, &text], keys, &format!("said Ok({yes})"), if yes { "the question about a dropped file, answered with yes," } else { "the question about a dropped file, answered with no," });
                said.send(well && yes)
            });
            return;
        }
        let next = next == "yes";
        println!("         {} {title:?} {text:?} {}", if question { "asked" } else { "told" }, if question { format!("and says {next}") } else { String::new() });
        std::thread::spawn(move || { std::thread::sleep(Duration::from_millis(1500)); said.send(next) });
    }
    // ASKED
}
/// Shows this by Geode's own app shell, which a build for a test is not, and
/// presses these keys once it is in front. Whether it said what it was to.
fn real(what: &[&str], keys: &[&str], says: &str, called: &str) -> bool {
    let with = std::env::var_os("GEODE_TRY_WINDOW").expect("GEODE_TRY_WINDOW");
    let mut shown = std::process::Command::new(with);
    shown.arg("kit").args(what).stdout(std::process::Stdio::piped());
    let mut shown = shown.spawn().unwrap();
    let pressed = hands::answer(shown.id(), what[1], keys);
    let till = Instant::now() + Duration::from_secs(15);
    while shown.try_wait().unwrap().is_none() && Instant::now() < till {
        std::thread::sleep(Duration::from_millis(100));
    }
    let _ = shown.kill();
    let said = shown.wait_with_output().unwrap();
    let said = String::from_utf8_lossy(&said.stdout).trim().to_string();
    println!("         {called}: {}; {said}", pressed.as_ref().unwrap_or_else(|why| why));
    let well = pressed.is_ok() && said.contains(says);
    REAL.lock().unwrap().push(format!("{} A: {called} comes in front and hears the keyboard", if well { "PASS" } else { "FAIL" }));
    well
}
static REAL: Mutex<Vec<String>> = Mutex::new(Vec::new());
static ANSWERS: Mutex<std::collections::VecDeque<String>> = Mutex::new(std::collections::VecDeque::new());

/// What somebody picks next, window by window.
static PICKS: Mutex<std::collections::VecDeque<Vec<PathBuf>>> = Mutex::new(std::collections::VecDeque::new());

#[derive(Default)]
struct Next {
    props: Vec<String>,
    options: Vec<String>,
    files: Vec<(String, String)>,
    env: Vec<(String, String)>,
    args: Vec<String>,
    java: Vec<String>,
    mic: Option<bool>,
    join: Option<String>,
    wrapper: Option<String>,
    memory: Option<u32>,
}

#[tokio::main]
async fn main() {
    geode_lib::sandbox::helper();
    geode_lib::instance::pack_reader::run_if_asked();
    #[cfg(target_os = "macos")]
    if std::env::args().nth(1).is_some_and(|one| one == "hands") {
        return hands::serve();
    }
    if std::env::var_os("GEODE_TRY_HANDS").is_some() {
        println!("answers for itself: {}", geode_lib::sandbox::answer_for_itself());
    }
    // A click is at a dot of the screen, also where Windows makes everything larger.
    #[cfg(windows)]
    unsafe {
        use windows_sys::Win32::UI::HiDpi::*;
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    let script = std::fs::read_to_string(&args[0]).unwrap_or_else(|why| panic!("{}: {why}", args[0]));
    let out = PathBuf::from(&args[1]);
    std::fs::create_dir_all(&out).unwrap();
    let beside = Path::new(&args[0]).parent().unwrap().to_path_buf();
    let paths = Paths::new();
    paths.ensure_all().await.unwrap();
    let client = geode_lib::net::client();
    let manifests = ManifestCache::new();
    let mut said: BTreeMap<String, Arc<Said>> = BTreeMap::new();
    let mut games: BTreeMap<String, (GameRegistry, String)> = BTreeMap::new();
    let servers = ServerRegistry::default();
    let mut server_id = String::new();
    let mut next = Next::default();
    let mut verdicts: Vec<String> = Vec::new();
    let (mut marks, mut rates) = (BTreeMap::<String, usize>::new(), BTreeMap::<String, f64>::new());
    let from = Instant::now();
    for line in script.lines().map(str::trim).filter(|line| !line.is_empty() && !line.starts_with('#')) {
        println!("[{:6.1}] {line}", from.elapsed().as_secs_f32());
        let (word, rest) = line.split_once(' ').unwrap_or((line, ""));
        let words: Vec<&str> = rest.split_whitespace().collect();
        match word {
            "echo" => {}
            // "pick <file>|<file>", or "pick" for a window that is closed again.
            // "pick real" for Geode's own window, which is closed with Escape.
            "pick" if rest == "real" => PICKS.lock().unwrap().push_back(vec!["real".into()]),
            "pick" => PICKS.lock().unwrap().push_back(rest.split('|').filter(|it| !it.is_empty()).map(|it| out.join(it)).collect()),
            "answer" => ANSWERS.lock().unwrap().push_back(rest.into()),
            "alone" => ALONE.store(true, std::sync::atomic::Ordering::Relaxed),
            "prop" => next.props.push(rest.into()),
            "option" => next.options.push(rest.into()),
            "file" => {
                let (at, text) = rest.split_once('|').unwrap();
                next.files.push((at.into(), text.replace("\\n", "\n")));
            }
            "env" => {
                let (name, value) = rest.split_once('=').unwrap();
                next.env.push((name.into(), value.into()));
            }
            "arg" => next.args.push(rest.into()),
            "java" => next.java.push(rest.into()),
            "mic" => next.mic = Some(rest != "off"),
            "join" => next.join = Some(rest.into()),
            "wrapper" => next.wrapper = Some(rest.into()),
            "memory" => next.memory = rest.parse().ok(),
            "server" => {
                let kind: ServerKind = serde_json::from_value(serde_json::json!(words[0])).unwrap();
                let next = std::mem::take(&mut next);
                let mut server =
                    server::create(&paths, format!("try {}", words[2]), kind, words[1].into()).await.unwrap();
                server::install::install_jar(&client, &paths, &mut server, &Progress::silent("try")).await.unwrap();
                server::accept_eula(&paths, &mut server).await.unwrap();
                server.settings.auto_restart = false;
                server.settings.memory_mb = next.memory.unwrap_or(1536);
                server.save(&paths).await.unwrap();
                let run = paths.server_run(&server.id);
                let props = [
                    "motd=try", "online-mode=false", "white-list=false",
                    "difficulty=peaceful", "gamemode=creative", "spawn-protection=0", "enforce-secure-profile=false",
                    "generate-structures=false",
                ];
                let flat = if version_key(words[1]) < (1, 16, 0) { "level-type=FLAT" } else { "level-type=minecraft\\:flat" };
                let props = [flat].into_iter().chain(props).map(String::from).chain(next.props).collect::<Vec<_>>().join("\n");
                std::fs::write(run.join("server.properties"), format!("server-port={}\n{props}\n", words[2])).unwrap();
                for (at, text) in &next.files {
                    std::fs::create_dir_all(run.join(at).parent().unwrap()).unwrap();
                    match text.strip_prefix("copy:") {
                        Some(from) => drop(std::fs::copy(beside.join(from), run.join(at)).unwrap()),
                        None => std::fs::write(run.join(at), text).unwrap(),
                    }
                }
                for one in &words[3..] {
                    a_mod(&client, &beside, one, words[0], words[1], &run.join("mods")).await;
                }
                let heard = Said::new(&out, if kind.is_proxy() { "proxy" } else { "server" });
                said.insert(if kind.is_proxy() { "proxy" } else { "server" }.into(), heard.clone());
                let started = Instant::now();
                if let Err(why) =
                    server::run::start(&(heard.clone() as EventSink), &paths, &client, &servers, &server.id, None).await
                {
                    println!("         FAILED {why}");
                }
                while heard.has("Done (").is_empty() && servers.is_running(&server.id) && started.elapsed().as_secs() < 300 {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                println!("         up {} after {:?}", !heard.has("Done (").is_empty(), started.elapsed());
                server_id = server.id;
            }
            "game" => {
                let [name, loader, version, how, mods @ ..] = &words[..] else { panic!("{line}") };
                let next = std::mem::take(&mut next);
                // A pack from Modrinth, with the version and the loader it is for.
                let pack = match *loader == "pack" {
                    true => Some(the_pack(&client, version, &out).await),
                    false => None,
                };
                let read = match &pack {
                    Some(archive) => Some(geode_lib::share::pack::preview(archive).await.unwrap()),
                    None => None,
                };
                let version = read.as_ref().map_or(*version, |read| read.mc_version.as_str());
                let parsed = read.as_ref().map_or_else(|| Loader::parse(loader).unwrap(), |read| read.loader);
                let build = match parsed {
                    _ if read.is_some() => read.as_ref().unwrap().loader_version.clone(),
                    Loader::Vanilla => String::new(),
                    _ => geode_lib::meta::loader_versions(&client, parsed, version).await.unwrap()[0].clone(),
                };
                let installed = geode_lib::install::install_version(
                    &client, &paths, &manifests, version, parsed, &build, None, &Progress::silent("try"),
                )
                .await
                .unwrap_or_else(|why| panic!("install: {why}"));
                for file in std::env::var_os("GEODE_TEST_MESA").iter().flat_map(std::fs::read_dir).flatten() {
                    let file = file.unwrap();
                    let _ = std::fs::copy(file.path(), installed.java.with_file_name(file.file_name()));
                }
                let mut instance = Instance::new(format!("Try {name}"), version.to_string(), parsed, build);
                instance.id = format!("try-{}", name.to_lowercase());
                instance.overrides.allow_unsandboxed = Some(*how == "free");
                instance.overrides.allow_microphone = next.mic;
                instance.overrides.quick_play_server = next.join;
                instance.overrides.wrapper_command = next.wrapper;
                instance.overrides.memory_mb = next.memory;
                instance.overrides.java_args = (!next.java.is_empty()).then(|| next.java.join(" "));
                instance.overrides.env = next.env.into_iter().collect();
                instance.save(&paths).await.unwrap();
                let game_dir = paths.game_dir(&instance.id);
                let _ = std::fs::remove_dir_all(game_dir.join("mods"));
                let _ = std::fs::remove_dir_all(game_dir.join("screenshots"));
                for one in mods {
                    a_mod(&client, &beside, one, loader, version, &game_dir.join("mods")).await;
                }
                if let Some(archive) = &pack {
                    let missing = geode_lib::share::pack::import(&client, &paths, &mut instance, archive, None, &Progress::silent("try")).await;
                    println!("         pack for {version} {parsed:?}, missing {missing:?}");
                    instance.save(&paths).await.unwrap();
                }
                for (at, text) in &next.files {
                    let at = game_dir.join(at);
                    std::fs::create_dir_all(at.parent().unwrap()).unwrap();
                    match text.strip_prefix("copy:") {
                        Some(from) => drop(std::fs::copy(beside.join(from), at).unwrap()),
                        None => std::fs::write(at, text).unwrap(),
                    }
                }
                let username = format!("Tester{name}");
                let session = Session {
                    uuid: offline_uuid(&username), username, access_token: "0".into(), user_type: "legacy",
                };
                let mut plan =
                    geode_lib::launch::build_plan(&paths, &Config::default(), &instance, &installed, &session).unwrap();
                plan.args.extend(next.args.into_iter());
                geode_lib::launch::shield(&paths, &instance, &mut plan).await.unwrap();
                std::fs::create_dir_all(&plan.game_dir).unwrap();
                let options = next.options.join("\n");
                std::fs::write(
                    plan.game_dir.join("options.txt"),
                    format!("onboardAccessibility:false\nskipMultiplayerWarning:true\ntutorialStep:none\npauseOnLostFocus:false\n{options}\n"),
                )
                .unwrap();
                let (heard, registry) = (Said::new(&out, name), GameRegistry::default());
                said.insert(name.to_string(), heard.clone());
                match geode_lib::launch::spawn(&(heard as EventSink), &paths, &instance, plan, registry.clone()).await {
                    Ok(pid) => println!("         process {pid}"),
                    Err(why) => println!("         FAILED {why}"),
                }
                games.insert(name.to_string(), (registry, instance.id));
            }
            "wait" => {
                let what = rest.splitn(3, ' ').nth(2).unwrap();
                let (heard, till) = (&said[words[0]], Instant::now() + Duration::from_secs(words[1].parse().unwrap()));
                let runs = || match games.get(words[0]) {
                    Some((registry, id)) => registry.is_running(id),
                    None => servers.is_running(&server_id),
                };
                let began = Instant::now();
                while heard.has(what).is_empty() && Instant::now() < till && runs() {
                    tokio::time::sleep(Duration::from_millis(200)).await;
                }
                match heard.has(what).first() {
                    Some(line) => println!("         ok after {:.1?}: {line}", began.elapsed()),
                    None => println!("         NOT SEEN, running {}", runs()),
                }
            }
            "sleep" => tokio::time::sleep(Duration::from_secs_f32(rest.parse().unwrap())).await,
            "say" => {
                servers.send(&server_id, rest);
                tokio::time::sleep(Duration::from_millis(700)).await;
                if let Some(last) = said["server"].lines.lock().unwrap().last() {
                    println!("         {last}");
                }
            }
            "count" => {
                let seen = said[words[0]].has(rest.split_once(' ').unwrap().1);
                println!("         {} lines", seen.len());
                for line in seen.iter().rev().take(3).rev() {
                    println!("           {}", line.chars().take(260).collect::<String>());
                }
            }
            // What voice chat heard since then: "loudest A over 100 <a verdict, or - for none>".
            "mark" => drop(marks.insert(words[0].to_string(), said[words[0]].lines.lock().unwrap().len())),
            "loudest" => {
                let from = marks.get(words[0]).copied().unwrap_or(0);
                let all = said[words[0]].lines.lock().unwrap();
                let heard = all.iter().skip(from).filter(|line| line.contains("geodetest: mic"));
                let heard: Vec<i64> = heard.filter_map(|line| line.split_whitespace().last()?.parse().ok()).collect();
                let most = heard.iter().max().copied().unwrap_or(0);
                println!("         heard in {} seconds, loudest {most} of 32767", heard.len());
                let limit: i64 = words[2].parse().unwrap();
                let what = words[3..].join(" ");
                if what != "-" {
                    let well = if words[1] == "over" { most > limit } else { most < limit };
                    println!("         {} {}: {what}", if well { "PASS" } else { "FAIL" }, words[0]);
                    verdicts.push(format!("{} {}: {what}", if well { "PASS" } else { "FAIL" }, words[0]));
                }
            }
            "seen" => {
                let (text, what) = rest.split_once(' ').unwrap().1.split_once('|').unwrap();
                let seen = said[words[0]].has(text);
                println!("         {} lines, {}", seen.len(), seen.first().map_or("", |line| line));
                verdicts.push(format!("{} {}: {what}", if seen.is_empty() { "FAIL" } else { "PASS" }, words[0]));
            }
            "rate" => {
                let half = |line: &String| line.split("half above ").nth(1)?.split(',').next()?.parse::<f64>().ok();
                let seen = said[words[0]].has("frames: half");
                seen.iter().for_each(|line| println!("           {line}"));
                // Not the first, in which the world is still coming in.
                let mut all: Vec<f64> = seen.iter().skip(1).filter_map(half).collect();
                all.sort_by(f64::total_cmp);
                rates.insert(words[0].to_string(), all.get(all.len() / 2).copied().unwrap_or(0.0));
                println!("         {} frames a second", rates[words[0]]);
            }
            "nearly" => {
                let part = rates[words[0]] / rates[words[1]];
                println!("         {part:.2} of what it is without");
                let what = words[3..].join(" ");
                let well = part >= words[2].parse::<f64>().unwrap();
                verdicts.push(format!("{} {}: {what} ({} frames a second, {} without)", if well { "PASS" } else { "FAIL" }, words[0], rates[words[0]], rates[words[1]]));
            }
            "tail" => {
                let all = said[words[0]].lines.lock().unwrap();
                all.iter().rev().take(words[1].parse().unwrap()).rev().for_each(|line| println!("           {line}"));
            }
            "bad" => {
                // What it complained of, without the numbers in it, for a comparison.
                let all = said[words[0]].lines.lock().unwrap();
                let mut seen = std::collections::BTreeSet::new();
                for line in all.iter().filter(|line| line.starts_with("WARN") || line.starts_with("ERROR")) {
                    let line: String = line.replace(|c: char| c.is_ascii_digit(), "#").chars().take(220).collect();
                    seen.insert(line);
                }
                std::fs::write(out.join(format!("{}.bad", words[0])), seen.into_iter().collect::<Vec<_>>().join("\n")).unwrap();
            }
            "stop" => {
                let (registry, id) = &games[words[0]];
                let began = Instant::now();
                registry.stop(id);
                while registry.is_running(id) && began.elapsed().as_secs() < 60 {
                    tokio::time::sleep(Duration::from_millis(50)).await;
                }
                println!("         stopped {} after {:.1?}", !registry.is_running(id), began.elapsed());
            }
            "stopserver" => {
                servers.stop(&server_id);
                let began = Instant::now();
                while servers.is_running(&server_id) && began.elapsed().as_secs() < 120 {
                    tokio::time::sleep(Duration::from_millis(100)).await;
                }
                println!("         stopped {} after {:.1?}", !servers.is_running(&server_id), began.elapsed());
            }
            // About, for so many seconds: to a new place now and then, looking and walking.
            "roam" => {
                let till = Instant::now() + Duration::from_secs(words[1].parse().unwrap());
                let mut leg = 0;
                while Instant::now() < till && games[words[0]].0.is_running(&games[words[0]].1) {
                    if leg % 6 == 0 {
                        servers.send(&server_id, &format!("execute as Tester{} run tp @s {} ~ {}", words[0], (leg / 6) * 40, (leg / 6) % 5 * 40));
                    }
                    leg += 1;
                    hands::key("w", Some(true));
                    for _ in 0..20 {
                        hands::shift(15, 0);
                        tokio::time::sleep(Duration::from_millis(400)).await;
                    }
                    hands::key("w", Some(false));
                    tokio::time::sleep(Duration::from_secs(2)).await;
                }
                println!("         roamed, running {}", games[words[0]].0.is_running(&games[words[0]].1));
            }
            "shake" => {
                let till = Instant::now() + Duration::from_secs(rest.parse().unwrap());
                while Instant::now() < till {
                    hands::shift(40, 5);
                    tokio::time::sleep(Duration::from_millis(500)).await;
                }
            }
            "hold" => {
                hands::key(words[0], Some(true));
                tokio::time::sleep(Duration::from_secs_f32(words[1].parse().unwrap())).await;
                hands::key(words[0], Some(false));
            }
            "front" => println!("         {}", hands::front()),
            "key" => hands::key(rest, None),
            "type" => hands::text(rest),
            "click" => hands::click(words[0].parse().unwrap(), words[1].parse().unwrap()),
            "move" => hands::shift(words[0].parse().unwrap(), words[1].parse().unwrap()),
            // "drag <file>|<file>": with the mouse, onto the middle of the game.
            "drag" => {
                let files: Vec<_> = rest.split('|').map(|it| out.join(it).display().to_string()).collect();
                println!("         {}", tokio::task::block_in_place(|| hands::drag(&files)));
            }
            "rect" => println!("         {}", hands::rect()),
            "windows" => println!("         {}", hands::windows().join(" | ")),
            // What a person would try with the game in front of them. With "links" it
            // opens a page and a folder outside as well.
            "play" => {
                let (name, version) = (words[0], words[1]);
                let said = said.clone();
                let mut told = |what: &str, well: bool| {
                    let line = format!("{} {name}: {what}", if well { "PASS" } else { "FAIL" });
                    println!("         {line}");
                    verdicts.push(line);
                };
                let nap = |secs: f32| tokio::time::sleep(Duration::from_secs_f32(secs));
                let player = format!("Tester{name}");
                let old = version_key(version) < (1, 13, 0);
                let ask = async |what: String, after: &str| {
                    let had = said["server"].lines.lock().unwrap().len();
                    servers.send(&server_id, &what);
                    for _ in 0..30 {
                        nap(0.1).await;
                        if let Some(line) = said["server"].lines.lock().unwrap()
                            .iter().skip(had).find(|line| line.contains(&player) && line.contains(after)) {
                            return line.clone();
                        }
                    }
                    String::new()
                };
                let numbers = |line: &str, after: &str| -> Vec<f64> {
                    let from = line.rfind(after).map_or(line.len(), |at| at + after.len());
                    line[from..].split(|c: char| !(c.is_ascii_digit() || "-.E".contains(c))).filter_map(|n| n.parse().ok()).collect()
                };
                let place = async || match old {
                    true => numbers(&ask(format!("tp {player} ~ ~ ~"), " to ").await, " to "),
                    false => numbers(&ask(format!("data get entity {player} Pos"), "data: ").await, "data: "),
                };
                // Which way they look, and in 1.12.2 which way they walk.
                let way = async || {
                    if !old {
                        return numbers(&ask(format!("data get entity {player} Rotation"), "data: ").await, "data: ").first().copied().unwrap_or(f64::NAN);
                    }
                    let from = place().await;
                    hands::key("w", Some(true));
                    nap(0.7).await;
                    hands::key("w", Some(false));
                    nap(0.5).await;
                    let to = place().await;
                    match (&from[..], &to[..]) {
                        ([x, _, z], [u, _, v]) if x != u || z != v => (v - z).atan2(u - x).to_degrees(),
                        _ => f64::NAN,
                    }
                };
                let turned = |a: f64, b: f64| ((a - b).abs() % 360.0) > 4.0;
                println!("         {}", hands::front());
                nap(1.0).await;
                // The first of it only gets an old game to hold the mouse.
                for _ in 0..10 { hands::shift(3, 0); nap(0.1).await; }
                nap(1.0).await;
                let first = way().await;
                for _ in 0..10 { hands::shift(30, 0); nap(0.03).await; }
                nap(0.5).await;
                let second = way().await;
                println!("         looks {first} then {second}");
                told("the mouse turns the player", turned(first, second));
                hands::key("esc", None);
                nap(1.0).await;
                for _ in 0..10 { hands::shift(30, 5); nap(0.03).await; }
                nap(0.3).await;
                hands::key("esc", None);
                nap(1.0).await;
                let third = way().await;
                for _ in 0..10 { hands::shift(30, 0); nap(0.03).await; }
                nap(0.5).await;
                let fourth = way().await;
                println!("         looks {third} then {fourth}");
                told("it is left alone in the menu", !turned(second, third));
                told("it turns the player again after the menu", turned(third, fourth));
                let from = place().await;
                hands::key("w", Some(true));
                nap(1.5).await;
                hands::key("w", Some(false));
                nap(0.5).await;
                let to = place().await;
                println!("         walked {from:.1?} to {to:.1?}");
                told("W walks", from.len() == 3 && to.len() == 3 && (from[0] - to[0]).hypot(from[2] - to[2]) > 1.0);
                // How loud it is outside, before something roars in the game and while it does.
                let loud = async || {
                    let (shell, with) = if cfg!(windows) { ("powershell.exe", "-Command") } else { ("bash", "-c") };
                    let how = std::env::var("GEODE_TRY_LOUD").unwrap_or_else(|_| {
                        format!("powershell -NoProfile -ExecutionPolicy Bypass -File '{}'", beside.join("heard.ps1").display())
                    });
                    let done = tokio::process::Command::new(shell).args([with, &how]).output().await.unwrap();
                    let text = String::from_utf8_lossy(&done.stdout).trim().to_string();
                    println!("         {}", text.lines().take(2).collect::<Vec<_>>().join("; "));
                    let after = text.split("loudest ").nth(1).unwrap_or("");
                    after.split_whitespace().next().and_then(|n| n.parse::<f32>().ok()).unwrap_or(-9.0)
                };
                servers.send(&server_id, &format!("stopsound {player}"));
                let quiet = loud().await;
                let roar = async {
                    for _ in 0..24 {
                        servers.send(&server_id, &match old {
                            true => format!("execute {player} ~ ~ ~ playsound minecraft:entity.enderdragon.growl master {player} ~ ~ ~ 10"),
                            false => format!("execute at {player} run playsound minecraft:entity.ender_dragon.growl master {player} ~ ~ ~ 10"),
                        });
                        nap(0.5).await;
                    }
                };
                let (_, roaring) = tokio::join!(roar, loud());
                println!("         {quiet} while it is quiet, {roaring} while a dragon roars");
                told("sound comes out", roaring > 0.01);
                let size = hands::rect();
                hands::key("f11", None);
                nap(4.0).await;
                let full = hands::rect();
                hands::key("f11", None);
                nap(4.0).await;
                let back = hands::rect();
                println!("         {size} | {full} | {back}");
                told("F11 and back", size != full && size.split("size").nth(1) == back.split("size").nth(1));
                println!("         {}", hands::front());
                nap(1.0).await;
                hands::key("f2", None);
                nap(3.0).await;
                let shots = paths.game_dir(&games[name].1).join("screenshots");
                told("F2 makes a screenshot", std::fs::read_dir(&shots).is_ok_and(|all| all.count() > 0));
                if words.get(2) == Some(&"links") {
                    let open = async |verdict: &str, x: i32, yes: bool, titles: &[&str]| {
                        let before = hands::windows();
                        hands::key("t", None);
                        nap(1.2).await;
                        // The newest line of the chat, from the bottom of the window.
                        let (wide, high) = hands::size();
                        hands::click(x, high - 91);
                        nap(1.5).await;
                        if yes {
                            hands::click(wide / 2 - 211, high / 2 + 52);
                        }
                        let mut new = Vec::new();
                        for _ in 0..40 {
                            nap(0.5).await;
                            new = hands::windows().into_iter().filter(|one| !before.contains(one) && !one.starts_with("Minecraft") && !one.starts_with("java|")).collect();
                            if new.iter().any(|one| titles.iter().any(|title| one.contains(title))) {
                                break;
                            }
                        }
                        println!("         new windows: {}", new.join(" | "));
                        let well = new.iter().any(|one| titles.iter().any(|title| one.contains(title)));
                        hands::close(titles);
                        nap(1.0).await;
                        println!("         {}", hands::front());
                        nap(0.5).await;
                        (verdict.to_string(), well)
                    };
                    let (what, well) = open("a click on the screenshot's name opens it", 290, false, &["2026-", "Preview", "Photos", "Paint", "How do you want", "Select an app"]).await;
                    told(&what, well);
                    let new = version_key(version) >= (1, 21, 5);
                    let page = r#""action":"open_url""#;
                    servers.send(&server_id, &match new {
                        true => format!(r#"tellraw @a {{"text":"LINKLINKLINKLINKLINKLINKLINK","click_event":{{{page},"url":"https://example.com/"}}}}"#),
                        false => format!(r#"tellraw @a {{"text":"LINKLINKLINKLINKLINKLINKLINK","clickEvent":{{{page},"value":"https://example.com/"}}}}"#),
                    });
                    nap(1.0).await;
                    let (what, well) = open("a link in chat opens the browser", 60, true, &[""]).await;
                    told(&what, well);
                }
            }
            // "right A <what ends in True>|<a verdict>"
            "right" => {
                let (what, called) = rest.split_once(' ').unwrap().1.rsplit_once('|').unwrap();
                let done = tokio::process::Command::new("powershell").args(["-NoProfile", "-Command", what]).env("OUT", &out).output().await.unwrap();
                let all = String::from_utf8_lossy(&[done.stdout, done.stderr].concat()).trim().to_string();
                println!("         {}", all.replace(['\r', '\n'], " "));
                verdicts.push(format!("{} {}: {called}", if all.ends_with("True") { "PASS" } else { "FAIL" }, words[0]));
            }
            "run" => {
                let (shell, with) = if cfg!(windows) { (if std::env::var_os("GITHUB_ACTIONS").is_some() { "pwsh" } else { "powershell" }, "-Command") } else { ("bash", "-c") };
                let done = tokio::process::Command::new(shell).args([with, rest]).env("OUT", &out).env("HERE", &beside).output().await.unwrap();
                for line in String::from_utf8_lossy(&[done.stdout, done.stderr].concat()).lines().take(40) {
                    println!("         {}", line.chars().take(300).collect::<String>());
                }
            }
            _ => panic!("no such line: {line}"),
        }
    }
    for (registry, _) in games.values() {
        registry.stop_all();
    }
    servers.stop_all();
    let began = Instant::now();
    while games.values().any(|(registry, id)| registry.is_running(id)) && began.elapsed().as_secs() < 30 {
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
    verdicts.append(&mut REAL.lock().unwrap());
    verdicts.iter().for_each(|line| println!("{line}"));
    println!("[{:6.1}] over", from.elapsed().as_secs_f32());
}

fn version_key(version: &str) -> (u32, u32, u32) {
    let mut parts = version.split('.').map(|part| part.parse().unwrap_or(0));
    let mut next = || parts.next().unwrap_or(0);
    (next(), next(), next())
}

async fn the_pack(client: &reqwest::Client, slug: &str, out: &Path) -> PathBuf {
    let url = format!("https://api.modrinth.com/v2/project/{slug}/version");
    let all = client.get(url).send().await.unwrap().bytes().await.unwrap();
    let all: Vec<serde_json::Value> = serde_json::from_slice(&all).unwrap();
    let files = all[0]["files"].as_array().unwrap();
    let file = files.iter().find(|file| file["primary"] == true).unwrap_or(&files[0]);
    println!("         {slug}: {}", file["filename"].as_str().unwrap());
    let to = out.join(format!("{slug}.mrpack"));
    std::fs::write(&to, client.get(file["url"].as_str().unwrap()).send().await.unwrap().bytes().await.unwrap()).unwrap();
    to
}

/// A mod by its name on Modrinth, or a file beside the script.
async fn a_mod(client: &reqwest::Client, beside: &Path, one: &str, loader: &str, version: &str, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    if let Some(file) = one.strip_prefix("./") {
        std::fs::copy(beside.join(file), to.join(Path::new(file).file_name().unwrap())).unwrap();
        return;
    }
    let (project, wanted) = one.split_once('@').map_or((one, None), |(project, wanted)| (project, Some(wanted)));
    let url = format!(
        "https://api.modrinth.com/v2/project/{project}/version?loaders=[\"{loader}\"]&game_versions=[\"{version}\"]"
    );
    let all = client.get(url).send().await.unwrap().bytes().await.unwrap();
    let all: Vec<serde_json::Value> = serde_json::from_slice(&all).unwrap();
    let found = all.iter().find(|one| wanted.map_or(true, |wanted| one["version_number"] == wanted));
    let Some(found) = found else {
        println!("         NO {one} for {loader} {version}");
        return;
    };
    let files = found["files"].as_array().unwrap();
    let file = files.iter().find(|file| file["primary"] == true).unwrap_or(&files[0]);
    println!("         {one}: {}", file["filename"].as_str().unwrap());
    let jar = client.get(file["url"].as_str().unwrap()).send().await.unwrap().bytes().await.unwrap();
    std::fs::write(to.join(file["filename"].as_str().unwrap()), jar).unwrap();
}

/// Drags files onto the middle of `rect`, by a program that has them in a window.
fn dragged(rect: &str, mut by: std::process::Command, files: &[String]) -> String {
    let n: Vec<i32> = rect.split(|c: char| !c.is_ascii_digit() && c != '-').filter_map(|it| it.parse().ok()).collect();
    if n.len() < 4 { return format!("nowhere to drop it: {rect}"); }
    let at = if cfg!(target_os = "linux") { [n[1], n[2], n[4], n[5]] } else { [n[0], n[1], n[2], n[3]] };
    let done = by.args([at[0] + at[2] / 2, at[1] + at[3] / 2].map(|it| it.to_string())).args(files).output().unwrap();
    format!("{at:?} {}", String::from_utf8_lossy(&[done.stdout, done.stderr].concat()).trim().replace('\n', " / "))
}

#[cfg(target_os = "linux")]
mod hands {
    pub fn answer(_: u32, _: &str, _: &[&str]) -> Result<String, String> { Err("only on Windows".into()) }
    pub fn drag(files: &[String]) -> String {
        let mut by = std::process::Command::new("python3");
        by.arg("/home/codyc/.cache/geode-agents/voice-tmp/run/drag.py");
        crate::dragged(&rect(), by, files)
    }
    fn xdotool(args: &[&str]) -> String {
        let out = std::process::Command::new("xdotool").args(args).output().unwrap();
        String::from_utf8_lossy(&out.stdout).trim().to_string()
    }
    fn window() -> String {
        let find = |by: &str, what: &str| xdotool(&["search", "--onlyvisible", by, what]).lines().last().map(String::from);
        // SDL gives its window no name that this can read.
        find("--name", "Minecraft").or_else(|| find("--class", ".")).unwrap_or_default()
    }
    pub fn front() -> String {
        let it = window();
        xdotool(&["windowfocus", &it]);
        xdotool(&["windowraise", &it]);
        rect()
    }
    pub fn rect() -> String {
        xdotool(&["getwindowgeometry", &window()]).replace('\n', " ")
    }
    pub fn size() -> (i32, i32) {
        (854, 480)
    }
    pub fn close(_: &[&str]) {}
    pub fn windows() -> Vec<String> {
        let all = xdotool(&["search", "--onlyvisible", "--name", "."]);
        // What would have been opened is written down there instead.
        let opened = std::env::var("GEODE_TRY_OPENED").ok().and_then(|at| std::fs::read_to_string(at).ok()).unwrap_or_default();
        let opened = opened.lines().enumerate().map(|(nth, line)| format!("{nth} {line}"));
        all.lines().map(|it| xdotool(&["getwindowname", it])).chain(opened).collect()
    }
    pub fn key(name: &str, down: Option<bool>) {
        let name = match name {
            "esc" => "Escape".into(),
            "enter" => "Return".into(),
            "tab" => "Tab".into(),
            f if f.starts_with('f') && f.len() > 1 => f.to_uppercase(),
            other => other.to_string(),
        };
        xdotool(&[match down { None => "key", Some(true) => "keydown", Some(false) => "keyup" }, &name]);
    }
    pub fn text(what: &str) {
        xdotool(&["type", "--delay", "30", what]);
    }
    pub fn shift(x: i32, y: i32) {
        xdotool(&["mousemove_relative", "--", &x.to_string(), &y.to_string()]);
    }
    pub fn click(x: i32, y: i32) {
        xdotool(&["mousemove", "--window", &window(), &x.to_string(), &y.to_string(), "sleep", "0.2", "click", "1"]);
    }
}

#[cfg(windows)]
mod hands {
    use windows_sys::core::BOOL;
    use windows_sys::Win32::Foundation::{HWND, LPARAM, POINT, RECT};
    use windows_sys::Win32::Graphics::Gdi::ClientToScreen;
    use windows_sys::Win32::UI::Input::KeyboardAndMouse::*;
    use windows_sys::Win32::UI::WindowsAndMessaging::*;

    fn all() -> Vec<(HWND, String)> {
        unsafe extern "system" fn each(it: HWND, to: LPARAM) -> BOOL {
            let all = unsafe { &mut *(to as *mut Vec<(HWND, String)>) };
            let mut name = [0u16; 300];
            let long = unsafe { GetWindowTextW(it, name.as_mut_ptr(), 300) };
            if long > 0 && unsafe { IsWindowVisible(it) } != 0 {
                all.push((it, String::from_utf16_lossy(&name[..long as usize])));
            }
            1
        }
        let mut all = Vec::new();
        unsafe { EnumWindows(Some(each), &mut all as *mut _ as LPARAM) };
        all
    }
    fn window() -> HWND {
        all().into_iter().find(|(_, name)| name.starts_with("Minecraft")).map_or(std::ptr::null_mut(), |(it, _)| it)
    }
    pub fn windows() -> Vec<String> {
        all().into_iter().map(|(_, name)| name).collect()
    }
    /// Only the folder windows: a browser may be somebody's own, with more in it.
    pub fn close(titles: &[&str]) {
        for (it, name) in all() {
            if name.contains("Explorer") && titles.iter().any(|title| !title.is_empty() && name.contains(title)) {
                unsafe { PostMessageW(it, WM_CLOSE, 0, 0) };
            }
        }
    }
    pub fn drag(files: &[String]) -> String {
        let mut by;
        if let Some(jar) = std::env::var_os("GEODE_TRY_DRAG") {
            // With the Java that Geode has for the game: there may be no other.
            let home = std::path::PathBuf::from(std::env::var_os("GEODE_HOME").unwrap()).join("java");
            let mut look = vec![home];
            let mut java = None;
            while let Some(at) = look.pop() {
                let one = at.join("bin/java.exe");
                if one.exists() { java = Some(one); continue; }
                look.extend(std::fs::read_dir(at).into_iter().flatten().flatten().map(|it| it.path()).filter(|it| it.is_dir()));
            }
            by = std::process::Command::new(java.expect("no Java"));
            // The dots of the screen, also where Windows makes everything larger.
            by.arg("-Dsun.java2d.uiScale=1").arg("-cp").arg(jar).arg("Drag");
        } else {
            by = std::process::Command::new(std::path::Path::new(&std::env::var_os("JAVA_HOME_17_X64").unwrap()).join("bin/java.exe"));
            by.arg(r"C:\try\Drag.java");
        }
        crate::dragged(&rect(), by, files)
    }
    /// Presses these in the window of that program, if it is the one in front.
    pub fn answer(of: u32, title: &str, keys: &[&str]) -> Result<String, String> {
        let from = std::time::Instant::now();
        loop {
            std::thread::sleep(std::time::Duration::from_millis(200));
            let mut whose = 0;
            let (front, name) = unsafe {
                let front = GetForegroundWindow();
                GetWindowThreadProcessId(front, &mut whose);
                (front, all().into_iter().find(|(it, _)| *it == front).map(|it| it.1).unwrap_or_default())
            };
            if whose == of && name == title {
                let after = from.elapsed();
                // Long enough for somebody to see it.
                std::thread::sleep(std::time::Duration::from_secs(2));
                for key in keys {
                    if unsafe { GetForegroundWindow() } != front { return Err("it did not stay in front".into()); }
                    let vk = match *key { "esc" => VK_ESCAPE, "enter" => VK_RETURN, "left" => VK_LEFT, _ => unreachable!() };
                    unsafe { press(vk, true); }
                    std::thread::sleep(std::time::Duration::from_millis(80));
                    unsafe { press(vk, false); }
                    std::thread::sleep(std::time::Duration::from_millis(300));
                }
                return Ok(format!("in front after {after:.1?}"));
            }
            if from.elapsed().as_secs() > 20 {
                let is = all().iter().any(|(_, name)| name == title);
                return Err(format!("{}, and in front is {name:?}", if is { "it is there" } else { "it is not there" }));
            }
        }
    }
    pub fn front() -> String {
        let it = window();
        unsafe {
            // Windows lets the one with the last input bring a window to the front,
            // and that can be a mouse that does nothing.
            let nothing = INPUT { r#type: INPUT_MOUSE, ..std::mem::zeroed() };
            SendInput(1, &nothing, size_of::<INPUT>() as i32);
            SetForegroundWindow(it);
            std::thread::sleep(std::time::Duration::from_millis(300));
            format!("in front {} {}", GetForegroundWindow() == it, rect())
        }
    }
    pub fn rect() -> String {
        unsafe {
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(window(), &mut r);
            let mut p = POINT { x: 0, y: 0 };
            ClientToScreen(window(), &mut p);
            let screen = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
            format!("at {},{} size {}x{} on a screen of {screen:?}", p.x, p.y, r.right, r.bottom)
        }
    }
    pub fn size() -> (i32, i32) {
        unsafe {
            let mut r: RECT = std::mem::zeroed();
            GetClientRect(window(), &mut r);
            (r.right, r.bottom)
        }
    }
    /// Nothing is typed or clicked in a window that is not the game's: it could
    /// be a question that is for the owner of this computer.
    fn ours() -> bool {
        let ours = unsafe { GetForegroundWindow() } == window();
        if !ours {
            println!("         another window is in front, so nothing was pressed");
        }
        ours
    }
    unsafe fn press(vk: u16, down: bool) {
        unsafe {
            let scan = MapVirtualKeyW(vk as u32, 0) as u8;
            keybd_event(vk as u8, scan, if down { 0 } else { KEYEVENTF_KEYUP }, 0);
        }
    }
    pub fn key(name: &str, down: Option<bool>) {
        if down != Some(false) && !ours() {
            return;
        }
        let vk = match name {
            "esc" => VK_ESCAPE,
            "enter" => VK_RETURN,
            "tab" => VK_TAB,
            "space" => VK_SPACE,
            f if f.starts_with('f') && f.len() > 1 => VK_F1 + f[1..].parse::<u16>().unwrap() - 1,
            one => one.to_uppercase().as_bytes()[0] as u16,
        };
        unsafe {
            if down != Some(false) {
                press(vk, true);
            }
            if down.is_none() {
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
            if down != Some(true) {
                press(vk, false);
            }
        }
    }
    pub fn text(what: &str) {
        if !ours() {
            return;
        }
        for unit in what.encode_utf16() {
            for flags in [KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP] {
                let mut one: INPUT = unsafe { std::mem::zeroed() };
                one.r#type = INPUT_KEYBOARD;
                one.Anonymous.ki = KEYBDINPUT { wVk: 0, wScan: unit, dwFlags: flags, time: 0, dwExtraInfo: 0 };
                unsafe { SendInput(1, &one, size_of::<INPUT>() as i32) };
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
    pub fn shift(x: i32, y: i32) {
        if unsafe { GetForegroundWindow() } != window() {
            return;
        }
        unsafe { mouse_event(MOUSEEVENTF_MOVE, x, y, 0, 0) };
    }
    pub fn click(x: i32, y: i32) {
        if !ours() {
            return;
        }
        unsafe {
            let mut p = POINT { x, y };
            ClientToScreen(window(), &mut p);
            SetCursorPos(p.x, p.y);
            shift(1, 0);
            std::thread::sleep(std::time::Duration::from_millis(200));
            mouse_event(MOUSEEVENTF_LEFTDOWN, 0, 0, 0, 0);
            std::thread::sleep(std::time::Duration::from_millis(80));
            mouse_event(MOUSEEVENTF_LEFTUP, 0, 0, 0, 0);
        }
    }
}

#[cfg(target_os = "macos")]
mod hands {
    use std::ffi::c_void;
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Point {
        x: f64,
        y: f64,
    }
    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Rect {
        at: Point,
        size: Point,
    }
    #[link(name = "ApplicationServices", kind = "framework")]
    extern "C" {
        fn CGEventCreateKeyboardEvent(source: *const c_void, code: u16, down: bool) -> *const c_void;
        fn CGEventCreateMouseEvent(source: *const c_void, kind: u32, at: Point, button: u32) -> *const c_void;
        fn CGEventKeyboardSetUnicodeString(event: *const c_void, long: usize, text: *const u16);
        fn CGEventSetIntegerValueField(event: *const c_void, field: u32, value: i64);
        fn CGEventPost(tap: u32, event: *const c_void);
        fn CGEventCreate(source: *const c_void) -> *const c_void;
        fn CGEventGetLocation(event: *const c_void) -> Point;
        fn CGMainDisplayID() -> u32;
        fn CGDisplayBounds(display: u32) -> Rect;
        fn CFRelease(it: *const c_void);
    }
    fn post(event: *const c_void) {
        unsafe {
            CGEventPost(0, event);
            CFRelease(event);
        }
    }
    fn at() -> Point {
        unsafe {
            let e = CGEventCreate(std::ptr::null());
            let p = CGEventGetLocation(e);
            CFRelease(e);
            p
        }
    }
    fn script(what: &str) -> String {
        let out = std::process::Command::new("osascript").args(["-e", what]).output().unwrap();
        format!("{}{}", String::from_utf8_lossy(&out.stdout).trim(), String::from_utf8_lossy(&out.stderr).trim())
    }
    const JAVA: &str = "tell application \"System Events\" to tell (first process whose name contains \"java\")";
    /// With `GEODE_TRY_HANDS`, somebody else's hands: this program may not type
    /// into another once it answers for itself, no more than Geode may.
    fn away(what: &str) -> Option<String> {
        use std::io::{BufRead, Write};
        type Ends = std::sync::Mutex<(std::fs::File, std::io::BufReader<std::fs::File>)>;
        static HANDS: std::sync::OnceLock<Option<Ends>> = std::sync::OnceLock::new();
        let hands = HANDS.get_or_init(|| {
            let at = std::env::var("GEODE_TRY_HANDS").ok()?;
            let to = std::fs::OpenOptions::new().write(true).open(format!("{at}.in")).unwrap();
            let from = std::fs::File::open(format!("{at}.out")).unwrap();
            Some(std::sync::Mutex::new((to, std::io::BufReader::new(from))))
        });
        let mut hands = hands.as_ref()?.lock().unwrap();
        writeln!(hands.0, "{what}").unwrap();
        let mut said = String::new();
        hands.1.read_line(&mut said).unwrap();
        Some(said.trim_end_matches('\n').to_string())
    }
    pub fn serve() {
        for line in std::io::stdin().lines() {
            let line = line.unwrap();
            let (what, rest) = line.split_once(' ').unwrap_or((&line, ""));
            let two = || { let mut n = rest.split(' ').map(|n| n.parse::<i32>().unwrap()); (n.next().unwrap(), n.next().unwrap()) };
            let said = match what {
                "front" => front(),
                "rect" => rect(),
                "drag" => drag(&rest.split('|').map(String::from).collect::<Vec<_>>()),
                "windows" => windows().join("\x1f"),
                "key" => { let (name, how) = rest.split_once(' ').unwrap(); key(name, how.parse().ok()); String::new() }
                "text" => { text(rest); String::new() }
                "shift" => { let (x, y) = two(); shift(x, y); String::new() }
                "click" => { let (x, y) = two(); click(x, y); String::new() }
                other => panic!("{other}"),
            };
            println!("{}", said.replace('\n', " "));
        }
    }
    pub fn answer(_: u32, _: &str, _: &[&str]) -> Result<String, String> { Err("only on Windows".into()) }
    pub fn drag(files: &[String]) -> String {
        if let Some(said) = away(&format!("drag {}", files.join("|"))) { return said; }
        let home = std::env::var_os("JAVA_HOME_21_arm64").or_else(|| std::env::var_os("JAVA_HOME_21_X64")).unwrap();
        let mut by = std::process::Command::new(std::path::Path::new(&home).join("bin/java"));
        by.arg("/tmp/try/Drag.java");
        crate::dragged(&rect(), by, files)
    }
    pub fn front() -> String {
        if let Some(said) = away("front") { return said; }
        script(&format!("{JAVA} to set frontmost to true"));
        std::thread::sleep(std::time::Duration::from_millis(500));
        rect()
    }
    pub fn size() -> (i32, i32) {
        (854, 480)
    }
    pub fn rect() -> String {
        if let Some(said) = away("rect") { return said; }
        let screen = unsafe { CGDisplayBounds(CGMainDisplayID()) };
        let game = windows().into_iter().find(|one| one.starts_with("java|")).unwrap_or_default();
        let mut parts = game.split('|').skip(1);
        let mut next = || parts.next().unwrap_or("nowhere").to_string();
        format!("at {} size {} on a screen of {}x{}", next(), next(), screen.size.x, screen.size.y)
    }
    pub fn close(_: &[&str]) {}
    pub fn windows() -> Vec<String> {
        if let Some(said) = away("windows") { return said.split('\x1f').map(String::from).collect(); }
        let out = std::process::Command::new("/tmp/try/lib/win").output().unwrap();
        String::from_utf8_lossy(&out.stdout).lines().map(String::from).collect()
    }
    pub fn key(name: &str, down: Option<bool>) {
        if away(&format!("key {name} {}", down.map_or("both".into(), |down| down.to_string()))).is_some() { return; }
        let code = match name {
            "esc" => 53, "enter" => 36, "tab" => 48, "space" => 49, "w" => 13, "t" => 17, "e" => 14, "u" => 32,
            "f2" => 120, "f3" => 99, "f11" => 103, "f5" => 96, "f1" => 122,
            other => panic!("{other}"),
        };
        for way in [true, false] {
            if down.is_none_or(|down| down == way) {
                post(unsafe { CGEventCreateKeyboardEvent(std::ptr::null(), code, way) });
                std::thread::sleep(std::time::Duration::from_millis(80));
            }
        }
    }
    pub fn text(what: &str) {
        if away(&format!("text {what}")).is_some() { return; }
        for unit in what.encode_utf16() {
            for way in [true, false] {
                let e = unsafe { CGEventCreateKeyboardEvent(std::ptr::null(), 0, way) };
                unsafe { CGEventKeyboardSetUnicodeString(e, 1, &unit) };
                post(e);
            }
            std::thread::sleep(std::time::Duration::from_millis(30));
        }
    }
    pub fn shift(x: i32, y: i32) {
        if away(&format!("shift {x} {y}")).is_some() { return; }
        let p = at();
        let e = unsafe { CGEventCreateMouseEvent(std::ptr::null(), 5, Point { x: p.x + x as f64, y: p.y + y as f64 }, 0) };
        unsafe {
            CGEventSetIntegerValueField(e, 4, x as i64);
            CGEventSetIntegerValueField(e, 5, y as i64);
        }
        post(e);
    }
    pub fn click(x: i32, y: i32) {
        if away(&format!("click {x} {y}")).is_some() { return; }
        let rect = rect();
        let corner = rect.trim_start_matches("at ").split(' ').next().unwrap_or("");
        let mut corner = corner.split(',').map(|n| n.parse::<f64>().unwrap_or(0.0));
        let mut next = || corner.next().unwrap_or(0.0);
        // The bar with the title is 28 high.
        let p = Point { x: next() + x as f64, y: next() + 28.0 + y as f64 };
        for kind in [5, 1, 2] {
            post(unsafe { CGEventCreateMouseEvent(std::ptr::null(), kind, p, 0) });
            std::thread::sleep(std::time::Duration::from_millis(150));
        }
    }
}
