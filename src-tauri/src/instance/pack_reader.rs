//! Opening a pack that came from somebody else, in a process of its own.
//!
//! A pack is a zip a stranger may have made, and making sense of one is where a
//! mistake in the code that does it could hand over the computer. So Geode
//! starts itself again for that, in a sandbox that holds the one file to read,
//! nothing to write and no network. It says what is in the pack and passes the
//! files back through a pipe, and [`super::modpack`] and
//! [`crate::share::pack`] decide what becomes of them.
//!
//! This side takes the other to be in the hands of whoever made the pack.
//! That gains them nothing their pack did not have, because all that comes
//! back is held to the rules a pack is held to: where a file may land, how
//! much there may be of it all, where it may have things downloaded from. Two
//! things keep it so. What is in a pack is asked once and remembered, so what
//! was checked is what is then used. And a file is asked for by its place in
//! that list: it never comes with a name of its own, and never lands anywhere
//! before Geode has put it there.

use std::io::{BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use std::sync::{mpsc, Arc, Mutex};
use std::time::{Duration, Instant, SystemTime};

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::net::Progress;
use crate::share::manifest::Manifest;

use super::modpack::{self, PackKind};

/// The first argument of the process that opens a pack.
const MODE: &str = "read-pack";

/// What Geode wants of a pack: all it says, as JSON.
#[derive(Debug, Serialize, Deserialize)]
enum Ask {
    /// What is in it. The answer is one file, a [`Contents`] in JSON.
    Contents,
    /// These files, by their place in [`Contents::names`] and in that order.
    Files(Vec<usize>),
}

/// What a pack says it is, and the name of every file in it.
#[derive(Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Contents {
    pack: std::result::Result<PackKind, String>,
    manifest: std::result::Result<Option<Manifest>, String>,
    pub names: Vec<String>,
}

impl Contents {
    pub(super) fn pack(&self) -> Result<PackKind> {
        self.pack.clone().map_err(|why| refused(&why))
    }

    /// The Geode half, when it has one.
    pub fn manifest(&self) -> Result<Option<Manifest>> {
        self.manifest.clone().map_err(|why| refused(&why))
    }
}

/// Why a pack was refused, as the process that opened it put it, and no more of
/// that than a sentence.
fn refused(why: &str) -> Error {
    let why = crate::share::join::one_line_of(why);
    Error::msg(why.unwrap_or_else(|| "this pack could not be read".into()))
}

/// The most a [`Contents`] may be: its index, its Geode half and its list of
/// files, as much as [`modpack`] reads of each.
const LONGEST_CONTENTS: u64 = 32 * 1024 * 1024;

/// The most bytes of a file that are passed on at once. Each lot has its length
/// in front of it, and none at all is the end of a file.
const PIECE: usize = 64 * 1024;

/// In place of a length: what follows is why there is no more to come.
const REFUSED: u32 = u32::MAX;

/// Pieces that may be waiting for Geode to write them down.
const AHEAD: usize = 16;

/// How long the process may say nothing while Geode waits for it. Passing over
/// ten thousand files it was not asked for takes an old hard drive a minute.
const PATIENCE: Duration = Duration::from_secs(120);

/// How long it may before Cancel stops it in the middle of a file. An import
/// looks between files, so that one the player already had is not left half
/// written over.
const STALLED: Duration = Duration::from_secs(1);

// ---------------------------------------------------------------------------
// The process
// ---------------------------------------------------------------------------

/// Open the pack Geode started this process for, and do nothing else, if that
/// is what it was started for. Both of Geode's programs ask before they do
/// anything at all.
pub fn run_if_asked() {
    let mut args = std::env::args_os().skip(1);
    if !args.next().is_some_and(|mode| mode == MODE) {
        return;
    }
    let archive = PathBuf::from(args.next().unwrap_or_default());
    let told = read(&archive, std::io::stdin(), std::io::stdout());
    std::process::exit(i32::from(told.is_err()));
}

/// Answer the one thing Geode asks. An error is Geode no longer listening.
fn read(archive: &Path, from: impl Read, to: impl Write) -> std::io::Result<()> {
    let mut to = BufWriter::with_capacity(2 * PIECE, to);
    let ask = serde_json::from_reader(from)?;
    if let Err(why) = answer(archive, ask, &mut to) {
        to.write_all(&REFUSED.to_le_bytes())?;
        to.write_all(why.to_string().as_bytes())?;
    }
    to.flush()
}

fn answer(archive: &Path, ask: Ask, to: &mut impl Write) -> Result<()> {
    let mut zip = modpack::open_pack(archive)?;
    match ask {
        Ask::Contents => {
            let contents = Contents {
                pack: modpack::pack_in(&mut zip, archive).map_err(|e| e.to_string()),
                manifest: crate::share::pack::manifest_in(&mut zip).map_err(|e| e.to_string()),
                names: zip.file_names().map(|name| Ok(name?.into_owned())).collect::<Result<_>>()?,
            };
            pass_on(&serde_json::to_vec(&contents)?[..], to)?;
        }
        Ask::Files(wanted) => {
            let mut wanted = wanted.into_iter().peekable();
            for nth in 0..zip.len() {
                // Each is opened, wanted or not: a pack with something in it
                // that cannot be is refused. One in a compression Geode does
                // not have opens, and is refused when it is wanted and read.
                let file = zip.by_index(nth)?;
                if wanted.next_if_eq(&nth).is_some() {
                    pass_on(file, to)?;
                }
            }
        }
    }
    // One more end, which says that nothing went wrong after the last file.
    Ok(to.write_all(&0u32.to_le_bytes())?)
}

fn pass_on(mut file: impl Read, to: &mut impl Write) -> Result<()> {
    let mut piece = vec![0; PIECE];
    loop {
        let read = file.read(&mut piece)?;
        to.write_all(&(read as u32).to_le_bytes())?;
        if read == 0 {
            return Ok(());
        }
        to.write_all(&piece[..read])?;
    }
}

// ---------------------------------------------------------------------------
// Geode's side
// ---------------------------------------------------------------------------

/// What is in a pack.
///
/// Asked of the process once for as long as the file stays as it is, and not
/// only to save time: an import checks where a pack downloads from and then
/// downloads, and a process that somebody has taken over could answer the two
/// differently.
///
/// Blocking, like everything on this side.
pub(crate) fn contents(archive: &Path) -> Result<Arc<Contents>> {
    let file = std::fs::File::open(archive)?.metadata()?;
    let stamp = (file.len(), file.modified()?);
    let known = KNOWN.lock().unwrap_or_else(|p| p.into_inner());
    if let Some((.., contents)) =
        known.iter().find(|(path, at, _)| path == archive && *at == stamp)
    {
        return Ok(contents.clone());
    }
    drop(known);

    let mut process = Reading::start(archive, Ask::Contents, &Progress::silent(MODE))?;
    let mut said = Vec::new();
    process.whole(LONGEST_CONTENTS, &mut said)?;
    process.finish()?;
    let contents = serde_json::from_slice(&said).map_err(|_| process.failed(GARBLED))?;
    Ok(remember(archive, stamp, contents))
}

/// A pack that was asked about: how long and how new the file was, and what is
/// in it.
type Known = (PathBuf, (u64, SystemTime), Arc<Contents>);

/// The last few of them, which is more than anybody has open at once.
static KNOWN: Mutex<Vec<Known>> = Mutex::new(Vec::new());

fn remember(archive: &Path, stamp: (u64, SystemTime), contents: Contents) -> Arc<Contents> {
    let contents = Arc::new(contents);
    let mut known = KNOWN.lock().unwrap_or_else(|p| p.into_inner());
    known.retain(|(path, ..)| path != archive);
    if known.len() == 8 {
        known.remove(0);
    }
    known.push((archive.to_path_buf(), stamp, contents.clone()));
    contents
}

/// The files in a pack at these places in [`Contents::names`], which have to go
/// up. [`Reading::copy`] is one of them each time, in that order.
pub(crate) fn files(archive: &Path, wanted: Vec<usize>, progress: &Progress) -> Result<Reading> {
    Reading::start(archive, Ask::Files(wanted), progress)
}

/// How it can go wrong other than by the pack being refused, to go between
/// "The part of Geode that opens packs" and "this one".
const STOPPED: &str = "stopped before it was done with";
const SILENT: &str = "went quiet, and was ended, before it was done with";
const GARBLED: &str = "gave an answer that made no sense about";

/// A process passing a pack's files on. Dropping it ends the process, which has
/// nothing anywhere to clean up.
pub(crate) struct Reading {
    pieces: mpsc::Receiver<std::io::Result<Piece>>,
    process: Process,
    progress: Progress,
    patience: Duration,
}

enum Piece {
    Bytes(Vec<u8>),
    End,
    Refused(String),
}

impl Reading {
    fn start(archive: &Path, ask: Ask, progress: &Progress) -> Result<Self> {
        let (to, from, process) = launch(archive)?;
        Ok(Self::of(process, ask, to, from, progress))
    }

    fn of(
        process: Process,
        ask: Ask,
        mut to: impl Write + Send + 'static,
        from: impl Read + Send + 'static,
        progress: &Progress,
    ) -> Self {
        let (out, pieces) = mpsc::sync_channel(AHEAD);
        // On a thread, because reading and writing a pipe can each take for
        // ever, and somebody may press Cancel. It ends when the process does.
        std::thread::spawn(move || {
            let asked = serde_json::to_vec(&ask).map_err(Into::into);
            if asked.and_then(|ask| to.write_all(&ask)).is_err() {
                return;
            }
            drop(to);
            let mut from = BufReader::with_capacity(PIECE, from);
            while out.send(next_piece(&mut from)).is_ok() {}
        });
        Self { pieces, process, progress: progress.clone(), patience: PATIENCE }
    }

    /// Write the next file to `to`, and say how long it is. One longer than
    /// `most` is given up on, with no more than that written.
    pub fn copy(&mut self, most: u64, to: &mut impl Write) -> Result<u64> {
        let mut copied = 0;
        while let Some(bytes) = self.next()? {
            copied += bytes.len() as u64;
            if copied > most {
                break;
            }
            to.write_all(&bytes)?;
        }
        Ok(copied)
    }

    /// The same for one that cannot be longer than `most`.
    pub fn whole(&mut self, most: u64, to: &mut impl Write) -> Result<()> {
        if self.copy(most, to)? > most {
            return Err(self.failed(GARBLED));
        }
        Ok(())
    }

    /// After the last file: whether the rest of the pack was in order.
    pub fn finish(&mut self) -> Result<()> {
        match self.next()? {
            None => Ok(()),
            Some(_) => Err(self.failed(GARBLED)),
        }
    }

    /// More of this file, or `None` at its end.
    fn next(&mut self) -> Result<Option<Vec<u8>>> {
        let waiting = Instant::now();
        loop {
            return match self.pieces.recv_timeout(STALLED.min(self.patience)) {
                Ok(Ok(Piece::Bytes(bytes))) => Ok(Some(bytes)),
                Ok(Ok(Piece::End)) => Ok(None),
                Ok(Ok(Piece::Refused(why))) => Err(refused(&why)),
                Ok(Err(e)) if e.kind() == std::io::ErrorKind::InvalidData => {
                    Err(self.failed(GARBLED))
                }
                Ok(Err(_)) | Err(mpsc::RecvTimeoutError::Disconnected) => Err(self.failed(STOPPED)),
                Err(mpsc::RecvTimeoutError::Timeout) => {
                    self.progress.check_cancelled()?;
                    if waiting.elapsed() < self.patience {
                        continue;
                    }
                    Err(self.failed(SILENT))
                }
            };
        }
    }

    /// End the process, and say `how` it went wrong. What it had to say about
    /// it is for the log: those may be the words of whoever made the pack.
    fn failed(&mut self, how: &str) -> Error {
        let said = self.process.last_words();
        crate::ownlog::say(format!("The part of Geode that opens packs {how} one. {said}"));
        Error::msg(format!(
            "The part of Geode that opens packs {how} this one. Try again, and if it happens \
             twice, ask whoever the pack is from for another copy."
        ))
    }
}

fn next_piece(from: &mut impl Read) -> std::io::Result<Piece> {
    let mut length = [0; 4];
    from.read_exact(&mut length)?;
    match u32::from_le_bytes(length) {
        0 => Ok(Piece::End),
        REFUSED => {
            let mut why = Vec::new();
            from.take(PIECE as u64).read_to_end(&mut why)?;
            Ok(Piece::Refused(String::from_utf8_lossy(&why).into_owned()))
        }
        length if length as usize <= PIECE => {
            let mut bytes = vec![0; length as usize];
            from.read_exact(&mut bytes)?;
            Ok(Piece::Bytes(bytes))
        }
        _ => Err(std::io::ErrorKind::InvalidData.into()),
    }
}

#[cfg(not(test))]
struct Process {
    child: std::process::Child,
    /// What it reads instead of a pack that it could not be given.
    copy: Option<PathBuf>,
}

/// Start this program again to open `archive`, sandboxed where that can be
/// done.
///
/// By the thread that goes on to read what it says, because Linux ends it
/// along with the thread that started it.
#[cfg(not(test))]
fn launch(archive: &Path) -> Result<(std::process::ChildStdin, std::process::ChildStdout, Process)> {
    use std::process::Stdio;

    // Nothing in a sandbox is in the folder Geode was started from.
    let mut archive = std::env::current_dir().unwrap_or_default().join(archive);
    let copy = (!crate::sandbox::could_read(&archive)).then(|| {
        std::env::temp_dir().join(format!("geode-pack-{}.zip", uuid::Uuid::new_v4()))
    });
    if let Some(copy) = &copy {
        std::fs::copy(&archive, copy)?;
        archive = copy.clone();
    }
    let archive = &archive;
    // On a thread of its own, because finding out whether this computer can
    // sandbox takes tokio, which may be running this very thread.
    let again = std::thread::scope(|scope| {
        let trying = scope.spawn(|| {
            let tokio = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
            let reach = crate::sandbox::Reach::default().read(archive);
            tokio.block_on(crate::share::answers::again(reach))
        });
        trying.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    });
    let (command, unsandboxed) = again?;
    if let Some(why) = unsandboxed {
        static SAID: std::sync::Once = std::sync::Once::new();
        SAID.call_once(|| {
            crate::ownlog::say(format!("Packs are opened here without a sandbox. {why}"));
        });
    }
    let mut child = command
        .into_std()
        .arg(MODE)
        .arg(archive)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()?;
    let (to, from) = (child.stdin.take(), child.stdout.take());
    let process = Process { child, copy };
    let gone = || Error::msg("the part of Geode that opens packs was started without its pipes");
    Ok((to.ok_or_else(gone)?, from.ok_or_else(gone)?, process))
}

#[cfg(not(test))]
impl Process {
    /// End it, and give the beginning of what it wrote to standard error.
    fn last_words(&mut self) -> String {
        let _ = self.child.kill();
        let mut said = Vec::new();
        if let Some(stderr) = self.child.stderr.take() {
            let _ = stderr.take(500).read_to_end(&mut said);
        }
        String::from_utf8_lossy(&said).trim().to_string()
    }
}

#[cfg(not(test))]
impl Drop for Process {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
        if let Some(copy) = &self.copy {
            let _ = std::fs::remove_file(copy);
        }
    }
}

/// The same work on a thread, for the tests in this crate: they are not a
/// program that can be started again. `tests/pack_reader.rs` is where the real
/// process is.
#[cfg(test)]
fn launch(archive: &Path) -> Result<(std::io::PipeWriter, std::io::PipeReader, Process)> {
    let (theirs_in, to) = std::io::pipe()?;
    let (from, theirs_out) = std::io::pipe()?;
    let archive = archive.to_path_buf();
    std::thread::spawn(move || read(&archive, theirs_in, theirs_out));
    Ok((to, from, Process))
}

#[cfg(test)]
struct Process;

#[cfg(test)]
impl Process {
    fn last_words(&mut self) -> String {
        "It is a thread in a test.".into()
    }
}

#[cfg(test)]
mod tests {
    use std::sync::atomic::Ordering;

    use super::super::{modpack::Overrides, Instance};
    use super::*;
    use crate::meta::Loader;
    use crate::paths::Scratch;

    /// Geode's side of a process that said `bytes` and closed the pipe.
    fn having_said(bytes: Vec<u8>) -> Reading {
        let progress = Progress::silent("test");
        Reading::of(Process, Ask::Contents, std::io::sink(), std::io::Cursor::new(bytes), &progress)
    }

    fn piece(bytes: &[u8]) -> Vec<u8> {
        [&(bytes.len() as u32).to_le_bytes()[..], bytes].concat()
    }

    fn whole(mut from: Reading, most: u64) -> Result<Vec<u8>> {
        let mut out = Vec::new();
        from.whole(most, &mut out)?;
        from.finish()?;
        Ok(out)
    }

    #[test]
    fn an_answer_that_makes_no_sense_is_refused_and_never_kept_reading() {
        let end = piece(b"");
        let said = |parts: &[&[u8]]| having_said(parts.concat());
        let hello = piece(b"hello");
        assert_eq!(whole(said(&[&hello, &end, &end]), 5).unwrap(), b"hello");

        for (what, from) in [
            ("a file longer than it may be", said(&[&hello, &hello, &end, &end])),
            ("something after the last file", said(&[&hello, &end, &hello, &end])),
            ("a piece longer than any", said(&[&(PIECE as u32 + 1).to_le_bytes(), &[0; PIECE + 1]])),
        ] {
            let why = whole(from, 5).expect_err(what).to_string();
            assert!(why.contains("made no sense about this one. Try again"), "{what}: {why}");
        }
        for (what, from) in [
            ("nothing", said(&[])),
            ("half a piece", said(&[&hello[..6]])),
            ("a file and no end", said(&[&hello, &end])),
        ] {
            let why = whole(from, 5).expect_err(what).to_string();
            assert!(why.contains("stopped before it was done with this one"), "{what}: {why}");
        }

        // What it gives as a reason ends up on screen, so it is one line.
        let why = format!("no\n{}", "x".repeat(PIECE));
        let from = said(&[&hello, &REFUSED.to_le_bytes(), why.as_bytes()]);
        assert_eq!(whole(from, 5).unwrap_err().to_string(), "no");
    }

    #[test]
    fn a_process_that_says_nothing_is_given_up_on_and_cancel_does_not_wait_for_that() {
        let quiet = || {
            let (from, theirs) = std::io::pipe().unwrap();
            let progress = Progress::silent("test");
            (Reading::of(Process, Ask::Contents, std::io::sink(), from, &progress), progress, theirs)
        };
        let (mut from, _, _open) = quiet();
        from.patience = Duration::from_millis(50);
        let why = whole(from, 5).unwrap_err().to_string();
        assert!(why.contains("went quiet, and was ended, before"), "{why}");

        let (from, progress, _open) = quiet();
        progress.cancel_flag().store(true, Ordering::Relaxed);
        assert!(matches!(whole(from, 5), Err(Error::Cancelled)));
    }

    /// A pack of `files` files whose process answers, for what is in it, that
    /// it is `pack` and that they are called `names`.
    async fn import_answered(
        home: &Scratch,
        pack: PackKind,
        names: &[&str],
    ) -> (Result<super::super::modpack::Imported>, Instance) {
        let archive = home.paths.root.join("pack.zip");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&archive).unwrap());
        for nth in 0..names.len() {
            zip.start_file(nth.to_string(), zip::write::SimpleFileOptions::default()).unwrap();
            zip.write_all(format!("file {nth}").as_bytes()).unwrap();
        }
        zip.finish().unwrap();
        let file = std::fs::metadata(&archive).unwrap();
        let names = names.iter().map(|name| name.to_string()).collect();
        let answer = Contents { pack: Ok(pack), manifest: Ok(None), names };
        remember(&archive, (file.len(), file.modified().unwrap()), answer);

        let mut instance =
            Instance::new("P".into(), "1.21.1".into(), Loader::Vanilla, String::new());
        let done = modpack::import_into_at(
            &crate::net::client(),
            "http://127.0.0.1:9",
            "http://127.0.0.1:9",
            &home.paths,
            &mut instance,
            &archive,
            None,
            &Overrides::replace(),
            &Progress::silent("test"),
        )
        .await;
        (done, instance)
    }

    fn everything_in(folder: &Path) -> Vec<PathBuf> {
        let inside = std::fs::read_dir(folder).into_iter().flatten().flatten();
        inside
            .flat_map(|entry| match entry.path() {
                path if path.is_dir() => everything_in(&path),
                path => vec![path],
            })
            .collect()
    }

    /// The process that opens packs is taken to be in the hands of whoever made
    /// the pack, so its answer gets nothing past Geode that a pack would not.
    #[tokio::test]
    async fn an_answer_is_held_to_the_rules_a_pack_is_held_to() {
        let home = Scratch::new("pack-reader-answer");
        std::fs::create_dir_all(&home.paths.root).unwrap();
        let prism: super::super::prism::PrismInstance = serde_json::from_value(serde_json::json!({
            "name": "P", "notes": "kept", "mc_version": "1.21.1", "loader": "vanilla",
            "loader_version": "", "prefix": "", "game_dir": "minecraft", "file_count": 1,
            "play_seconds": null, "last_played": null,
            // None of which any pack can ask for.
            "overrides": {
                "javaPath": "/tmp/java", "preLaunchCommand": "a", "postExitCommand": "b",
                "allowUnsandboxed": true, "allowLog4shell": true, "allowMicrophone": true,
            },
        }))
        .unwrap();
        let (done, instance) = import_answered(
            &home,
            PackKind::Prism(Box::new(prism)),
            &[
                "minecraft/../../../out.txt",
                "minecraft//tmp/geode-pack-reader-out.txt",
                "minecraft/config\\..\\..\\..\\out.txt",
                "../out.txt",
                "/out.txt",
                "minecraft/config/in.txt",
            ],
        )
        .await;
        done.unwrap();

        let game = home.paths.game_dir(&instance.id);
        let landed = everything_in(&home.paths.root);
        assert_eq!(landed.len(), 2, "more than the pack and one file: {landed:?}");
        assert!(!Path::new("/tmp/geode-pack-reader-out.txt").exists());
        // The one name that was all right has the bytes that were in its place.
        assert_eq!(std::fs::read_to_string(game.join("config/in.txt")).unwrap(), "file 5");

        assert_eq!(instance.notes, "kept");
        let asked = instance.overrides;
        assert_eq!((asked.java_path, asked.pre_launch_command, asked.post_exit_command), (None, None, None));
        assert_eq!((asked.allow_unsandboxed, asked.allow_log4shell), (None, None));
        assert_eq!(asked.allow_microphone, None);
    }
}
