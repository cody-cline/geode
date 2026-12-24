//! Learning what commands a server actually has.
//!
//! A server knows its own commands exactly: vanilla's, every mod's and every
//! plugin's, all registered into one Brigadier dispatcher. It hands that whole
//! tree to each client that joins — which is the only complete account of it
//! anywhere, since nothing in a mod jar declares the commands it registers.
//!
//! Reading it off the wire would mean joining the world as a visible player,
//! because the packet that carries it exists only in the PLAY state. So Geode
//! reads the same tree from inside the server instead, with nobody joining: a
//! small Java agent goes on the server's own command line, notes the dispatcher
//! the first time anything registers a command on it, and writes the tree out
//! as JSON.
//!
//! The hook point is Brigadier rather than Minecraft because Brigadier is not
//! Mojang's obfuscated code — the server ships it as a plain library, so
//! `com.mojang.brigadier.CommandDispatcher` has that name on vanilla, Paper,
//! Forge and Fabric alike, and no per-version mapping table is needed to find
//! it. See `agent/src/geode/probe/Probe.java`.
//!
//! Two things about the agent matter from this side, both learned by breaking
//! real servers rather than by reading about them:
//!
//! - The flag has to come **before** `@argfile`. A Forge or NeoForge argument
//!   file names the main class, so JVM option parsing stops there and anything
//!   after it is passed to the game instead — where it is not a JVM flag at
//!   all, and the server refuses to start.
//! - A jar the JVM cannot open is fatal *before any Java runs*, so a truncated
//!   agent would stop the server booting, and no amount of care inside the
//!   agent could help. That is why [`ensure`] verifies the jar opens as an
//!   archive and simply declines to pass the flag if it does not.
//!
//! The same agent also closes Log4Shell, in servers and in the game itself,
//! for every Minecraft version that has it. See [`has_log4shell`].

use std::path::{Path, PathBuf};

use serde::Serialize;

use crate::error::Error;
use crate::paths::Paths;

/// The agent, built by `agent/build.sh` and committed alongside its source.
///
/// Carried in the binary rather than downloaded: it has to be there the first
/// time a server starts, offline included, and it is the same 130-odd KB for
/// every install.
const AGENT: &[u8] = include_bytes!("../../resources/geode-probe.jar");

/// One command, and the words that may follow it.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct CommandNode {
    pub name: String,
    /// Literal children — the next word, when the next word is a fixed choice.
    pub children: Vec<CommandNode>,
    /// Argument children, by the name the server gave them.
    ///
    /// Kept apart from [`CommandNode::children`] because these cannot be
    /// completed: `<player>` is a description of what to type, not something to
    /// type. Showing them still tells you what the command wants.
    pub args: Vec<String>,
}

/// How deep the tree is worth carrying to the frontend.
///
/// `/execute` nests far deeper than this by redirecting to itself, and nobody
/// is completing the twelfth word of a command from a list.
const MAX_DEPTH: usize = 12;

pub(super) fn agent_jar(paths: &Paths) -> PathBuf {
    paths.tools().join("geode-probe.jar")
}

/// Where a server's tree lives: beside its run directory and not in it, so no
/// backup or pack takes it for the server's own data.
///
/// In a folder with nothing else in it, because the agent writes it from
/// inside the server's process, so that process has to be able to write there.
/// Every mod and plugin runs in it too and can write this as easily, so
/// [`read`] trusts nothing about it.
pub fn tree_file(paths: &Paths, id: &str) -> PathBuf {
    paths.server(id).join("probe").join("commands.json")
}

/// Whether a server, or a game, of this Minecraft version has Log4Shell
/// (CVE-2021-44228): a line of chat that makes whoever logs it run a
/// stranger's code. 1.18.1 is the release Mojang closed it in.
///
/// A snapshot, or a proxy's own version, is one this cannot place and so
/// counts. The shield does nothing to a copy of log4j that does not need it,
/// and the other mistake leaves the hole open.
pub fn has_log4shell(kind: Option<super::ServerKind>, version: &str) -> bool {
    kind.is_some_and(super::ServerKind::is_proxy) || super::meta::version_key(version) < (1, 18, 1)
}

/// What a start says when the shield was wanted and could not be put on.
pub fn unshielded() -> Error {
    Error::msg(
        "Make sure Geode's own folder can be written to and has no \"=\" in its path. Geode \
         could not put its Log4Shell protection in place, and without it anybody who can chat \
         here could run programs on this computer.",
    )
}

/// Put the agent on disk and return the `-javaagent:` argument that starts it.
///
/// `tree` is where it should write the command tree, and `shield` whether it
/// should close Log4Shell. `None` means it cannot run at all. For the tree
/// alone that is a start without one: a server with no autocomplete is a small
/// loss, and a server that will not start is not. For the shield it is
/// [`unshielded`], and what was starting must not.
pub async fn agent_arg(paths: &Paths, tree: Option<&Path>, shield: bool) -> Option<String> {
    // The agent splits its own argument on commas, so a path holding one would
    // be read as something else entirely. Rather than invent an escape nobody
    // would ever exercise, go without the tree.
    let tree = tree.and_then(Path::to_str).filter(|tree| !tree.contains(','));
    let asked: Vec<&str> = shield.then_some("shield").into_iter().chain(tree).collect();
    if asked.is_empty() {
        return None;
    }
    let jar = ensure(paths).await?;
    // `-javaagent:<jar>=<args>` is cut at the first `=`, wherever that is.
    let jar = jar.to_str().filter(|jar| !jar.contains('='))?;
    Some(format!("-javaagent:{jar}={}", asked.join(",")))
}

/// The agent, and the argument that has it do `what` for a Java in a sandbox
/// that is not Linux's. `contained` tells one what it cannot look up in the
/// one Windows has, without which no server gets as far as reading its
/// settings, `serving` beside it is for a server, and `playing` is for a game:
/// see `Contained`, `Nearby` and `Playing` in the agent.
#[cfg(not(target_os = "linux"))]
pub async fn boxed_arg(paths: &Paths, what: &str) -> crate::error::Result<(PathBuf, String)> {
    let jar = ensure(paths).await;
    let named = jar.as_deref().and_then(Path::to_str).filter(|jar| !jar.contains('='));
    let arg = named.map(|jar| format!("-javaagent:{jar}={what}"));
    jar.zip(arg).ok_or_else(|| {
        Error::msg(
            "Make sure Geode's own folder can be written to and has no \"=\" in its path. Geode \
             could not put in place what a Java needs to run in its sandbox.",
        )
    })
}

/// Drop the tree an earlier start read, for a start with no probe in it.
///
/// Nothing will write another one, so this is what turning the probe off
/// means. A tree left behind goes on being offered, and it is the one thing
/// the Players tab decides by: a list of commands from before a plugin was
/// taken out has it asking the server for a command that is not there.
pub async fn forget(paths: &Paths, id: &str) {
    // Nearly always there is none, and nothing else that can go wrong here is
    // worth more than the start it would stand in the way of.
    let _ = tokio::fs::remove_file(tree_file(paths, id)).await;
}

/// Write the agent out if it is missing or stale, and prove it is usable.
pub(crate) async fn ensure(paths: &Paths) -> Option<PathBuf> {
    let jar = agent_jar(paths);
    // Servers starting together all come through here, and Windows will not
    // rename over a jar while another of them is reading it.
    let _turn = crate::net::turn(&jar).await;

    // Compare the whole file, not its length: a jar rebuilt from the same
    // sources is very often the same size, and shipping a stale agent would be
    // a confusing bug to chase.
    if tokio::fs::read(&jar).await.is_ok_and(|on_disk| on_disk == AGENT) && opens_as_archive(&jar) {
        return Some(jar);
    }

    if let Some(parent) = jar.parent() {
        tokio::fs::create_dir_all(parent).await.ok()?;
    }
    // Written beside and renamed, so a server can never start against a
    // half-written jar — which the JVM would refuse to open, and refuse
    // loudly enough to stop the server.
    super::write_atomic(&jar, AGENT).await.ok()?;

    opens_as_archive(&jar).then_some(jar)
}

/// Whether the JVM will be able to open this as an agent jar.
///
/// Checked because the alternative is discovering it at server start, where a
/// bad jar is not a degraded feature but a dead server: the JVM aborts during
/// initialisation, before any of the agent's own care can apply.
fn opens_as_archive(jar: &Path) -> bool {
    let Ok(file) = std::fs::File::open(jar) else {
        return false;
    };
    let Ok(mut zip) = zip::ZipArchive::new(file) else {
        return false;
    };
    let found = zip.by_name("META-INF/MANIFEST.MF").is_ok();
    found
}

/// The commands this server had the last time it ran.
///
/// Read from the file rather than from the running server: a tree that
/// survives a restart is what makes the console useful before the server is
/// up, and the agent rewrites it whenever what it sees changes.
pub async fn read(paths: &Paths, id: &str) -> Vec<CommandNode> {
    let Ok(bytes) = super::read_server_file(&tree_file(paths, id)).await else {
        return Vec::new();
    };
    let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) else {
        return Vec::new();
    };
    let mut roots = children_of(&value, 0);
    // Bukkit registers every plugin command a second time under its plugin's
    // namespace — `essentials:afk` beside `afk` — which doubles the list
    // without adding anything anyone types. The game's own client hides them.
    roots.retain(|node| !node.name.contains(':'));
    roots
}

fn children_of(node: &serde_json::Value, depth: usize) -> Vec<CommandNode> {
    if depth >= MAX_DEPTH {
        return Vec::new();
    }
    let Some(children) = node.get("children").and_then(|c| c.as_object()) else {
        return Vec::new();
    };

    let mut out = Vec::new();
    for (name, child) in children {
        // Arguments are recorded on their parent, since they are shown rather
        // than completed.
        if child.get("type").and_then(|t| t.as_str()) == Some("argument") {
            continue;
        }
        // Completing a command types its name into the console, and a line
        // break in one would be a second command nobody read.
        if name.contains(char::is_control) {
            continue;
        }
        out.push(CommandNode {
            name: name.clone(),
            children: children_of(child, depth + 1),
            args: argument_names(child),
        });
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    out
}

fn argument_names(node: &serde_json::Value) -> Vec<String> {
    let Some(children) = node.get("children").and_then(|c| c.as_object()) else {
        return Vec::new();
    };
    let mut names: Vec<String> = children
        .iter()
        .filter(|(_, child)| child.get("type").and_then(|t| t.as_str()) == Some("argument"))
        .map(|(name, _)| name.clone())
        .collect();
    names.sort();
    names
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Scratch;
    use crate::server::ServerKind;

    #[test]
    fn every_minecraft_before_the_fix_counts_as_having_log4shell() {
        for version in ["1.7.10", "1.12.2", "1.16.5", "1.17.1", "1.18", "1.18-pre1", "21w43a"] {
            assert!(has_log4shell(None, version), "{version}");
            assert!(has_log4shell(Some(ServerKind::Paper), version), "{version}");
        }
        for version in ["1.18.1", "1.18.2", "1.20.1", "1.21.11", "26.2"] {
            assert!(!has_log4shell(None, version), "{version}");
            assert!(!has_log4shell(Some(ServerKind::Paper), version), "{version}");
        }
        // Velocity counts its own releases, and 3.1.0 had the hole.
        assert!(has_log4shell(Some(ServerKind::Velocity), "3.1.0"));
    }

    /// The probe is a convenience and may be dropped; the shield may not.
    #[tokio::test]
    async fn the_agent_is_asked_for_exactly_what_was_wanted() {
        let scratch = Scratch::new("probe-agent-arg");
        let tree = tree_file(&scratch.paths, "survival");
        let jar = agent_jar(&scratch.paths);
        let (tree_s, jar_s) = (tree.display(), jar.display());

        assert_eq!(agent_arg(&scratch.paths, None, false).await, None);
        assert_eq!(
            agent_arg(&scratch.paths, Some(&tree), false).await.unwrap(),
            format!("-javaagent:{jar_s}={tree_s}")
        );
        assert_eq!(
            agent_arg(&scratch.paths, None, true).await.unwrap(),
            format!("-javaagent:{jar_s}=shield")
        );
        assert_eq!(
            agent_arg(&scratch.paths, Some(&tree), true).await.unwrap(),
            format!("-javaagent:{jar_s}=shield,{tree_s}")
        );
        // A path the agent cannot be handed costs the tree and not the shield.
        assert_eq!(
            agent_arg(&scratch.paths, Some(Path::new("/a,b/commands.json")), true).await.unwrap(),
            format!("-javaagent:{jar_s}=shield")
        );
        // And one the JVM would cut short costs both, which the caller refuses.
        let odd = Paths { root: scratch.paths.root.join("a=b") };
        assert_eq!(agent_arg(&odd, None, true).await, None);
    }

    /// The agent is committed, so the thing most likely to go wrong is it being
    /// absent or truncated — which would stop servers booting rather than
    /// degrade quietly.
    #[test]
    fn the_agent_is_present_and_is_a_jar() {
        assert!(AGENT.len() > 50_000, "agent jar looks truncated");
        let mut zip = zip::ZipArchive::new(std::io::Cursor::new(AGENT)).expect("a zip");
        let manifest = {
            use std::io::Read;
            let mut entry = zip.by_name("META-INF/MANIFEST.MF").expect("a manifest");
            let mut s = String::new();
            entry.read_to_string(&mut s).expect("readable");
            s
        };
        assert!(
            manifest.contains("Premain-Class: geode.probe.Probe"),
            "the manifest does not name the agent: {manifest}"
        );
        // Fabric Loader refuses to start a server that has two ASMs on its
        // class path, and a -javaagent jar is always on the class path. Ours
        // must therefore not be carrying one under its own name.
        assert!(
            zip.by_name("org/objectweb/asm/ClassReader.class").is_err(),
            "ASM is unshaded — this stops every Fabric server booting"
        );
        assert!(
            zip.by_name("geode/probe/zzasm/ClassReader.class").is_ok(),
            "the shaded ASM is missing"
        );
        assert!(
            zip.by_name("geode-probe-hook.jar").is_ok(),
            "the bootstrap hook jar is missing, so nothing would be woven"
        );
    }

    /// Most of the committed jar is ASM, and ASM is downloaded by
    /// `agent/build.sh`. Nothing in a `cargo test` can hash the ASM inside the
    /// bytes above, but it can read the record of which one that is — and
    /// these bytes go into every server's JVM as the earliest code in it, so
    /// having a record is the point. A version chosen here and only the bytes
    /// asked for is one host asked for something already named; asking one
    /// host which release is current and then asking the same host for it is
    /// one host trusted twice, with TLS the only thing in between.
    ///
    /// This read the *script* for the words `asm.lock` and `sha256sum` for as
    /// long as there was no `agent/asm.lock` at all — so it passed while every
    /// build took the branch that asked the repository which version to use
    /// and then wrote the lock from the answer. The pin was written down and
    /// never once in force, and the check could not tell. It reads the lock
    /// now: `include_str!` fails the build outright if the file goes away,
    /// which is the one failure the old shape could not have.
    ///
    /// A rule nothing enforces is a rule a tired afternoon skips.
    #[test]
    fn the_agents_asm_is_pinned_and_checked_against_a_digest() {
        let lock = include_str!("../../../agent/asm.lock");
        let line = lock.lines().next().expect("agent/asm.lock is empty");
        let mut fields = line.split_whitespace();
        let (Some(version), Some(digest), None) = (fields.next(), fields.next(), fields.next())
        else {
            panic!("agent/asm.lock is not one '<version> <sha256>' line: {line:?}");
        };
        assert_eq!(
            digest.len(),
            64,
            "agent/asm.lock's second field is not a SHA-256: {digest:?} (asm {version})"
        );
        assert!(
            digest.bytes().all(|b| b.is_ascii_hexdigit()),
            "agent/asm.lock's second field is not hex: {digest:?} (asm {version})"
        );

        // And a lock the script would write rather than obey pins nothing, so
        // the bootstrap branch must stay gone.
        let script = include_str!("../../../agent/build.sh");
        let code = script
            .lines()
            .filter(|line| !line.trim_start().starts_with('#'))
            .collect::<Vec<_>>()
            .join("\n");
        assert!(
            code.contains("read -r asm_version asm_sha256"),
            "agent/build.sh does not take its ASM version from agent/asm.lock"
        );
        assert!(
            !code.contains("maven-metadata.xml"),
            "agent/build.sh asks the repository which ASM release is current again, so the \
             version it checks a digest against is one that host chose"
        );
        assert!(
            !code.contains("> \"$lock\""),
            "agent/build.sh writes agent/asm.lock again, so a build records whatever it was \
             served instead of refusing it"
        );
    }

    /// The one failure the agent cannot defend against, so this side must.
    ///
    /// A jar the JVM cannot open is fatal during VM initialisation — the server
    /// does not start at all, and no `catch` inside the agent is ever reached.
    /// Verified by breaking a real server with a truncated jar, which is why
    /// [`ensure`] replaces a bad copy and refuses to hand back one it cannot
    /// open.
    #[tokio::test]
    async fn a_damaged_agent_on_disk_is_replaced_rather_than_passed_to_a_server() {
        let scratch = Scratch::new("probe-test");
        let paths = scratch.paths.clone();
        let jar = agent_jar(&paths);
        tokio::fs::create_dir_all(jar.parent().unwrap()).await.unwrap();
        tokio::fs::write(&jar, b"not a zip, and half-written at that")
            .await
            .unwrap();
        assert!(!opens_as_archive(&jar), "the setup should be broken");

        let arg = agent_arg(&paths, Some(&tree_file(&paths, "some-server")), false).await;

        assert!(arg.is_some(), "a damaged jar should be repaired, not skipped");
        assert!(
            opens_as_archive(&jar),
            "the agent left on disk must be one the JVM can open"
        );
        assert_eq!(tokio::fs::read(&jar).await.unwrap(), AGENT);
    }

    /// A data directory whose name would corrupt the flag gets no probe rather
    /// than a mangled one.
    ///
    /// `-javaagent:<jar>=<args>` is delimited by `=`, and the agent splits its
    /// own argument on `,` — so either character in a path silently truncates
    /// what the agent is told, and it would write its tree somewhere else or
    /// nowhere.
    #[tokio::test]
    async fn a_path_that_would_break_the_flag_is_declined() {
        for awkward in ["comma,dir", "equals=dir"] {
            let scratch = Scratch::new(&format!("probe-{awkward}"));
            let paths = scratch.paths.clone();
            assert_eq!(
                agent_arg(&paths, Some(&tree_file(&paths, "server")), false).await,
                None,
                "a path containing the delimiter should be refused: {awkward}"
            );
        }

        // The ordinary case still works, so the check is not simply refusing
        // everything.
        let scratch = Scratch::new("probe-plain");
        let fine = scratch.paths.clone();
        assert!(agent_arg(&fine, Some(&tree_file(&fine, "server")), false).await.is_some());
    }

    fn parse(json: &str) -> Vec<CommandNode> {
        let value: serde_json::Value = serde_json::from_str(json).unwrap();
        let mut roots = children_of(&value, 0);
        roots.retain(|n| !n.name.contains(':'));
        roots
    }

    #[test]
    fn arguments_are_described_and_literals_are_completed() {
        // The shape a real server produces, trimmed: one literal with a literal
        // child and an argument child.
        let roots = parse(
            r#"{"type":"root","children":{
                 "spark":{"type":"literal","children":{
                    "profiler":{"type":"literal","executable":true},
                    "args":{"type":"argument","parser":"brigadier:string"}}},
                 "gamemode":{"type":"literal","children":{
                    "gamemode":{"type":"argument","parser":"minecraft:gamemode"}}}}}"#,
        );
        let names: Vec<&str> = roots.iter().map(|n| n.name.as_str()).collect();
        assert_eq!(names, vec!["gamemode", "spark"]);

        let spark = &roots[1];
        assert_eq!(
            spark.children.iter().map(|c| &c.name).collect::<Vec<_>>(),
            vec!["profiler"],
            "only literals are completable"
        );
        assert_eq!(spark.args, vec!["args"]);
        // A command whose only child is an argument has nothing to complete but
        // still has something to say.
        assert!(roots[0].children.is_empty());
        assert_eq!(roots[0].args, vec!["gamemode"]);
    }

    /// A server older than Brigadier reports names and nothing else.
    ///
    /// Minecraft 1.13 introduced the command tree; before it, a server knew
    /// only a flat list of names, so that is what the probe sends back. It
    /// still completes the first word, which is the part anyone types.
    #[test]
    fn a_pre_brigadier_server_returns_names_with_no_structure() {
        let roots = parse(
            r#"{"_probe":{"format":1,"nodes":3,"legacy":true},"type":"root","children":{
                 "afk":{"type":"literal"},
                 "gamemode":{"type":"literal"},
                 "worldedit":{"type":"literal"}}}"#,
        );
        assert_eq!(
            roots.iter().map(|n| n.name.as_str()).collect::<Vec<_>>(),
            vec!["afk", "gamemode", "worldedit"]
        );
        // No argument structure exists to report, and claiming otherwise would
        // be inventing it.
        assert!(roots.iter().all(|n| n.children.is_empty() && n.args.is_empty()));
    }

    #[test]
    fn a_plugins_namespaced_twin_is_dropped() {
        let roots = parse(
            r#"{"type":"root","children":{
                 "afk":{"type":"literal"},
                 "essentials:afk":{"type":"literal"},
                 "minecraft:gamemode":{"type":"literal"}}}"#,
        );
        assert_eq!(
            roots.iter().map(|n| &n.name).collect::<Vec<_>>(),
            vec!["afk"]
        );
    }

    #[test]
    fn a_tree_that_is_missing_or_nonsense_is_simply_empty() {
        assert!(parse(r#"{"type":"root"}"#).is_empty());
        assert!(parse(r#"{}"#).is_empty());
    }

    /// The file is written from inside the server's own process, where any mod
    /// can write it too, and is read again by every screen that shows a
    /// player. Valid JSON all the way through, so the size is the only thing
    /// wrong with it.
    #[tokio::test]
    async fn a_tree_too_big_to_be_one_is_not_read() {
        let scratch = Scratch::new("probe-huge");
        let paths = scratch.paths.clone();
        let file = tree_file(&paths, "survival");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();

        let mut tree = br#"{"type":"root","children":{"list":{"type":"literal"}}}"#.to_vec();
        std::fs::write(&file, &tree).unwrap();
        assert_eq!(read(&paths, "survival").await.len(), 1);

        tree.resize(crate::server::SERVER_FILE_LIMIT as usize + 1, b' ');
        std::fs::write(&file, &tree).unwrap();
        assert!(read(&paths, "survival").await.is_empty(), "all of it was read");
    }

    /// A name is spliced into a console line when somebody completes it, and
    /// a line break in one is a second command. Brigadier takes any name a mod
    /// gives it, and the agent passes on what Brigadier has.
    #[test]
    fn a_command_whose_name_would_end_the_line_is_not_offered() {
        let roots = parse(
            r#"{"type":"root","children":{
                 "spark":{"type":"literal","children":{
                    "tps":{"type":"literal"},
                    "tps\nop mallory":{"type":"literal"}}},
                 "spark\rop mallory":{"type":"literal"},
                 "spark\nop mallory":{"type":"literal"}}}"#,
        );
        assert_eq!(
            roots.iter().map(|n| &n.name).collect::<Vec<_>>(),
            vec!["spark"]
        );
        assert_eq!(
            roots[0].children.iter().map(|n| &n.name).collect::<Vec<_>>(),
            vec!["tps"]
        );
    }

    /// Two servers starting at once, on the first run after an update, both
    /// put the agent out. They did it through one temporary file, so either
    /// could cut short what the other was about to rename into place — and
    /// the one that lost the rename started with no probe at all.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn servers_starting_together_each_get_a_whole_agent() {
        for round in 0..20 {
            let scratch = Scratch::new("probe-together");
            let starts: Vec<_> = (0..8)
                .map(|n| {
                    let paths = scratch.paths.clone();
                    tokio::spawn(async move {
                        let tree = tree_file(&paths, &format!("server-{n}"));
                        agent_arg(&paths, Some(&tree), false).await
                    })
                })
                .collect();
            for start in starts {
                assert!(
                    start.await.unwrap().is_some(),
                    "a server started without its probe in round {round}"
                );
            }
        }
    }

    /// `/execute` redirects to itself, so a real tree nests without end. The
    /// agent writes redirects as paths rather than recursing, but the depth cap
    /// is what guarantees this side terminates whatever it is handed.
    #[test]
    fn a_tree_deeper_than_anyone_types_is_cut_off() {
        let mut json = String::from(r#"{"type":"root","children":{"a":{"type":"literal""#);
        for _ in 0..40 {
            json.push_str(r#","children":{"a":{"type":"literal""#);
        }
        for _ in 0..40 {
            json.push_str("}}");
        }
        json.push_str("}}}");

        let roots = parse(&json);
        let mut depth = 0;
        let mut here = &roots;
        while let Some(first) = here.first() {
            depth += 1;
            here = &first.children;
        }
        assert_eq!(depth, MAX_DEPTH, "the cap should be what stops the walk");
    }
}
