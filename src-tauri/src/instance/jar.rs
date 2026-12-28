//! What a mod jar says about itself.
//!
//! The dependency graph is read from the jars rather than from Modrinth or
//! CurseForge. The jar is what the loader actually enforces, it is right even
//! when the provider's metadata is not, and it works for mods that were
//! dropped into the folder by hand. Provider data is only a fallback for jars
//! that declare nothing we can read.

use serde::{Deserialize, Serialize};

use std::collections::HashMap;
use std::io::{Cursor, Read, Seek};
use std::path::{Path, PathBuf};
use std::sync::RwLock;

/// The most a jar's manifest may inflate to before it is treated as saying
/// nothing. A real `fabric.mod.json` — or any of the others read here — is a
/// few kilobytes of declarations, and the jars this runs over come from
/// whoever runs the server a player joined.
const MANIFEST_LIMIT: u64 = 8 * 1024 * 1024;

/// The most a jar packed inside another may inflate to. Larger than a manifest
/// because the whole thing is held in memory to be opened from there. It bounds
/// the bytes, which is what the nested archive's list of files is then read
/// from; what it does not bound is the count of files that archive declares,
/// the same gap [`crate::instance::modpack::open_pack`] has.
const NESTED_JAR_LIMIT: u64 = 64 * 1024 * 1024;

/// Ids every mod depends on that no file in the folder provides. Left in, they
/// would show up as missing dependencies on literally everything.
const PLATFORM_IDS: &[&str] = &[
    "minecraft",
    "java",
    "fabricloader",
    "fabric-loader",
    "quilt_loader",
    "quiltloader",
    "neoforge",
    "forge",
    "fml",
    "javafml",
    "mcp",
];

/// Which side of the game a jar belongs on.
///
/// Only ever what the jar *declared*. There is no `Unknown` variant because
/// the absence of a declaration is not a third kind of sidedness — it is the
/// jar not saying, which is [`JarMeta::side`] being `None`. Guessing here would
/// mean a server silently missing a mod, or shipping one that does nothing.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Side {
    Client,
    Server,
    Both,
}

/// A jar's own account of what it is and what it needs.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct JarMeta {
    pub name: Option<String>,
    pub version: Option<String>,
    /// Ids the jar itself answers to: its own, plus any declared aliases.
    pub primary: Vec<String>,
    /// Ids satisfied by jars packed inside it.
    ///
    /// Held apart from [`JarMeta::primary`] because a mod carrying a copy of a
    /// library is a worse answer to "what provides this" than the library
    /// itself, when both are installed.
    pub bundled: Vec<String>,
    /// Ids it requires, platform ids aside.
    ///
    /// Deliberately still lists what the jar bundles. Fabric Loader prefers an
    /// installed copy over a packed one, so Mod Menu carrying its own
    /// fabric-resource-loader-v0 does not stop Fabric API being what actually
    /// answers for it — and that relationship is the point of the graph.
    pub requires: Vec<String>,
    /// Which side it declared itself for, if it declared one at all.
    ///
    /// `None` is the common case on NeoForge, which has no field for this —
    /// not on the mod, not on the file. The `side` key that does appear in a
    /// NeoForge manifest belongs to a `[[dependencies.*]]` entry and describes
    /// the dependency, so reading it as the mod's own side gets the answer
    /// backwards: Create marks its *flywheel* dependency CLIENT while Create
    /// itself runs on both.
    pub side: Option<Side>,
}

/// A read, stamped with the size and mtime it was valid for.
type Cached = (u64, u64, Option<JarMeta>);

/// Jar metadata keyed by path.
///
/// Reading a folder of mods means opening every jar, and the ones that bundle
/// their dependencies — Forgified Fabric API carries about fifty — mean
/// opening those too. Doing that on every visit to the Content tab would be
/// felt, and jars do not change unless the file does.
#[derive(Default)]
pub struct MetaCache {
    inner: RwLock<HashMap<PathBuf, Cached>>,
}

impl MetaCache {
    pub fn new() -> Self {
        Self::default()
    }

    /// Read `path`, reusing the last result while size and mtime are unchanged.
    pub async fn get(&self, path: &Path) -> Option<JarMeta> {
        let stamp = stamp(path).await;
        if let Some((size, mtime, meta)) = self.inner.read().ok().and_then(|m| m.get(path).cloned())
        {
            if (size, mtime) == stamp {
                return meta;
            }
        }

        let owned = path.to_path_buf();
        let meta = tokio::task::spawn_blocking(move || read(&owned))
            .await
            .ok()
            .flatten();

        if let Ok(mut map) = self.inner.write() {
            map.insert(path.to_path_buf(), (stamp.0, stamp.1, meta.clone()));
        }
        meta
    }
}

async fn stamp(path: &Path) -> (u64, u64) {
    match tokio::fs::metadata(path).await {
        Ok(m) => {
            let mtime = m
                .modified()
                .ok()
                .and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok())
                .map(|d| d.as_secs())
                .unwrap_or(0);
            (m.len(), mtime)
        }
        Err(_) => (0, 0),
    }
}

/// Read one jar. Blocking — callers go through [`MetaCache`].
pub fn read(path: &Path) -> Option<JarMeta> {
    let mut zip = crate::instance::modpack::open_pack(path).ok()?;
    let own = declaration(&mut zip);
    let bare = own.is_none();
    let mut meta = own.unwrap_or_default();

    // A bundled jar satisfies its ids without being a separate file, so those
    // ids count as provided here. Skipping this is how a mod that carries its
    // own dependencies ends up looking like it is missing them.
    bundled_ids(&mut zip, 0, &mut meta.bundled);
    // Some libraries are only a box around the mod inside them, Kotlin for
    // Forge being the one everybody meets.
    if bare && meta.bundled.is_empty() {
        return None;
    }

    normalise(&mut meta);
    Some(meta)
}

/// The ids of the jars packed inside this one, and inside those: a loader
/// unpacks them all.
fn bundled_ids<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, depth: usize, ids: &mut Vec<String>) {
    for name in nested_jar_names(zip) {
        let Some(bytes) = entry_bytes(zip, &name) else {
            continue;
        };
        let Ok(mut inner) = zip::ZipArchive::new(Cursor::new(bytes)) else {
            continue;
        };
        if let Some(nested) = declaration(&mut inner) {
            ids.extend(nested.primary);
        }
        if depth < 2 {
            bundled_ids(&mut inner, depth + 1, ids);
        }
    }
}

fn normalise(meta: &mut JarMeta) {
    for list in [&mut meta.primary, &mut meta.bundled, &mut meta.requires] {
        for id in list.iter_mut() {
            *id = id.trim().to_ascii_lowercase();
        }
        list.retain(|id| !id.is_empty());
        list.sort();
        list.dedup();
    }
    meta.bundled.retain(|id| !meta.primary.contains(id));
    meta.requires
        .retain(|id| !PLATFORM_IDS.contains(&id.as_str()));
}

fn declaration<R: Read + Seek>(zip: &mut zip::ZipArchive<R>) -> Option<JarMeta> {
    if let Some(text) =
        entry_text(zip, "fabric.mod.json").or_else(|| entry_text(zip, "quilt.mod.json"))
    {
        if let Ok(value) = serde_json::from_str::<serde_json::Value>(&text) {
            return Some(from_fabric(&value));
        }
    }
    if let Some(text) = entry_text(zip, "META-INF/neoforge.mods.toml")
        .or_else(|| entry_text(zip, "META-INF/mods.toml"))
    {
        if let Some(meta) = from_mods_toml(&text) {
            return Some(meta);
        }
    }

    // A Bukkit plugin. One jar may legitimately carry both manifests so it runs
    // on Spigot and on Paper alike; Paper reads its own first, so this does too,
    // and either way it is one thing in the graph.
    if let Some(text) = entry_text(zip, "paper-plugin.yml") {
        if let Some(meta) = from_paper_plugin(&text) {
            return Some(meta);
        }
    }
    from_plugin_yml(&entry_text(zip, "plugin.yml")?)
}

fn nested_jar_names<R: Read + Seek>(zip: &mut zip::ZipArchive<R>) -> Vec<String> {
    zip.file_names()
        .flatten()
        .filter(|n| {
            n.ends_with(".jar")
                && (n.starts_with("META-INF/jars/") || n.starts_with("META-INF/jarjar/"))
        })
        .map(|n| n.into_owned())
        .collect()
}

fn entry_text<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, name: &str) -> Option<String> {
    let mut entry = zip.by_name(name).ok()?;
    let mut s = String::new();
    // Counted as it inflates: the entry's header states a size too, and a
    // crafted jar can understate it. Reaching the limit is a jar that says
    // nothing readable, not a jar that says a great deal.
    (&mut entry)
        .take(MANIFEST_LIMIT)
        .read_to_string(&mut s)
        .ok()?;
    if s.len() as u64 == MANIFEST_LIMIT {
        return None;
    }
    Some(s)
}

fn entry_bytes<R: Read + Seek>(zip: &mut zip::ZipArchive<R>, name: &str) -> Option<Vec<u8>> {
    let mut entry = zip.by_name(name).ok()?;
    let mut buf = Vec::new();
    (&mut entry)
        .take(NESTED_JAR_LIMIT)
        .read_to_end(&mut buf)
        .ok()?;
    if buf.len() as u64 == NESTED_JAR_LIMIT {
        return None;
    }
    Some(buf)
}

// ---------------------------------------------------------------------------
// Bukkit and Paper plugin manifests
//
// These are YAML, and what we want out of them is five keys at known depths.
// That is read here rather than by pulling in a YAML parser, but "read the
// lines" is not enough on its own: a plugin.yml routinely declares a *command*
// called `version`, so keys are anchored to indentation rather than matched
// anywhere they appear.
// ---------------------------------------------------------------------------

/// Everything from `#` onwards, unless the `#` is inside quotes or butted up
/// against a value — `version: 1.0#2` has no comment in it.
fn strip_comment(line: &str) -> &str {
    let bytes = line.as_bytes();
    let mut quote: Option<u8> = None;
    for (i, &c) in bytes.iter().enumerate() {
        match quote {
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if c == b'"' || c == b'\'' => quote = Some(c),
            None if c == b'#' && (i == 0 || bytes[i - 1].is_ascii_whitespace()) => {
                return &line[..i];
            }
            None => {}
        }
    }
    line
}

fn indent_of(line: &str) -> usize {
    line.len() - line.trim_start().len()
}

/// A scalar, taken as written. Never parsed as a number: SnakeYAML reads an
/// unquoted `version: 1.20` as a float and hands back "1.2".
fn unquote(value: &str) -> String {
    let v = value.trim();
    let bytes = v.as_bytes();
    if v.len() >= 2
        && ((bytes[0] == b'"' && bytes[v.len() - 1] == b'"')
            || (bytes[0] == b'\'' && bytes[v.len() - 1] == b'\''))
    {
        return v[1..v.len() - 1].to_string();
    }
    v.to_string()
}

/// A top-level `key: value`. Only at indent zero, which is what keeps a command
/// named `version` from answering for the plugin's own.
fn root_scalar(text: &str, key: &str) -> Option<String> {
    for raw in text.lines() {
        let line = strip_comment(raw);
        if indent_of(line) != 0 {
            continue;
        }
        let Some(rest) = line.trim_end().strip_prefix(key) else {
            continue;
        };
        let Some(value) = rest.strip_prefix(':') else {
            continue;
        };
        let value = unquote(value);
        if !value.is_empty() {
            return Some(value);
        }
    }
    None
}

/// Split a flow sequence's innards on commas that are not inside quotes.
fn split_flow(inner: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut current = String::new();
    let mut quote: Option<char> = None;
    for c in inner.chars() {
        match quote {
            Some(q) if c == q => {
                quote = None;
                current.push(c);
            }
            Some(_) => current.push(c),
            None if c == '"' || c == '\'' => {
                quote = Some(c);
                current.push(c);
            }
            None if c == ',' => {
                out.push(std::mem::take(&mut current));
            }
            None => current.push(c),
        }
    }
    out.push(current);
    out.into_iter()
        .map(|s| unquote(&s))
        .filter(|s| !s.is_empty())
        .collect()
}

/// A top-level list, in either form it actually takes.
///
/// Both of these are normal, and the second is what every build plugin emits —
/// SnakeYAML puts block dashes at the *same* column as their key, so requiring
/// them to be indented further misses exactly the well-formed files:
///
/// ```yaml
/// depend: [Vault, WorldEdit]
/// softdepend:
/// - PlaceholderAPI
/// ```
fn root_list(text: &str, key: &str) -> Vec<String> {
    let lines: Vec<&str> = text.lines().map(strip_comment).collect();
    let Some(at) = lines.iter().position(|line| {
        indent_of(line) == 0
            && line
                .trim_end()
                .strip_prefix(key)
                .is_some_and(|rest| rest.starts_with(':'))
    }) else {
        return Vec::new();
    };

    let after = lines[at].trim_end().split_once(':').map(|(_, v)| v).unwrap_or("").trim();

    // Flow form, which may run past the end of its own line.
    if after.starts_with('[') {
        let mut buf = String::new();
        let mut depth = 0usize;
        for line in &lines[at..] {
            let part = if buf.is_empty() {
                line.split_once(':').map(|(_, v)| v).unwrap_or(line)
            } else {
                line
            };
            for c in part.chars() {
                if c == '[' {
                    depth += 1;
                    continue;
                }
                if c == ']' {
                    depth = depth.saturating_sub(1);
                    if depth == 0 {
                        return split_flow(&buf);
                    }
                    continue;
                }
                if depth > 0 {
                    buf.push(c);
                }
            }
        }
        return split_flow(&buf);
    }

    // Block form. Entries may sit at the key's own indent or deeper; anything
    // else at indent zero ends the list.
    let mut out = Vec::new();
    for line in &lines[at + 1..] {
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        if let Some(item) = trimmed.strip_prefix("- ").or_else(|| trimmed.strip_prefix('-')) {
            let value = unquote(item);
            if !value.is_empty() {
                out.push(value);
            }
            continue;
        }
        if indent_of(line) == 0 {
            break;
        }
    }
    out
}

/// Bukkit normalises spaces to underscores on both a plugin's own name and
/// every name it depends on, so the graph has to match the same way.
fn plugin_id(name: &str) -> String {
    name.trim().replace(' ', "_")
}

/// `plugin.yml` — Bukkit, Spigot, Purpur and every fork of them.
fn from_plugin_yml(text: &str) -> Option<JarMeta> {
    let name = root_scalar(text, "name")?;

    let mut primary = vec![plugin_id(&name)];
    // `provides` are other names this plugin answers to, exactly like an alias.
    primary.extend(root_list(text, "provides").iter().map(|p| plugin_id(p)));

    // Only `depend` is a requirement. `softdepend` is optional by definition,
    // `loadbefore` points the other way — "load me before these" — and
    // `libraries` are Maven coordinates that will never be a file in the
    // plugins folder. Treating any of those as a requirement invents missing
    // dependencies, or edges that run backwards.
    let requires = root_list(text, "depend")
        .iter()
        .map(|d| plugin_id(d))
        .collect();

    Some(JarMeta {
        name: Some(name),
        version: root_scalar(text, "version"),
        primary,
        bundled: Vec::new(),
        requires,
        // A Bukkit plugin only ever runs on a server. Nothing declares this
        // because nothing needs to.
        side: Some(Side::Server),
    })
}

/// `paper-plugin.yml` — a map rather than lists, where `required` alone decides
/// whether a dependency is hard and `load` alone decides ordering. The two are
/// independent, so hardness is never inferred from the ordering.
fn from_paper_plugin(text: &str) -> Option<JarMeta> {
    let name = root_scalar(text, "name")?;

    let lines: Vec<&str> = text.lines().map(strip_comment).collect();
    let mut requires = Vec::new();

    if let Some(at) = lines
        .iter()
        .position(|l| indent_of(l) == 0 && l.trim_end().starts_with("dependencies:"))
    {
        // Inside `dependencies`, each named plugin is a key whose block may
        // carry `required`. Anything back at indent zero ends the section.
        let mut pending: Option<(usize, String)> = None;
        let mut required = true;
        for line in &lines[at + 1..] {
            if line.trim().is_empty() {
                continue;
            }
            let indent = indent_of(line);
            if indent == 0 {
                break;
            }
            let trimmed = line.trim();

            if let Some((key_indent, plugin)) = &pending {
                if indent > *key_indent {
                    if let Some(rest) = trimmed.strip_prefix("required:") {
                        required = unquote(rest) != "false";
                    }
                    continue;
                }
                if required {
                    requires.push(plugin_id(plugin));
                }
                pending = None;
            }

            let Some((key, _)) = trimmed.split_once(':') else {
                continue;
            };
            // `bootstrap` and `server` are the two phases, not plugin names.
            if key == "bootstrap" || key == "server" {
                continue;
            }
            pending = Some((indent, key.to_string()));
            // Paper defaults a dependency to required.
            required = true;
        }
        if let Some((_, plugin)) = pending {
            if required {
                requires.push(plugin_id(&plugin));
            }
        }
    }

    Some(JarMeta {
        name: Some(name.clone()),
        version: root_scalar(text, "version"),
        primary: vec![plugin_id(&name)],
        bundled: Vec::new(),
        requires,
        // A Paper plugin only ever runs on a server.
        side: Some(Side::Server),
    })
}

/// `fabric.mod.json`, and Quilt's variant of it.
///
/// Fabric writes `depends` as an object of id to version range; Quilt writes an
/// array, whose entries may be bare ids or objects that can mark themselves
/// optional. Both shapes appear in the wild, sometimes in the same folder.
/// Fabric's `environment`, and Quilt's `minecraft.environment`.
///
/// Read from the document root in both cases — Quilt's key sits *outside*
/// `quilt_loader`, which is the object the rest of this function rebases onto.
/// The vocabularies differ too: Quilt spells the server value
/// `dedicated_server`, and `server` is not valid Quilt any more than
/// `dedicated_server` is valid Fabric. Both default to both-sides when absent.
fn declared_environment(value: &serde_json::Value) -> Option<Side> {
    let text = value
        .get("environment")
        .or_else(|| value.get("minecraft").and_then(|m| m.get("environment")))
        .and_then(|v| v.as_str())?;
    match text.to_ascii_lowercase().as_str() {
        "client" => Some(Side::Client),
        "server" | "dedicated_server" => Some(Side::Server),
        "" | "*" => Some(Side::Both),
        // An unrecognised value is the jar saying something this does not
        // understand, which is not the same as the jar saying nothing.
        _ => None,
    }
}

fn from_fabric(value: &serde_json::Value) -> JarMeta {
    let side = declared_environment(value);
    let root = value.get("quilt_loader").unwrap_or(value);
    let named = root.get("metadata").unwrap_or(root);

    let mut primary = Vec::new();
    if let Some(id) = root.get("id").and_then(|v| v.as_str()) {
        primary.push(id.to_string());
    }
    if let Some(list) = root.get("provides").and_then(|v| v.as_array()) {
        primary.extend(list.iter().filter_map(entry_id));
    }

    let mut requires = Vec::new();
    match root.get("depends") {
        Some(serde_json::Value::Object(map)) => {
            requires.extend(map.keys().cloned());
        }
        Some(serde_json::Value::Array(list)) => {
            requires.extend(
                list.iter()
                    .filter(|d| d.get("optional").and_then(|o| o.as_bool()) != Some(true))
                    .filter_map(entry_id),
            );
        }
        _ => {}
    }

    JarMeta {
        name: named
            .get("name")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        version: root
            .get("version")
            .and_then(|v| v.as_str())
            .map(str::to_string),
        primary,
        bundled: Vec::new(),
        requires,
        side,
    }
}

/// An id written either bare or as an object with an `id` field.
fn entry_id(value: &serde_json::Value) -> Option<String> {
    value
        .as_str()
        .or_else(|| value.get("id").and_then(|v| v.as_str()))
        .map(str::to_string)
}

/// `META-INF/neoforge.mods.toml`, and Forge's older `mods.toml`.
///
/// Dependencies live under `[[dependencies.<modid>]]`, one array per mod in the
/// file. Older files mark a dependency with `mandatory`, newer ones with
/// `type`, and both still ship.
fn from_mods_toml(text: &str) -> Option<JarMeta> {
    let root: toml::Table = text.parse().ok()?;
    let mods = root.get("mods")?.as_array()?;

    // Forge added a file-level `clientSideOnly` in 1.20.4. NeoForge never
    // adopted it and has nothing equivalent, so a NeoForge jar leaves this
    // `None` and the answer is honestly "it did not say".
    let side = match root.get("clientSideOnly").and_then(|v| v.as_bool()) {
        Some(true) => Some(Side::Client),
        Some(false) => Some(Side::Both),
        None => None,
    };

    let primary: Vec<String> = mods
        .iter()
        .filter_map(|m| m.get("modId").and_then(|v| v.as_str()))
        .map(str::to_string)
        .collect();

    let mut requires = Vec::new();
    if let Some(table) = root.get("dependencies").and_then(|v| v.as_table()) {
        for entries in table.values().filter_map(|v| v.as_array()) {
            for entry in entries {
                let required = match entry.get("type").and_then(|v| v.as_str()) {
                    Some(kind) => kind.eq_ignore_ascii_case("required"),
                    // Pre-`type` files; absent `mandatory` meant required.
                    None => entry
                        .get("mandatory")
                        .and_then(|v| v.as_bool())
                        .unwrap_or(true),
                };
                if required {
                    if let Some(id) = entry.get("modId").and_then(|v| v.as_str()) {
                        requires.push(id.to_string());
                    }
                }
            }
        }
    }

    let first = mods.first();
    Some(JarMeta {
        name: first
            .and_then(|m| m.get("displayName"))
            .and_then(|v| v.as_str())
            .map(str::to_string),
        version: first
            .and_then(|m| m.get("version"))
            .and_then(|v| v.as_str())
            // `${file.jarVersion}` is filled in by the loader from the jar
            // manifest, so it says nothing here.
            .filter(|v| !v.starts_with("${"))
            .map(str::to_string),
        primary,
        bundled: Vec::new(),
        requires,
        side,
    })
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::paths::Scratch;

    /// A jar with a real `fabric.mod.json`, so `read` finds its id and side.
    ///
    /// It lives here, beside the code that parses the format, because five
    /// test modules across `instance`, `server`, `share` and the command layer
    /// need one. Copied per module, a change to the shape a test needs — a
    /// `depends` block to exercise dependency edges, say — reaches one copy,
    /// that module's tests pass, and the rest quietly keep asserting against
    /// the old shape.
    pub(crate) fn fabric_jar(id: &str, environment: &str) -> Vec<u8> {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options: zip::write::SimpleFileOptions = zip::write::FileOptions::default();
        zip.start_file("fabric.mod.json", options).unwrap();
        zip.write_all(
            format!(
                r#"{{"schemaVersion":1,"id":"{id}","version":"1.0","environment":"{environment}"}}"#
            )
            .as_bytes(),
        )
        .unwrap();
        zip.finish().unwrap().into_inner()
    }

    fn parse_fabric(json: &str) -> JarMeta {
        let mut meta = from_fabric(&serde_json::from_str(json).unwrap());
        normalise(&mut meta);
        meta
    }

    // -----------------------------------------------------------------
    // Which side a jar is for, where the jar says so
    // -----------------------------------------------------------------

    #[test]
    fn fabric_declares_its_environment_at_the_root() {
        assert_eq!(
            parse_fabric(r#"{"id":"sodium","environment":"client"}"#).side,
            Some(Side::Client)
        );
        assert_eq!(
            parse_fabric(r#"{"id":"carpet","environment":"server"}"#).side,
            Some(Side::Server)
        );
        assert_eq!(
            parse_fabric(r#"{"id":"jei","environment":"*"}"#).side,
            Some(Side::Both)
        );
        // Absent means both sides, which is the spec's default — but it is the
        // jar not saying, and this reports exactly that.
        assert_eq!(parse_fabric(r#"{"id":"jei"}"#).side, None);
    }

    /// Quilt puts the key somewhere else and spells the server value
    /// differently. Reading it with Fabric's rules gets both wrong.
    #[test]
    fn quilt_declares_its_environment_outside_quilt_loader() {
        let meta = parse_fabric(
            r#"{"quilt_loader":{"id":"mymod","version":"1.0"},
                "minecraft":{"environment":"dedicated_server"}}"#,
        );
        assert_eq!(meta.side, Some(Side::Server));
        assert_eq!(meta.primary, vec!["mymod"], "the id still comes from quilt_loader");

        let client = parse_fabric(
            r#"{"quilt_loader":{"id":"m"},"minecraft":{"environment":"client"}}"#,
        );
        assert_eq!(client.side, Some(Side::Client));
    }

    #[test]
    fn forge_declares_client_only_at_the_file_level() {
        let meta = from_mods_toml(
            r#"
            modLoader = "javafml"
            clientSideOnly = true
            [[mods]]
            modId = "sodiumextras"
            "#,
        )
        .unwrap();
        assert_eq!(meta.side, Some(Side::Client));
    }

    /// The trap. A NeoForge manifest has no side of its own, but it does have
    /// a `side` on each dependency — and reading that as the mod's own side
    /// inverts the answer, since Create marks its *flywheel* dependency CLIENT
    /// while Create itself runs on both.
    #[test]
    fn a_dependencys_side_is_never_read_as_the_mods_own() {
        let meta = from_mods_toml(
            r#"
            modLoader = "javafml"
            [[mods]]
            modId = "create"
            [[dependencies.create]]
            modId = "flywheel"
            type = "required"
            side = "CLIENT"
            "#,
        )
        .unwrap();
        assert_eq!(
            meta.side, None,
            "NeoForge declares no side; the dependency's is not the mod's"
        );
        assert_eq!(meta.requires, vec!["flywheel"]);
    }

    #[test]
    fn a_bukkit_plugin_is_a_server_thing_without_having_to_say_so() {
        let meta = from_plugin_yml("name: Vault\nversion: 1.7\n").unwrap();
        assert_eq!(meta.side, Some(Side::Server));
    }

    #[test]
    fn reads_a_fabric_mod() {
        let meta = parse_fabric(
            r#"{"id":"sodium","version":"0.5.0","name":"Sodium",
                "depends":{"minecraft":">=1.21","fabricloader":"*","fabric-api":"*"}}"#,
        );
        assert_eq!(meta.name.as_deref(), Some("Sodium"));
        assert_eq!(meta.primary, vec!["sodium"]);
        // minecraft and the loader are the platform, not installed files.
        assert_eq!(meta.requires, vec!["fabric-api"]);
    }

    #[test]
    fn a_bukkit_plugin_declares_itself() {
        // Deliberately carries the traps: a command named `version` above the
        // real one, a block list at its key's own indent, and two keys that
        // look like dependencies and are not.
        let meta = from_plugin_yml(
            r#"
name: Shop Keeper
main: com.example.Main
commands:
  version:
    description: shows the version
version: '2.14.0'
depend: [Vault, WorldEdit]
softdepend:
- PlaceholderAPI
loadbefore:
  - SomeOtherPlugin
libraries:
  - com.zaxxer:HikariCP:5.1.0
"#,
        )
        .unwrap();

        assert_eq!(meta.name.as_deref(), Some("Shop Keeper"));
        // The plugin's own version, not the command that shares its name.
        assert_eq!(meta.version.as_deref(), Some("2.14.0"));
        // Bukkit matches names with spaces turned into underscores.
        assert_eq!(meta.primary, vec!["Shop_Keeper"]);
        // Only the hard list. A soft dependency is optional, `loadbefore`
        // points the other way, and a library is a Maven coordinate that will
        // never be a file in the plugins folder.
        assert_eq!(meta.requires, vec!["Vault", "WorldEdit"]);
    }

    #[test]
    fn a_plugin_that_needs_nothing_says_so() {
        let meta = from_plugin_yml("name: Solo\nversion: 1.0\ndepend: []\n").unwrap();
        assert!(meta.requires.is_empty());
        // Taken as written: parsed as a number this would come back as "1".
        assert_eq!(meta.version.as_deref(), Some("1.0"));
    }

    #[test]
    fn a_comment_is_not_part_of_the_value() {
        let meta =
            from_plugin_yml("name: Thing\nversion: 1.0\ndepend: [Vault] # for economy\n").unwrap();
        assert_eq!(meta.requires, vec!["Vault"]);
    }

    #[test]
    fn a_paper_plugin_takes_hardness_from_required_alone() {
        let meta = from_paper_plugin(
            r#"
name: ShopKeeper
version: '2.14.0'
dependencies:
  server:
    Vault:
      load: BEFORE
      required: true
    PlaceholderAPI:
      load: AFTER
      required: false
"#,
        )
        .unwrap();

        // Vault is required and PlaceholderAPI is not. Which way each one
        // loads says nothing about whether it is needed.
        assert_eq!(meta.requires, vec!["Vault"]);
        assert_eq!(meta.primary, vec!["ShopKeeper"]);
    }

    #[test]
    fn reads_quilts_array_of_dependencies() {
        let meta = parse_fabric(
            r#"{"quilt_loader":{"id":"example","version":"1.0",
                "metadata":{"name":"Example"},
                "provides":[{"id":"legacy_name"}],
                "depends":[{"id":"cloth-config"},{"id":"emi","optional":true},"quilt_loader"]}}"#,
        );
        assert_eq!(meta.name.as_deref(), Some("Example"));
        assert_eq!(meta.primary, vec!["example", "legacy_name"]);
        // Optional dependencies are the author saying "works well with", and
        // pulling them into the graph would make half a folder look required.
        assert_eq!(meta.requires, vec!["cloth-config"]);
    }

    #[test]
    fn reads_a_neoforge_mod() {
        let meta = from_mods_toml(
            r#"
            modLoader = "javafml"
            [[mods]]
            modId = "jei"
            displayName = "Just Enough Items"
            version = "19.0.0"
            [[dependencies.jei]]
            modId = "neoforge"
            type = "required"
            [[dependencies.jei]]
            modId = "cloth_config"
            type = "required"
            [[dependencies.jei]]
            modId = "emi"
            type = "optional"
            "#,
        )
        .map(|mut m| {
            normalise(&mut m);
            m
        })
        .unwrap();
        assert_eq!(meta.name.as_deref(), Some("Just Enough Items"));
        assert_eq!(meta.version.as_deref(), Some("19.0.0"));
        assert_eq!(meta.primary, vec!["jei"]);
        assert_eq!(meta.requires, vec!["cloth_config"]);
    }

    #[test]
    fn treats_a_forge_dependency_without_a_type_as_required() {
        let meta = from_mods_toml(
            r#"
            [[mods]]
            modId = "old"
            displayName = "Old Mod"
            version = "${file.jarVersion}"
            [[dependencies.old]]
            modId = "patchouli"
            [[dependencies.old]]
            modId = "jei"
            mandatory = false
            "#,
        )
        .map(|mut m| {
            normalise(&mut m);
            m
        })
        .unwrap();
        // A version the loader substitutes tells the user nothing.
        assert_eq!(meta.version, None);
        assert_eq!(meta.requires, vec!["patchouli"]);
    }

    #[test]
    fn a_bundled_id_stays_out_of_the_jars_own_identity() {
        let mut meta = JarMeta {
            primary: vec!["modmenu".into()],
            // A jar can bundle a copy of something it also names itself.
            bundled: vec!["modmenu".into(), "fabric-resource-loader-v0".into()],
            requires: vec![
                "fabric-resource-loader-v0".into(),
                "minecraft".into(),
                "sodium".into(),
            ],
            ..Default::default()
        };
        normalise(&mut meta);
        assert_eq!(meta.primary, vec!["modmenu"]);
        assert_eq!(meta.bundled, vec!["fabric-resource-loader-v0"]);
        // The requirement survives being bundled: an installed Fabric API is
        // still what the loader would use, and what the graph should show.
        assert_eq!(meta.requires, vec!["fabric-resource-loader-v0", "sodium"]);
    }

    // -----------------------------------------------------------------
    // Reading a jar off disk
    // -----------------------------------------------------------------

    fn scratch_dir(tag: &str) -> Scratch {
        let scratch = Scratch::new(&format!("jar-{tag}"));
        std::fs::create_dir_all(&scratch.paths.root).unwrap();
        scratch
    }

    fn write_jar(dest: &Path, entries: &[(&str, &[u8])]) {
        use std::io::Write;
        let mut zip = zip::ZipWriter::new(std::fs::File::create(dest).unwrap());
        let options: zip::write::SimpleFileOptions =
            zip::write::FileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        for (name, bytes) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(bytes).unwrap();
        }
        zip.finish().unwrap();
    }

    /// The jars this reads belong to whoever runs the server a player joined,
    /// and deflate turns a run of spaces into a thousandth of its size — so a
    /// manifest that arrives as kilobytes and inflates to gigabytes is a way to
    /// exhaust the player's memory from the Content tab. Padding with spaces
    /// keeps the JSON valid: only its size refuses it.
    #[test]
    fn a_manifest_too_large_to_be_real_is_not_read() {
        let scratch = scratch_dir("bigmanifest");
        let dir = scratch.paths.root.clone();
        let path = dir.join("bloated.jar");
        let declaration = br#"{"schemaVersion":1,"id":"bloated","version":"1.0"}"#;
        let padded = [declaration.as_slice(), &vec![b' '; 9 * 1024 * 1024]].concat();
        write_jar(&path, &[("fabric.mod.json", &padded)]);
        assert!(
            std::fs::metadata(&path).unwrap().len() < 1024 * 1024,
            "not a bomb"
        );

        assert_eq!(read(&path), None);
    }

    /// The other side of the same caps: a jar shaped like the ones the rest of
    /// the app's tests build — a manifest, and a library packed inside — still
    /// gives up its ids and its side. The manifest is padded to a quarter of a
    /// megabyte, well past any real one, so a cap lowered to "a manifest is
    /// kilobytes" fails here instead of quietly reading real mods as untracked.
    #[test]
    fn a_real_jars_ids_and_side_are_still_found() {
        let scratch = scratch_dir("realjar");
        let dir = scratch.paths.root.clone();
        let nested = dir.join("nested.jar");
        write_jar(
            &nested,
            &[(
                "fabric.mod.json",
                br#"{"schemaVersion":1,"id":"packed-lib","version":"1.0"}"#,
            )],
        );
        let declaration =
            br#"{"schemaVersion":1,"id":"sodium","version":"1.0","environment":"client"}"#;
        let roomy = [declaration.as_slice(), &vec![b' '; 256 * 1024]].concat();
        let path = dir.join("sodium.jar");
        write_jar(
            &path,
            &[
                ("fabric.mod.json", &roomy),
                ("META-INF/jars/nested.jar", &std::fs::read(&nested).unwrap()),
            ],
        );

        let meta = read(&path).expect("a real jar reads");
        assert_eq!(meta.primary, vec!["sodium"]);
        assert_eq!(meta.bundled, vec!["packed-lib"]);
        assert_eq!(meta.side, Some(Side::Client));
    }
}
