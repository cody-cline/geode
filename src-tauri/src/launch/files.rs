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
//!
//! A file that is dropped on a game goes the same way (`Outside.outside`), with a
//! question instead of the window. The system tells the game which one it was and
//! not Geode, and a game can say that of any file there is. So the player is
//! shown its full name, and the game gets a copy if they say that it may. Some
//! places are never asked about, because nobody drags anything out of them and
//! keys and passwords are there: see `Outside::real`.

use std::ffi::OsString;
use std::io;
use std::path::{Component, Path, PathBuf, Prefix};
use std::time::{Duration, Instant};

use tokio::sync::{oneshot, watch};

use super::boxed::{to_open, Asked};
use super::screenshot::open_inside;
use crate::events::{EventSink, FileWindow};
use crate::java::resolved;
use crate::paths::Paths;

/// Where a game writes what is to be saved, in its own home folder.
const SAVING: &str = "saving";

pub struct Outside {
    /// Everything of Geode's.
    geode: PathBuf,
    game_dir: PathBuf,
    home: PathBuf,
    opened: PathBuf,
    /// Where the game finds its answers and the copies, and can only read.
    picked: PathBuf,
    window: EventSink,
    before: Asked,
    /// What the player said the game may not have, by its real name.
    refused: Vec<PathBuf>,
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
            geode: paths.root.clone(),
            game_dir: game_dir.into(),
            home,
            opened: paths.opened(),
            picked,
            window: window.clone(),
            before: Asked::default(),
            refused: Vec::new(),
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
        let (what, asked) = line.split_once('?').unwrap_or_default();
        if what != "pick" && what != "drop" {
            return if more { to_open(line, &self.game_dir, &self.opened).await } else { None };
        }
        let id = number(asked)?;
        // The mod waits, and asks again unless it sees that it was heard.
        let copies = self.picked.join(&id);
        std::fs::create_dir(&copies).ok()?;
        let files = match what {
            _ if !more => Vec::new(),
            "drop" => self.dropped(asked, &copies, say).await,
            _ => self.pick(&id, window(asked, &self.game_dir), &copies, say).await,
        };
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

    /// Copies of the files that the game says were dropped on it, if the player
    /// says that it may have them.
    async fn dropped(&mut self, asked: &str, copies: &Path, say: &impl Fn(String, &str)) -> Vec<PathBuf> {
        let named = url::form_urlencoded::parse(asked.as_bytes()).filter(|(key, _)| key == "file");
        let files: Option<Vec<_>> = named.map(|(_, file)| self.real(&file)).collect();
        let refused = files.is_none();
        // What is the game's anyway needs no question, and a mod gave it its name.
        let (own, files): (Vec<_>, Vec<_>) =
            files.unwrap_or_default().into_iter().partition(|file| self.own(file).is_some());
        let mut given: Vec<_> = own.iter().filter_map(|file| self.own(file)).collect();
        let names: Vec<_> = files.iter().map(|file| visible(file)).collect();
        let mut to = 0;
        while to < files.len() {
            let from = to;
            if from > 0 && !self.before.one_more(say) {
                break;
            }
            // One question lists them all, or as many as there is room for on a screen.
            to += 1;
            while to < files.len().min(from + 10) && names[from..=to].concat().len() < 1200 {
                to += 1;
            }
            let some = &files[from..to];
            let title = if some.len() == 1 { "Give the game this file?" } else { "Give the game these files?" };
            // What `Desktop::ask` has on its buttons.
            let no = if cfg!(target_os = "linux") { "No" } else { "Cancel" };
            let text = format!(
                "{}\n\nThe game gets a copy. Choose {no} if you did not just drop this on it.",
                names[from..to].join("\n")
            );
            let said = self.ask(title, &text).await;
            if said != Some(true) {
                if said.is_some() {
                    self.refused.extend(some.iter().cloned());
                }
                break;
            }
            for file in some {
                let Some(name) = file.file_name() else { continue };
                let (from, copy) = (file.clone(), copies.join(name));
                let copied = tokio::task::spawn_blocking(move || copy_of(&from, &copy).map(|_| copy));
                match copied.await.map_err(io::Error::other).and_then(|it| it) {
                    Ok(copy) => given.push(copy),
                    Err(why) => {
                        say(format!("{} could not be given to the game: {why}", file.display()), "WARN");
                    }
                }
            }
        }
        // The same for all of them, or a game could find out what there is.
        if refused {
            let text = "It gives a game files, but no folder, nothing hidden or private, and nothing \
                        that you said no to since the game started. You can put it in the game's own \
                        folder yourself.";
            let (read, over) = oneshot::channel();
            self.window.ask("Geode did not give that to the game", text, false, read);
            let _ = over.await;
        }
        given
    }

    /// What the player says to this, unless they cannot have read it.
    async fn ask(&self, title: &str, text: &str) -> Option<bool> {
        loop {
            let (said, answer) = oneshot::channel();
            let from = Instant::now();
            self.window.ask(title, text, true, said);
            let yes = answer.await.ok()?;
            if from.elapsed() > Duration::from_secs(1) {
                return Some(yes);
            }
            // Something was pressed from playing.
            if !yes {
                return None;
            }
        }
    }

    /// The file that a game means by `named`, with every link followed, if the
    /// player may be asked about it.
    fn real(&self, named: &str) -> Option<PathBuf> {
        // On Windows one with a letter in front, because looking at one on another
        // computer tells that computer who is looking.
        let on_a_drive = |first| matches!(first, Component::Prefix(it) if matches!(it.kind(), Prefix::Disk(_)));
        if cfg!(windows) && !Path::new(named).components().next().is_some_and(on_a_drive) {
            return None;
        }
        let file = std::fs::canonicalize(named).ok().filter(|file| file.is_file())?;
        let within = |folder: &Path| std::fs::canonicalize(folder).is_ok_and(|folder| file.starts_with(folder));
        let private = (within(&self.geode) || hidden(&file)) && !within(&self.game_dir) && !a_pack(&file);
        (!private && !self.refused.contains(&file)).then_some(file)
    }

    /// This file or folder as the game knows it, if it is one that the game has
    /// anyway.
    fn own(&self, there: &Path) -> Option<PathBuf> {
        let real = std::fs::canonicalize(there).ok()?;
        let rel = real.strip_prefix(std::fs::canonicalize(&self.game_dir).ok()?).ok()?;
        Some(self.game_dir.join(rel))
    }
}

impl Drop for Outside {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.picked);
    }
}

/// Whether this real path is that of a pack where a game has its packs. People
/// do drag those from one game to another, and the official launcher's are in a
/// place that is hidden.
fn a_pack(file: &Path) -> bool {
    let name = |it: &Path| it.file_name().unwrap_or_default().to_string_lossy().into_owned();
    let (folder, file) = (file.parent().map(name).unwrap_or_default(), name(file));
    ["resourcepacks", "shaderpacks", "datapacks"].contains(&&*folder)
        && file.to_lowercase().ends_with(".zip")
        && !file.starts_with('.')
}

/// Whether this real path has anything hidden in it, or is where a system has
/// its programs keep what is theirs.
fn hidden(file: &Path) -> bool {
    // These are in such a place, on Windows and on a Mac, and are for people all
    // the same: archive programs and browsers hand over files from the first, and
    // the others are iCloud Drive, Dropbox and the like.
    let mut shown = vec![std::fs::canonicalize(std::env::temp_dir()).unwrap_or_default()];
    if cfg!(target_os = "macos") {
        let library = resolved(&dirs::home_dir().unwrap_or_default()).join("Library");
        shown.extend(["Mobile Documents", "CloudStorage"].map(|it| library.join(it)));
        if file.starts_with(library) && !shown.iter().any(|it| file.starts_with(it)) {
            return true;
        }
    }
    let from = file.ancestors().find(|it| it.parent().is_none() || shown.iter().any(|shown| shown == it));
    file.ancestors().take_while(|it| Some(*it) != from).any(|it| {
        let name = it.file_name().unwrap_or_default().to_string_lossy();
        #[cfg(windows)]
        {
            use std::os::windows::fs::MetadataExt;
            use windows_sys::Win32::Storage::FileSystem::FILE_ATTRIBUTE_HIDDEN;
            // Many have had Windows show them this one, and it is no less private.
            if name.eq_ignore_ascii_case("AppData")
                || it.metadata().map_or(true, |it| it.file_attributes() & FILE_ATTRIBUTE_HIDDEN != 0)
            {
                return true;
            }
        }
        // The second is the folder for temporary files that a sandbox has on a Mac.
        name.starts_with('.') || name.starts_with("geode.") && it.parent() == Some(shown[0].as_path())
    })
}

/// A real path for a question, with everything in it to be seen. No name begins a
/// line of its own, or has the ones after it read the other way round.
fn visible(file: &Path) -> String {
    let name = resolved(file).display().to_string();
    name.chars().map(|c| if unseen(c) { char::REPLACEMENT_CHARACTER } else { c }).collect()
}

/// Copy the file that was at `from` with every link followed, and not one that
/// a link leads to since.
fn copy_of(from: &Path, to: &Path) -> io::Result<u64> {
    let top = from.ancestors().last().unwrap_or(from);
    let mut file = open_inside(top, from.strip_prefix(top).map_err(io::Error::other)?)?;
    if !file.metadata()?.is_file() {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    io::copy(&mut file, &mut std::fs::File::create(to)?)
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

/// The number that a mod waits for its answer under.
fn number(asked: &str) -> Option<String> {
    let id = url::form_urlencoded::parse(asked.as_bytes()).find(|(key, _)| key == "id")?.1;
    (!id.is_empty() && id.bytes().all(|byte| byte.is_ascii_digit())).then(|| id.into_owned())
}

/// The window that a mod asks for.
fn window(asked: &str, game_dir: &Path) -> FileWindow {
    let mut window = FileWindow::default();
    let mut path = String::new();
    let mut endings = Vec::new();
    for (key, value) in url::form_urlencoded::parse(asked.as_bytes()) {
        match &*key {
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
    window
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
    text.chars().filter(|c| !unseen(*c)).take(100).collect()
}

/// Whether a system does something with this in a text and does not show it.
fn unseen(c: char) -> bool {
    // A new line, and what turns the reading direction.
    c.is_control()
        || matches!(c, '\u{61c}' | '\u{200e}' | '\u{200f}' | '\u{2028}'..='\u{202e}' | '\u{2066}'..='\u{2069}')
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
        /// What they are asked, and how soon they say what.
        asked: Mutex<Vec<String>>,
        says: Mutex<Vec<(u64, bool)>>,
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
        fn ask(&self, title: &str, text: &str, _: bool, said: oneshot::Sender<bool>) {
            self.asked.lock().unwrap().push(format!("{title}\n{text}"));
            let (after, yes) = self.says.lock().unwrap().remove(0);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_millis(after)).await;
                said.send(yes).unwrap();
            });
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

    /// What a game is answered that says these were dropped, and what was asked.
    async fn drop_on(
        (screen, outside): &mut (Arc<Picks>, Outside),
        id: u32,
        files: &[&Path],
        says: &[(u64, bool)],
    ) -> (String, Vec<String>) {
        *screen.says.lock().unwrap() = says.to_vec();
        let mut line = url::form_urlencoded::Serializer::new(format!("drop?id={id}&"));
        for file in files {
            line.append_pair("file", file.to_str().unwrap());
        }
        outside.answer(&line.finish(), &quiet).await;
        assert!(screen.says.lock().unwrap().is_empty());
        let answer = std::fs::read_to_string(outside.picked.join(format!("{id}.txt"))).unwrap();
        (answer, std::mem::take(&mut *screen.asked.lock().unwrap()))
    }

    #[tokio::test]
    async fn a_game_gets_what_was_dropped_on_it_when_the_player_says_so() {
        let scratch = Scratch::new("game-drops");
        let mut game = game(&scratch);
        let outside = Scratch::new("dropped");
        std::fs::create_dir_all(outside.paths.root.join(".keys")).unwrap();
        let folder = resolved(&outside.paths.root);
        let [pack, other, key] = ["My pack.zip", "other.zip", ".keys/key"].map(|it| folder.join(it));
        let own = resolved(&scratch.paths.root).join("config.json");
        for file in [&pack, &other, &key, &own] {
            std::fs::write(file, file.to_str().unwrap()).unwrap();
        }
        let copy = |id: &str| scratch.paths.instance("own").join("picked").join(id).join("My pack.zip");

        let (answer, asked) = drop_on(&mut game, 1, &[&pack], &[(1100, true)]).await;
        assert_eq!(answer, copy("1").display().to_string());
        assert_eq!(std::fs::read_to_string(copy("1")).unwrap(), pack.display().to_string());
        assert!(asked[0].contains(&format!("\n{}\n", pack.display())), "{asked:?}");
        // Both, and nobody can have read it so soon.
        let (answer, asked) = drop_on(&mut game, 2, &[&pack, &other], &[(0, true), (0, false)]).await;
        assert_eq!((answer.as_str(), asked.len(), copy("2").exists()), ("", 2, false));
        assert!(asked[1].contains(&format!("\n{}\n{}\n", pack.display(), other.display())));
        // By its real name, whatever it goes by, and nothing that is there since.
        #[cfg(unix)]
        {
            let (link, way) = (scratch.paths.game_dir("own").join("pack.zip"), folder.join("way"));
            std::os::unix::fs::symlink(&pack, &link).unwrap();
            let (_, asked) = drop_on(&mut game, 5, &[&link], &[(0, false)]).await;
            assert!(asked[0].contains(&format!("\n{}\n", pack.display())), "{asked:?}");
            std::os::unix::fs::symlink(&folder, &way).unwrap();
            assert!(copy_of(&way.join("other.zip"), &copy("5")).is_err());
        }

        // What a mod gave its name is the game's anyway, and stands in no question.
        let (mine, both) = (scratch.paths.game_dir("own").join("mine"), "Give the game these files?");
        std::fs::write(&mine, "").unwrap();
        let (answer, asked) = drop_on(&mut game, 3, &[&mine, &pack], &[(1100, true)]).await;
        assert_eq!(answer, format!("{}|{}", mine.display(), copy("3").display()));
        assert!(!asked[0].contains(both) && !asked[0].contains("mine"), "{asked:?}");
        assert_eq!(drop_on(&mut game, 4, &[&mine], &[]).await, (mine.display().to_string(), Vec::new()));
        // A name is one line, and is read in the order it is written.
        #[cfg(unix)]
        {
            let odd = folder.join("odd\nThe game needs \u{2028}this \u{202e}piz.zip");
            std::fs::write(&odd, "").unwrap();
            let (_, asked) = drop_on(&mut game, 12, &[&odd], &[(0, false)]).await;
            let line = format!("{}/odd\u{fffd}The game needs \u{fffd}this \u{fffd}piz.zip", folder.display());
            assert_eq!(asked[0].lines().nth(1), Some(&*line), "{asked:?}");
        }

        // Never a question about these, and nothing by which a game could tell them apart.
        let (_, told) = drop_on(&mut game, 6, &[&pack, &folder], &[(0, true)]).await;
        assert!(told[0].starts_with("Geode did not"), "{told:?}");
        for (id, file) in [(7, &folder.join("none")), (8, &key), (9, &own)] {
            assert_eq!(drop_on(&mut game, id, &[file], &[(1100, true)]).await, (String::new(), told.clone()));
        }
        // Except a pack out of another game, and nothing else that is with it.
        let packs = resolved(&scratch.paths.root).join("instances/other/.minecraft/resourcepacks");
        std::fs::create_dir_all(packs.join("deeper")).unwrap();
        for (n, name) in ["Its own.ZIP", ".its own.zip", "options.txt", "its.jar", "deeper/its own.zip"].iter().enumerate() {
            let file = packs.join(name);
            std::fs::write(&file, "").unwrap();
            let (_, asked) = drop_on(&mut game, 20 + n as u32, &[&file], &[(1100, n == 0)]).await;
            assert_eq!(asked == told, n > 0, "{name}: {asked:?}");
        }
        // One that the player said no to neither.
        drop_on(&mut game, 10, &[&pack], &[(1100, false)]).await;
        assert_eq!(drop_on(&mut game, 11, &[&pack], &[(0, true)]).await.1, told);
        #[cfg(windows)]
        assert_eq!(drop_on(&mut game, 13, &[Path::new(r"\\localhost\C$\Windows\win.ini")], &[(0, true)]).await.1, told);
    }

    /// Whatever a game says was dropped on it, it fills no screen with questions.
    #[tokio::test]
    async fn a_game_that_names_file_after_file_is_soon_asked_about_no_more() {
        let scratch = Scratch::new("game-drops-many");
        let mut game = game(&scratch);
        let outside = Scratch::new("dropped-many");
        std::fs::create_dir_all(&outside.paths.root).unwrap();
        let files: Vec<_> = (0..40).map(|n| outside.paths.root.join(format!("{n}.zip"))).collect();
        for file in &files {
            std::fs::write(file, "").unwrap();
        }
        let files: Vec<_> = files.iter().map(|it| &**it).collect();
        // What is dropped together is asked about together.
        let (_, asked) = drop_on(&mut game, 1, &files[..10], &[(0, false)]).await;
        assert_eq!((asked.len(), asked[0].matches(".zip\n").count()), (1, 10));
        // Unless that is more than fits on a screen, or the last would not be seen.
        let folder = outside.paths.root.join("deep".repeat(50));
        std::fs::create_dir_all(&folder).unwrap();
        let deep: Vec<_> = (0..10).map(|n| folder.join(format!("{n}{}.zip", "long".repeat(40)))).collect();
        for file in &deep {
            std::fs::write(file, "").unwrap();
        }
        let deep: Vec<_> = deep.iter().map(|it| &**it).collect();
        let (_, asked) = drop_on(&mut game, 101, &deep, &[(1100, true), (1100, false)]).await;
        assert!(asked.iter().all(|it| it.len() < 1400 && it.matches(".zip\n").count() > 1), "{asked:?}");
        // No more than twenty, whether it is a lot at once or one after another.
        let yes = [(1100, true); 4];
        assert_eq!(drop_on(&mut game, 2, &files, &yes).await.1.len(), 4);
        let mut asked = 0;
        for (id, file) in (3..).zip(&files) {
            let says: &[_] = if asked < 13 { &[(0, false)] } else { &[] };
            asked += drop_on(&mut game, id, &[file], says).await.1.len();
        }
        assert_eq!(asked, 13);
        assert_eq!(drop_on(&mut game, 100, &files, &[]).await, (String::new(), Vec::new()));
    }

    /// Where the programs of a Mac keep what is theirs, and what of that is for people.
    #[cfg(target_os = "macos")]
    #[test]
    fn what_is_in_the_cloud_is_not_hidden_on_a_mac_and_what_a_game_unpacks_is() {
        let library = resolved(&dirs::home_dir().unwrap()).join("Library");
        for (file, is) in [
            ("Mobile Documents/com~apple~CloudDocs/pack.zip", false),
            ("CloudStorage/Dropbox/Packs/pack.zip", false),
            ("CloudStorage/Dropbox/.dropbox.cache/key", true),
            ("Mobile Documents/com~apple~CloudDocs/.key", true),
            ("Keychains/login.keychain-db", true),
            ("Application Support/minecraft/launcher_accounts.json", true),
        ] {
            assert_eq!(hidden(&library.join(file)), is, "{file}");
        }
        let temporary = resolved(&std::env::temp_dir());
        assert!(!hidden(&temporary.join("unpacked/pack.zip")) && hidden(&temporary.join("geode.0a/pack.zip")));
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
            window(&asked.finish(), &game_dir)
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
