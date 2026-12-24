//! Running somebody else's program where it can reach only what it was given.
//!
//! A Minecraft server is on the internet, and is as strong as the weakest
//! plugin in it. Run plainly, whoever breaks into one has everything the
//! person running it has. Run through here it has its own folder, the system's
//! programs to read, and nothing else: no home folder, no other server, no
//! account. The network is not limited, because a server is made of it.
//!
//! On Linux that is bubblewrap, which is what Flatpak is built on. It gives a
//! program a filesystem holding only what is named here, so a path nobody
//! thought of is a path that does not exist.

use std::path::{Path, PathBuf};

use tokio::process::{Child, Command};

use crate::error::{Error, Result};

/// What a program may reach beyond the system's own files.
#[derive(Debug, Clone, Default)]
pub struct Reach {
    read: Vec<PathBuf>,
    write: Vec<PathBuf>,
    outlives_geode: bool,
    #[cfg(target_os = "linux")]
    no_sockets: bool,
    makes_its_own: bool,
    #[cfg(target_os = "linux")]
    options: Vec<std::ffi::OsString>,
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
pub async fn java(java: &Path, reach: Option<Reach>) -> Result<Command> {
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
    let mut command = command(java, &reach.read(home.unwrap_or(java)));
    crate::childenv::keep_only_what_java_needs(&mut command);
    Ok(command)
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
    child.start_kill()
}

/// Whether `dir` is a Java and not only a folder with a `bin` in it. A script
/// called `java` in `~/bin` would otherwise open the whole home folder.
pub(crate) fn is_java(dir: &Path) -> bool {
    ["lib/jvm.cfg", "lib/rt.jar", "jre/lib/rt.jar"].iter().any(|file| dir.join(file).is_file())
}

#[cfg(target_os = "linux")]
#[path = "linux.rs"]
mod system;

#[cfg(target_os = "macos")]
#[path = "macos.rs"]
mod system;

#[cfg(windows)]
#[path = "windows.rs"]
mod system;
