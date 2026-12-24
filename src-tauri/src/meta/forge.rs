//! NeoForge and Forge (1.13+).
//!
//! Unlike Fabric, these do not publish a ready-to-use launch profile. Their
//! installer jar carries an `install_profile.json` describing a chain of
//! *processors* — small Java programs that patch and remap the vanilla client
//! jar on the user's machine. We reimplement the client-side half of the
//! official installer: extract, fetch the processor libraries, run the chain.

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;
use sha1::{Digest, Sha1};

use crate::error::{Error, Result};
use crate::meta::piston::{Library, VersionJson};
use crate::net::{sha1_file, Download, Progress};
use crate::paths::{maven_relative_path, Paths};
use crate::sandbox::Reach;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Flavor {
    NeoForge,
    Forge,
}

const NEO_VERSIONS: &str =
    "https://maven.neoforged.net/api/maven/versions/releases/net/neoforged/neoforge";
const NEO_MAVEN: &str = "https://maven.neoforged.net/releases";
const FORGE_METADATA: &str =
    "https://maven.minecraftforge.net/net/minecraftforge/forge/maven-metadata.xml";
const FORGE_MAVEN: &str = "https://maven.minecraftforge.net";

#[derive(Debug, Deserialize)]
struct NeoVersions {
    versions: Vec<String>,
}

/// Loader builds for a Minecraft version, newest first.
pub async fn versions(
    client: &reqwest::Client,
    flavor: Flavor,
    mc_version: &str,
) -> Result<Vec<String>> {
    match flavor {
        Flavor::NeoForge => {
            let all: NeoVersions = crate::net::get_json(client, NEO_VERSIONS).await?;
            let prefix = neo_prefix(mc_version);
            let mut matched: Vec<String> = all
                .versions
                .into_iter()
                .filter(|v| v.starts_with(&prefix))
                .collect();
            matched.reverse();
            Ok(matched)
        }
        Flavor::Forge => {
            let xml = client.get(FORGE_METADATA).send().await?.text().await?;
            Ok(forge_builds(&xml, mc_version))
        }
    }
}

/// Forge's builds for a Minecraft version, by number. The feed is in no one
/// order: most versions run newest to oldest, and what has been built since
/// is added after them oldest to newest.
fn forge_builds(xml: &str, mc_version: &str) -> Vec<String> {
    let prefix = format!("{mc_version}-");
    let mut matched: Vec<String> = xml
        .split("<version>")
        .skip(1)
        .filter_map(|chunk| chunk.split("</version>").next())
        .filter(|v| v.starts_with(&prefix))
        .map(|s| s.to_string())
        .collect();
    // `1.7.10-10.13.4.1614-1.7.10`: the build is the part in the middle.
    matched.sort_by_key(|v| {
        let build = v[prefix.len()..].split('-').next().unwrap_or_default();
        let numbers: Vec<u32> = build.split('.').filter_map(|n| n.parse().ok()).collect();
        std::cmp::Reverse(numbers)
    });
    matched
}

/// NeoForge drops the leading `1.` and encodes the patch as its minor:
/// Minecraft `1.21.4` -> NeoForge `21.4.x`, and `1.21` -> `21.0.x`. A version
/// with no `1.` to drop is written out whole: `26.1` -> `26.1.0.x`.
fn neo_prefix(mc_version: &str) -> String {
    let (rest, parts) = match mc_version.strip_prefix("1.") {
        Some(rest) => (rest, 2),
        None => (mc_version, 3),
    };
    let mut numbers: Vec<&str> = rest.split('.').collect();
    numbers.resize(parts, "0");
    format!("{}.", numbers.join("."))
}

fn installer_url(flavor: Flavor, mc_version: &str, loader: &str) -> String {
    match flavor {
        Flavor::NeoForge => {
            format!("{NEO_MAVEN}/net/neoforged/neoforge/{loader}/neoforge-{loader}-installer.jar")
        }
        // Forge loader ids already include the game version (`1.20.1-47.2.0`),
        // but older releases append the game version a second time.
        Flavor::Forge => {
            let full = if loader.starts_with(mc_version) {
                loader.to_string()
            } else {
                format!("{mc_version}-{loader}")
            };
            format!("{FORGE_MAVEN}/net/minecraftforge/forge/{full}/forge-{full}-installer.jar")
        }
    }
}

pub fn version_id(flavor: Flavor, mc_version: &str, loader: &str) -> String {
    match flavor {
        Flavor::NeoForge => format!("neoforge-{loader}"),
        Flavor::Forge => {
            if loader.starts_with(mc_version) {
                format!("{loader}-forge")
            } else {
                format!("{mc_version}-forge-{loader}")
            }
        }
    }
}

// ---------------------------------------------------------------------------
// install_profile.json
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct InstallProfile {
    #[serde(default)]
    data: HashMap<String, SidedValue>,
    #[serde(default)]
    processors: Vec<Processor>,
    #[serde(default)]
    libraries: Vec<Library>,
    #[serde(default)]
    path: Option<String>,
}

#[derive(Debug, Deserialize)]
struct SidedValue {
    client: String,
    #[allow(dead_code)]
    #[serde(default)]
    server: String,
}

#[derive(Debug, Deserialize)]
struct Processor {
    /// Absent means "run on every side".
    #[serde(default)]
    sides: Option<Vec<String>>,
    jar: String,
    #[serde(default)]
    classpath: Vec<String>,
    #[serde(default)]
    args: Vec<String>,
    #[serde(default)]
    outputs: HashMap<String, String>,
}

/// Download the installer, run its client processors, and return the loader's
/// version JSON (still carrying `inheritsFrom`).
///
/// `pinned` is what [`crate::meta::pinned_libraries`] found: the files in the
/// shared store whose bytes are not this installer's to choose.
#[allow(clippy::too_many_arguments)] // the installer genuinely needs all of it
pub async fn install(
    client: &reqwest::Client,
    paths: &Paths,
    flavor: Flavor,
    mc_version: &str,
    loader: &str,
    vanilla_jar: &Path,
    pinned: HashMap<PathBuf, String>,
    java_exe: &Path,
    progress: &Progress,
) -> Result<VersionJson> {
    let installer_path = paths.loader_installer(flavor_slug(flavor), loader)?;
    let work_dir = paths.loader_work(loader)?;

    // One loader install at a time for each Minecraft version, whichever
    // loader it is. Two builds for one version share the patched game jars
    // their processors write into the library store, and two instances of one
    // build share `work_dir` as well, which the first to finish deletes. Two
    // versions share neither, and every launch comes through here, so nothing
    // waits for a version that is not its own.
    let _turn = crate::net::turn_for(
        &paths.version_dir(mc_version)?,
        progress,
        &format!("Waiting for another {mc_version} install"),
    )
    .await?;

    progress.stage("Fetching installer", 1).await;
    let url = installer_url(flavor, mc_version, loader);
    crate::net::fetch_one(client, &Download::new(url, installer_path.clone()).hash_beside()).await?;
    progress.advance(1, "installer").await;

    // Unpack in a blocking task: `zip` is synchronous and these archives run to
    // tens of megabytes.
    let installer_for_read = installer_path.clone();
    let libraries_dir = paths.libraries();
    let work_for_extract = work_dir.clone();

    let unpacked = tokio::task::spawn_blocking(move || {
        unpack_installer(&installer_for_read, &libraries_dir, &work_for_extract, &pinned)
    })
    .await
    .map_err(|e| Error::msg(format!("installer unpack panicked: {e}")))?;
    if unpacked.is_err() {
        // There is no hash to know this jar by, so one that arrived damaged is
        // only found out here — and being on disk is all the next attempt
        // would ask of it. Fetching it again is the way out of that.
        let _ = tokio::fs::remove_file(&installer_path).await;
    }
    let unpacked = unpacked?;

    let profile: InstallProfile = serde_json::from_slice(&unpacked.install_profile)
        .map_err(|e| Error::json("install_profile.json", e))?;
    let version: VersionJson = serde_json::from_slice(&unpacked.version_json)
        .map_err(|e| Error::json("version.json", e))?;
    let extracted = unpacked.extracted;

    // Processor libraries live in the same shared store as game libraries.
    progress
        .stage(
            "Downloading loader libraries",
            profile.libraries.len() as u64,
        )
        .await;
    let mut downloads = Vec::new();
    for lib in &profile.libraries {
        if let Some(d) = library_download(lib, paths)? {
            downloads.push(d);
        }
    }
    crate::net::fetch_all(client, downloads, progress, 8).await?;

    if profile.processors.is_empty() {
        return Ok(version);
    }

    // Build the substitution table the processor args are templated against.
    let mut tokens: HashMap<String, String> = HashMap::new();
    for (key, value) in &profile.data {
        tokens.insert(
            key.clone(),
            resolve_data_value(&value.client, paths, &extracted)?,
        );
    }
    tokens.insert("SIDE".into(), "client".into());
    tokens.insert("MINECRAFT_JAR".into(), path_str(vanilla_jar));
    tokens.insert("ROOT".into(), path_str(&work_dir));
    tokens.insert("INSTALLER".into(), path_str(&installer_path));
    tokens.insert("LIBRARY_DIR".into(), path_str(&paths.libraries()));

    let client_processors: Vec<&Processor> = profile
        .processors
        .iter()
        .filter(|p| match &p.sides {
            Some(sides) => sides.iter().any(|s| s == "client"),
            None => true,
        })
        .collect();

    progress
        .stage("Patching Minecraft", client_processors.len() as u64)
        .await;

    for (i, proc) in client_processors.iter().enumerate() {
        progress.check_cancelled()?;
        if outputs_valid(&proc.outputs, &tokens, paths).await? {
            progress.advance(1, "already patched").await;
            continue;
        }
        run_processor(proc, &tokens, paths, java_exe).await?;
        progress
            .advance(1, &format!("step {}/{}", i + 1, client_processors.len()))
            .await;
    }

    // `path` names the loader jar itself, which some installers only ship
    // inside the installer's embedded maven tree (already extracted above).
    if let Some(p) = &profile.path {
        let jar = paths.maven(p)?;
        if !jar.exists() {
            return Err(Error::msg(format!(
                "loader jar {p} missing after install — the installer may have changed format"
            )));
        }
    }

    let _ = tokio::fs::remove_dir_all(&work_dir).await;
    Ok(version)
}

fn flavor_slug(f: Flavor) -> &'static str {
    match f {
        Flavor::NeoForge => "neoforge",
        Flavor::Forge => "forge",
    }
}

fn path_str(p: &Path) -> String {
    p.to_string_lossy().to_string()
}

/// Pull `install_profile.json`, `version.json`, the `data/` payloads, and the
/// embedded `maven/` tree out of the installer jar.
/// What we pull out of an installer jar.
struct UnpackedInstaller {
    install_profile: Vec<u8>,
    version_json: Vec<u8>,
    /// `/data/...` payload paths as referenced by the profile, mapped to where
    /// they landed on disk.
    extracted: HashMap<String, PathBuf>,
}

fn unpack_installer(
    installer: &Path,
    libraries_dir: &Path,
    work_dir: &Path,
    pinned: &HashMap<PathBuf, String>,
) -> Result<UnpackedInstaller> {
    let file = std::fs::File::open(installer)?;
    let mut zip = zip::ZipArchive::new(file)?;

    let mut profile_raw = Vec::new();
    let mut version_raw = Vec::new();
    let mut extracted = HashMap::new();

    // Compared without regard to case, because Windows and macOS keep one file
    // where an installer can write two names. Still as paths, which have
    // already seen through a `./` and either separator.
    let any_case = |path: &Path| PathBuf::from(path.to_string_lossy().to_lowercase());
    let pinned: HashMap<PathBuf, &String> =
        pinned.iter().map(|(path, sha1)| (any_case(path), sha1)).collect();

    std::fs::create_dir_all(work_dir)?;

    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        // Separators normalised before any name is matched or joined, the way
        // `worlds::extract` does it. An installer jar written with backslashes
        // names `maven\net\...` in one `Normal` component on Linux: the
        // `maven/` prefix never matches, so the embedded library tree is
        // silently not unpacked and the loader install fails later with a
        // missing jar instead of here with a reason.
        let name = entry.name().replace('\\', "/");

        match name.as_str() {
            "install_profile.json" => {
                entry.read_to_end(&mut profile_raw)?;
                continue;
            }
            "version.json" => {
                entry.read_to_end(&mut version_raw)?;
                continue;
            }
            _ => {}
        }

        // `data/` holds binary patches referenced as `/data/client.lzma`.
        if name.starts_with("data/") {
            let rel = Path::new(&name);
            if !crate::paths::is_safe_relative(rel) {
                continue;
            }
            let dest = work_dir.join(rel);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            let mut out = std::fs::File::create(&dest)?;
            std::io::copy(&mut entry, &mut out)?;
            extracted.insert(format!("/{name}"), dest);
            continue;
        }

        // `maven/` is a pre-populated library tree — mostly the loader's own
        // universal jar, which is published nowhere else.
        if let Some(rel) = name.strip_prefix("maven/") {
            let rel_path = Path::new(rel);
            if !crate::paths::is_safe_relative(rel_path) {
                continue;
            }
            let dest = libraries_dir.join(rel_path);
            if let Some(parent) = dest.parent() {
                std::fs::create_dir_all(parent)?;
            }
            // Beside its place first, because the store is shared and every
            // launch comes through here: writing straight onto `dest` empties
            // a jar that another running game has open. Under a name with the
            // build in it, because another Minecraft version's installer can
            // be unpacking beside this one.
            let build = work_dir.file_name().unwrap_or_default().to_string_lossy();
            let part = dest.with_extension(format!("{build}.part"));
            std::io::copy(&mut entry, &mut std::fs::File::create(&part)?)?;
            let theirs = sha1_of(&part)?;

            // Where Mojang pins this path, only the bytes it pins may be here.
            // An installer arrives with nothing to check it against, and that
            // must not be a way around a hash that was checked. Real ones have
            // no use for it: 186 were looked at, across every Minecraft
            // version from 1.12 on, and they carry the loader's own jars and
            // nothing Mojang lists anywhere.
            let not_theirs = pinned
                .get(&any_case(&dest))
                .is_some_and(|sha1| !sha1.eq_ignore_ascii_case(&theirs));
            if not_theirs || sha1_of(&dest).is_ok_and(|there| there == theirs) {
                std::fs::remove_file(&part)?;
            } else {
                std::fs::rename(&part, &dest)?;
            }
        }
    }

    if profile_raw.is_empty() {
        return Err(Error::msg(
            "installer has no install_profile.json (Forge below 1.13 is not supported)",
        ));
    }
    if version_raw.is_empty() {
        return Err(Error::msg("installer has no version.json"));
    }
    Ok(UnpackedInstaller {
        install_profile: profile_raw,
        version_json: version_raw,
        extracted,
    })
}

fn sha1_of(path: &Path) -> Result<String> {
    let mut hash = Sha1::new();
    std::io::copy(&mut std::fs::File::open(path)?, &mut hash)?;
    Ok(hex::encode(hash.finalize()))
}

/// A `data` entry is one of: a maven coordinate in brackets, a path into the
/// installer jar, or a literal string.
fn resolve_data_value(
    raw: &str,
    paths: &Paths,
    extracted: &HashMap<String, PathBuf>,
) -> Result<String> {
    if let Some(coord) = raw.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Ok(path_str(&paths.maven(coord)?));
    }
    if raw.starts_with('/') {
        if let Some(p) = extracted.get(raw) {
            return Ok(path_str(p));
        }
    }
    Ok(raw.to_string())
}

/// Expand `{TOKEN}` and `[maven:coord]` in a processor argument.
fn expand_arg(raw: &str, tokens: &HashMap<String, String>, paths: &Paths) -> Result<String> {
    if let Some(coord) = raw.strip_prefix('[').and_then(|s| s.strip_suffix(']')) {
        return Ok(path_str(&paths.maven(coord)?));
    }
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(start) = rest.find('{') {
        out.push_str(&rest[..start]);
        let Some(end) = rest[start..].find('}') else {
            out.push_str(&rest[start..]);
            return Ok(out);
        };
        let key = &rest[start + 1..start + end];
        match tokens.get(key) {
            Some(v) => out.push_str(v),
            // Unknown token: leave it verbatim so the failure surfaces in the
            // processor's own error rather than as a silent empty string.
            None => out.push_str(&rest[start..start + end + 1]),
        }
        rest = &rest[start + end + 1..];
    }
    out.push_str(rest);
    Ok(out)
}

async fn outputs_valid(
    outputs: &HashMap<String, String>,
    tokens: &HashMap<String, String>,
    paths: &Paths,
) -> Result<bool> {
    if outputs.is_empty() {
        return Ok(false);
    }
    for (path_tpl, sha_tpl) in outputs {
        let path = PathBuf::from(expand_arg(path_tpl, tokens, paths)?);
        let expected = expand_arg(sha_tpl, tokens, paths)?;
        if expected.is_empty() {
            return Ok(false);
        }
        match sha1_file(&path).await {
            Ok(actual) if actual.eq_ignore_ascii_case(&expected) => {}
            _ => return Ok(false),
        }
    }
    Ok(true)
}

async fn run_processor(
    proc: &Processor,
    tokens: &HashMap<String, String>,
    paths: &Paths,
    java_exe: &Path,
) -> Result<()> {
    let jar_path = paths.maven(&proc.jar)?;
    let main_class = read_main_class(&jar_path).await?;

    let sep = if cfg!(windows) { ";" } else { ":" };
    let mut cp: Vec<String> = proc
        .classpath
        .iter()
        .map(|c| Ok(path_str(&paths.maven(c)?)))
        .collect::<Result<_>>()?;
    cp.push(path_str(&jar_path));

    let args: Vec<String> = proc
        .args
        .iter()
        .map(|a| expand_arg(a, tokens, paths))
        .collect::<Result<_>>()?;

    // A Forge processor is a jar from Forge's own manifest, run here on this
    // machine, so it gets a sandbox as a server does: the library store, which
    // is where what it makes goes, and the other things it is told about.
    let mut reach = Reach::default().write(paths.libraries());
    for (name, value) in tokens {
        reach = match name.as_str() {
            "MINECRAFT_JAR" | "INSTALLER" => reach.read(value),
            "ROOT" => reach.write(value),
            _ => reach,
        };
    }
    let output = crate::sandbox::java(paths, java_exe, Some(reach))
        .await?
        .arg("-cp")
        .arg(cp.join(sep))
        .arg(&main_class)
        .args(&args)
        .output()
        .await?;

    if !output.status.success() {
        let stderr = String::from_utf8_lossy(&output.stderr);
        let stdout = String::from_utf8_lossy(&output.stdout);
        let detail = if stderr.trim().is_empty() {
            stdout
        } else {
            stderr
        };
        let tail: String = detail.lines().rev().take(12).collect::<Vec<_>>().join("\n");
        return Err(Error::msg(format!(
            "loader install step `{main_class}` failed:\n{tail}"
        )));
    }
    Ok(())
}

async fn read_main_class(jar: &Path) -> Result<String> {
    let jar = jar.to_path_buf();
    tokio::task::spawn_blocking(move || -> Result<String> {
        let file = std::fs::File::open(&jar)
            .map_err(|e| Error::msg(format!("processor jar {}: {e}", jar.display())))?;
        let mut zip = zip::ZipArchive::new(file)?;
        let mut manifest = String::new();
        zip.by_name("META-INF/MANIFEST.MF")?
            .read_to_string(&mut manifest)?;
        manifest
            .lines()
            .find_map(|l| l.strip_prefix("Main-Class:"))
            .map(|s| s.trim().to_string())
            .ok_or_else(|| Error::msg(format!("{} has no Main-Class", jar.display())))
    })
    .await
    .map_err(|e| Error::msg(format!("reading manifest panicked: {e}")))?
}

/// Build a download for a library entry, preferring the explicit artifact URL
/// and falling back to the manifest's maven base.
fn library_download(lib: &Library, paths: &Paths) -> Result<Option<Download>> {
    if let Some(dl) = &lib.downloads {
        if let Some(art) = &dl.artifact {
            if art.url.is_empty() {
                // Supplied by the installer's embedded maven tree.
                return Ok(None);
            }
            let dest = match &art.path {
                Some(path) => paths.library(path)?,
                None => paths.maven(&lib.name)?,
            };
            return Ok(Some(
                Download::new(art.url.clone(), dest)
                    .sha1(art.sha1.clone())
                    .size(art.size)
                    .label(lib.name.clone()),
            ));
        }
    }
    let Some(base) = lib.url.clone() else {
        return Ok(None);
    };
    let rel = maven_relative_path(&lib.name)?;
    let url = format!(
        "{}/{}",
        base.trim_end_matches('/'),
        rel.to_string_lossy().replace('\\', "/")
    );
    Ok(Some(
        Download::new(url, paths.libraries().join(rel))
            .hash_beside()
            .label(lib.name.clone()),
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn neo_prefix_from_patch_version() {
        assert_eq!(neo_prefix("1.21.4"), "21.4.");
        assert_eq!(neo_prefix("1.20.2"), "20.2.");
    }

    #[test]
    fn neo_prefix_from_minor_version() {
        assert_eq!(neo_prefix("1.21"), "21.0.");
    }

    /// From 26.1 on NeoForge writes the whole Minecraft version, zero
    /// included. Matched on its first two parts, 26.1 was offered the builds
    /// for 26.1.1 and 26.1.2 as well, newest first, so theirs came top.
    #[test]
    fn neo_prefix_from_a_dated_version() {
        assert_eq!(neo_prefix("26.1"), "26.1.0.");
        assert_eq!(neo_prefix("26.1.2"), "26.1.2.");
    }

    /// The feed's own order, cut from each version's real entries: 1.16.5 runs
    /// newest to oldest, and 1.20.1 does too until the builds made since are
    /// added after them the other way round. The first of these is the one a
    /// new instance is given.
    #[test]
    fn forge_builds_are_newest_first_whatever_order_they_arrive_in() {
        let feed = |builds: &[&str]| -> String {
            builds.iter().map(|b| format!("<version>{b}</version>")).collect()
        };
        let xml = feed(&[
            "1.20.1-47.4.5",
            "1.20.1-47.4.4",
            "1.20.1-47.3.39",
            "1.20.1-47.4.28",
            "1.20.1-47.4.32",
            "1.16.5-36.2.42",
            "1.16.5-36.2.9",
            "1.16.5-36.0.0",
            "1.7.10-10.13.4.1614-1.7.10",
            "1.7.10-10.13.4.1566-1.7.10",
            "1.7.10-10.13.0.1150",
        ]);
        assert_eq!(
            forge_builds(&xml, "1.16.5"),
            ["1.16.5-36.2.42", "1.16.5-36.2.9", "1.16.5-36.0.0"]
        );
        assert_eq!(
            forge_builds(&xml, "1.20.1"),
            [
                "1.20.1-47.4.32",
                "1.20.1-47.4.28",
                "1.20.1-47.4.5",
                "1.20.1-47.4.4",
                "1.20.1-47.3.39",
            ]
        );
        assert_eq!(
            forge_builds(&xml, "1.7.10"),
            [
                "1.7.10-10.13.4.1614-1.7.10",
                "1.7.10-10.13.4.1566-1.7.10",
                "1.7.10-10.13.0.1150",
            ]
        );
    }

    #[test]
    fn forge_version_id_avoids_double_game_version() {
        assert_eq!(
            version_id(Flavor::Forge, "1.20.1", "1.20.1-47.2.0"),
            "1.20.1-47.2.0-forge"
        );
        assert_eq!(
            version_id(Flavor::Forge, "1.20.1", "47.2.0"),
            "1.20.1-forge-47.2.0"
        );
    }

    #[test]
    fn expands_tokens() {
        let paths = Paths {
            root: PathBuf::from("/root"),
        };
        let mut tokens = HashMap::new();
        tokens.insert("SIDE".to_string(), "client".to_string());
        assert_eq!(
            expand_arg("--side={SIDE}", &tokens, &paths).unwrap(),
            "--side=client"
        );
    }

    #[test]
    fn leaves_unknown_tokens_alone() {
        let paths = Paths {
            root: PathBuf::from("/root"),
        };
        let tokens = HashMap::new();
        assert_eq!(expand_arg("{NOPE}", &tokens, &paths).unwrap(), "{NOPE}");
    }

    #[test]
    fn expands_maven_brackets() {
        let paths = Paths {
            root: PathBuf::from("/root"),
        };
        let tokens = HashMap::new();
        // Built from `Paths` rather than written out, because the separator is
        // the platform's: a literal with forward slashes passes on Linux and
        // fails on Windows for a reason that has nothing to do with whether a
        // Maven coordinate expands correctly.
        let expected = paths
            .libraries()
            .join("net")
            .join("minecraft")
            .join("client")
            .join("1.20.1")
            .join("client-1.20.1-slim.jar");
        assert_eq!(
            expand_arg("[net.minecraft:client:1.20.1:slim]", &tokens, &paths).unwrap(),
            expected.to_string_lossy()
        );
    }

    /// An installer jar whose entries were written with backslashes is still
    /// unpacked, and an entry that climbs out is still refused.
    ///
    /// Not a security hole — a quiet loss, the same one `extract_trees` had.
    /// On Linux `maven\net\x\x.jar` is a single `Normal` component: the
    /// `maven/` prefix never matched, so the embedded library tree — which
    /// holds the loader's own universal jar, published nowhere else — was
    /// silently not written, and the install failed later with a missing jar
    /// instead of here with a reason.
    ///
    /// The climbing entry is the other half: normalising turns a name the
    /// component check could not see into one it can, so the check has to stay
    /// *after* it.
    #[test]
    fn an_installer_entry_named_with_backslashes_is_still_unpacked() {
        use std::io::Write;

        let scratch = crate::paths::Scratch::new("forge-backslash");
        std::fs::create_dir_all(&scratch.paths.root).unwrap();
        let installer = scratch.paths.root.join("forge-installer.jar");
        {
            let file = std::fs::File::create(&installer).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            for (name, body) in [
                ("install_profile.json", "{}"),
                ("version.json", "{}"),
                // The shape an archiver on Windows writes.
                ("maven\\net\\minecraftforge\\forge\\1.20.1-47.2.0\\forge.jar", "UNIVERSAL"),
                ("data\\client.lzma", "PATCH"),
                ("maven/..\\../climbed.jar", "CLIMBED"),
            ] {
                zip.start_file(name, options).unwrap();
                zip.write_all(body.as_bytes()).unwrap();
            }
            zip.finish().unwrap();
        }

        let libraries = scratch.paths.libraries();
        let work = scratch.paths.cache().join("forge-work").join("47.2.0");
        let unpacked = unpack_installer(&installer, &libraries, &work, &HashMap::new())
            .expect("an installer written with backslashes unpacks");

        assert_eq!(
            std::fs::read(
                libraries
                    .join("net/minecraftforge/forge/1.20.1-47.2.0/forge.jar")
            )
            .unwrap(),
            b"UNIVERSAL",
            "the embedded maven tree was silently not written"
        );
        let patch = unpacked
            .extracted
            .get("/data/client.lzma")
            .expect("the data payload is referenced under the name the profile uses");
        assert_eq!(std::fs::read(patch).unwrap(), b"PATCH");

        assert!(
            !libraries.join("../climbed.jar").exists()
                && !scratch.paths.root.join("climbed.jar").exists(),
            "normalising a name let it climb out of libraries/"
        );
    }

    /// An installer jar holding exactly these entries, where a launch looks for
    /// the one it already fetched. Nothing is downloaded when it is there.
    fn cached_installer(paths: &Paths, loader: &str, entries: &[(&str, &[u8])]) -> PathBuf {
        use std::io::Write;

        let installer = paths.loader_installer("neoforge", loader).unwrap();
        std::fs::create_dir_all(installer.parent().unwrap()).unwrap();
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&installer).unwrap());
        let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default();
        for (name, body) in entries {
            zip.start_file(*name, options).unwrap();
            zip.write_all(body).unwrap();
        }
        zip.finish().unwrap();
        installer
    }

    /// A client that can reach nothing, so a test about what happens before a
    /// request cannot make one when it goes wrong.
    fn offline() -> reqwest::Client {
        reqwest::Client::builder()
            .proxy(reqwest::Proxy::all("http://127.0.0.1:9").unwrap())
            .build()
            .unwrap()
    }

    /// What Mojang pins at a path is what stays there, and everything a real
    /// installer needs written is still written.
    ///
    /// The embedded tree went into the shared store with a truncating create,
    /// from a jar nothing was checked against, so it could stand in for a
    /// library whose hash had been checked — for every instance, not only the
    /// one being installed.
    #[test]
    fn an_installer_does_not_replace_a_library_mojang_pins() {
        let scratch = crate::paths::Scratch::new("forge-pinned");
        let paths = &scratch.paths;
        let sha1 = |bytes: &[u8]| hex::encode(Sha1::digest(bytes));
        let at = |rel: &str| paths.library(rel).unwrap();
        let put = |rel: &str, body: &[u8]| {
            std::fs::create_dir_all(at(rel).parent().unwrap()).unwrap();
            std::fs::write(at(rel), body).unwrap();
        };

        let pinned = HashMap::from([
            (at("com/guava/guava.jar"), sha1(b"MOJANG'S GUAVA")),
            (at("com/gson/gson.jar"), sha1(b"MOJANG'S GSON")),
            (at("com/netty/netty.jar"), sha1(b"MOJANG'S NETTY")),
        ]);
        put("com/guava/guava.jar", b"MOJANG'S GUAVA");
        // Left by a launch that was killed while it was writing this.
        put("net/loader/loader-universal.jar", b"UNIV");

        let installer = cached_installer(
            paths,
            "21.1.248",
            &[
                ("install_profile.json", b"{}"),
                ("version.json", b"{}"),
                // Pinned and on disk, pinned and not here yet, and the first
                // again by two names that reach the same file: one anywhere,
                // and one on Windows and macOS.
                ("maven/com/guava/guava.jar", b"SOMETHING ELSE"),
                ("maven/com/gson/gson.jar", b"SOMETHING ELSE"),
                ("maven/./com/guava/guava.jar", b"SOMETHING ELSE"),
                ("maven/COM/guava/guava.jar", b"SOMETHING ELSE"),
                // Pinned, and the very bytes the pin names.
                ("maven/com/netty/netty.jar", b"MOJANG'S NETTY"),
                ("maven/net/loader/loader-universal.jar", b"UNIVERSAL"),
                ("maven/net/loader/loader-shim.jar", b"SHIM"),
            ],
        );
        unpack_installer(
            &installer,
            &paths.libraries(),
            &paths.loader_work("21.1.248").unwrap(),
            &pinned,
        )
        .expect("the installer unpacks");

        let read = |rel: &str| std::fs::read(at(rel)).ok();
        assert_eq!(
            read("com/guava/guava.jar").as_deref(),
            Some(&b"MOJANG'S GUAVA"[..]),
            "an installer replaced a library Mojang pins"
        );
        assert_ne!(
            read("COM/guava/guava.jar").as_deref(),
            Some(&b"SOMETHING ELSE"[..]),
            "a pin was got round with a capital letter"
        );
        assert_eq!(
            read("com/gson/gson.jar"),
            None,
            "an installer put its own bytes where Mojang pins others"
        );
        for (rel, body) in [
            ("com/netty/netty.jar", &b"MOJANG'S NETTY"[..]),
            ("net/loader/loader-universal.jar", b"UNIVERSAL"),
            ("net/loader/loader-shim.jar", b"SHIM"),
        ] {
            assert_eq!(read(rel).as_deref(), Some(body), "{rel} did not arrive");
        }
        let left: Vec<_> = ["com/guava", "com/gson", "com/netty", "net/loader"]
            .iter()
            .flat_map(|dir| std::fs::read_dir(at(dir)).unwrap())
            .map(|e| e.unwrap().path())
            .filter(|p| p.extension().is_none_or(|e| e != "jar"))
            .collect();
        assert!(left.is_empty(), "left behind: {left:?}");
    }

    /// The installer is unpacked on every launch, so a jar already in place is
    /// left alone: an instance of the same loader may be running from it, and
    /// this used to empty the file under that game and fill it again.
    #[cfg(unix)]
    #[test]
    fn a_loader_jar_already_in_place_is_not_written_again() {
        use std::os::unix::fs::MetadataExt;

        let scratch = crate::paths::Scratch::new("forge-again");
        let paths = &scratch.paths;
        let jar = paths.library("net/loader/loader.jar").unwrap();
        let installer = cached_installer(
            paths,
            "21.1.248",
            &[
                ("install_profile.json", b"{}"),
                ("version.json", b"{}"),
                ("maven/net/loader/loader.jar", b"UNIVERSAL"),
            ],
        );
        let unpack = || {
            unpack_installer(
                &installer,
                &paths.libraries(),
                &paths.loader_work("21.1.248").unwrap(),
                &HashMap::new(),
            )
            .expect("the installer unpacks");
            let meta = std::fs::metadata(&jar).unwrap();
            (meta.ino(), meta.mtime(), meta.mtime_nsec())
        };
        let first = unpack();
        std::thread::sleep(std::time::Duration::from_millis(20));
        assert_eq!(first, unpack(), "the jar was written again");
    }

    /// A loader version a pack made up is refused before it is a path.
    ///
    /// It names the installer in the cache and the directory the installer is
    /// unpacked into, and that directory is deleted whole at the end. Fetching
    /// made the first one's parents before it asked for anything, so a version
    /// that no server would ever answer for still made directories.
    #[tokio::test]
    async fn a_loader_version_that_is_a_path_is_refused_before_anything_is_made() {
        let scratch = crate::paths::Scratch::new("forge-loader-path");
        let paths = Paths {
            root: scratch.paths.root.join("geode"),
        };
        for loader in ["../../../escaped/x", "..", "/tmp/x", "."] {
            let refused = install(
                &offline(),
                &paths,
                Flavor::NeoForge,
                "1.21.1",
                loader,
                Path::new("client.jar"),
                HashMap::new(),
                Path::new("java"),
                &Progress::silent("forge"),
            )
            .await
            .expect_err("a loader version that is a path was installed");
            assert!(
                refused.to_string().contains("is not a version name"),
                "refused {loader:?} for some other reason: {refused}"
            );
        }
        assert!(
            !scratch.paths.root.exists(),
            "a refused loader version still made directories"
        );
    }

    /// An installer that will not unpack is not kept.
    ///
    /// There is no hash to know it by, so being on disk is all a later launch
    /// asks of it, and a damaged one failed the same way for good.
    #[tokio::test]
    async fn an_installer_that_will_not_unpack_is_fetched_again_next_time() {
        let scratch = crate::paths::Scratch::new("forge-damaged");
        let paths = &scratch.paths;
        let installer = paths.loader_installer("neoforge", "21.1.248").unwrap();
        std::fs::create_dir_all(installer.parent().unwrap()).unwrap();
        std::fs::write(&installer, b"PK, and then the connection went").unwrap();

        install(
            &offline(),
            paths,
            Flavor::NeoForge,
            "1.21.1",
            "21.1.248",
            Path::new("client.jar"),
            HashMap::new(),
            Path::new("java"),
            &Progress::silent("forge"),
        )
        .await
        .expect_err("half an installer was installed");
        assert!(!installer.exists(), "the damaged installer is still in the cache");
    }

    /// An installer whose one processor is handed a file out of the installer.
    #[cfg(unix)]
    fn patching_installer(paths: &Paths, loader: &str) {
        std::fs::create_dir_all(&paths.root).unwrap();
        std::fs::write(paths.root.join("client.jar"), "").unwrap();
        let mut tool = std::io::Cursor::new(Vec::new());
        {
            use std::io::Write;
            let mut zip = zip::ZipWriter::new(&mut tool);
            let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default();
            zip.start_file("META-INF/MANIFEST.MF", options).unwrap();
            zip.write_all(b"Main-Class: tool.Main\n").unwrap();
            zip.finish().unwrap();
        }
        cached_installer(
            paths,
            loader,
            &[
                (
                    "install_profile.json",
                    br#"{"data": {"BINPATCH": {"client": "/data/client.lzma"}},
                         "processors": [{"jar": "net.loader:tool:1", "args": ["{BINPATCH}"]}]}"#,
                ),
                ("version.json", br#"{"id": "neoforge"}"#),
                ("data/client.lzma", b"PATCH"),
                ("maven/net/loader/tool/1/tool-1.jar", tool.get_ref()),
            ],
        );
    }

    /// A `java` that does `script` instead, once it is ready to be run.
    #[cfg(unix)]
    async fn stand_in_java(paths: &Paths, script: &str) -> PathBuf {
        use std::os::unix::fs::PermissionsExt;

        let java = paths.root.join("java.sh");
        std::fs::write(&java, format!("#!/bin/sh\n{script}\n")).unwrap();
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        // A process another test is starting right now may hold a copy of the
        // handle that wrote this, and a file open for writing cannot be run.
        let mut tried = tokio::process::Command::new(&java);
        crate::childenv::keep_geodes_own_out(&mut tried);
        while tried.status().await.is_err() {
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }
        java
    }

    /// Two instances of one loader launched together both get it.
    ///
    /// They unpack into one directory and the first to finish deletes it, so
    /// the second one's processors were handed files that had just gone. The
    /// `java` here takes a moment and then looks for the file it was given,
    /// which is all a processor has to do to be caught by it.
    #[cfg(unix)]
    #[tokio::test]
    async fn two_installs_of_one_loader_do_not_pull_the_files_from_under_each_other() {
        let scratch = crate::paths::Scratch::new("forge-together");
        let paths = &scratch.paths;
        patching_installer(paths, "21.1.248");
        // Called as `java -cp <classpath> <main class> <the file>`.
        let java = stand_in_java(paths, "sleep 0.3\ntest \"$#\" = 0 || test -f \"$4\"").await;

        let one = |after: u64| {
            let java = &java;
            async move {
                tokio::time::sleep(std::time::Duration::from_millis(after)).await;
                install(
                    &offline(),
                    paths,
                    Flavor::NeoForge,
                    "1.21.1",
                    "21.1.248",
                    &paths.root.join("client.jar"),
                    HashMap::new(),
                    java,
                    &Progress::silent("forge"),
                )
                .await
            }
        };
        let (first, second) = tokio::join!(one(0), one(150));
        first.expect("the first instance gets its loader");
        second.expect("the second instance gets it too");
    }

    /// A launch waits only for an install of its own Minecraft version, says
    /// that it is waiting, and can be cancelled while it does.
    ///
    /// One turn for every loader held up an instance that shares nothing with
    /// the one installing, for as long as that took, under a line saying it
    /// was fetching something and with a Cancel that did nothing. The first
    /// install here never gets past its patch step, so only what does not wait
    /// for it can finish.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_launch_waits_only_for_its_own_minecraft_version_and_can_stop_waiting() {
        use std::time::Duration;

        let scratch = crate::paths::Scratch::new("forge-apart");
        let paths = &scratch.paths;
        let started = paths.libraries().join("started");
        patching_installer(paths, "21.1.248");
        // Run once with nothing, to see that it can be, and then as a step.
        let java = stand_in_java(
            paths,
            &format!("test \"$#\" = 0 || {{ touch '{}'; exec sleep 5; }}", started.display()),
        )
        .await;
        for loader in ["21.1.200", "20.4.251"] {
            let nothing_to_do: &[(&str, &[u8])] = &[
                ("install_profile.json", b"{}"),
                ("version.json", br#"{"id": "neoforge"}"#),
            ];
            cached_installer(paths, loader, nothing_to_do);
        }
        let seen = std::sync::Arc::new(crate::events::Recorder::default());
        let same = Progress::new(seen.clone(), "same");
        let client = offline();
        let run = |mc: &'static str, loader: &'static str, progress: Progress| {
            let (client, java) = (&client, &java);
            async move {
                let vanilla = &paths.root.join("client.jar");
                install(
                    client, paths, Flavor::NeoForge, mc, loader, vanilla, HashMap::new(), java,
                    &progress,
                )
                .await
            }
        };

        let rest = async {
            while !started.exists() {
                tokio::time::sleep(Duration::from_millis(5)).await;
            }
            tokio::time::timeout(
                Duration::from_secs(2),
                run("1.20.4", "20.4.251", Progress::silent("other")),
            )
            .await
            .expect("an instance on another Minecraft version waited")
            .expect("and it had nothing to stop it");

            let cancel = same.cancel_flag();
            let (waited, ()) = tokio::join!(
                tokio::time::timeout(
                    Duration::from_secs(2),
                    run("1.21.1", "21.1.200", same.clone()),
                ),
                async {
                    tokio::time::sleep(Duration::from_millis(300)).await;
                    cancel.store(true, std::sync::atomic::Ordering::Relaxed);
                }
            );
            let stopped = waited.expect("Cancel did not reach an install waiting its turn");
            assert!(matches!(stopped, Err(Error::Cancelled)), "{:?}", stopped.err());
        };
        tokio::select! {
            _ = run("1.21.1", "21.1.248", Progress::silent("first")) => {
                panic!("the patch step returned, so nothing was waited for")
            }
            () = rest => {}
        }
        let stages: Vec<_> = seen.events().into_iter().map(|(_, e)| e["stage"].clone()).collect();
        assert_eq!(stages, ["Waiting for another 1.21.1 install"]);
    }
}
