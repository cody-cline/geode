//! The host in a sandbox of its own.
//!
//! `geoded` listens on a network and does what the holder of a token says, so
//! it is one of the few things here somebody could break into from outside.
//! Started plainly, whoever did would have the whole account it runs as. So it
//! starts itself again where there is only what a host needs: `GEODE_HOME`, the
//! system's own files, and the Javas it could start a server with.
//!
//! The process somebody started stays outside and does nothing but wait: it
//! reads no request and no file of a server's. The one inside makes a sandbox
//! for each server again, so breaking into a server is still not breaking into
//! the host.
//!
//! What asks a host to stop reaches the one outside, which tells the one
//! inside by closing its standard input. That is also what the end of the one
//! outside looks like, however it came, so servers are stopped properly then
//! too.
//!
//! Docker lets nothing inside it make one unless it is told to, which
//! `container/docker-compose.yml` does. Where that was left out, and on a system
//! that will not have it, the host runs as it is and says so.

use std::path::{Path, PathBuf};
use std::process::{ExitCode, Stdio};

use tokio::io::AsyncReadExt;
use tokio::process::Command;

use crate::paths::Paths;
use crate::sandbox::{self, Reach};

/// The arguments `geoded` gives itself, which nobody types: to be the host
/// inside, and to only say whether it could be.
const INSIDE: &str = "locked-up";
const TRY: &str = "try-locking-up";

/// What this process is, going by how it was started. `None` when that is with
/// arguments nobody should be giving it.
pub enum Start {
    Outside,
    Inside,
    Try,
}

impl Start {
    pub fn asked_for() -> Option<Self> {
        let given: Vec<_> = std::env::args_os().skip(1).collect();
        match given.as_slice() {
            [] => Some(Self::Outside),
            [one] if one == INSIDE => Some(Self::Inside),
            [one] if one == TRY => Some(Self::Try),
            _ => None,
        }
    }
}

/// Whether servers can have a sandbox each inside the one this is in.
pub async fn try_it() -> ExitCode {
    if sandbox::unavailable().await.is_none() { ExitCode::SUCCESS } else { ExitCode::FAILURE }
}

/// Run the host in a sandbox, and end as it does. `Err` is why it cannot be
/// run in one, in words for whoever runs the host.
pub async fn lock_up() -> std::result::Result<ExitCode, String> {
    if !cfg!(target_os = "linux") {
        return Err("Geode can only do that on Linux.".into());
    }
    if let Some(why) = sandbox::unavailable().await {
        return Err(why.into());
    }
    let paths = Paths::new();
    let program = where_this_is(&paths).await.map_err(|e| e.to_string())?;
    // Whoever broke in could put another program in its place, and that would
    // be started with no sandbox the next time.
    if is_in(&paths, &program) {
        return Err(format!(
            "geoded is in {}, where the sandbox would let it be changed. Move it out of there.",
            paths.root.display()
        ));
    }

    // Tried first, because a sandbox inside a sandbox is more than some systems
    // allow. If only one of the two can be had it is the one around each
    // server, which runs other people's code and is open to every player.
    let tried = inside(&program, &paths, TRY).stdin(Stdio::null()).status().await;
    if !tried.is_ok_and(|status| status.success()) {
        return Err("This system does not let a sandbox be made inside another, and each server \
                    needs its own."
            .into());
    }

    let mut host = inside(&program, &paths, INSIDE)
        .stdin(Stdio::piped())
        .spawn()
        .map_err(|e| format!("It would not start: {e}."))?;
    let told = host.stdin.take();
    let ended = tokio::select! {
        ended = host.wait() => ended,
        () = super::shutdown::asked_to_stop() => {
            drop(told);
            host.wait().await
        }
    };
    let code = ended.ok().and_then(|status| status.code()).and_then(|code| u8::try_from(code).ok());
    Ok(code.map_or(ExitCode::FAILURE, ExitCode::from))
}

/// Resolve when the host inside is asked to stop.
pub async fn told_to_stop() {
    let _ = tokio::io::stdin().read_to_end(&mut Vec::new()).await;
}

/// Say which links in `GEODE_HOME` lead nowhere from in here: a disk somebody
/// put their servers on, most likely, and the reason they are not found.
pub fn say_what_is_out_of_reach(paths: &Paths) {
    // Down to what is in each server's own folder, and no further.
    let mut folders = vec![(paths.root.clone(), 0), (paths.root.join("servers"), 2)];
    while let Some((folder, deeper)) = folders.pop() {
        for entry in std::fs::read_dir(folder).into_iter().flatten().flatten() {
            let path = entry.path();
            match std::fs::read_link(&path) {
                Ok(to) if !path.exists() => crate::ownlog::say(format!(
                    "{} is a link to {}, which this host cannot reach from its sandbox. Mount \
                     that folder there instead of linking to it.",
                    path.display(),
                    to.display()
                )),
                Err(_) if deeper > 0 => folders.push((path, deeper - 1)),
                _ => {}
            }
        }
    }
}

/// This program, with `GEODE_HOME` made so there is one to hand over.
async fn where_this_is(paths: &Paths) -> std::io::Result<PathBuf> {
    tokio::fs::create_dir_all(&paths.root).await?;
    std::env::current_exe()?.canonicalize()
}

/// Whether `path` is kept in `GEODE_HOME`, whatever it is a link to.
fn is_in(paths: &Paths, path: &Path) -> bool {
    let real = |path: &Path| path.canonicalize().ok();
    let (home, folder) = (real(&paths.root), path.parent().and_then(real));
    home.zip(folder).is_some_and(|(home, folder)| folder.starts_with(home))
}

/// This program, to be started again where it reaches only what a host needs.
///
/// Nothing already in `GEODE_HOME` is asked for by name: it is there anyway,
/// and whoever broke in could have left a link in its place, leading out, for
/// this to follow the next time.
fn inside(program: &Path, paths: &Paths, asked: &str) -> Command {
    let here = std::env::current_dir().unwrap_or_default();
    let home = here.join(&paths.root);
    let token = std::env::var_os("GEODE_TOKEN_FILE").filter(|file| !file.is_empty());
    let token = token.map(|file| here.join(file));

    let mut reach = Reach::default().read(program).write(&home).outlives_geode().makes_its_own();
    // Out of the session of a terminal it was started in, which an older Linux
    // would let it type into. Ctrl-C reaches the one outside.
    #[cfg(target_os = "linux")]
    {
        reach = reach.option(["--new-session"]);
    }
    let javas = crate::java::homes(paths);
    for path in token.iter().filter(|file| file.is_file()).chain(&javas) {
        if !is_in(paths, path) {
            reach = reach.read(path);
        }
    }

    let mut command = sandbox::command(program, &reach);
    command.arg(asked);
    // What else is in the environment is the account's, like the rest of it.
    crate::childenv::keep_only_what_java_needs(&mut command);
    let ours = |name: &str| name.starts_with("GEODE_") || name == "JAVA_HOME";
    command.envs(std::env::vars_os().filter(|(name, _)| name.to_str().is_some_and(ours)));
    command.env("GEODE_HOME", home);
    if let Some(token) = token {
        command.env("GEODE_TOKEN_FILE", token);
    }
    command
}
