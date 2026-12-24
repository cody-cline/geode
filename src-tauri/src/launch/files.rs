//! What a sandboxed game asks for that is outside, and the files a mod wants.
//!
//! A window to pick a file in would show the sandbox if a mod opened it in
//! there. So the agent sends out here what the mod wants to know
//! (`Outside.picked` in `agent/`), Geode has the system show its window, and the
//! game gets what was picked in it and nothing besides. To open, that is a copy
//! which it can only read. To save, it is a file of its own, and Geode copies
//! that to where the player said each time the game is done writing it.
//!
//! What a mod says about the window is for reading: a title, a name to start
//! from, which files to show. The window starts in the game's own folder if the
//! mod would have it start in there, and else wherever the system does.

use std::ffi::OsString;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

use tokio::sync::{oneshot, watch};

use super::boxed::{to_open, Asked};
use super::screenshot::open_inside;
use crate::events::{EventSink, FileWindow};
use crate::paths::Paths;

/// Where a game writes what is to be saved, in its own home folder.
const SAVING: &str = "saving";

pub struct Outside {
    game_dir: PathBuf,
    home: PathBuf,
    opened: PathBuf,
    /// Where the game finds its answers and the copies, and can only read.
    picked: PathBuf,
    window: EventSink,
    before: Asked,
    /// Whoever copies something out hears from this that the game is over.
    over: watch::Sender<()>,
}

impl Outside {
    pub fn new(paths: &Paths, id: &str, game_dir: &Path, window: &EventSink) -> io::Result<Self> {
        let (home, picked) = (paths.instance_home(id), paths.instance(id).join("picked"));
        for last in [&picked, &home.join(SAVING)] {
            let _ = std::fs::remove_dir_all(last);
        }
        std::fs::create_dir_all(&picked)?;
        Ok(Self {
            game_dir: game_dir.into(),
            home,
            opened: paths.opened(),
            picked,
            window: window.clone(),
            before: Asked::default(),
            over: watch::channel(()).0,
        })
    }

    pub fn picked(&self) -> &Path {
        &self.picked
    }

    /// Do what `line` asks for, or say what is to be opened for it.
    pub async fn answer(
        &mut self,
        line: &str,
        say: &(impl Fn(String, &str) + Clone + Send + 'static),
    ) -> Option<OsString> {
        let more = self.before.one_more(say);
        let Some(asked) = line.strip_prefix("pick?") else {
            return if more { to_open(line, &self.game_dir, &self.opened).await } else { None };
        };
        let (id, window) = window(asked, &self.game_dir)?;
        // The mod waits, and asks again unless it sees that it was heard.
        let copies = self.picked.join(&id);
        std::fs::create_dir(&copies).ok()?;
        let files = if more { self.pick(&id, window, &copies, say).await } else { Vec::new() };
        let files: Vec<_> = files.iter().map(|file| file.to_string_lossy()).collect();
        // Under its name once all of it is there.
        let written = copies.with_extension("new");
        let _ = std::fs::write(&written, files.join("|"));
        let _ = std::fs::rename(written, copies.with_extension("txt"));
        None
    }

    /// The files that somebody picks, by the paths the game has them at.
    async fn pick(
        &self,
        id: &str,
        window: FileWindow,
        copies: &Path,
        say: &(impl Fn(String, &str) + Clone + Send + 'static),
    ) -> Vec<PathBuf> {
        let save = window.save;
        let (picked, files) = oneshot::channel();
        self.window.pick(window, picked);
        let mut given = Vec::new();
        for file in files.await.unwrap_or_default() {
            let (Some(folder), Some(name)) = (file.parent(), file.file_name()) else { continue };
            if let Some(own) = self.own(folder) {
                given.push(own.join(name));
            } else if save {
                let from = Path::new(SAVING).join(id).join(name);
                given.push(self.home.join(&from));
                let (home, over) = (self.home.clone(), self.over.subscribe());
                tokio::spawn(bring_out(home, from, file, over, say.clone()));
            } else {
                let copy = copies.join(name);
                match tokio::fs::copy(&file, &copy).await {
                    Ok(_) => given.push(copy),
                    Err(why) => {
                        say(format!("{} could not be given to the game: {why}", file.display()), "WARN");
                    }
                }
            }
        }
        given
    }

    /// This folder as the game knows it, if it is one that the game has anyway.
    fn own(&self, folder: &Path) -> Option<PathBuf> {
        let real = std::fs::canonicalize(folder).ok()?;
        let rel = real.strip_prefix(std::fs::canonicalize(&self.game_dir).ok()?).ok()?;
        Some(self.game_dir.join(rel))
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.picked);
    }
}

/// Copy `from`, which is in `home`, to `to` each time the game has stopped
/// writing it, and a last time when the game is over.
async fn bring_out(
    home: PathBuf,
    from: PathBuf,
    to: PathBuf,
    mut over: watch::Receiver<()>,
    say: impl Fn(String, &str),
) {
    let (mut last, mut brought) = (None, None);
    loop {
        let ended = tokio::time::timeout(Duration::from_millis(500), over.changed()).await.is_ok();
        // Never through a link, which a game could have lead to anywhere.
        let file = std::fs::canonicalize(&home).and_then(|home| open_inside(&home, &from)).ok();
        let now = file.as_ref().and_then(|file| file.metadata().ok()).filter(|it| it.is_file());
        let now = now.and_then(|it| Some((it.len(), it.modified().ok()?)));
        if now.is_some() && now != brought && (ended || now == last) {
            let there = to.clone();
            let copy = move || {
                let mut out = std::fs::File::create(&there)?;
                // Not every drive can hold one, and the file is what was asked for.
                let _ = mark(&there);
                io::copy(&mut file.unwrap(), &mut out)
            };
            if let Ok(Err(why)) = tokio::task::spawn_blocking(copy).await {
                say(format!("{} could not be saved: {why}", to.display()), "WARN");
            }
            brought = now;
        }
        last = now;
        if ended {
            let _ = std::fs::remove_dir_all(home.join(from.parent().unwrap()));
            return;
        }
    }
}

/// Mark a file the way a browser marks what it downloaded, so that the system asks
/// before it runs one. It can be of any kind, and what is in it is from a mod.
#[cfg(windows)]
fn mark(file: &Path) -> io::Result<()> {
    let mut mark = file.as_os_str().to_owned();
    mark.push(":Zone.Identifier");
    std::fs::write(mark, "[ZoneTransfer]\r\nZoneId=3\r\n")
}

#[cfg(target_os = "macos")]
fn mark(file: &Path) -> io::Result<()> {
    use std::os::unix::ffi::OsStrExt;

    let path = std::ffi::CString::new(file.as_os_str().as_bytes())?;
    // What a browser writes: that it was downloaded, when, and by whom.
    let now = std::time::UNIX_EPOCH.elapsed().unwrap_or_default().as_secs();
    let mark = format!("0081;{now:x};Geode;");
    // SAFETY: two strings that end in a NUL, and as many bytes as there are.
    let done = unsafe {
        libc::setxattr(path.as_ptr(), c"com.apple.quarantine".as_ptr(), mark.as_ptr().cast(), mark.len(), 0, 0)
    };
    if done == 0 { Ok(()) } else { Err(io::Error::last_os_error()) }
}

/// Linux has no such mark, and runs nothing that is not marked to be run.
#[cfg(not(any(windows, target_os = "macos")))]
fn mark(_: &Path) -> io::Result<()> {
    Ok(())
}

/// The window that a mod asks for, and the number it waits for the answer under.
fn window(asked: &str, game_dir: &Path) -> Option<(String, FileWindow)> {
    let mut window = FileWindow::default();
    let (mut id, mut path) = (String::new(), String::new());
    let mut endings = Vec::new();
    for (key, value) in url::form_urlencoded::parse(asked.as_bytes()) {
        match &*key {
            "id" => id = value.into_owned(),
            "title" => window.title = plain(&value),
            "label" => window.label = plain(&value),
            "path" => path = value.into_owned(),
            "save" => window.save = true,
            "many" => window.many = true,
            "kind" => endings.push(ending(&value)),
            _ => {}
        }
    }
    // One that is not simply an ending, and it shows everything.
    window.kinds = endings.into_iter().collect::<Option<_>>().unwrap_or_default();
    if window.save {
        window.name = name(&path);
    }
    // In its own folder, if that is where the mod would have it start, and else
    // wherever the system does.
    if !path.is_empty() && game_dir.join(&path).starts_with(game_dir) {
        window.folder = Some(game_dir.into());
    }
    (!id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())).then_some((id, window))
}

/// `png` for `*.png`.
fn ending(kind: &str) -> Option<String> {
    let ending = kind.strip_prefix("*.")?;
    let plain = ending.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
    (plain && !ending.is_empty()).then(|| ending.into())
}

/// The file's own name at the end of `path`, with nothing in it that means
/// something to a system.
fn name(path: &str) -> Option<String> {
    let last = path.rsplit(['/', '\\']).next()?;
    let fits = |c: char| if c.is_alphanumeric() || " -_.()[]+,'&".contains(c) { c } else { '_' };
    let name: String = last.chars().map(fits).take(100).collect();
    let name = name.trim_matches([' ', '.']);
    (!name.is_empty()).then(|| name.into())
}

/// Text from a mod for a window of the system's: one line, and read in the
/// order it is written.
fn plain(text: &str) -> String {
    let turns =
        |c| matches!(c, '\u{200e}' | '\u{200f}' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}');
    text.chars().filter(|c| !c.is_control() && !turns(*c)).take(100).collect()
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use super::*;
    use crate::events::Events;
    use crate::paths::Scratch;

    /// Somebody at the screen who picks these, whatever they are asked.
    #[derive(Default)]
    struct Picks {
        next: Mutex<Vec<PathBuf>>,
        shown: Mutex<usize>,
    }

    impl Events for Picks {
        fn emit(&self, _: &str, _: serde_json::Value) {}
        fn pick(&self, _: FileWindow, picked: oneshot::Sender<Vec<PathBuf>>) {
            *self.shown.lock().unwrap() += 1;
            let files = std::mem::take(&mut *self.next.lock().unwrap());
            if !files.is_empty() {
                picked.send(files).unwrap();
            }
        }
    }

    fn game(scratch: &Scratch) -> (Arc<Picks>, Outside) {
        let screen = Arc::new(Picks::default());
        let game_dir = scratch.paths.game_dir("own");
        std::fs::create_dir_all(game_dir.join("shaderpacks")).unwrap();
        std::fs::create_dir_all(scratch.paths.instance_home("own")).unwrap();
        let window: EventSink = screen.clone();
        (screen, Outside::new(&scratch.paths, "own", &game_dir, &window).unwrap())
    }

    fn quiet(_: String, _: &str) {}

    async fn until(done: impl Fn() -> bool) {
        for _ in 0..80 {
            if done() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("it never was");
    }

    #[tokio::test]
    async fn a_mod_gets_a_copy_of_what_was_picked_and_nothing_else() {
        let scratch = Scratch::new("game-picks");
        let (screen, mut outside) = game(&scratch);
        let folder = scratch.paths.root.join("Downloads");
        std::fs::create_dir_all(&folder).unwrap();
        for name in ["one.png", "two.png", "secret"] {
            std::fs::write(folder.join(name), name).unwrap();
        }
        let own = scratch.paths.game_dir("own").join("options.txt");
        std::fs::write(&own, "").unwrap();
        let picked = scratch.paths.instance("own").join("picked");
        let answer = |id: u32| std::fs::read_to_string(picked.join(format!("{id}.txt"))).unwrap();

        *screen.next.lock().unwrap() = vec![folder.join("one.png"), folder.join("two.png"), own.clone()];
        assert_eq!(outside.answer("pick?id=1&many=1&title=Pick", &quiet).await, None);
        let copies = [picked.join("1").join("one.png"), picked.join("1").join("two.png"), own];
        assert_eq!(answer(1), copies.map(|it| it.display().to_string()).join("|"));
        assert_eq!(std::fs::read_to_string(picked.join("1/two.png")).unwrap(), "two.png");
        assert_eq!(std::fs::read_dir(picked.join("1")).unwrap().count(), 2);

        // Nobody picked anything.
        outside.answer("pick?id=2", &quiet).await;
        assert_eq!(answer(2), "");
        assert_eq!(std::fs::read_dir(picked.join("2")).unwrap().count(), 0);
        // A number is all that an answer goes by, and only once.
        for no in ["pick?id=../3", "pick?id=", "pick?", "pick?id=1"] {
            outside.answer(no, &quiet).await;
        }
        assert_eq!(std::fs::read_dir(&picked).unwrap().count(), 4);
        assert_eq!(*screen.shown.lock().unwrap(), 2);
        // One more than anybody asks for is told so, and there is no window.
        for id in 100..120 {
            outside.answer(&format!("pick?id={id}"), &quiet).await;
        }
        let shown = *screen.shown.lock().unwrap();
        outside.answer("pick?id=200", &quiet).await;
        assert_eq!((answer(200), *screen.shown.lock().unwrap()), (String::new(), shown));
        drop(outside);
        assert!(!picked.exists());
    }

    #[tokio::test]
    async fn what_a_mod_saves_goes_where_the_player_said() {
        let scratch = Scratch::new("game-saves");
        let (screen, mut outside) = game(&scratch);
        let to = scratch.paths.root.join("settings.txt");
        *screen.next.lock().unwrap() = vec![to.clone()];
        outside.answer("pick?id=1&save=1&path=shaderpacks%2FBSL.txt", &quiet).await;
        let own = scratch.paths.instance_home("own").join(SAVING).join("1").join("settings.txt");
        let answer = scratch.paths.instance("own").join("picked/1.txt");
        assert_eq!(std::fs::read_to_string(answer).unwrap(), own.display().to_string());

        std::fs::create_dir_all(own.parent().unwrap()).unwrap();
        std::fs::write(&own, "first").unwrap();
        let has = |what: &str| std::fs::read_to_string(&to).is_ok_and(|it| it == what);
        until(|| has("first")).await;
        // Once more, with the game over right after.
        std::fs::write(&own, "and the last").unwrap();
        drop(outside);
        until(|| has("and the last") && !own.exists()).await;
        #[cfg(windows)]
        {
            let mark = std::fs::read_to_string(format!("{}:Zone.Identifier", to.display())).unwrap();
            assert!(mark.contains("ZoneId=3"), "{mark}");
        }
        #[cfg(target_os = "macos")]
        {
            let mark = std::process::Command::new("/usr/bin/xattr")
                .args(["-p", "com.apple.quarantine"])
                .arg(&to)
                .output()
                .unwrap();
            assert!(String::from_utf8_lossy(&mark.stdout).contains(";Geode;"), "{mark:?}");
        }
    }

    /// A link in the place of the file is not followed, wherever it leads.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_mod_saves_nothing_that_it_could_not_read() {
        let scratch = Scratch::new("game-saves-link");
        let (screen, mut outside) = game(&scratch);
        let secret = scratch.paths.accounts_file();
        std::fs::write(&secret, "secret").unwrap();
        let to = scratch.paths.root.join("settings.txt");
        *screen.next.lock().unwrap() = vec![to.clone()];
        outside.answer("pick?id=1&save=1", &quiet).await;
        let own = scratch.paths.instance_home("own").join(SAVING).join("1");
        std::fs::create_dir_all(&own).unwrap();
        std::os::unix::fs::symlink(&secret, own.join("settings.txt")).unwrap();
        tokio::time::sleep(Duration::from_millis(1300)).await;
        drop(outside);
        until(|| !own.exists()).await;
        assert!(!to.exists());
    }

    #[test]
    fn what_a_mod_says_about_the_window_is_only_text() {
        let scratch = Scratch::new("game-window");
        let _game = game(&scratch);
        let game_dir = scratch.paths.game_dir("own");
        let ask = |fields: &[(&str, &str)]| {
            let mut asked = url::form_urlencoded::Serializer::new(String::new());
            asked.append_pair("id", "7").extend_pairs(fields);
            window(&asked.finish(), &game_dir).unwrap().1
        };
        let here = game_dir.join("shaderpacks").join("new.txt").display().to_string();
        assert_eq!(
            ask(&[
                ("title", "Save\nit \u{202e}now"),
                ("save", "1"),
                ("path", &here),
                ("kind", "*.txt"),
                ("label", "Text"),
            ]),
            FileWindow {
                title: "Saveit now".into(),
                save: true,
                folder: Some(game_dir.clone()),
                name: Some("new.txt".into()),
                kinds: vec!["txt".into()],
                label: "Text".into(),
                ..Default::default()
            }
        );
        let somewhere_else = scratch.paths.accounts_file().display().to_string();
        for (path, own, called) in [
            ("", false, None),
            ("new.txt", true, Some("new.txt")),
            (&somewhere_else, false, Some("accounts.json")),
            ("../../../accounts.json", true, Some("accounts.json")),
            ("https://example.com/%APPDATA%:a", true, Some("_APPDATA__a")),
        ] {
            let window = ask(&[("save", "1"), ("path", path)]);
            assert_eq!(window.folder, own.then(|| game_dir.clone()), "{path}");
            assert_eq!(window.name.as_deref(), called, "{path}");
        }
        assert!(ask(&[("kind", "*.txt"), ("kind", "*")]).kinds.is_empty());
        assert!(ask(&[("kind", "*.t/x")]).kinds.is_empty());
    }
}
