//! Running somebody else's program where it can reach only what it was given.
//!
//! A Minecraft server is on the internet, and is as strong as the weakest
//! plugin in it. Run plainly, whoever breaks into one has everything the
//! person running it has. Run through here it has its own folder, the system's
//! programs to read, and nothing else: no home folder, no other server, no
//! account. The network stays, because a server is made of it. On Linux
//! `home.rs` can take the one thing out of it that a server rarely needs.
//!
//! On Linux that is bubblewrap, which is what Flatpak is built on. It gives a
//! program a filesystem holding only what is named here, so a path nobody
//! thought of is a path that does not exist.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

#[cfg(windows)]
use serde::{Deserialize, Serialize};
#[cfg(not(target_os = "linux"))]
use sha2::{Digest, Sha256};
use tokio::process::{Child, Command};

use crate::error::{Error, Result};
use crate::instance::content::{is_content_file, ContentKind};
use crate::paths::Paths;

/// What a program may reach beyond the system's own files.
#[derive(Debug, Clone, Default)]
pub struct Reach {
    read: Vec<PathBuf>,
    write: Vec<PathBuf>,
    fixed: Fixed,
    /// Which everything does on a Mac.
    #[cfg_attr(target_os = "macos", allow(dead_code))]
    outlives_geode: bool,
    /// Which is so for everything elsewhere.
    #[cfg(target_os = "linux")]
    no_sockets: bool,
    makes_its_own: bool,
    #[cfg(target_os = "linux")]
    options: Vec<std::ffi::OsString>,
    #[cfg(not(target_os = "linux"))]
    plays: bool,
    #[cfg(target_os = "macos")]
    records: bool,
    #[cfg(not(target_os = "linux"))]
    told: Vec<(std::ffi::OsString, std::ffi::OsString)>,
}

impl Reach {
    /// Let it read this file or folder.
    pub fn read(mut self, path: impl Into<PathBuf>) -> Self {
        self.read.push(path.into());
        self
    }

    /// Let it read and change this file or folder.
    pub fn write(mut self, path: impl Into<PathBuf>) -> Self {
        self.write.push(path.into());
        self
    }

    /// Let it only read this file, or this folder and all that is in it, inside
    /// a folder it may change: not write to it, move it, delete it or put
    /// another in its place. For what a program is made of, so that whoever
    /// breaks into one that is running is not in the next one as well.
    ///
    /// Nothing is said about one that is not there.
    pub fn fixed(mut self, path: impl Into<PathBuf>) -> Self {
        self.fixed.whole.push(path.into());
        self
    }

    /// The same for each jar that is in this folder when the program starts.
    /// What else is in there it may change, and it may add to it.
    pub fn fixed_jars(mut self, folder: impl Into<PathBuf>) -> Self {
        self.fixed.jars.push(folder.into());
        self
    }

    /// Let it go on when Geode is gone, and hear what the computer tells
    /// every program, as it would with no sandbox around it.
    ///
    /// For a server, which has a world to save. Logging out asks everything to
    /// stop at once, and Geode is the quicker of the two.
    pub fn outlives_geode(mut self) -> Self {
        self.outlives_geode = true;
        self
    }

    /// Let it use what `folder` has links to, and `say` so about each. `who` is
    /// what to call the program.
    ///
    /// Followed without a question, because making the link was the answer to
    /// it: nothing in a sandbox can make one. Said all the same, as is the one
    /// kind that is not followed, which is to Geode's own files or to a folder
    /// with them in it. A server's or a game's folder is neither.
    pub fn through_links(
        mut self,
        folder: &Path,
        geode: &Path,
        who: &str,
        mut say: impl FnMut(String),
    ) -> Result<Self> {
        let geode = std::fs::canonicalize(geode)?;
        let own = std::fs::canonicalize(folder)?;
        // As deep as anybody puts one by hand. A map plugin alone can keep a
        // million files further down.
        let mut folders = vec![(own.clone(), 3)];
        while let Some((folder, deeper)) = folders.pop() {
            for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
                let link = entry.path();
                if deeper > 0 && entry.file_type().is_ok_and(|kind| kind.is_dir()) {
                    folders.push((link, deeper - 1));
                    continue;
                }
                let Ok(text) = std::fs::read_link(&link) else { continue };
                // One that leads nowhere leads nowhere in there as well.
                let Ok(real) = std::fs::canonicalize(&link) else { continue };
                if real.starts_with(&own) || real.starts_with("/usr") || real.starts_with("/dev") {
                    continue;
                }
                let anothers = [("servers", "run"), ("instances", ".minecraft")].iter().any(|(all, one)| {
                    real.strip_prefix(geode.join(all)).is_ok_and(|rest| {
                        rest.components().nth(1).is_some_and(|dir| dir.as_os_str() == *one)
                    })
                });
                let geodes = geode.starts_with(&real) || real.starts_with(&geode) && !anothers;
                let (name, at) = (link.strip_prefix(&own).unwrap_or(&link).display(), real.display());
                if geodes {
                    say(format!(
                        "{name} is a link to {at}. Geode keeps its own files there, so {who} \
                         cannot follow it."
                    ));
                    continue;
                }
                say(format!("{name} is a link to {at}, so {who} can use that too."));
                // By the name the link has for it, with each `..` worked out,
                // and by its real one, which the core adds.
                let mut named = PathBuf::new();
                for part in folder.join(text).components() {
                    match part {
                        std::path::Component::ParentDir => _ = named.pop(),
                        part => named.push(part),
                    }
                }
                // A link with another link on its way can mean somewhere else
                // once it is worked out like that, and was not looked at.
                let same = std::fs::canonicalize(&named).is_ok_and(|at| at == real);
                self = self.write(if same { &named } else { &real });
                if deeper > 0 && real.is_dir() {
                    folders.push((real, deeper - 1));
                }
            }
        }
        Ok(self)
    }

    /// Let it make sandboxes, and symbolic links, as nothing else in one may.
    /// For Geode's own host, which starts servers and unpacks Javas.
    pub fn makes_its_own(mut self) -> Self {
        self.makes_its_own = true;
        self
    }

    /// One more of bubblewrap's own options, after the folders above. For the
    /// game, which needs devices, and folders that are not where they seem.
    #[cfg(target_os = "linux")]
    pub fn option<W: AsRef<std::ffi::OsStr>>(mut self, words: impl IntoIterator<Item = W>) -> Self {
        self.options.extend(words.into_iter().map(|word| word.as_ref().to_owned()));
        self
    }

    /// Let it be a game: open a window, draw in it, play sound, and use the
    /// mouse, the keyboard and a controller.
    #[cfg(not(target_os = "linux"))]
    pub fn plays(mut self) -> Self {
        self.plays = true;
        self
    }

    /// And let it use the microphone, which macOS still asks the player about.
    #[cfg(target_os = "macos")]
    pub fn records(mut self) -> Self {
        self.records = true;
        self
    }

    /// Set this in its environment, and not in that of what puts it in its
    /// sandbox. An imported pack can bring variables, and some of them choose
    /// what a program loads.
    #[cfg(not(target_os = "linux"))]
    pub fn told(
        mut self,
        name: impl Into<std::ffi::OsString>,
        value: impl Into<std::ffi::OsString>,
    ) -> Self {
        self.told.push((name.into(), value.into()));
        self
    }

    /// A name for what runs with this reach, by the first folder it may
    /// change: the same every time, and another one for every other server.
    #[cfg(not(target_os = "linux"))]
    fn name(&self) -> String {
        let mut digest = Sha256::new();
        for path in self.write.first().map_or(&self.read[..], std::slice::from_ref) {
            digest.update(path.as_os_str().as_encoded_bytes());
            digest.update([0]);
        }
        format!("geode.{}", hex::encode(&digest.finalize()[..16]))
    }
}

/// What may only be read of what may be changed: see [`Reach::fixed`].
#[derive(Debug, Clone, Default)]
#[cfg_attr(windows, derive(Serialize, Deserialize))]
struct Fixed {
    whole: Vec<PathBuf>,
    jars: Vec<PathBuf>,
}

impl Fixed {
    /// What of this is in `folder`, which may be changed, from there on: the
    /// folders on the way, which have to stay where they are or another could
    /// be put in their place, and then the things themselves. An outer folder
    /// comes before what is in it, and there is no link in any of the paths.
    fn within(&self, folder: &Path) -> (BTreeSet<PathBuf>, BTreeSet<PathBuf>) {
        let (mut around, mut fixed) = (BTreeSet::new(), BTreeSet::new());
        let Ok(folder) = std::fs::canonicalize(folder) else { return (around, fixed) };
        let jars = self.jars.iter().flat_map(|dir| std::fs::read_dir(dir).into_iter().flatten());
        let jars = jars.flatten().map(|entry| entry.path()).filter(|path| {
            path.is_file()
                && path.file_name().is_some_and(|name| {
                    is_content_file(&name.to_string_lossy(), ContentKind::Mod)
                })
        });
        for path in self.whole.iter().cloned().chain(jars) {
            let Ok(real) = std::fs::canonicalize(path) else { continue };
            let Ok(rel) = real.strip_prefix(&folder) else { continue };
            let on_the_way = rel.ancestors().skip(1).filter(|dir| !dir.as_os_str().is_empty());
            around.extend(on_the_way.map(Path::to_path_buf));
            fixed.insert(rel.to_path_buf());
        }
        (around, fixed)
    }
}

/// `folder/rel`, or `folder` itself when it is a file and `rel` is nothing.
fn joined(folder: &Path, rel: &Path) -> PathBuf {
    folder.components().chain(rel.components()).collect()
}

/// Why this computer cannot sandbox anything and what to do about it, or
/// `None` when it can.
///
/// Found out by doing it rather than by looking for the program: a system can
/// have bubblewrap and forbid what it needs, which is how Ubuntu ships. Asked
/// again for as long as the answer is no, so fixing it needs no restart.
pub async fn unavailable() -> Option<&'static str> {
    system::unavailable().await
}

/// `program`, set up to run with only `reach`. The caller adds its arguments,
/// environment and working folder as it would to any other command, and has
/// asked [`unavailable`] first.
pub fn command(program: &Path, reach: &Reach) -> Command {
    system::command(program, reach)
}

/// `java`, set up to run somebody else's code with only `reach`, the Java
/// itself, and an environment that says no more than it needs.
///
/// Where this computer cannot sandbox it runs without one, and `None` is
/// somebody having asked for that.
pub async fn java(paths: &Paths, java: &Path, reach: Option<Reach>) -> Result<Command> {
    let reach = match reach {
        Some(reach) if unavailable().await.is_none() => reach,
        // Told what it always was. There is nothing around it to hide from it.
        _ => {
            let mut command = Command::new(java);
            crate::childenv::keep_geodes_own_out(&mut command);
            return Ok(command);
        }
    };
    // Where it really is. A path through a link, like the ones sdkman
    // keeps, leads nowhere inside.
    let java = &crate::java::resolved(java);
    if !java.is_file() {
        return Err(Error::msg(format!(
            "could not start Java at {}: there is no such file",
            java.display()
        )));
    }
    let home = java.parent().and_then(Path::parent).filter(|dir| is_java(dir));
    // No server talks to the desktop, and none of this needs to.
    #[cfg(target_os = "linux")]
    let reach = Reach { no_sockets: true, ..reach };
    let reach = reach.read(home.unwrap_or(java));
    #[cfg(not(windows))]
    let _ = paths;
    #[cfg(windows)]
    let (reach, contained) = {
        let what = if reach.plays { "contained" } else { "contained,serving" };
        let (jar, arg) = crate::server::probe::boxed_arg(paths, what).await?;
        (reach.read(jar), arg)
    };
    let mut command = command(java, &reach);
    // Java keeps a port it opens to itself, and Geode has to open the same one
    // next to it: see `sandbox/windows.rs`.
    #[cfg(windows)]
    command.arg(contained).arg("-Dsun.net.useExclusiveBind=false");
    crate::childenv::keep_only_what_java_needs(&mut command);
    Ok(command)
}

/// Whether `file` can be given to a sandbox to read. Not on Windows when it is
/// on a drive that does not keep who may open what, such as most USB sticks, or
/// is somebody else's.
pub fn could_read(file: &Path) -> bool {
    #[cfg(windows)]
    return system::could_let_in(file);
    #[cfg(not(windows))]
    return file.exists();
}

/// Whether the Java at `java` could be used in a sandbox. On Windows somebody
/// else's folder cannot be opened up to one, unless it is in Program Files.
/// Nor can the one Oracle puts first on the `PATH`, which is in there and lets
/// in fewer than what is around it.
pub fn could_use(java: &Path) -> bool {
    #[cfg(windows)]
    return system::could_let_in(java)
        && java.parent().and_then(Path::parent).is_some_and(system::could_let_in);
    #[cfg(not(windows))]
    return java.is_file();
}

/// Whether something in a sandbox could have changed `path`, so that running it
/// outside one would let that out.
#[cfg(windows)]
pub fn could_change(path: &Path) -> bool {
    system::could_change(path)
}

/// Kill what runs inside a sandbox, and leave what stands around it to end by
/// itself. Then waiting for `child` is waiting for all of it, and a server that
/// is over no longer holds its port or its world.
pub fn kill(child: &mut Child) -> std::io::Result<()> {
    #[cfg(target_os = "linux")]
    if let Some(inside) = child.id().and_then(system::first_inside) {
        // SAFETY: a signal, to a process that is not gone before the one above
        // it, which has not been waited for, has seen it go.
        unsafe { libc::kill(inside, libc::SIGKILL) };
        return Ok(());
    }
    #[cfg(windows)]
    if child.id().is_some_and(system::end) {
        return Ok(());
    }
    child.start_kill()
}

/// Whether `dir` is a Java and not only a folder with a `bin` in it. A script
/// called `java` in `~/bin` would otherwise open the whole home folder.
pub(crate) fn is_java(dir: &Path) -> bool {
    ["lib/jvm.cfg", "lib/rt.jar", "jre/lib/rt.jar"].iter().any(|file| dir.join(file).is_file())
}

/// Become the program that puts another one in its sandbox, if that is what
/// this one was started for, and never come back.
///
/// The first thing in every `main` here. Windows has no way to say on a
/// command line that what it starts is to be locked up, so there [`command`]
/// is this program again, which can.
pub fn helper() {
    #[cfg(windows)]
    system::helper();
}

/// Have macOS ask about this program by its own name, whatever started it, and
/// say whether it does. It may start this program over for that.
///
/// What a person lets one program do there, everything it starts may do as well.
/// Started from a Terminal that may read the keyboard, Geode would pass that on
/// to a game, and no rule of the sandbox stops it: the keys come from what the
/// game shows its window through.
pub fn answer_for_itself() -> bool {
    #[cfg(target_os = "macos")]
    return system::answer_for_itself();
    #[cfg(not(target_os = "macos"))]
    true
}

// Its test needs 127.0.0.2, which a Mac does not have.
#[cfg(any(windows, all(test, target_os = "linux")))]
mod datagrams;

#[cfg(target_os = "linux")]
pub mod home;

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod system;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod system;
#[cfg(target_os = "macos")]
pub use system::temporary;

#[cfg(windows)]
#[path = "windows.rs"]
mod system;
#[cfg(windows)]
pub use system::{listens, who};

/// A phone, where Geode looks after servers on other computers and starts
/// nothing of its own.
#[cfg(not(any(target_os = "linux", target_os = "macos", windows)))]
mod system {
    use super::{Command, Path, Reach};

    pub async fn unavailable() -> Option<&'static str> {
        Some("Geode has no sandbox for this system.")
    }

    /// Nobody gets here who asked first, and one who did not is not given a
    /// program with nothing around it.
    pub fn command(program: &Path, _: &Reach) -> Command {
        panic!("there is no sandbox here to start {} in", program.display())
    }
}
