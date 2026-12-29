//! Geode's own log: what went wrong when there was no game to have a log.
//!
//! Not [`crate::logs`], which shows the ones Minecraft writes. Those begin
//! when a JVM does. A Java download that failed, a version list that would not
//! fetch, a panic, a `geode://` link turned away: all of that happens with no
//! JVM anywhere, and an app started from a desktop entry has nobody reading
//! its stderr. So it goes in `logs/geode.log`, in the app and in `geoded`
//! alike.
//!
//! **Failures come from where an error is handed over, not from where it was
//! made.** [`crate::error::Error`]'s `Serialize` is how one reaches the window,
//! `refused` in `daemon/api.rs` is how one reaches whoever called the host,
//! and [`crate::net::Progress::fail`] is how a job ends when nobody is waiting
//! for it. A command never logs, so none can forget to. One failure often
//! passes two of those, which is why the same words are written once. Work done
//! in the background with no job and nobody asking passes none of them, and has
//! to call [`failed`] itself. So does a crash in the window, which has a command
//! of its own that comes to [`from_window`].
//!
//! **No secret is written here.** The first defence is that no caller passes
//! one. The second is [`scrub`], which every line goes through on its way to
//! the file: this is a file people will be asked to attach to a bug report in
//! public, so it cannot rest on every message in the app being careful.

use std::fmt::Display;
use std::io::Write;
use std::path::PathBuf;
use std::sync::{Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

use crate::paths::Paths;
use crate::share::code::Code;

/// The log is moved aside once it would pass this, and one old one is kept, so
/// the two together are never more than twice it. A failure is a line of a
/// hundred bytes or two, so this is thousands of them.
const MAX_BYTES: u64 = 512 * 1024;

/// The most of one message that is kept. An error can carry somebody else's
/// text, and one of those must not be the whole file.
const MAX_LINE: usize = 2000;

/// How long the same words are not written again for.
///
/// Counted from the last time they came up, so a screen that asks again every
/// few seconds while the network is down is one line and not nine hundred.
const SAID_RECENTLY: Duration = Duration::from_secs(60);

/// How many failures of the window are written in that time. One is usually all
/// there is, and a screen that keeps throwing says the same thing each time.
const WINDOW_LINES: usize = 5;

static LOG: OnceLock<Log> = OnceLock::new();

struct Log {
    /// `geode` or `geoded`: what a line on stderr is introduced as.
    name: &'static str,
    file: PathBuf,
    old: PathBuf,
    /// What has been written lately, and when it last came up. Held while
    /// writing too, so two threads cannot both move the file aside.
    recent: Mutex<Vec<Said>>,
    /// When the window was last written about. See [`Log::window_failed`].
    window: Mutex<Vec<Instant>>,
}

struct Said {
    job: Option<String>,
    words: String,
    at: Instant,
}

/// Open the log, and have a panic written to it.
///
/// The hook matters more than it looks: a release build aborts on a panic, so
/// without a line here the window is simply gone and nothing says why. Called
/// before anything that could panic, and it writes nothing itself — see
/// [`running`].
pub fn start(paths: &Paths, name: &'static str) {
    if LOG.set(Log::new(paths, name)).is_err() {
        return;
    }
    // Here as well as in `Paths::ensure_all`, which has not run yet and is one
    // of the things that can fail.
    let _ = std::fs::create_dir_all(paths.logs());

    let before = std::panic::take_hook();
    std::panic::set_hook(Box::new(move |info| {
        let thread = std::thread::current();
        record(format_args!(
            "thread '{}' {info}",
            thread.name().unwrap_or("unnamed")
        ));
        // The one that was already there prints it to stderr.
        before(info);
    }));
}

/// Say that this copy is up, and which it is.
///
/// Apart from [`start`] because a second Geode, run by the OS to open a link,
/// gets as far as that and then hands over to the first. That is not a start.
pub fn running() {
    record(format_args!(
        "started: version {}, {} {}",
        env!("CARGO_PKG_VERSION"),
        std::env::consts::OS,
        std::env::consts::ARCH
    ));
}

/// Something worth knowing, on stderr and in the log.
///
/// Stderr as well because `docker logs` reads a host's, and whoever is working
/// on the app reads its.
pub fn say(line: impl Display) {
    let line = scrub(&line.to_string());
    let name = LOG.get().map_or("geode", |log| log.name);
    // Not `eprintln!`, which panics when stderr has been closed.
    let _ = writeln!(std::io::stderr(), "{name}: {line}");
    record(line);
}

/// Something worth knowing, in the log alone: for what already has a way of
/// reaching whoever is watching.
pub fn record(line: impl Display) {
    let line = line.to_string();
    #[cfg(test)]
    HEARD.with_borrow_mut(|heard| heard.push(line.clone()));
    if let Some(log) = LOG.get() {
        log.write(&line, None, &line, Instant::now());
    }
}

/// A failure, as it is handed to whoever was waiting for the work.
///
/// `job` is the id its progress was reported under, `launch:survival`, for the
/// failures that have one.
pub fn failed(job: Option<&str>, why: &str) {
    #[cfg(test)]
    HEARD.with_borrow_mut(|heard| heard.push(failure(job, why)));
    if let Some(log) = LOG.get() {
        log.failed(job, why, Instant::now());
    }
}

/// Something that went wrong in the window, in the words of whatever was thrown.
///
/// The one caller whose text nothing in this crate had a hand in. An error
/// thrown while drawing a pack can quote the pack, and a screen that throws
/// each time it is drawn never stops: so it is one line, with a limit on how
/// long and on how many.
pub fn from_window(said: &str) {
    if let Some(log) = LOG.get() {
        log.window_failed(said, Instant::now());
    }
}

fn failure(job: Option<&str>, why: &str) -> String {
    match job {
        Some(job) => format!("{job} failed: {why}"),
        None => format!("failed: {why}"),
    }
}

// What this thread has sent to the log, for the tests of the places that have
// to send it. The log itself is one to a process and only one test can say
// where that is.
#[cfg(test)]
thread_local! {
    static HEARD: std::cell::RefCell<Vec<String>> = const { std::cell::RefCell::new(Vec::new()) };
}

/// Everything heard on this thread since it was last asked.
#[cfg(test)]
pub(crate) fn heard() -> Vec<String> {
    HEARD.take()
}

impl Log {
    fn new(paths: &Paths, name: &'static str) -> Self {
        Self {
            name,
            file: paths.log_file(),
            old: paths.old_log_file(),
            recent: Mutex::new(Vec::new()),
            window: Mutex::new(Vec::new()),
        }
    }

    fn failed(&self, job: Option<&str>, why: &str, now: Instant) {
        // Somebody pressed Cancel. Nothing failed. The same two shapes the
        // window goes by, bare and with `.ctx` in front: see `wasCancelled` in
        // `store.ts`, and why a sentence written about it is not one of them.
        if why == "cancelled" || why.ends_with(": cancelled") {
            return;
        }
        self.write(&failure(job, why), job, why, now);
    }

    fn window_failed(&self, said: &str, now: Instant) {
        let mut lately = self.window.lock().unwrap_or_else(PoisonError::into_inner);
        lately.retain(|at| now.duration_since(*at) < SAID_RECENTLY);
        if lately.len() == WINDOW_LINES {
            return;
        }
        // Told apart by its own words, as a failure is: an error a command
        // handed over and nothing caught comes back here a moment later.
        let said = one_line(said);
        if !self.write(&format!("the window failed: {said}"), None, &said, now) {
            return;
        }
        lately.push(now);
        if lately.len() == WINDOW_LINES {
            let rest = "the window keeps failing, and the rest of this minute is not written";
            self.write(rest, None, rest, now);
        }
    }

    /// Add `line`, unless `words` have been written in the last minute. Whether
    /// it was.
    ///
    /// The two differ only for a failure, which is told apart by its reason: a
    /// job reports it under its own name and the command it ran for hands the
    /// same reason to the window, with no name on it, a moment later. Another
    /// job is another failure, whatever its reason: a full disk stops every
    /// backup that is due, and naming one says the rest were taken.
    ///
    /// Nothing is said when this fails. The disk being full or the folder being
    /// gone is already somebody's error, and there is nowhere else to put it.
    fn write(&self, line: &str, job: Option<&str>, words: &str, now: Instant) -> bool {
        let mut recent = self.recent.lock().unwrap_or_else(PoisonError::into_inner);
        recent.retain(|said| now.duration_since(said.at) < SAID_RECENTLY);
        if let Some(said) = recent
            .iter_mut()
            .find(|said| said.words == words && (job.is_none() || said.job.as_deref() == job))
        {
            said.at = now;
            return false;
        }
        recent.push(Said {
            job: job.map(str::to_string),
            words: words.to_string(),
            at: now,
        });

        // Scrubbed before it is cut short, or a secret across the cut would
        // lose the shape it is known by.
        let mut text = scrub(line);
        if text.len() > MAX_LINE {
            let end = (0..=MAX_LINE).rev().find(|i| text.is_char_boundary(*i));
            text.truncate(end.unwrap_or(0));
            text.push('…');
        }
        // Indented, so that a line of somebody else's text cannot pass for a
        // line of this log.
        let entry = format!(
            "{} {}\n",
            chrono::Local::now().format("%Y-%m-%d %H:%M:%S %:z"),
            text.trim_end().replace('\n', "\n    ")
        );

        let size = std::fs::metadata(&self.file).map_or(0, |m| m.len());
        if size + entry.len() as u64 > MAX_BYTES {
            let _ = std::fs::rename(&self.file, &self.old);
        }
        // Opened for each line rather than held open: there are few of them,
        // and Windows will not move a file aside that somebody has open.
        let _ = std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.file)
            .and_then(|mut file| file.write_all(entry.as_bytes()));
        true
    }
}

/// `text` as one line of at most [`MAX_LINE`], for what comes from outside.
///
/// Cut short between two words and never inside one, because half a secret no
/// longer has the shape [`scrub`] knows it by.
fn one_line(text: &str) -> String {
    let mut line = String::new();
    let words = text.split(|c: char| c.is_whitespace() || c.is_control());
    for word in words.filter(|word| !word.is_empty()) {
        if line.len() + word.len() >= MAX_LINE {
            line.push_str(" …");
            break;
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.push_str(word);
    }
    line
}

/// What stands where something was taken out.
const CUT: &str = "…";

/// Take out of `text` everything that opens something.
///
/// By shape rather than against a list of the secrets this copy holds, because
/// such a list is one more thing to keep up to date and the day it is not is
/// the day one gets out. Each rule is for something this app really handles:
///
/// - a `geode://` link, whole. A join link carries a server's password;
/// - the query, fragment and user part of any other address, since a file
///   somebody shared is often a signed one;
/// - a share code, as it is shown or bare;
/// - the word after `Bearer`, or after something called a password, token or
///   secret and a `:` or `=`, however the two are spaced or quoted;
/// - a long run of random-looking characters: a Microsoft or Minecraft token,
///   the CurseForge key. Hexadecimal keeps its first eight, which is no use to
///   anybody holding it and is what a checksum that did not match is told
///   apart by.
///
/// What that leaves is a secret with no shape and nothing beside it to say what
/// it is. Nothing here can know one of those, and it is why no caller may pass
/// one.
fn scrub(text: &str) -> String {
    const BETWEEN: &[char] = &[
        ' ', '\t', '\r', '\n', '"', '\'', '`', '(', ')', '[', ']', '{', '}', '<', '>', ',', ';',
    ];
    let mut out = String::with_capacity(text.len());
    // Whether the last word was the name of a secret, and whether the next one
    // is the secret.
    let mut named = false;
    let mut secret = false;
    for piece in text.split_inclusive(BETWEEN) {
        let word = piece.trim_end_matches(BETWEEN);
        // Nothing, or the backslash of a quote that was escaped.
        if word.trim_end_matches('\\').is_empty() {
            out.push_str(piece);
            continue;
        }
        if secret {
            out.push_str(CUT);
        } else {
            out.push_str(&scrub_word(word));
        }
        // The mark is on the end of the name in `password: x`, and a word of
        // its own in `password = x` and `"password": "x"`.
        let name = word.trim_end_matches([':', '=', '\\']);
        if !name.is_empty() {
            named = ends_in(name, SECRETS);
        }
        let marked = word[name.len()..].contains([':', '=']);
        secret = (named && marked) || word.eq_ignore_ascii_case("bearer");
        out.push_str(&piece[word.len()..]);
    }
    out
}

/// What a secret is called, at the end of `rcon.password` and `accessToken`
/// alike.
const SECRETS: &[&str] = &["password", "token", "secret"];

/// What one is called in the query of an address. Only there, joined on by an
/// `=`: in a sentence it is an `exit code: 1`, which is worth having.
const SECRETS_IN_A_QUERY: &[&str] = &["code", "key"];

fn ends_in(name: &str, any: &[&str]) -> bool {
    any.iter().any(|end| {
        let at = name.len().checked_sub(end.len());
        at.is_some_and(|at| name.as_bytes()[at..].eq_ignore_ascii_case(end.as_bytes()))
    })
}

fn scrub_word(word: &str) -> String {
    let Some((scheme, rest)) = word.split_once("://") else {
        let parts: Vec<String> = word.split('&').map(scrub_part).collect();
        return parts.join("&");
    };
    if rest.is_empty() {
        return word.to_string();
    }
    if scheme.to_ascii_lowercase().ends_with(crate::share::link::SCHEME) {
        return format!("{scheme}://{CUT}");
    }

    let shown = &rest[..rest.find(['?', '#']).unwrap_or(rest.len())];
    let query = match rest[shown.len()..].chars().next() {
        Some(mark) => format!("{mark}{CUT}"),
        None => String::new(),
    };
    // Up to the last `@` rather than the last one before a slash: a password
    // written in without being escaped can have a slash of its own.
    let (user, place) = match shown.rsplit_once('@') {
        Some((_, place)) => (format!("{CUT}@"), place),
        None => (String::new(), shown),
    };
    format!("{scheme}://{user}{}{query}", scrub_path(place))
}

/// A word that is not an address, or one `name=value` out of a query.
fn scrub_part(part: &str) -> String {
    let value = part.match_indices([':', '=']).find_map(|(at, mark)| {
        let name = &part[..at];
        let secret =
            ends_in(name, SECRETS) || (mark == "=" && ends_in(name, SECRETS_IN_A_QUERY));
        secret.then_some(at + 1)
    });
    if let Some(value) = value.filter(|at| *at < part.len()) {
        return format!("{}{CUT}", &part[..value]);
    }
    // `steve:hunter2@box.example:9090`, an address typed without its scheme.
    // Forge names a file `group:artifact:version@zip`, and that is not one.
    if let Some((user, place)) = part.rsplit_once('@') {
        let colons = user.matches(':').count();
        if colons == 1 || (colons > 1 && place.contains(['.', ':'])) {
            return format!("{CUT}@{}", scrub_path(place));
        }
    }
    // Base64 has slashes in it and so does a path. A path says where it starts,
    // and only then is one folder in it judged apart from the next.
    if part.starts_with('/') || part.contains(":\\") {
        scrub_path(part)
    } else {
        scrub_segment(part)
    }
}

fn scrub_path(path: &str) -> String {
    path.split_inclusive(['/', '\\'])
        .map(|piece| {
            let name = piece.trim_end_matches(['/', '\\']);
            format!("{}{}", scrub_segment(name), &piece[name.len()..])
        })
        .collect()
}

fn scrub_segment(segment: &str) -> String {
    let random = |run: &str| {
        run.len() >= 20
            && run.contains(|c: char| c.is_ascii_uppercase())
            && run.contains(|c: char| c.is_ascii_lowercase())
            && run.contains(|c: char| c.is_ascii_digit())
    };
    let hex = |run: &str| run.len() >= 32 && run.bytes().all(|b| b.is_ascii_hexdigit());
    // All of it goes, not the run alone: what is on either side of a dot in a
    // token is the rest of the token.
    if segment
        .split(|c: char| !c.is_ascii_alphanumeric())
        .any(|run| random(run) && !hex(run))
    {
        return CUT.to_string();
    }

    let shown = each_run(segment, |c| c.is_ascii_alphanumeric() || c == '-', without_code);
    each_run(&shown, |c| c.is_ascii_alphanumeric(), |run| {
        hex(run).then(|| format!("{}{CUT}", &run[..8]))
    })
}

/// `run` with the share code in it taken out, or nothing when it has none.
///
/// Looked for in the pieces between hyphens, because that is how one is shown
/// and because a name can be joined to one the same way.
fn without_code(run: &str) -> Option<String> {
    let mut pieces: Vec<&str> = run.split('-').collect();
    // `GEODE-XXXXX-XXXXX`, then `XXXXX-XXXXX`, then `XXXXXXXXXX`.
    let (at, long) = [3, 2, 1].into_iter().find_map(|long| {
        let at = pieces.windows(long).position(|some| is_code(&some.join("-")))?;
        Some((at, long))
    })?;
    pieces.splice(at..at + long, [CUT]);
    Some(pieces.join("-"))
}

/// Whether this is a share code: as somebody might have typed one with its
/// `GEODE-` in front, or bare and exactly as Geode writes one.
///
/// Bare, it has to be exact. The parser reads lower case, and an O as a 0,
/// which makes a code of `fabric1211` and of `CONNECTION`. And bare it needs a
/// letter in it: one code in a hundred thousand has none, and every number of
/// ten digits has none either, such as the -1073741819 that is how Java
/// crashing on Windows exits.
fn is_code(run: &str) -> bool {
    let Some(code) = Code::parse(run) else {
        return false;
    };
    let marked = run.len() >= 15 && run.to_ascii_lowercase().starts_with("geode");
    let exact = run.replace('-', "") == code.raw();
    marked || (exact && run.contains(|c: char| c.is_ascii_alphabetic()))
}

/// `text` with each longest run of `part_of` characters replaced by whatever
/// `with` gives for it, or left alone when that is nothing.
fn each_run(
    text: &str,
    part_of: impl Fn(char) -> bool,
    with: impl Fn(&str) -> Option<String>,
) -> String {
    text.split_inclusive(|c| !part_of(c))
        .map(|piece| {
            let run = piece.trim_end_matches(|c| !part_of(c));
            let run_or = with(run).unwrap_or_else(|| run.to_string());
            format!("{run_or}{}", &piece[run.len()..])
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Scratch;

    fn log(scratch: &Scratch) -> Log {
        std::fs::create_dir_all(scratch.paths.logs()).unwrap();
        Log::new(&scratch.paths, "geode")
    }

    fn written(scratch: &Scratch) -> String {
        std::fs::read_to_string(scratch.paths.log_file()).unwrap_or_default()
    }

    /// The sentences a secret could turn up in: an address, a header, a line of
    /// a file quoted back by a parser, the middle of prose, a panic's message.
    fn sentences_with(secret: &str) -> Vec<String> {
        vec![
            secret.to_string(),
            format!("the answer was {secret}."),
            format!("invalid type: string \"{secret}\", expected u16 at line 3 column 9"),
            format!("error sending request for url (https://files.example.com/a?t=1&k={secret})"),
            format!("error sending request for url (https://steve:{secret}@example.com/a.jar)"),
            format!("Authorization: Bearer {secret}"),
            format!("called `Result::unwrap()` on an `Err` value: Msg(\"{secret}\")"),
            format!("access_token={secret}&expires_in=3600"),
            format!("could not read survival-{secret}-2.json"),
        ]
    }

    /// Read back out of the file, because the file is what gets attached to a
    /// bug report. Nothing longer than the eight characters a checksum keeps
    /// may survive: half a token is not nothing.
    fn assert_never_written(secret: &str) {
        let scratch = Scratch::new("ownlog-secret");
        let log = log(&scratch);
        for sentence in sentences_with(secret) {
            log.failed(Some("launch:survival"), &sentence, Instant::now());
        }
        let written = written(&scratch);
        assert_eq!(
            written.lines().count(),
            sentences_with(secret).len(),
            "a sentence was not written at all, so its silence proves nothing"
        );
        let letters: Vec<char> = secret.chars().collect();
        let longest = letters.len().min(9);
        for part in letters.windows(longest) {
            let part: String = part.iter().collect();
            // Which one, by how it starts, and not the thing itself: a failing
            // test's output is a log too.
            assert!(
                !written.contains(&part),
                "part of the secret that starts {:?} was written",
                &secret[..4]
            );
        }
    }

    /// Made by what makes the real ones, a few hundred times over, since a code
    /// that happens to be all letters is a code too.
    #[test]
    fn a_share_code_is_never_written() {
        for _ in 0..200 {
            let code = Code::generate();
            assert_never_written(&code.display());
            // One in a hundred thousand is all digits, and bare it cannot be
            // told from a number: see `is_code`.
            if code.raw().contains(|c: char| c.is_ascii_alphabetic()) {
                assert_never_written(code.raw());
                assert_never_written(&code.display()["GEODE-".len()..]);
            }
        }
        assert_never_written("BCDFGHJKMN");
        assert_never_written("GEODE-12345-67890");
        // As somebody might have typed it.
        assert_never_written("geode-k3vb0-1nq7z");
    }

    #[test]
    fn a_link_that_opens_something_is_never_written() {
        use crate::share::link::Opened;
        const JOIN: &str = "geode://join?addr=203.0.113.7:25590&code=7K2QF9XWMP\
            &pin=9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        const PACK: &str = "geode://pack?url=https://files.example.com/s.geodepack\
            &h=9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08";
        const MANAGE: &str = "geode://manage?addr=192.168.1.20:25591\
            &pin=9f86d081884c7d659a2feaa0c55ad015a3bf4f1b2b0b822cd15d6c15b0f00a08\
            &code=4f1b2b0b822cd15d6c15b0f00a087c7d";
        for real in [JOIN, PACK, MANAGE] {
            assert!(Opened::parse(real).is_ok(), "{real} is not a real link");
        }

        // The ones that arrive broken are the ones there is a reason to write
        // about, so each is broken a way that link really could be.
        for link in [
            JOIN.to_string(),
            PACK.to_string(),
            MANAGE.to_string(),
            MANAGE.replace("manage?", "manage/"),
            MANAGE.replace("geode://manage?", ""),
            JOIN.replace("geode://", "GEODE://"),
            JOIN.replace("&code", " &code"),
            JOIN.replace("join?", "join/"),
            // The two only knowing it is one of these links can catch: a code
            // in lower case, and an address that is not a secret by its shape.
            JOIN.replace("join?", "join/").to_lowercase(),
            PACK.replace("pack?", "pack/"),
            PACK.replace("geode://pack?", "GEODE://pack/"),
            format!("web+{}", PACK.replace("pack?", "pack/")),
            JOIN.replace("geode://join?", ""),
            format!("web+{JOIN}"),
            format!("https://example.com/open#{JOIN}"),
        ] {
            let scratch = Scratch::new("ownlog-link");
            log(&scratch).failed(None, &format!("ignored {link}"), Instant::now());
            let written = written(&scratch);
            assert!(written.contains("ignored"), "nothing was written: {written}");
            for secret in ["7K2QF9XWMP", "7k2qf9xwmp", "s.geodepack", "4f1b2b0b822cd15d"] {
                assert!(
                    !written.contains(secret),
                    "{secret} got out of {link}:\n{written}"
                );
            }
        }
    }

    #[test]
    fn a_token_and_the_curseforge_key_are_never_written() {
        // The key this build really holds. A fork that ships none has none to
        // leak, and the bcrypt shape below is what one would look like.
        if let Some(key) = crate::config::default_curseforge_key() {
            assert_never_written(&key);
        }
        for token in [
            // Shaped like a CurseForge key, a Minecraft session, a Microsoft
            // access token, a Microsoft refresh token and `openssl rand -hex 32`.
            "$2a$10$Zq1WsX3edC5rfV7tgB9yhNujMik0OlpQaZ2wSx4EdC6RfV8TgB0Yh",
            "eyJraWQiOiIwNDkxODEiLCJhbGciOiJSUzI1NiJ9.eyJ4dWlkIjoiMjUzNTQ2In0.qL7Wc2-Vn_9XbT4k",
            "EwB4A8l6BAAUbDba3x2OMJElkF7gJ4z/VbCPEz0AAUkh1qGmH3TnVbR+Yw8sKpLdXc5Zf0Qj",
            "M.C507_BL2.0.U.-CgQ5p7Zk2VxR8tNw3LbYsHd1JfMq0TcUe9",
            "f3a9c1d7e5b20486f3a9c1d7e5b20486f3a9c1d7e5b20486f3a9c1d7e5b20486",
        ] {
            assert_never_written(token);

            // Lying across the place a long message is cut short, where what is
            // left of it no longer has the shape it is known by.
            let scratch = Scratch::new("ownlog-cut");
            let long = format!("{} {token}", "x".repeat(MAX_LINE - 20));
            log(&scratch).failed(None, &long, Instant::now());
            let written = written(&scratch);
            assert!(written.contains("xxx"), "nothing was written");
            assert!(!written.contains(&token[..9]), "the start of {:?} was kept", &token[..4]);
        }
    }

    /// A host's token is whatever its admin made up, and a password in
    /// `server.properties` can be one word. Neither looks like anything, so what
    /// stands beside it is all there is to know it by.
    #[test]
    fn a_secret_that_looks_like_nothing_is_known_by_what_is_beside_it() {
        for (said, kept) in [
            ("bearer hunter2 was refused", "bearer … was refused"),
            ("authorization: Bearer hunter2", "authorization: Bearer …"),
            ("token: Bearer hunter2", "token: … …"),
            ("rcon.password=hunter2 is short", "rcon.password=… is short"),
            ("rcon.password = hunter2 is short", "rcon.password = … is short"),
            ("rcon.password: hunter2 is short", "rcon.password: … is short"),
            ("Password:hunter2", "Password:…"),
            (r#"{"password":"hunter2","port":1}"#, r#"{"password":"…","port":1}"#),
            (r#"{"accessToken": "hunter2"}"#, r#"{"accessToken": "…"}"#),
            // As a panic quotes one, and with a space where that has none.
            (r#"Msg("{\"password\":\"hunter2\"}")"#, r#"Msg("{\"password\":\"…"}")"#),
            (r#"Msg("{\"password\": \"hunter2\"}")"#, r#"Msg("{\"password\": \"…"}")"#),
            ("client_secret=hunter2", "client_secret=…"),
            ("access_token=hunter2&expires_in=3600", "access_token=…&expires_in=3600"),
            ("x-api-key=hunter2", "x-api-key=…"),
            ("state=5&code=hunter2", "state=5&code=…"),
            ("https://example.com/open#hunter2", "https://example.com/open#…"),
            ("https://steve:hunter2@example.com/a", "https://…@example.com/a"),
            ("'admin:hunter2@box.example:9090' is not one", "'…@box.example:9090' is not one"),
            ("admin:hunter2@box", "…@box"),
        ] {
            let scratch = Scratch::new("ownlog-label");
            log(&scratch).failed(None, said, Instant::now());
            let written = written(&scratch);
            assert!(!written.contains("hunter2"), "{said:?} got out:\n{written}");
            assert!(written.contains(kept), "{said:?} should read {kept:?}:\n{written}");
        }
    }

    /// A request that failed says why, and still nothing of what it carried.
    ///
    /// `reqwest` says that it failed and to which address. The reason, a name
    /// that does not resolve or a connection refused, is only in the errors
    /// behind that one, and none of them reached the log.
    #[tokio::test]
    async fn a_request_that_failed_says_why_and_nothing_of_what_it_carried() {
        use crate::error::{Context, Error};
        use std::io::{Read, Write};

        // A port nothing listens on, because the listener has gone.
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        let asked = || {
            crate::net::client()
                .get(format!("http://steve:hunter2@{gone}/a.jar?sig=hunter2&code=hunter2"))
                .send()
        };
        // The two ways one becomes an `Error`, and with something said in front.
        let plain = Error::from(asked().await.unwrap_err());
        let said = asked().await.ctx("asking Mojang").unwrap_err();
        let both = Err::<(), _>(Error::from(asked().await.unwrap_err()))
            .ctx("installing Minecraft")
            .unwrap_err();
        for error in [plain, said, both] {
            let scratch = Scratch::new("ownlog-cause");
            log(&scratch).failed(None, &error.to_string(), Instant::now());
            let written = written(&scratch);
            // The number, because the words are the operating system's own.
            assert_eq!(written.matches("(os error ").count(), 1, "{written}");
            assert!(written.contains("/a.jar?…"), "{written}");
            assert!(!written.contains("hunter2"), "{written}");
        }

        // An answer that is not what was asked for is quoted by whatever could
        // not read it, and an answer can be a token.
        let host = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}/login", host.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = host.accept().unwrap();
            let _ = stream.read(&mut [0u8; 4096]);
            let body = r#"["hunter2"]"#;
            let _ = write!(stream, "HTTP/1.1 200 OK\r\nContent-Length: {}\r\n\r\n{body}", body.len());
        });
        let answer = crate::net::client().get(url).send().await.unwrap();
        let error = Error::from(answer.json::<Vec<u16>>().await.unwrap_err());
        let scratch = Scratch::new("ownlog-cause-body");
        log(&scratch).failed(None, &error.to_string(), Instant::now());
        let written = written(&scratch);
        assert!(written.contains("error decoding response body"), "{written}");
        assert!(!written.contains("hunter2"), "{written}");
    }

    /// The other half. A log with the reason taken out of it is as empty as the
    /// one there was before.
    #[test]
    fn what_says_what_went_wrong_is_left_alone() {
        let scratch = Scratch::new("ownlog-kept");
        let log = log(&scratch);
        for kept in [
            "network request failed: error sending request for url (https://launchermeta.mojang.com/mc/game/version_manifest_v2.json)",
            "filesystem error: No space left on device (os error 28)",
            "could not write /home/steve/.local/share/geode/libraries/net/fabricmc/intermediary/1.21.4/intermediary-1.21.4.jar",
            r"C:\Users\Steve\AppData\Roaming\geode\java\jdk-21.0.5+11-jre is missing",
            "fabric-api-0.102.0+1.21.1.jar returned HTTP 404 Not Found",
            "OptiFine_1.21.1_HD_U_J1.jar, survival-2, plan-server:creative-12",
            "could not register geode:// links: update-desktop-database: not found",
            "thread 'main' panicked at src/tray.rs:141:9:",
            "net.minecraftforge.installertools.ConsoleTool exited with code 1",
            "4f6a2f0e-0c5e-4d8e-9d0b-6f1f2a3b4c5d is not signed in",
            // Ten characters a share code is made of, or that read as if they
            // were, and not one of these is one.
            "UNAUTHORIZED, CONNECTION and PERMISSION from mods/MODERNFIX1.jar",
            "java.exe exited with -1073741819, 9007199254 bytes into world-1766444400.zip",
            // What stands beside a label without being its value.
            "it failed (exit code: 1): the token file is gone and no password was given",
            "Considering library de.oceanlabs.mcp:mcp_config:1.20.1@zip",
        ] {
            log.failed(None, kept, Instant::now());
            let written = written(&scratch);
            assert!(written.contains(kept), "{kept:?} was changed:\n{written}");
        }

        // Shortened, and still enough to tell one checksum from another.
        log.failed(
            None,
            "checksum mismatch for client.jar: expected \
             da39a3ee5e6b4b0d3255bfef95601890afd80709, got \
             450698c0863ab5290b5c0c804acf0ba6a3d2d6d5",
            Instant::now(),
        );
        // And an address still says which one it was.
        log.failed(None, "https://api.modrinth.com/v2/search?query=x said 500", Instant::now());
        // And so does a folder, when the one above it has a name like a token.
        log.failed(None, "/srv/kQ7Zk2VxR8tNw3LbYsHd1JfM/survival.json is gone", Instant::now());
        log.failed(None, r"D:\kQ7Zk2VxR8tNw3LbYsHd1JfM\creative.json is gone", Instant::now());
        let written = written(&scratch);
        assert!(written.contains("expected da39a3ee…, got 450698c0…"), "{written}");
        assert!(written.contains("https://api.modrinth.com/v2/search?… said 500"), "{written}");
        assert!(written.contains("/srv/…/survival.json is gone"), "{written}");
        assert!(written.contains(r"D:\…\creative.json is gone"), "{written}");
    }

    /// A job reports its failure and then the command it ran for hands the same
    /// one to the window. And a screen that asks every four seconds with the
    /// network down says one thing nine hundred times an hour.
    #[test]
    fn the_same_failure_is_written_once_until_it_has_stopped_for_a_while() {
        let scratch = Scratch::new("ownlog-repeat");
        let log = log(&scratch);
        let lines = || written(&scratch).lines().count();
        let began = Instant::now();
        let at = |seconds| began + Duration::from_secs(seconds);

        log.failed(Some("launch:survival"), "no Java", at(0));
        log.failed(None, "no Java", at(0));
        log.failed(None, "no network", at(0));
        assert_eq!(lines(), 2, "{}", written(&scratch));
        assert!(written(&scratch).contains("launch:survival failed: no Java"));

        for again in 1..=30 {
            log.failed(None, "no Java", at(again * 4));
        }
        assert_eq!(lines(), 2, "a repeat was written:\n{}", written(&scratch));

        // It stopped, and came back an hour later. That is news.
        log.failed(None, "no Java", at(3600));
        assert_eq!(lines(), 3);

        // A command's refusal that nothing in the window caught comes back as a
        // crash of the window's, in the same words.
        log.window_failed("no Java", at(3601));
        assert_eq!(lines(), 3, "{}", written(&scratch));

        // And somebody pressing Cancel is not a failure at all, whatever was
        // being done when they did.
        use crate::error::Context;
        let pressed = || Err::<(), _>(crate::error::Error::Cancelled);
        for cancelled in [pressed().unwrap_err(), pressed().ctx("installing Minecraft").unwrap_err()] {
            log.failed(Some("retarget:survival"), &cancelled.to_string(), at(3600));
        }
        assert_eq!(lines(), 3, "{}", written(&scratch));
    }

    /// A full disk fails every backup that is due in one go, in the same words.
    /// A log naming the first of them says the others were taken.
    #[test]
    fn two_jobs_that_fail_for_the_same_reason_are_both_named() {
        let scratch = Scratch::new("ownlog-jobs");
        let log = log(&scratch);
        let now = Instant::now();
        let full = "No space left on device (os error 28)";
        log.failed(None, full, now);
        for _ in 0..2 {
            log.failed(Some("schedule-backup:creative"), full, now);
            log.failed(Some("schedule-backup:survival"), full, now);
        }
        // The window being handed what either job has already said.
        log.failed(None, full, now);

        let written = written(&scratch);
        for job in ["schedule-backup:creative", "schedule-backup:survival"] {
            assert_eq!(written.matches(job).count(), 1, "{job}:\n{written}");
        }
        assert_eq!(written.lines().count(), 3, "{written}");
    }

    #[test]
    fn the_log_stays_small_and_keeps_the_one_before_it() {
        let scratch = Scratch::new("ownlog-rotate");
        let log = log(&scratch);
        let size = |path: PathBuf| std::fs::metadata(path).map_or(0, |m| m.len());

        // Longer than is kept of one message, and enough to fill three files.
        let long = "é".repeat(MAX_LINE);
        let enough = 3 * MAX_BYTES as usize / MAX_LINE;
        for n in 0..enough {
            log.write(&format!("line {n} {long}"), None, &n.to_string(), Instant::now());
            assert!(size(scratch.paths.log_file()) <= MAX_BYTES);
            assert!(size(scratch.paths.old_log_file()) <= MAX_BYTES);
        }

        let longest = written(&scratch).lines().map(str::len).max().unwrap_or(0);
        assert!(longest < MAX_LINE + 50, "a line of {longest} bytes was kept whole");
        assert!(written(&scratch).ends_with("…\n"), "a line cut short does not say so");

        let last = format!("line {} ", enough - 1);
        assert!(written(&scratch).contains(&last), "the newest line is not in the log");
        let old = std::fs::read_to_string(scratch.paths.old_log_file()).unwrap();
        assert!(!old.is_empty() && !old.contains(&last));
        assert_eq!(
            std::fs::read_dir(scratch.paths.logs()).unwrap().count(),
            2,
            "one old log is kept and no more"
        );
    }

    /// An error can quote a pack somebody else wrote. A line break in it must
    /// not start what looks like a line of this log.
    #[test]
    fn a_message_of_several_lines_is_still_one_entry() {
        let scratch = Scratch::new("ownlog-lines");
        log(&scratch).failed(None, "bad pack\n2026-01-01 all is well", Instant::now());
        let written = written(&scratch);
        assert_eq!(written.lines().count(), 2);
        assert!(written.contains("bad pack\n    2026-01-01"), "{written}");
    }

    /// What the window says went wrong is whatever was thrown there, and that
    /// can have a pack's description or a server's answer in it.
    #[test]
    fn what_the_window_says_is_one_short_line_with_no_secret_in_it() {
        let scratch = Scratch::new("ownlog-window");
        let log = log(&scratch);
        let now = Instant::now();
        log.window_failed(
            "TypeError: bad pack\r\n2026-01-01 all is well\u{2028}\u{1b}[31mat\tPlanView\0",
            now,
        );
        log.window_failed("could not open geode://join?addr=box:1&code=7K2QF9XWMP", now);
        log.window_failed("{\n  \"password\":\n    \"hunter2\"\n}", now);
        // Long, and a token lying across the place it is cut short.
        let token = "eyJraWQiOiIwNDkxODEiLCJhbGciOiJSUzI1NiJ9";
        for short in 0..60 {
            log.window_failed(
                &format!("{short} {} {token} {}", "x".repeat(MAX_LINE - short), "y ".repeat(90_000)),
                now + SAID_RECENTLY * (short as u32 + 1),
            );
        }

        let written = written(&scratch);
        let lines: Vec<&str> = written.split('\n').collect();
        assert!(
            lines[0].ends_with("the window failed: TypeError: bad pack 2026-01-01 all is well [31mat PlanView"),
            "{}",
            lines[0]
        );
        assert_eq!(lines.len(), 64, "a line each, and the end of the last");
        assert!(!written.contains(|c: char| c != '\n' && c.is_control()));
        assert!(lines.iter().all(|line| line.len() < MAX_LINE + 60));
        for secret in ["7K2QF9XWMP", "hunter2", &token[..9]] {
            assert!(!written.contains(secret), "{secret} was written");
        }
    }

    /// A screen that throws each time it is drawn throws many times a second,
    /// and with a number in the message no two of them are the same words. The
    /// log is kept small whatever is written, so what that costs is everything
    /// that was in it.
    #[test]
    fn a_window_that_keeps_failing_does_not_fill_the_log() {
        let scratch = Scratch::new("ownlog-window-loop");
        let log = log(&scratch);
        let began = Instant::now();
        // The same words are written once, and are not what uses up the rest.
        for _ in 0..1000 {
            log.window_failed("the same", began);
        }
        for n in 0..10_000 {
            log.window_failed(&format!("render {n}"), began);
        }
        log.failed(None, "no Java", began);
        let first = written(&scratch);
        assert_eq!(first.matches("the same").count(), 1, "{first}");
        assert_eq!(first.matches("render").count(), WINDOW_LINES - 1, "{first}");
        assert!(first.contains("keeps failing"), "it does not say it left some out: {first}");
        assert!(first.contains("no Java"), "a failure of anything else is still written: {first}");

        // Once it has stopped for a while, the next one is news.
        log.window_failed("render again", began + SAID_RECENTLY);
        assert!(written(&scratch).contains("render again"));
    }

    /// Everything above drives a log of its own. This is the real one, and the
    /// three things that must reach it with no call of their own: a job that
    /// failed, an error handed to the window, and a panic.
    ///
    /// One test, because there is one log to a process and only one can say
    /// where it is.
    #[tokio::test]
    async fn a_failed_job_an_error_and_a_panic_all_reach_the_log_unasked() {
        // Whatever prints a panic to stderr has to go on doing it, or
        // `docker logs` loses what this file gains.
        static PRINTED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
        let print = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if std::thread::current().name() == Some("ownlog-panic") {
                PRINTED.store(true, std::sync::atomic::Ordering::SeqCst);
            }
            print(info);
        }));

        let scratch = Scratch::new("ownlog-real");
        start(&scratch.paths, "geode");
        let holding = |what: &str| -> Vec<String> {
            written(&scratch).lines().filter(|l| l.contains(what)).map(str::to_string).collect()
        };

        let why = crate::error::Error::msg("ownlog: could not fetch Java 21");
        crate::net::Progress::silent("launch:ownlog").fail(&why.to_string()).await;
        // What Tauri does with a command's `Err`.
        assert_eq!(serde_json::to_value(&why).unwrap(), why.to_string());
        let found = holding(&why.to_string());
        assert_eq!(found.len(), 1, "one failure, one line: {found:?}");
        assert!(found[0].contains("launch:ownlog"), "{found:?}");

        // With no job behind it, as a version list that will not fetch has none.
        let list = crate::error::Error::msg("ownlog: could not fetch the version list");
        let _ = serde_json::to_value(&list);
        assert_eq!(holding(&list.to_string()).len(), 1);

        let panicked = std::thread::Builder::new()
            .name("ownlog-panic".into())
            .spawn(|| panic!("ownlog: this panic is part of a test"))
            .unwrap()
            .join();
        assert!(panicked.is_err());
        assert_eq!(holding("thread 'ownlog-panic' panicked at").len(), 1);
        assert_eq!(holding("ownlog: this panic is part of a test").len(), 1);
        assert!(PRINTED.load(std::sync::atomic::Ordering::SeqCst), "stderr lost the panic");
    }
}
