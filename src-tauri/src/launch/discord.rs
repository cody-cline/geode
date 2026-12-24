//! What a sandboxed game shows of itself in Discord.
//!
//! Whoever reaches Discord can show what is being played, and can also read who
//! is signed in, ask to use the account, and answer invitations. So a game does
//! not reach it. It talks to a stand-in here, and Geode talks to Discord.
//! Nothing that one of them says is passed on to the other. What is understood
//! of it is written anew, and that is the number of an application at Discord,
//! two lines of text, a time, and two pictures with a caption each. The rest is
//! left out, and nobody is told: not links, which could lead anywhere, not
//! invitations, and not pictures on somebody's own server, which would hear of
//! everybody who looks at one.
//!
//! The stand-in is there whether or not Discord is, so a mod that looks for it
//! once finds it, and what it shows is there when Discord is started later.
//!
//! Each piece is two numbers, for what it is and how long it is, and then JSON.

use std::future::Future;
use std::io::{Error, ErrorKind, Result};
use std::time::Duration;

use serde_json::{json, Map, Value};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::sync::{mpsc, watch};
use tokio::task::JoinSet;
use tokio::time::{sleep, sleep_until, timeout, Instant};

pub use system::Listener;

const HELLO: u32 = 0;
const SAID: u32 = 1;
const OVER: u32 = 2;
const PING: u32 = 3;
const PONG: u32 = 4;

/// The longest piece that Discord takes itself.
const LONGEST: u32 = 64 * 1024;

/// How long after one thing it was told Discord is told the next. It takes five
/// in twenty seconds.
const BETWEEN: Duration = Duration::from_secs(4);

/// How long until somebody looks for Discord again.
const AGAIN: Duration = Duration::from_secs(10);

/// Stand in for Discord for whoever connects to `game`.
pub async fn stand_in(mut game: Listener) {
    let mut open = JoinSet::new();
    while let Ok(one) = game.next().await {
        while open.try_join_next().is_some() {}
        // Two mods may do this, and no game has a reason for more than a few.
        if open.len() < 4 {
            open.spawn(answer(one, system::find));
        }
    }
}

/// Answer one mod, and show in what `find` finds what it wants shown, until it
/// goes.
async fn answer<D: AsyncRead + AsyncWrite, F: Future<Output = Option<D>>>(
    game: impl AsyncRead + AsyncWrite,
    find: impl Fn() -> F,
) -> Result<()> {
    let (mut said, mut heard) = tokio::io::split(game);
    let (HELLO, hello) = read(&mut said).await? else { return Err(ErrorKind::InvalidData.into()) };
    let app = application(&parsed(&hello)).ok_or(ErrorKind::InvalidData)?;
    // Who is signed in is nothing a game has to know, and mods do ask.
    let nobody = json!({
        "id": "100000000000000000", "username": "player", "global_name": "Player",
        "discriminator": "0", "avatar": null, "bot": false, "flags": 0, "premium_type": 0,
    });
    let config = json!({
        "cdn_host": "cdn.discordapp.com", "api_endpoint": "//discord.com/api", "environment": "production",
    });
    let ready = json!({
        "cmd": "DISPATCH", "evt": "READY", "nonce": null,
        "data": { "v": 1, "config": config, "user": nobody },
    });
    write(&mut heard, SAID, &ready).await?;

    let (show, shown) = watch::channel(None);
    let listen = async {
        loop {
            let (what, body) = read(&mut said).await?;
            match what {
                PING => write_bytes(&mut heard, PONG, &body).await?,
                OVER => return Ok(()),
                SAID => {
                    let asked = parsed(&body);
                    if asked["cmd"] != "SET_ACTIVITY" {
                        continue;
                    }
                    let activity = activity(&asked["args"]["activity"]);
                    // By this a mod knows which of its questions was answered.
                    let nonce = Some(&asked["nonce"]);
                    let nonce = nonce.filter(|it| it.is_number() || it.as_str().is_some_and(|it| it.len() <= 100));
                    let done =
                        json!({ "cmd": "SET_ACTIVITY", "evt": null, "nonce": nonce, "data": &activity });
                    show.send_if_modified(|last| std::mem::replace(last, activity.clone()) != activity);
                    write(&mut heard, SAID, &done).await?;
                }
                _ => {}
            }
        }
    };
    tokio::select! {
        over = listen => over,
        never = keep_showing(&app, shown, find) => never,
    }
}

/// Show in Discord the last thing in `shown`, whenever Discord is there.
async fn keep_showing<D: AsyncRead + AsyncWrite, F: Future<Output = Option<D>>>(
    app: &str,
    mut shown: watch::Receiver<Option<Value>>,
    find: impl Fn() -> F,
) -> Result<()> {
    loop {
        shown.wait_for(Option::is_some).await.map_err(Error::other)?;
        if let Some(discord) = find().await {
            // Not running, closed, or not wanting this one is all the same.
            let _ = tell(discord, app, &mut shown).await;
        }
        sleep(AGAIN).await;
    }
}

/// Tell Discord what is in `shown` for as long as it listens.
async fn tell(
    discord: impl AsyncRead + AsyncWrite,
    app: &str,
    shown: &mut watch::Receiver<Option<Value>>,
) -> Result<()> {
    let (mut heard, mut say) = tokio::io::split(discord);
    write(&mut say, HELLO, &json!({ "v": 1, "client_id": app })).await?;
    let ready = async {
        while !matches!(read(&mut heard).await?, (SAID, body) if parsed(&body)["evt"] == "READY") {}
        Ok::<_, Error>(())
    };
    timeout(AGAIN, ready).await??;

    // It stops when nobody reads what it says, and there is nothing in that for
    // a game.
    let (ping, mut pings) = mpsc::channel(1);
    let listen = async {
        loop {
            match read(&mut heard).await? {
                (OVER, _) => return Ok(()),
                (PING, body) => drop(ping.try_send(body)),
                _ => {}
            }
        }
    };
    let speak = async {
        shown.mark_changed();
        let mut next = Instant::now();
        for nonce in 0u64.. {
            tokio::select! {
                Some(body) = pings.recv() => write_bytes(&mut say, PONG, &body).await?,
                changed = async { sleep_until(next).await; shown.changed().await } => {
                    changed.map_err(Error::other)?;
                    let activity = shown.borrow_and_update().clone();
                    let args = json!({ "pid": std::process::id(), "activity": activity });
                    let all = json!({ "cmd": "SET_ACTIVITY", "nonce": nonce.to_string(), "args": args });
                    write(&mut say, SAID, &all).await?;
                    next = Instant::now() + BETWEEN;
                }
            }
        }
        Ok(())
    };
    tokio::select! {
        over = listen => over,
        over = speak => over,
    }
}

/// The application that a mod says it is, whose name Discord shows.
fn application(hello: &Value) -> Option<String> {
    let app = &hello["client_id"];
    let app = app.as_str().map_or_else(|| app.as_u64().map(|it| it.to_string()), |it| Some(it.into()))?;
    ((1..=20).contains(&app.len()) && app.bytes().all(|byte| byte.is_ascii_digit())).then_some(app)
}

/// What is shown of what a mod asks to have shown. Nothing is a mod that wants
/// nothing shown any more.
fn activity(asked: &Value) -> Option<Value> {
    asked.as_object()?;
    let mut shown = Map::new();
    for line in ["details", "state"] {
        shown.extend(text(&asked[line]).map(|it| (line.to_string(), it)));
    }
    let time = |name: &str| Some((name.to_string(), asked["timestamps"][name].as_u64()?.into()));
    let times: Map<_, _> = ["start", "end"].into_iter().filter_map(time).collect();
    if !times.is_empty() {
        shown.insert("timestamps".into(), times.into());
    }
    let mut pictures = Map::new();
    for which in ["large", "small"] {
        let (image, caption) = (format!("{which}_image"), format!("{which}_text"));
        let Some(name) = picture(&asked["assets"][&image]) else { continue };
        pictures.insert(image, name);
        pictures.extend(text(&asked["assets"][&caption]).map(|it| (caption, it)));
    }
    if !pictures.is_empty() {
        shown.insert("assets".into(), pictures.into());
    }
    Some(shown.into())
}

/// One line, as long as Discord takes one, which it counts as JavaScript does.
/// It refuses all of it for a line of fewer than two letters.
fn text(asked: &Value) -> Option<Value> {
    let mut length = 0;
    let fits = |c: &char| {
        length += c.len_utf16();
        length <= 128
    };
    let line: String = asked.as_str()?.chars().filter(|c| !c.is_control()).take_while(fits).collect();
    (line.chars().nth(1).is_some()).then(|| line.into())
}

/// A picture that the application has at Discord goes by a name of its own, and
/// one that is anywhere else by an address, which has a colon in it.
fn picture(asked: &Value) -> Option<Value> {
    let name = asked.as_str()?;
    let plain = name.chars().all(|c| c.is_alphanumeric() || " _-.".contains(c));
    (plain && (1..=100).contains(&name.len())).then(|| name.into())
}

fn parsed(body: &[u8]) -> Value {
    serde_json::from_slice(body).unwrap_or_default()
}

async fn read(from: &mut (impl AsyncRead + Unpin)) -> Result<(u32, Vec<u8>)> {
    let what = from.read_u32_le().await?;
    let length = from.read_u32_le().await?;
    if length > LONGEST {
        return Err(ErrorKind::InvalidData.into());
    }
    let mut body = vec![0; length as usize];
    from.read_exact(&mut body).await?;
    Ok((what, body))
}

async fn write(to: &mut (impl AsyncWrite + Unpin), what: u32, body: &Value) -> Result<()> {
    write_bytes(to, what, body.to_string().as_bytes()).await
}

/// All of it at once, because some read a piece in one go.
async fn write_bytes(to: &mut (impl AsyncWrite + Unpin), what: u32, body: &[u8]) -> Result<()> {
    let head = [what.to_le_bytes(), (body.len() as u32).to_le_bytes()].concat();
    to.write_all(&[&head, body].concat()).await?;
    to.flush().await
}

#[cfg(unix)]
mod system {
    use std::io::Result;
    use std::path::{Path, PathBuf};

    use tokio::net::{UnixListener, UnixStream};

    /// Where a game finds the stand-in, which is gone when this is.
    pub struct Listener(UnixListener, PathBuf);

    impl Listener {
        pub fn at(path: &Path) -> Result<Self> {
            let _ = std::fs::remove_file(path);
            Ok(Self(UnixListener::bind(path)?, path.into()))
        }

        pub async fn next(&mut self) -> Result<UnixStream> {
            Ok(self.0.accept().await?.0)
        }
    }

    impl Drop for Listener {
        fn drop(&mut self) {
            let _ = std::fs::remove_file(&self.1);
        }
    }

    /// Discord, in the first of the places where it listens.
    pub async fn find() -> Option<UnixStream> {
        let runtime = std::env::var_os("XDG_RUNTIME_DIR").map(PathBuf::from);
        let folder = if cfg!(target_os = "macos") { std::env::temp_dir() } else { runtime? };
        for part in ["", "app/com.discordapp.Discord", "snap.discord"] {
            for nth in 0..10 {
                let at = folder.join(part).join(format!("discord-ipc-{nth}"));
                if let Ok(discord) = UnixStream::connect(at).await {
                    return Some(discord);
                }
            }
        }
        None
    }
}

#[cfg(windows)]
mod system {
    use std::io::{Error, ErrorKind, Result};

    use tokio::net::windows::named_pipe::{
        ClientOptions, NamedPipeClient, NamedPipeServer, ServerOptions,
    };
    use windows_sys::Win32::Foundation::LocalFree;
    use windows_sys::Win32::Security::Authorization::{
        ConvertStringSecurityDescriptorToSecurityDescriptorW, SDDL_REVISION_1,
    };
    use windows_sys::Win32::Security::SECURITY_ATTRIBUTES;

    fn name(nth: u32) -> String {
        format!(r"\\.\pipe\discord-ipc-{nth}")
    }

    /// Where a game finds the stand-in. There are ten names, and a mod tries
    /// them all until one lets it in. Discord takes the first that is free, so
    /// the later half is for these, and each game has one of its own.
    ///
    /// Several wait at once, as Discord has it. A mod looks first whether there
    /// is one, which takes one up, and gives up if the next is not there yet.
    pub struct Listener {
        name: String,
        who: String,
        waiting: Vec<NamedPipeServer>,
    }

    impl Listener {
        /// Only the container `game` may connect, and nothing else in one.
        pub fn open(game: &str) -> Result<Self> {
            let who = format!("D:(A;;GA;;;OW)(A;;GRGW;;;{game})");
            let free = (5..10).map(name).find_map(|name| {
                let waiting = pipe(&name, &who, true).ok()?;
                Some((name, waiting))
            });
            let (name, first) = free.ok_or(ErrorKind::AddrInUse)?;
            let mut waiting = vec![first];
            for _ in 0..3 {
                waiting.push(pipe(&name, &who, false)?);
            }
            Ok(Self { name, who, waiting })
        }

        pub async fn next(&mut self) -> Result<NamedPipeServer> {
            loop {
                let all = self.waiting.iter().map(|one| Box::pin(one.connect()));
                let (came, at, _) = futures::future::select_all(all).await;
                let next = pipe(&self.name, &self.who, false)?;
                let one = std::mem::replace(&mut self.waiting[at], next);
                // Or it only looked, and is gone again.
                if came.is_ok() {
                    return Ok(one);
                }
            }
        }
    }

    fn pipe(name: &str, who: &str, first: bool) -> Result<NamedPipeServer> {
        let who: Vec<u16> = who.encode_utf16().chain([0]).collect();
        let mut descriptor = std::ptr::null_mut();
        // SAFETY: a string that ends in a NUL, and what comes back of it is
        // given back once the pipe has been made.
        unsafe {
            let done = ConvertStringSecurityDescriptorToSecurityDescriptorW(
                who.as_ptr(),
                SDDL_REVISION_1,
                &mut descriptor,
                std::ptr::null_mut(),
            );
            if done == 0 {
                return Err(Error::last_os_error());
            }
            let mut security = SECURITY_ATTRIBUTES {
                nLength: std::mem::size_of::<SECURITY_ATTRIBUTES>() as u32,
                lpSecurityDescriptor: descriptor,
                bInheritHandle: 0,
            };
            let made = ServerOptions::new()
                .first_pipe_instance(first)
                .create_with_security_attributes_raw(name, std::ptr::from_mut(&mut security).cast());
            LocalFree(descriptor);
            made
        }
    }

    /// Discord, in the first of the places where it listens.
    pub async fn find() -> Option<NamedPipeClient> {
        (0..5).find_map(|nth| ClientOptions::new().open(name(nth)).ok())
    }

    #[cfg(test)]
    #[tokio::test]
    async fn a_mod_that_looks_first_is_let_in_right_after() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};

        let mut game = Listener::open("S-1-15-2-1").unwrap();
        for _ in 0..20 {
            let look = || ClientOptions::new().open(&game.name).unwrap();
            drop(look());
            let mut there = look();
            let mut here = game.next().await.unwrap();
            here.write_all(b"x").await.unwrap();
            assert_eq!(there.read_u8().await.unwrap(), b'x');
        }
        // And another game has another.
        assert_ne!(Listener::open("S-1-15-2-1").unwrap().name, game.name);
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use tokio::io::{duplex, DuplexStream};

    use super::*;

    async fn say(to: &mut DuplexStream, what: u32, body: Value) {
        write(to, what, &body).await.unwrap();
    }

    async fn hear(from: &mut DuplexStream) -> (u32, Value) {
        let (what, body) = timeout(Duration::from_secs(60), read(from)).await.unwrap().unwrap();
        (what, parsed(&body))
    }

    /// Whoever looks for Discord gets the next of these, and none is a Discord
    /// that is not running.
    type Discords = Rc<RefCell<Vec<DuplexStream>>>;

    fn game(discords: &Discords) -> (DuplexStream, tokio::task::JoinHandle<Result<()>>) {
        let (game, stand_in) = duplex(1 << 17);
        let discords = discords.clone();
        let find = move || std::future::ready(discords.borrow_mut().pop());
        (game, tokio::task::spawn_local(answer(stand_in, find)))
    }

    /// A Discord that is there from now on, once it has been greeted.
    async fn started(discords: &Discords, app: &str) -> DuplexStream {
        let (mut discord, end) = duplex(1 << 17);
        discords.borrow_mut().push(end);
        assert_eq!(hear(&mut discord).await, (HELLO, json!({ "v": 1, "client_id": app })));
        let user = json!({ "id": "4711", "username": "somebody", "email": "a@example.com" });
        say(&mut discord, SAID, json!({ "cmd": "DISPATCH", "evt": "READY", "data": { "user": user } })).await;
        discord
    }

    fn shows(line: &str) -> Value {
        json!({ "cmd": "SET_ACTIVITY", "nonce": "a", "args": { "pid": 1, "activity": { "state": line } } })
    }

    async fn state(discord: &mut DuplexStream) -> Value {
        let (what, body) = hear(discord).await;
        assert_eq!((what, &body["cmd"]), (SAID, &"SET_ACTIVITY".into()));
        body["args"]["activity"]["state"].clone()
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn a_mod_is_answered_and_shown_and_learns_nothing() {
        let discords = Discords::default();
        let (mut game, over) = game(&discords);
        say(&mut game, HELLO, json!({ "v": 1, "client_id": "608012526537408579", "nonce": "x" })).await;
        let (_, ready) = hear(&mut game).await;
        assert_eq!((&ready["evt"], &ready["data"]["user"]["username"]), (&"READY".into(), &"player".into()));

        // Answered without a Discord, and shown to one that is started later.
        say(&mut game, SAID, shows("In a cave")).await;
        assert_eq!(hear(&mut game).await.1["nonce"], "a");
        sleep(Duration::from_secs(25)).await;
        let mut discord = started(&discords, "608012526537408579").await;
        assert_eq!(state(&mut discord).await, "In a cave");

        // Nothing else that a mod asks for gets there, or an answer.
        for cmd in ["AUTHORIZE", "SUBSCRIBE", "SEND_ACTIVITY_JOIN_INVITE", "GET_GUILDS"] {
            say(&mut game, SAID, json!({ "cmd": cmd, "evt": "ACTIVITY_JOIN", "args": {}, "nonce": "b" })).await;
        }
        say(&mut game, 9, json!({})).await;
        say(&mut game, PING, json!({ "ping": 1 })).await;
        assert_eq!(hear(&mut game).await, (PONG, json!({ "ping": 1 })));

        // Nor does anything that Discord says get to the mod.
        say(&mut discord, SAID, json!({ "cmd": "DISPATCH", "evt": "ACTIVITY_JOIN", "data": { "secret": "s" } })).await;
        say(&mut discord, PING, json!({ "ping": 2 })).await;
        assert_eq!(hear(&mut discord).await, (PONG, json!({ "ping": 2 })));

        // Of a lot at once Discord hears the last, and not at once.
        let began = Instant::now();
        for nth in 0..50 {
            say(&mut game, SAID, shows(&format!("Number {nth}"))).await;
            assert_eq!(hear(&mut game).await.1["cmd"], "SET_ACTIVITY");
        }
        assert_eq!(state(&mut discord).await, "Number 49");
        assert!(began.elapsed() <= BETWEEN);

        // Closed and started again.
        drop(discord);
        let mut discord = started(&discords, "608012526537408579").await;
        assert_eq!(state(&mut discord).await, "Number 49");
        say(&mut game, SAID, json!({ "cmd": "SET_ACTIVITY", "args": { "activity": null } })).await;
        assert_eq!(state(&mut discord).await, Value::Null);

        // And with the game over Discord is left, which ends what it shows.
        drop(game);
        assert!(read(&mut discord).await.is_err());
        over.await.unwrap().unwrap_err();
    }

    #[tokio::test(flavor = "local", start_paused = true)]
    async fn nobody_gets_in_with_anything_but_a_number() {
        for hello in [json!({ "client_id": "1/../2" }), json!({ "client_id": "" }), json!({}), json!([])] {
            let (mut game, over) = game(&Discords::default());
            say(&mut game, HELLO, hello).await;
            over.await.unwrap().unwrap_err();
        }
        // Not greeted, and longer than anything is.
        for start in [[1u32, 2], [0, LONGEST + 1]] {
            let (mut game, over) = game(&Discords::default());
            game.write_all(&start.map(u32::to_le_bytes).concat()).await.unwrap();
            game.write_all(b"{}").await.unwrap();
            over.await.unwrap().unwrap_err();
        }
    }

    #[test]
    fn only_the_lines_the_time_and_the_applications_own_pictures_are_shown() {
        let asked = json!({
            "name": "Another name", "type": 2, "instance": true, "status_display_type": 1,
            "details": "On a\nserver", "details_url": "https://example.com",
            "state": "x".repeat(500), "state_url": "https://example.com",
            "timestamps": { "start": 1798140482u64, "end": -1, "other": 5 },
            "assets": {
                "large_image": "over world-1.21", "large_text": "Overworld", "large_url": "https://example.com",
                "small_image": "https://example.com/a.png", "small_text": "Somebody's own",
            },
            "party": { "id": "p", "size": [1, 5] },
            "secrets": { "join": "s" },
            "buttons": [{ "label": "Join", "url": "https://example.com" }],
        });
        assert_eq!(
            activity(&asked).unwrap(),
            json!({
                "details": "On aserver", "state": "x".repeat(128),
                "timestamps": { "start": 1798140482u64 },
                "assets": { "large_image": "over world-1.21", "large_text": "Overworld" },
            })
        );
        for no in ["mp:external/abc/https/example.com/a.png", "spotify:abc", "a/b", "", "http:a"] {
            assert_eq!(picture(&no.into()), None, "{no}");
        }
        // Discord refuses all of it for one line that is too short.
        assert_eq!(activity(&json!({ "state": "x", "details": 5 })).unwrap(), json!({}));
        assert_eq!(activity(&Value::Null), None);
    }
}
