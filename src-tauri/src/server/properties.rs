//! `server.properties`, read and written without losing what is already there.
//!
//! The file is the server's, not ours. It arrives full of Mojang's comments and
//! in Mojang's order, and a round-trip through a map would hand it back sorted
//! and stripped — which is both rude and a nuisance to diff. So edits are
//! applied line by line, and anything we do not understand is copied through
//! untouched.
//!
//! It is also not always the same encoding. Minecraft loads it with
//! `java.util.Properties`, which used to be handed the bytes and read them as
//! Latin-1, writing anything else as `\uXXXX`; it now reads UTF-8, falls back
//! to Latin-1 for a file that is not, and saves UTF-8. So a file here may be
//! either, and [`decode`] tells them apart the way Minecraft does.

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::paths::Paths;

/// The key naming the port Minecraft itself listens on — the one another
/// server can be holding.
const PORT: &str = "server-port";
/// Which address the server binds, when it has been told to bind just one.
/// Empty — the default — means every interface.
const IP: &str = "server-ip";

/// One setting, in the order the file lists it.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Property {
    pub key: String,
    pub value: String,
}

/// Read the settings out of a properties file's text.
pub fn parse(text: &str) -> Vec<Property> {
    let mut out = Vec::new();
    for line in text.lines() {
        let trimmed = line.trim_start();
        // `!` is a comment marker in the Java properties format too.
        if trimmed.is_empty() || trimmed.starts_with('#') || trimmed.starts_with('!') {
            continue;
        }
        let Some((key, value)) = trimmed.split_once('=') else {
            continue;
        };
        out.push(Property {
            key: key.trim().to_string(),
            // Values are otherwise kept verbatim: a MOTD's trailing space is a
            // choice, and section signs and colons are ordinary characters
            // here.
            value: without_javas_escapes(value),
        });
    }
    out
}

/// A value without the escapes Java added when it saved the file.
///
/// Java writes `level-type=minecraft\:normal`, and `motd=Caf\u00E9` where the
/// file is Latin-1. Shown like that, the first is a backslash nobody typed and
/// the second is not a word.
///
/// Only those two kinds are undone. A `\n` is how this file spells a MOTD of
/// two lines, and it is what an admin types into the box to get one, so it and
/// `\\` are left exactly as they are.
fn without_javas_escapes(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('\\') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let after = rest[1..].chars().next();
        if let Some((c, len)) = numbered(rest) {
            out.push(c);
            rest = &rest[len..];
        } else if let Some(c @ (':' | '=' | '#' | '!')) = after {
            out.push(c);
            rest = &rest[2..];
        } else {
            // Taken together, or the second half of `\\` would be read as the
            // start of an escape of its own.
            let len = 1 + after.map_or(0, char::len_utf8);
            out.push_str(&rest[..len]);
            rest = &rest[len..];
        }
    }
    out + rest
}

/// The character the `\uXXXX` at the front of `text` names, and how long it is
/// written: one of them, or two for a character outside the first 65,536.
///
/// `None` for one that names an ASCII character. Java writes those only for
/// control characters, which nobody could see here, and undoing `\u000A` would
/// put a line break in the middle of a value.
fn numbered(text: &str) -> Option<(char, usize)> {
    let unit = |at: usize| {
        let digits = text.get(at..at + 6)?.strip_prefix("\\u")?;
        // `from_str_radix` would take a sign as well.
        if !digits.bytes().all(|b| b.is_ascii_hexdigit()) {
            return None;
        }
        u16::from_str_radix(digits, 16).ok()
    };
    let first = unit(0)?;
    if let Some(c) = char::from_u32(first.into()) {
        return (!c.is_ascii()).then_some((c, 6));
    }
    let c = char::decode_utf16([first, unit(6)?]).next()?.ok()?;
    Some((c, 12))
}

/// A value spelled in ASCII, which is the one spelling every Minecraft reads.
///
/// An `é` written as UTF-8 comes up as `Ã©` on a version that reads Latin-1,
/// and on any version at all when the rest of the file is Latin-1, because
/// then the file as a whole is not valid UTF-8. `\u00E9` is `é` in both.
fn in_ascii(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut chars = value.chars();
    while let Some(mut c) = chars.next() {
        // A backslash goes with what it escapes. In front of a letter it means
        // nothing, so Java drops it — and kept in front of one that is about
        // to be spelled `\u00E9`, it would escape that backslash instead.
        if c == '\\' {
            match chars.next() {
                Some(next) if next.is_ascii() => {
                    out.extend(['\\', next]);
                    continue;
                }
                Some(next) => c = next,
                None => {}
            }
        }
        if c.is_ascii() {
            out.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0; 2]) {
                out.push_str(&format!("\\u{unit:04X}"));
            }
        }
    }
    out
}

/// Rewrite `original`, replacing the values of any keys in `changes`.
///
/// Comments, blank lines and ordering survive. A key that is not already in the
/// file is appended rather than dropped.
pub fn apply(original: &str, changes: &[Property]) -> String {
    let mut written: std::collections::HashSet<&str> = std::collections::HashSet::new();
    let mut out = String::with_capacity(original.len() + 64);

    for line in original.lines() {
        let trimmed = line.trim_start();
        let is_setting =
            !trimmed.is_empty() && !trimmed.starts_with('#') && !trimmed.starts_with('!');

        let replacement = is_setting
            .then(|| trimmed.split_once('='))
            .flatten()
            .and_then(|(key, _)| {
                let key = key.trim();
                changes
                    .iter()
                    .find(|c| c.key == key)
                    .map(|c| (key, c.value.as_str()))
            });

        match replacement {
            Some((key, value)) => {
                written.insert(key);
                out.push_str(&format!("{key}={}\n", in_ascii(value)));
            }
            None => {
                out.push_str(line);
                out.push('\n');
            }
        }
    }

    for change in changes {
        if !written.contains(change.key.as_str()) {
            out.push_str(&format!("{}={}\n", in_ascii(&change.key), in_ascii(&change.value)));
        }
    }
    out
}

/// Refuse a change this file cannot hold, rather than writing something else.
///
/// One setting is one line, so a value carrying a newline would be written as
/// a value that stops at it followed by a line of its own — which the server
/// reads back as an extra key nobody asked for, named after whatever came
/// after the break. A multi-line MOTD is a thing people genuinely want, and
/// it needs the `\n` escape honoured in both directions before it can be
/// offered; until then it is refused in a sentence rather than half-written.
fn refuse_unwritable(changes: &[Property]) -> Result<()> {
    for change in changes {
        if change.value.contains(['\n', '\r']) {
            return Err(Error::msg(format!(
                "{} cannot hold a line break: one setting is one line in server.properties",
                change.key
            )));
        }
        // The same thing from the other end: a line ending in a backslash is
        // joined to the one after it, which stops being a setting. Two are one
        // backslash, escaped, and join nothing.
        if change.value.bytes().rev().take_while(|b| *b == b'\\').count() % 2 == 1 {
            return Err(Error::msg(format!(
                "{} cannot end in a single backslash: server.properties would run it into the \
                 next setting",
                change.key
            )));
        }
        if change.key.is_empty()
            || change
                .key
                .contains(|c: char| c == '=' || c == ':' || c == '#' || c.is_whitespace())
        {
            return Err(Error::msg(format!(
                "'{}' is not a setting name server.properties can hold",
                change.key
            )));
        }
    }
    Ok(())
}

fn file(paths: &Paths, id: &str) -> std::path::PathBuf {
    paths.server_run(id).join("server.properties")
}

/// Which of the two encodings a file turned out to be in.
#[derive(Clone, Copy, PartialEq)]
enum Encoding {
    Utf8,
    Latin1,
}

/// The file's text, and which encoding it was in: UTF-8, or Latin-1 when it is
/// not valid UTF-8, which is the choice Minecraft makes.
fn decode(bytes: Vec<u8>) -> (String, Encoding) {
    match String::from_utf8(bytes) {
        Ok(text) => (text, Encoding::Utf8),
        // Latin-1 is the first 256 characters, each its own number.
        Err(e) => (
            e.into_bytes().into_iter().map(char::from).collect(),
            Encoding::Latin1,
        ),
    }
}

/// The file as it stands, empty when the server has not written one yet. Any
/// other failure to read it is a failure: a file taken for empty is a file
/// about to be written over.
async fn text(paths: &Paths, id: &str) -> Result<(String, Encoding)> {
    match super::read_server_file(&file(paths, id)).await {
        Ok(bytes) => Ok(decode(bytes)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            Ok((String::new(), Encoding::Utf8))
        }
        Err(e) => Err(e.into()),
    }
}

/// The server's settings, or nothing at all when it has never been started —
/// the file is written by the server on its first run, not by us.
pub async fn read(paths: &Paths, id: &str) -> Result<Vec<Property>> {
    Ok(parse(&text(paths, id).await?.0))
}

/// The port this server listens on for the game, from its own
/// `server.properties`.
///
/// A server that has never started has no such file yet, and 25565 is what it
/// will write there on its first boot — so that, rather than nothing, is the
/// answer for one not yet run. `None` when the file names no usable port:
/// `server-port=0` means "any free port", a value that is not a number names
/// nothing at all, and a file that could not be read has not been asked.
pub async fn game_port(paths: &Paths, id: &str) -> Option<u16> {
    let properties = read(paths, id).await.ok()?;
    match properties.iter().find(|p| p.key == PORT) {
        Some(property) => property
            .value
            .trim()
            .parse::<u16>()
            .ok()
            .filter(|port| *port != 0),
        None => Some(crate::share::link::GAME_PORT),
    }
}

/// The other servers already on this game port, by name.
///
/// Two servers on one port is allowed, and this is something to say rather
/// than a rule to enforce: servers that are never run at the same time share a
/// port perfectly well, and nothing here can know which those are. What it can
/// do is say so where the port is set, instead of letting the second server
/// find out by failing to bind.
///
/// `port` is the port to ask about — what the admin has typed, which may not be
/// saved yet. `None` asks about the port this server already has, which is the
/// only way to ask about one that has never started and so has no file to read
/// a port out of.
///
/// Two things are deliberately not here. A port held by a program outside
/// Geode cannot be seen from the servers' own files, and only a failed start
/// reveals it. And a proxy keeps its port in a config format of its own that
/// Geode does not read, so a proxy is left out of the comparison altogether —
/// never named as the other server, never warned about one: saying 25565 for
/// a proxy would be repeating Velocity's default back as though it had been
/// read.
/// The socket this server will try to bind, as Minecraft itself would read it.
///
/// `None` for a server set to port 0, which means "any free port" and so can
/// never be in anyone's way. The address is `server-ip` where one is set, and
/// every interface where it is not — asking about the wrong one is how a
/// probe comes back with the opposite of the truth.
pub async fn game_socket(paths: &Paths, id: &str) -> Option<std::net::SocketAddr> {
    let port = game_port(paths, id).await?;
    let properties = read(paths, id).await.unwrap_or_default();
    let ip = properties
        .iter()
        .find(|p| p.key == IP)
        .map(|p| p.value.trim())
        .filter(|value| !value.is_empty())
        .and_then(|value| value.parse::<std::net::IpAddr>().ok())
        .unwrap_or(std::net::IpAddr::from([0, 0, 0, 0]));
    Some(std::net::SocketAddr::new(ip, port))
}

pub async fn clashes(paths: &Paths, id: &str, port: Option<u16>) -> Result<Vec<String>> {
    let servers = super::list(paths).await?;
    if servers.iter().any(|s| s.id == id && s.kind.is_proxy()) {
        return Ok(Vec::new());
    }
    let asked = match port {
        Some(port) => Some(port),
        None => game_port(paths, id).await,
    };
    // Nothing to compare: `server-port=0` is "any free port", so each server
    // set to it gets one of its own and none is in another's way.
    let Some(port) = asked else {
        return Ok(Vec::new());
    };

    let mut names = Vec::new();
    for other in &servers {
        if other.id == id || other.kind.is_proxy() {
            continue;
        }
        if game_port(paths, &other.id).await == Some(port) {
            names.push(other.name.clone());
        }
    }
    Ok(names)
}

pub async fn write(paths: &Paths, id: &str, changes: &[Property]) -> Result<()> {
    refuse_unwritable(changes)?;
    let path = file(paths, id);
    let (original, encoding) = text(paths, id).await?;
    if let Some(parent) = path.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }
    let text = apply(&original, changes);
    let bytes = match encoding {
        Encoding::Utf8 => text.into_bytes(),
        // Back to the bytes they came from. Nothing is cut short here: what
        // was in the file was one byte each, and what `apply` adds is ASCII.
        Encoding::Latin1 => text.chars().map(|c| c as u8).collect(),
    };
    // Whole or not at all, and otherwise as writing into the file would have
    // left it. It is the admin's as much as Geode's: they may have made it
    // read-only to keep a setting, narrowed it because RCON's password is in
    // it, or linked to one kept somewhere else.
    let path = tokio::fs::canonicalize(&path).await.unwrap_or(path);
    let had = tokio::fs::metadata(&path).await.ok().map(|meta| meta.permissions());
    if had.as_ref().is_some_and(|had| had.readonly()) {
        return Err(Error::msg("server.properties is read-only, so nothing in it was changed"));
    }
    super::write_atomic(&path, &bytes).await?;
    if let Some(had) = had {
        tokio::fs::set_permissions(&path, had).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A server that finds half of this file reads the rest as its defaults,
    /// and writes them back: another port, another world, cheats on or off. So
    /// a save puts a whole file in the old one's place, which a second name for
    /// the old file can see.
    #[tokio::test]
    async fn a_save_puts_a_whole_file_in_the_old_ones_place() {
        let scratch = crate::paths::Scratch::new("properties-save-whole");
        let paths = scratch.paths.clone();
        let path = file(&paths, "survival");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "server-port=25565\n").unwrap();
        let old = paths.root.join("the-old-file");
        std::fs::hard_link(&path, &old).unwrap();

        let port = Property { key: "server-port".into(), value: "25570".into() };
        write(&paths, "survival", &[port]).await.unwrap();
        assert_eq!(std::fs::read_to_string(old).unwrap(), "server-port=25565\n");
        assert_eq!(game_port(&paths, "survival").await, Some(25570));
    }

    /// The file is the server's and the admin's, and it holds a password when
    /// RCON is on. One they narrowed stays narrow, one they keep somewhere else
    /// and link to from here is changed where it is, and one they made
    /// read-only is not changed at all.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_save_leaves_the_files_mode_and_a_link_to_it_alone() {
        use std::os::unix::fs::PermissionsExt;

        let scratch = crate::paths::Scratch::new("properties-save-link");
        let paths = scratch.paths.clone();
        let path = file(&paths, "survival");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        let kept = paths.root.join("shared.properties");
        std::fs::write(&kept, "server-port=25565\n").unwrap();
        std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o600)).unwrap();
        std::os::unix::fs::symlink(&kept, &path).unwrap();

        let port = Property { key: "server-port".into(), value: "25570".into() };
        write(&paths, "survival", &[port]).await.unwrap();
        assert!(path.is_symlink(), "the link was replaced with a copy");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "server-port=25570\n");
        assert_eq!(std::fs::metadata(&kept).unwrap().permissions().mode() & 0o777, 0o600);

        std::fs::set_permissions(&kept, std::fs::Permissions::from_mode(0o400)).unwrap();
        let port = Property { key: "server-port".into(), value: "25580".into() };
        let said = write(&paths, "survival", &[port]).await.expect_err("read-only").to_string();
        assert!(said.contains("read-only"), "{said}");
        assert_eq!(std::fs::read_to_string(&kept).unwrap(), "server-port=25570\n");
    }

    /// A value with a line break in it used to be written as two lines, so the
    /// server read back the tail as an extra key of its own — and the value
    /// the admin typed was silently cut at the break.
    #[tokio::test]
    async fn a_value_with_a_line_break_is_refused_rather_than_written_as_two() {
        let scratch = crate::paths::Scratch::new("properties-newline");
        let paths = scratch.paths.clone();
        tokio::fs::create_dir_all(paths.server_run("survival"))
            .await
            .unwrap();

        let said = write(
            &paths,
            "survival",
            &[Property {
                key: "motd".into(),
                value: "A Minecraft Server\nenable-rcon=true".into(),
            }],
        )
        .await
        .expect_err("a line break must not reach the file")
        .to_string();
        assert!(said.contains("motd"), "{said}");
        assert!(said.contains("line break"), "{said}");

        // And nothing was written on the way to refusing.
        assert!(
            tokio::fs::read_to_string(paths.server_run("survival").join("server.properties"))
                .await
                .is_err()
        );

        // The ordinary value still goes through.
        write(
            &paths,
            "survival",
            &[Property {
                key: "motd".into(),
                value: "A Minecraft Server".into(),
            }],
        )
        .await
        .expect("an ordinary value");
    }


    const SAMPLE: &str = "\
#Minecraft server properties
#Fri Sep 12 03:00:00 GMT 2026
enable-jmx-monitoring=false
level-name=world
motd=A Minecraft Server
max-players=20
";

    fn change(key: &str, value: &str) -> Property {
        Property {
            key: key.into(),
            value: value.into(),
        }
    }

    #[test]
    fn reads_settings_and_ignores_comments() {
        let props = parse(SAMPLE);
        assert_eq!(props.len(), 4);
        assert_eq!(props[0].key, "enable-jmx-monitoring");
        assert_eq!(props[1].value, "world");
    }

    #[test]
    fn a_value_may_contain_anything_including_equals() {
        let props = parse("motd=Welcome! x=y\n");
        assert_eq!(props[0].key, "motd");
        assert_eq!(props[0].value, "Welcome! x=y");
    }

    #[test]
    fn an_empty_value_is_still_a_setting() {
        let props = parse("resource-pack=\n");
        assert_eq!(props.len(), 1);
        assert_eq!(props[0].value, "");
    }

    #[test]
    fn writing_keeps_the_comments_and_the_order() {
        let out = apply(SAMPLE, &[change("max-players", "40")]);
        assert!(out.starts_with("#Minecraft server properties"));
        assert!(out.contains("max-players=40"));
        assert!(!out.contains("max-players=20"));
        // Untouched settings stay where they were, in the order they were.
        let keys: Vec<String> = parse(&out).into_iter().map(|p| p.key).collect();
        assert_eq!(
            keys,
            vec!["enable-jmx-monitoring", "level-name", "motd", "max-players"]
        );
    }

    #[test]
    fn a_setting_the_file_lacks_is_added_rather_than_lost() {
        let out = apply(SAMPLE, &[change("view-distance", "12")]);
        assert!(out.contains("view-distance=12"));
        assert_eq!(parse(&out).len(), 5);
    }

    #[test]
    fn nothing_else_is_disturbed() {
        let out = apply(SAMPLE, &[change("motd", "Hello")]);
        let props = parse(&out);
        assert_eq!(props[3].value, "20");
        assert_eq!(props[2].value, "Hello");
    }

    /// The file is not always UTF-8: Minecraft read and wrote it as Latin-1
    /// for years, and still reads one that way when it is not valid UTF-8. One
    /// `é` in it used to make this write the changed setting over the whole
    /// file, so the world, the port and the player limit all went back to
    /// Minecraft's defaults at the next start.
    #[tokio::test]
    async fn a_file_that_is_not_utf8_keeps_every_byte_nobody_changed() {
        let scratch = Scratch::new("properties-latin1");
        let paths = scratch.paths.clone();
        let file = file(&paths, "survival");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            b"#Minecraft server properties\nmotd=Caf\xe9\nlevel-name=\xfcber\nserver-port=25570\nwhite-list=false\n",
        )
        .unwrap();

        // The whitelist switch, which reads nothing first.
        write(&paths, "survival", &[change("white-list", "true")])
            .await
            .unwrap();
        assert_eq!(
            std::fs::read(&file).unwrap(),
            b"#Minecraft server properties\nmotd=Caf\xe9\nlevel-name=\xfcber\nserver-port=25570\nwhite-list=true\n"
        );

        // Read as Minecraft reads it, so the screen has something to change.
        assert_eq!(read(&paths, "survival").await.unwrap()[0].value, "Café");
        assert_eq!(game_port(&paths, "survival").await, Some(25570));

        write(&paths, "survival", &[change("motd", "Señor €")]).await.unwrap();
        // The changed value is ASCII, so what is around it is still the
        // Latin-1 file it was — a UTF-8 line in the middle of one is read as
        // `SeÃ±or` by every Minecraft there is.
        assert_eq!(
            std::fs::read(&file).unwrap(),
            b"#Minecraft server properties\nmotd=Se\\u00F1or \\u20AC\nlevel-name=\xfcber\nserver-port=25570\nwhite-list=true\n"
        );
        assert_eq!(read(&paths, "survival").await.unwrap()[0].value, "Señor €");
    }

    /// And a file that could not be read at all is not an empty one, whatever
    /// can be written to it.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_file_that_cannot_be_read_is_left_alone_and_names_no_port() {
        use std::os::unix::fs::PermissionsExt;

        let scratch = Scratch::new("properties-unreadable");
        let paths = scratch.paths.clone();
        write(&paths, "survival", &[change("level-name", "earth"), change(PORT, "25570")])
            .await
            .unwrap();
        let file = file(&paths, "survival");
        let allow = |mode| {
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(mode)).unwrap()
        };
        allow(0o200);
        assert!(
            std::fs::read(&file).is_err(),
            "this test cannot detect the regression on this machine: it is running as \
             somebody a file's permissions do not stop"
        );

        // 25565 is what a server that has never started will write. This one
        // has a file, and nothing here knows what it says.
        assert_eq!(game_port(&paths, "survival").await, None);
        let wrote = write(&paths, "survival", &[change("pvp", "false")]).await;
        allow(0o600);
        assert!(wrote.is_err(), "it said it saved a file it could not read");
        assert_eq!(std::fs::read(&file).unwrap(), b"level-name=earth\nserver-port=25570\n");
    }

    /// What Minecraft saves is not what anybody typed: Java puts a backslash
    /// in front of every colon and, on the versions that write Latin-1, spells
    /// a letter outside it as a number.
    #[test]
    fn a_value_is_shown_without_the_escapes_java_added() {
        let of = |line: &str| parse(line).remove(0).value;
        // Exactly what a vanilla server writes on its first boot.
        assert_eq!(of("level-type=minecraft\\:normal"), "minecraft:normal");
        assert_eq!(of("motd=Caf\\u00E9 \\u00a7a\\#1\\!"), "Café §a#1!");
        // One character written as two halves.
        assert_eq!(of("motd=\\uD83D\\uDE00!"), "😀!");

        // What the admin has to be able to see and type is left as it is
        // spelled: a two-line MOTD is a `\n`, and an escaped backslash is not
        // the start of the escape its second half looks like.
        assert_eq!(of("motd=one\\ntwo"), "one\\ntwo");
        assert_eq!(of("motd=a\\\\u00E9"), "a\\\\u00E9");
        // So is a control character, by number: undone, this line break would
        // end the value where it stands.
        assert_eq!(of("motd=a\\u000Aop=b\\u001Bc"), "a\\u000Aop=b\\u001Bc");
        // Nor is anything that is only shaped like one.
        assert_eq!(of("motd=\\u00G9 \\u+0E9 \\uD83D \\u00"), "\\u00G9 \\u+0E9 \\uD83D \\u00");
    }

    /// And the other direction. The bytes are what `java.util.Properties` was
    /// checked to read back as the same text both ways Minecraft calls it.
    #[test]
    fn what_is_typed_is_written_in_ascii_and_reads_back_as_typed() {
        for (typed, held) in [
            ("Café §a😀", "Caf\\u00E9 \\u00A7a\\uD83D\\uDE00"),
            // Already the file's own spelling, so there is nothing to add.
            ("one\\ntwo: a=b #1!", "one\\ntwo: a=b #1!"),
            ("a\\\\é", "a\\\\\\u00E9"),
        ] {
            let text = apply("", &[change("motd", typed)]);
            assert_eq!(text, format!("motd={held}\n"));
            assert_eq!(parse(&text)[0].value, typed);
        }
        // The one that does not come back as typed: a backslash in front of a
        // letter is not a character of the value, to Java or to this.
        assert_eq!(apply("", &[change("motd", "a\\é")]), "motd=a\\u00E9\n");
    }

    /// A backslash at the end of a line joins the next one onto it, so a MOTD
    /// ending in one used to take the setting beneath it out of the file.
    #[test]
    fn a_value_that_would_swallow_the_next_line_is_refused() {
        let said = refuse_unwritable(&[change("motd", "C:\\")])
            .expect_err("a trailing backslash")
            .to_string();
        assert!(said.contains("motd") && said.contains("backslash"), "{said}");
        // Two are one backslash, escaped, and end nothing but the value.
        refuse_unwritable(&[change("motd", "C:\\\\")]).expect("an escaped backslash");
    }

    #[test]
    fn an_empty_file_takes_every_setting() {
        let out = apply("", &[change("motd", "New"), change("max-players", "8")]);
        let props = parse(&out);
        assert_eq!(props.len(), 2);
    }

    use crate::paths::Scratch;
    use crate::server::{Server, ServerKind};

    /// A saved server, with the `server.properties` it would have if it had
    /// been started — or none at all, for one that never has.
    async fn server(paths: &Paths, name: &str, kind: ServerKind, port: Option<&str>) -> String {
        let server = Server::new(name.into(), kind, "1.21.1".into());
        server.save(paths).await.unwrap();
        if let Some(port) = port {
            write(paths, &server.id, &[change(PORT, port)]).await.unwrap();
        }
        server.id
    }

    #[tokio::test]
    async fn another_server_on_the_same_port_is_named_and_this_one_is_not() {
        let scratch = Scratch::new("properties-clash");
        let paths = scratch.paths.clone();
        let survival = server(&paths, "Survival", ServerKind::Paper, Some("25566")).await;
        server(&paths, "Creative", ServerKind::Paper, Some("25566")).await;
        server(&paths, "Skyblock", ServerKind::Paper, Some("25567")).await;

        assert_eq!(
            clashes(&paths, &survival, Some(25566)).await.unwrap(),
            vec!["Creative"]
        );
        // The port the admin has just typed, not the one on disk: the warning
        // has to appear while it is being set, before anything is saved.
        assert_eq!(
            clashes(&paths, &survival, Some(25567)).await.unwrap(),
            vec!["Skyblock"]
        );
        assert!(clashes(&paths, &survival, Some(25568))
            .await
            .unwrap()
            .is_empty());
    }

    /// Nobody set these: both took 25565 because that is what a server writes
    /// on its first boot, and neither has a file yet to read it out of.
    #[tokio::test]
    async fn a_server_that_has_never_started_clashes_on_the_port_it_will_write() {
        let scratch = Scratch::new("properties-clash-default");
        let paths = scratch.paths.clone();
        let first = server(&paths, "First", ServerKind::Paper, None).await;
        server(&paths, "Second", ServerKind::Fabric, None).await;

        assert_eq!(clashes(&paths, &first, None).await.unwrap(), vec!["Second"]);
    }

    /// `0` is "any free port": two servers set to it each get one of their
    /// own, so neither is in the other's way.
    #[tokio::test]
    async fn servers_set_to_any_free_port_clash_with_nothing() {
        let scratch = Scratch::new("properties-clash-zero");
        let paths = scratch.paths.clone();
        let roaming = server(&paths, "Roaming", ServerKind::Paper, Some("0")).await;
        server(&paths, "Drifting", ServerKind::Paper, Some("0")).await;
        let survival = server(&paths, "Survival", ServerKind::Paper, Some("25565")).await;

        assert!(clashes(&paths, &roaming, None).await.unwrap().is_empty());
        assert!(clashes(&paths, &survival, None).await.unwrap().is_empty());
    }

    /// A proxy's port is in `velocity.toml` or `config.yml`, which Geode does
    /// not read. Naming one would be reporting the default back as a fact.
    #[tokio::test]
    async fn a_proxy_is_neither_named_nor_warned_because_its_port_is_elsewhere() {
        let scratch = Scratch::new("properties-clash-proxy");
        let paths = scratch.paths.clone();
        let survival = server(&paths, "Survival", ServerKind::Paper, None).await;
        let proxy = server(&paths, "Lobby", ServerKind::Velocity, None).await;

        assert!(clashes(&paths, &survival, None).await.unwrap().is_empty());
        assert!(clashes(&paths, &proxy, None).await.unwrap().is_empty());
    }
}
