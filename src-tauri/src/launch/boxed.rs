//! What is the same for a game in its sandbox on every system.

use std::collections::VecDeque;
use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// How long after one thing a game asked for until it can ask for another.
pub const BETWEEN_ASKS: Duration = Duration::from_secs(2);

/// When a game asked for something. Nobody clicks on twenty links in ten
/// minutes, and a mod that means to fill the screen with windows gets no more.
#[derive(Default)]
pub struct Asked {
    when: VecDeque<Instant>,
    said: bool,
}

impl Asked {
    /// Whether it may have one more now. `say` hears the first time that it may
    /// not, or a player who clicks would wonder.
    pub fn one_more(&mut self, say: impl Fn(String, &str)) -> bool {
        self.when.retain(|at| at.elapsed() < Duration::from_secs(600));
        let more = self.when.len() < 20;
        if more {
            self.when.push_back(Instant::now());
        } else if !std::mem::replace(&mut self.said, true) {
            let line = "This game had twenty links, folders or pictures opened in ten minutes. \
                        Geode opens no more for it until some time has passed.";
            say(line.into(), "WARN");
        }
        more
    }
}

/// Where Minecraft since 1.19 has the libraries it carries unpacked: in one
/// folder, where every instance of that version would load them from. In here
/// they go where only this game does.
pub const UNPACKS: [&str; 3] = [
    "-Djna.tmpdir=",
    "-Dorg.lwjgl.system.SharedLibraryExtractPath=",
    "-Dio.netty.native.workdir=",
];

/// The most a picture may have in it that a game hands out: a few more than the
/// largest screens. All of it is read at once.
pub const MOST_DOTS: u64 = 40_000_000;

/// What to open for a game that asked for `asked`: one of its screenshots, as a
/// picture in `copies`, or else what [`may_open`] says.
pub async fn to_open(asked: &str, game_dir: &Path, copies: &Path) -> Option<OsString> {
    let (asked, game_dir) = (asked.to_string(), game_dir.to_path_buf());
    let copies = copies.to_path_buf();
    let found = move || {
        super::screenshot::copy(&asked, &game_dir, &copies).or_else(|| may_open(&asked, &game_dir))
    };
    tokio::task::spawn_blocking(found).await.ok()?
}

/// The file or folder that `asked` names, which is nothing for a page.
pub fn file_asked(asked: &str) -> Option<PathBuf> {
    match url::Url::parse(asked) {
        Ok(url) if url.scheme() == "file" => url.to_file_path().ok(),
        // `C:` is the start of a path there, and a scheme everywhere else.
        Ok(url) if cfg!(windows) && url.scheme().len() == 1 => Some(asked.into()),
        Ok(_) => None,
        Err(_) => Some(asked.into()),
    }
}

/// What to open that is not a picture: a web page, or for anything in its own
/// `.minecraft`, that folder.
///
/// Never what it named in there. This is opened outside the sandbox, where a
/// `.desktop`, a `.jar` or a page of its own making would run as the person
/// playing, and a folder that was looked at a moment ago can be a file by the
/// time it is opened. The `.minecraft` is the one a game cannot put anything
/// else in the place of.
pub fn may_open(asked: &str, game_dir: &Path) -> Option<OsString> {
    let path = match url::Url::parse(asked) {
        Ok(url) if matches!(url.scheme(), "http" | "https") => return Some(url.as_str().into()),
        _ => file_asked(asked)?,
    };
    // Both with every link followed, so one that leads out of there is out.
    let own = std::fs::canonicalize(game_dir).ok()?;
    let real = std::fs::canonicalize(own.join(path)).ok()?;
    // Windows has a way of writing that one which its file manager cannot read.
    let own_name = if cfg!(windows) { game_dir } else { &own };
    real.starts_with(&own).then(|| own_name.into())
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use crate::paths::Scratch;

    fn put(path: PathBuf) -> String {
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "secret").unwrap();
        path.display().to_string()
    }

    #[test]
    fn a_game_opens_web_pages_and_its_own_folder_and_never_a_file() {
        let scratch = Scratch::new("game-open");
        let game_dir = scratch.paths.game_dir("own");
        let at = game_dir.display();
        for name in ["screenshots/one two.png", "evil.desktop", "evil.jar", "evil.sh", "evil.html", "-h"] {
            put(game_dir.join(name));
        }
        let accounts = put(scratch.paths.accounts_file());
        put(scratch.paths.game_dir("own-2").join("options.txt"));
        let link = |to: &str, name: &str| std::os::unix::fs::symlink(to, game_dir.join(name)).unwrap();
        link(&accounts, "accounts");
        link("/usr", "usr");
        link("screenshots", "pictures");

        let own = || Some(std::fs::canonicalize(&game_dir).unwrap().into_os_string());
        for (asked, opened) in [
            ("https://modrinth.com/mod/sodium?a=b", Some("https://modrinth.com/mod/sodium?a=b".into())),
            ("HTTP://Example.com", Some("http://example.com/".into())),
            // Anything in there is the folder itself and not what was named.
            ("", own()),
            ("screenshots", own()),
            ("pictures", own()),
            (&format!("file://{at}/screenshots/one%20two.png"), own()),
            (&format!("file://{at}/evil.desktop"), own()),
            (&format!("{at}/evil.jar"), own()),
            ("evil.sh", own()),
            ("evil.html", own()),
            ("-h", own()),
            // Out of it, by any road.
            ("accounts", None),
            ("usr", None),
            ("usr/bin/true", None),
            ("/usr/bin/true", None),
            ("..", None),
            ("../../own-2/.minecraft", None),
            (&format!("file://{at}/../../../accounts.json"), None),
            (&format!("file://{at}/%2e%2e/%2e%2e/%2e%2e/accounts.json"), None),
            ("file:///etc", None),
            ("file://elsewhere/share", None),
            // And anything that some other program would answer to.
            ("steam://run/1", None),
            ("javascript:alert(1)", None),
            ("data:text/html,x", None),
            ("mailto:somebody@example.com", None),
            ("smb://elsewhere/share", None),
            ("--help", None),
            ("-https://example.com", None),
            ("nowhere", None),
        ] {
            let what = may_open(asked, &game_dir);
            assert_eq!(what, opened, "{asked}");
            // So it can be nothing else to the program it is handed to.
            let what = what.map(|what| what.into_string().unwrap()).unwrap_or("/".into());
            assert!(what.starts_with("http") || Path::new(&what).is_dir() && what.starts_with('/'), "{asked}");
        }
    }

    #[test]
    fn a_game_opens_twenty_things_and_then_waits() {
        let mut asked = Asked::default();
        let said = std::cell::Cell::new(0);
        let say = |_, _: &str| said.set(said.get() + 1);
        assert_eq!((0..100).filter(|_| asked.one_more(say)).count(), 20);
        asked.when[0] -= Duration::from_secs(600);
        assert_eq!((0..100).filter(|_| asked.one_more(say)).count(), 1);
        assert_eq!(said.get(), 1);
    }
}
