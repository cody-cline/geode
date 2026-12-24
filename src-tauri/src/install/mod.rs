//! Turning "I want 1.21.4 with Fabric" into a directory tree the JVM can run.

pub mod blocked;
pub mod content;
pub mod identity;

use std::collections::HashMap;
use std::io::Read;
use std::path::{Path, PathBuf};

use serde::Deserialize;

use crate::error::{Error, Result};
use crate::java;
use crate::meta::{self, piston, Loader};
use crate::net::{Download, Progress};
use crate::paths::{maven_relative_path, Paths};

const RESOURCES_BASE: &str = "https://resources.download.minecraft.net";

pub struct Installed {
    pub version_id: String,
    pub version: piston::VersionJson,
    pub java: PathBuf,
    pub natives_dir: PathBuf,
    /// The client jar to put on the classpath. For loaders this is an alias of
    /// the shared jar named after `version_id` — see [`alias_client_jar`].
    pub client_jar: PathBuf,
    /// Absolute path to the log4j config the game should use, if the version
    /// ships one.
    pub log_config: Option<PathBuf>,
}

/// Install (or verify) everything needed to launch, then return the resolved
/// launch inputs. Safe to re-run: every step short-circuits on valid files.
#[allow(clippy::too_many_arguments)]
pub async fn install_version(
    client: &reqwest::Client,
    paths: &Paths,
    manifests: &meta::ManifestCache,
    mc_version: &str,
    loader: Loader,
    loader_version: &str,
    java_override: Option<&Path>,
    progress: &Progress,
) -> Result<Installed> {
    paths.ensure_all().await?;

    progress.stage("Reading version metadata", 1).await;
    let manifest = manifests.get(client, paths).await?;
    let vanilla = meta::vanilla_version_json(client, paths, &manifest, mc_version).await?;
    progress.advance(1, mc_version).await;

    // The client jar is both a launch input and a processor input for
    // Forge/NeoForge, so it has to land before the loader install runs.
    let client_jar = paths.version_jar(mc_version)?;
    if let Some(art) = vanilla.downloads.get("client") {
        progress.stage("Downloading Minecraft", 1).await;
        crate::net::fetch_one(
            client,
            &Download::new(art.url.clone(), client_jar.clone())
                .sha1(art.sha1.clone())
                .size(art.size)
                .label(format!("minecraft {mc_version}")),
        )
        .await?;
        progress.advance(1, "client jar").await;
    }

    let required_java = java::required_major(&vanilla);
    let java_path = java::ensure(client, paths, required_java, java_override, progress).await?;

    // Layer the loader on top of vanilla.
    let version_id = meta::version_id(mc_version, loader, loader_version);
    let version = match loader {
        Loader::Vanilla => vanilla,
        Loader::Fabric | Loader::Quilt => {
            progress.stage("Fetching loader metadata", 1).await;
            let flavor = if loader == Loader::Fabric {
                meta::fabric::Flavor::Fabric
            } else {
                meta::fabric::Flavor::Quilt
            };
            let profile = meta::fabric::profile(client, flavor, mc_version, loader_version).await?;
            progress.advance(1, loader.display_name()).await;
            piston::merge_inherited(profile, vanilla)
        }
        Loader::NeoForge | Loader::Forge => {
            let flavor = if loader == Loader::NeoForge {
                meta::forge::Flavor::NeoForge
            } else {
                meta::forge::Flavor::Forge
            };
            let pinned = meta::pinned_libraries(paths, &manifest).await?;
            let profile = meta::forge::install(
                client,
                paths,
                flavor,
                mc_version,
                loader_version,
                &client_jar,
                pinned,
                &java_path,
                progress,
            )
            .await?;
            piston::merge_inherited(profile, vanilla)
        }
    };

    // Cache the merged manifest so a relaunch skips all the meta round-trips.
    tokio::fs::create_dir_all(paths.version_dir(&version_id)?).await?;
    crate::server::write_atomic(
        &paths.version_json(&version_id)?,
        &serde_json::to_vec_pretty(&version)?,
    )
    .await?;

    let client_jar = alias_client_jar(paths, &client_jar, mc_version, &version_id).await?;

    let features = launch_features();
    download_libraries(client, paths, &version, &features, progress).await?;
    let natives_dir = extract_natives(paths, &version, &features, progress).await?;
    download_assets(client, paths, &version, progress).await?;
    let log_config = download_log_config(client, paths, &version).await?;

    progress.finish().await;

    Ok(Installed {
        version_id,
        version,
        java: java_path,
        natives_dir,
        client_jar,
        log_config,
    })
}

/// Give the shared client jar a second name matching the resolved version id.
///
/// NeoForge and Forge pass `-DignoreList=client-extra,${version_name}.jar` so
/// BootstrapLauncher can keep the unpatched client jar out of the module layer.
/// That match is on the *filename*, so a jar sitting at `1.21.1.jar` while
/// `version_name` is `neoforge-21.1.248` is not excluded — and the game dies
/// with a duplicate-module error before it ever draws a frame.
///
/// A hard link keeps one copy of the ~25 MB jar on disk; a plain copy is the
/// fallback for filesystems or platforms that will not link.
async fn alias_client_jar(
    paths: &Paths,
    shared: &Path,
    mc_version: &str,
    version_id: &str,
) -> Result<PathBuf> {
    if version_id == mc_version {
        return Ok(shared.to_path_buf());
    }

    let alias = paths.version_jar(version_id)?;
    if let Ok(existing) = tokio::fs::metadata(&alias).await {
        // Re-link if the shared jar was replaced (a corrupt download redownloaded).
        let source_len = tokio::fs::metadata(shared)
            .await
            .map(|m| m.len())
            .unwrap_or(0);
        if existing.len() == source_len && source_len > 0 {
            return Ok(alias);
        }
        let _ = tokio::fs::remove_file(&alias).await;
    }

    if let Some(parent) = alias.parent() {
        tokio::fs::create_dir_all(parent).await?;
    }

    match tokio::fs::hard_link(shared, &alias).await {
        Ok(()) => Ok(alias),
        Err(_) => {
            tokio::fs::copy(shared, &alias).await?;
            Ok(alias)
        }
    }
}

/// Feature flags used when evaluating argument and library rules. We do not
/// support demo mode or quick-play yet, and custom resolution is decided per
/// launch, so this is the conservative baseline.
pub fn launch_features() -> HashMap<String, bool> {
    HashMap::new()
}

/// Where a library's jar lives in the shared store, and where to get it.
fn library_download(lib: &piston::Library, paths: &Paths) -> Result<Download> {
    if let Some(downloads) = &lib.downloads {
        if let Some(art) = &downloads.artifact {
            if !art.url.is_empty() {
                let dest = match &art.path {
                    Some(path) => paths.library(path)?,
                    None => paths.maven(&lib.name)?,
                };
                return Ok(Download::new(art.url.clone(), dest)
                    .sha1(art.sha1.clone())
                    .size(art.size)
                    .label(lib.name.clone()));
            }
        }
    }
    // Fabric/Quilt list libraries as a coordinate plus a maven base URL.
    let base = lib
        .url
        .clone()
        .unwrap_or_else(|| "https://libraries.minecraft.net/".to_string());
    let rel = maven_relative_path(&lib.name)?;
    let url = format!(
        "{}/{}",
        base.trim_end_matches('/'),
        rel.to_string_lossy().replace('\\', "/")
    );
    Ok(Download::new(url, paths.libraries().join(rel))
        .sha1(lib.sha1.clone())
        .hash_beside()
        .size(lib.size)
        .label(lib.name.clone()))
}

/// The native payload for a library on this OS, for manifests that still use
/// the legacy `natives` + `classifiers` layout.
fn native_download(
    lib: &piston::Library,
    paths: &Paths,
) -> Result<Option<(Download, Vec<String>)>> {
    let Some(classifier) = lib.native_classifier() else {
        return Ok(None);
    };
    let Some(art) = lib
        .downloads
        .as_ref()
        .and_then(|d| d.classifiers.get(&classifier))
    else {
        return Ok(None);
    };
    let dest = match &art.path {
        Some(path) => paths.library(path)?,
        None => paths.maven(&format!("{}:{}", lib.name, classifier))?,
    };
    let exclude = lib
        .extract
        .as_ref()
        .map(|e| e.exclude.clone())
        .unwrap_or_default();
    Ok(Some((
        Download::new(art.url.clone(), dest)
            .sha1(art.sha1.clone())
            .size(art.size)
            .label(format!("{} ({classifier})", lib.name)),
        exclude,
    )))
}

async fn download_libraries(
    client: &reqwest::Client,
    paths: &Paths,
    version: &piston::VersionJson,
    features: &HashMap<String, bool>,
    progress: &Progress,
) -> Result<()> {
    let mut downloads = Vec::new();
    for lib in &version.libraries {
        if !lib.is_allowed(features) {
            continue;
        }
        if let Some((native, _)) = native_download(lib, paths)? {
            downloads.push(native);
        }
        if !lib.is_native_only() {
            downloads.push(library_download(lib, paths)?);
        }
    }

    progress
        .stage("Downloading libraries", downloads.len() as u64)
        .await;
    crate::net::fetch_all(client, downloads, progress, 12).await
}

/// Unpack native `.so`/`.dll`/`.dylib` payloads into a per-version directory
/// that gets passed as `java.library.path`.
async fn extract_natives(
    paths: &Paths,
    version: &piston::VersionJson,
    features: &HashMap<String, bool>,
    progress: &Progress,
) -> Result<PathBuf> {
    let dir = paths.natives(&version.id)?;
    tokio::fs::create_dir_all(&dir).await?;
    // Every instance of this version unpacks here, and under the same names.
    let _turn = crate::net::turn(&dir).await;

    let mut jobs: Vec<(PathBuf, Vec<String>)> = Vec::new();
    for lib in &version.libraries {
        if !lib.is_allowed(features) {
            continue;
        }
        if let Some((download, exclude)) = native_download(lib, paths)? {
            jobs.push((download.dest, exclude));
        } else if lib.name.contains(":natives-") {
            // 1.19+ ships natives as ordinary rule-gated libraries.
            jobs.push((library_download(lib, paths)?.dest, Vec::new()));
        }
    }

    if jobs.is_empty() {
        return Ok(dir);
    }

    progress
        .stage("Extracting natives", jobs.len() as u64)
        .await;
    for (jar, exclude) in jobs {
        let dir = dir.clone();
        tokio::task::spawn_blocking(move || extract_native_jar(&jar, &dir, &exclude))
            .await
            .map_err(|e| Error::msg(format!("native extraction panicked: {e}")))??;
        progress.advance(1, "natives").await;
    }
    Ok(dir)
}

/// The most one native payload inside a library jar may inflate to.
///
/// These are `.so`/`.dll`/`.dylib` files. Nearly all are under two megabytes,
/// and the largest in any Minecraft release is one of 20 MB that Twitch
/// streaming brought to 1.7.3 through 1.8.9 on Windows. This is past that one
/// and still a bound, which `read_to_end` on its own was not.
const MAX_NATIVE_BYTES: u64 = 32 * 1024 * 1024;

fn extract_native_jar(jar: &Path, dest: &Path, exclude: &[String]) -> Result<()> {
    if !jar.exists() {
        return Ok(());
    }
    let file = std::fs::File::open(jar)?;
    let mut zip = zip::ZipArchive::new(file)?;

    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        if entry.is_dir() {
            continue;
        }
        let name = entry.name().to_string();

        // Manifests, signatures and the `META-INF` tree are never native code.
        if name.starts_with("META-INF/") || exclude.iter().any(|e| name.starts_with(e)) {
            continue;
        }
        let is_native = name.ends_with(".so")
            || name.ends_with(".dll")
            || name.ends_with(".dylib")
            || name.ends_with(".jnilib");
        if !is_native {
            continue;
        }

        // Flatten: the JVM only scans the top level of java.library.path.
        let Some(filename) = Path::new(&name).file_name() else {
            continue;
        };
        let out_path = dest.join(filename);
        let mut buf = Vec::new();
        // Counted on the bytes as they inflate, not on the size the entry's
        // header declares, which a crafted jar can understate. Mojang's own
        // libraries arrive sha1-pinned and are not the worry; a loader
        // manifest's are listed as a coordinate and a maven base with no
        // digest at all (`library_download`), so what lands in `libraries/`
        // for one of those is whatever that host served.
        (&mut entry).take(MAX_NATIVE_BYTES + 1).read_to_end(&mut buf)?;
        if buf.len() as u64 > MAX_NATIVE_BYTES {
            return Err(Error::msg(format!(
                "'{name}' in {} unpacks to more than {} MB, which is more than any native \
                 library is",
                jar.display(),
                MAX_NATIVE_BYTES / (1024 * 1024)
            )));
        }
        // Left alone when it is already right, and otherwise put in place by
        // name rather than written over. Every launch comes through here, and
        // a game that is running has this file mapped: written over, the code
        // it is executing changes under it and it dies on the spot.
        if std::fs::read(&out_path).is_ok_and(|there| there == buf) {
            continue;
        }
        let part = out_path.with_extension("part");
        std::fs::write(&part, buf)?;

        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mut perms = std::fs::metadata(&part)?.permissions();
            perms.set_mode(0o755);
            let _ = std::fs::set_permissions(&part, perms);
        }
        if let Err(e) = std::fs::rename(&part, &out_path) {
            let _ = std::fs::remove_file(&part);
            // Windows will not have a library replaced while a game has it
            // loaded, and one that loads is one that suits this machine, so it
            // can stay. Not a rare case: from 1.19 on, Mojang lists a jar for
            // each kind of processor and here they all come down to one name.
            if !(cfg!(windows) && out_path.exists()) {
                return Err(e.into());
            }
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------
// Assets
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct AssetIndex {
    objects: HashMap<String, AssetObject>,
    /// Versions up to 1.7.2 read assets from a plain directory tree instead of
    /// the hashed object store.
    #[serde(default)]
    r#virtual: bool,
    #[serde(default)]
    map_to_resources: bool,
}

#[derive(Debug, Deserialize)]
struct AssetObject {
    hash: String,
    size: u64,
}

impl AssetIndex {
    /// Refuse an index holding a hash that is not one.
    ///
    /// An object's hash is its name on disk as well as what its bytes are
    /// checked against: the first two characters are a directory and the whole
    /// is the file in it. Held to the shape of a SHA-1 here, once, because the
    /// two places that build that path slice the string to do it, and a slice
    /// past the end of a short one ends the whole app in a release build.
    fn check_hashes(&self) -> Result<()> {
        for (name, obj) in &self.objects {
            if obj.hash.len() != 40 || !obj.hash.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(Error::msg(format!(
                    "the asset index gives '{name}' the hash '{}', which is not a SHA-1",
                    obj.hash
                )));
            }
        }
        Ok(())
    }
}

async fn download_assets(
    client: &reqwest::Client,
    paths: &Paths,
    version: &piston::VersionJson,
    progress: &Progress,
) -> Result<()> {
    let Some(index_ref) = &version.asset_index else {
        return Ok(());
    };

    progress.stage("Fetching asset index", 1).await;
    let index_path = paths.asset_index(&index_ref.id)?;
    crate::net::fetch_one(
        client,
        &Download::new(index_ref.url.clone(), index_path.clone())
            .sha1(Some(index_ref.sha1.clone()))
            .size(Some(index_ref.size))
            .label("asset index"),
    )
    .await?;
    progress.advance(1, &index_ref.id).await;

    let raw = tokio::fs::read(&index_path).await?;
    let index: AssetIndex =
        serde_json::from_slice(&raw).map_err(|e| Error::json("asset index", e))?;
    index.check_hashes()?;

    let downloads: Vec<Download> = index
        .objects
        .iter()
        .map(|(name, obj)| {
            let prefix = &obj.hash[..2];
            Download::new(
                format!("{RESOURCES_BASE}/{prefix}/{}", obj.hash),
                paths.asset_objects().join(prefix).join(&obj.hash),
            )
            .sha1(Some(obj.hash.clone()))
            .size(Some(obj.size))
            .label(name.clone())
        })
        .collect();

    progress
        .stage("Downloading assets", downloads.len() as u64)
        .await;
    // Asset objects are small and numerous; higher concurrency pays off here.
    crate::net::fetch_all(client, downloads, progress, 24).await?;

    if index.r#virtual || index.map_to_resources {
        materialize_virtual_assets(paths, &index, &index_ref.id, progress).await?;
    }
    Ok(())
}

/// Old versions expect `assets/virtual/<index>/<name>` as real files rather
/// than the content-addressed object store.
async fn materialize_virtual_assets(
    paths: &Paths,
    index: &AssetIndex,
    index_id: &str,
    progress: &Progress,
) -> Result<()> {
    let root = paths.virtual_assets(index_id)?;
    // Every old instance reads this one tree, and a file another launch is
    // still copying is there already and not yet whole.
    let _turn = crate::net::turn(&root).await;
    progress
        .stage("Preparing legacy assets", index.objects.len() as u64)
        .await;

    for (name, obj) in &index.objects {
        let rel = Path::new(name);
        if !crate::paths::is_safe_relative(rel) {
            continue;
        }
        let dest = root.join(rel);
        if tokio::fs::metadata(&dest).await.is_ok_and(|m| m.len() == obj.size) {
            progress.advance(1, name).await;
            continue;
        }
        if let Some(parent) = dest.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        let src = paths.asset_objects().join(&obj.hash[..2]).join(&obj.hash);
        tokio::fs::copy(&src, &dest).await?;
        progress.advance(1, name).await;
    }
    Ok(())
}

/// Where the game should look for assets. Legacy indexes get the virtual tree.
pub fn assets_dir_for(paths: &Paths, version: &piston::VersionJson) -> PathBuf {
    let Some(index) = &version.asset_index else {
        return paths.assets();
    };
    // `pre-1.6` and `legacy` are the two index ids Mojang uses for the old
    // layout; checking the id avoids re-reading the index JSON at launch.
    if index.id == "pre-1.6" || index.id == "legacy" {
        paths.assets().join("virtual").join(&index.id)
    } else {
        paths.assets()
    }
}

async fn download_log_config(
    client: &reqwest::Client,
    paths: &Paths,
    version: &piston::VersionJson,
) -> Result<Option<PathBuf>> {
    let Some(logging) = &version.logging else {
        return Ok(None);
    };
    let Some(client_log) = &logging.client else {
        return Ok(None);
    };

    let dest = paths.log_config(&client_log.file.id)?;
    crate::net::fetch_one(
        client,
        &Download::new(client_log.file.url.clone(), dest.clone())
            .sha1(Some(client_log.file.sha1.clone()))
            .size(Some(client_log.file.size))
            .label("log config"),
    )
    .await?;
    Ok(Some(dest))
}

/// Every jar that belongs on the classpath, in manifest order.
pub fn classpath(
    paths: &Paths,
    version: &piston::VersionJson,
    client_jar: &Path,
    features: &HashMap<String, bool>,
) -> Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for lib in &version.libraries {
        if !lib.is_allowed(features) || lib.is_native_only() {
            continue;
        }
        out.push(library_download(lib, paths)?.dest);
    }
    // The client jar goes last so loader-patched classes shadow vanilla ones.
    out.push(client_jar.to_path_buf());
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Scratch;

    fn version(json: serde_json::Value) -> piston::VersionJson {
        serde_json::from_value(json).expect("a version manifest")
    }

    /// Every place a manifest can name for a library, tried with one that is
    /// outside the store: the jar, the native beside it, the coordinate either
    /// is worked out from when there is no path, and the classpath built from
    /// the same list.
    #[tokio::test]
    async fn a_manifest_cannot_put_a_library_outside_the_store() {
        let scratch = Scratch::new("install-escape");
        let paths = &scratch.paths;
        let client = reqwest::Client::new();
        let features = launch_features();
        let progress = Progress::silent("install");
        let elsewhere = paths.root.join("elsewhere");
        let at = |path: Option<&str>| {
            serde_json::json!({"path": path, "sha1": "0", "url": "http://127.0.0.1:9/x"})
        };
        let absolute = elsewhere.join("evil.jar");
        let absolute = absolute.to_str().unwrap();
        let named = format!("g:{}:1", elsewhere.join("evil").display());

        for library in [
            serde_json::json!({"name": "g:a:1", "downloads": {"artifact": at(Some(absolute))}}),
            serde_json::json!({"name": "g:a:1", "downloads": {"artifact": at(Some("../elsewhere/evil.jar"))}}),
            serde_json::json!({"name": named, "downloads": {"artifact": at(None)}}),
            serde_json::json!({"name": named, "url": "http://127.0.0.1:9/"}),
            serde_json::json!({
                "name": "g:a:1",
                "natives": {piston::current_os(): "natives"},
                "downloads": {"classifiers": {"natives": at(Some(absolute))}}
            }),
        ] {
            let said = library.to_string();
            let version = version(serde_json::json!({"id": "1.21.1", "libraries": [library]}));
            let refused = download_libraries(&client, paths, &version, &features, &progress)
                .await
                .expect_err(&format!("accepted {said}"));
            assert!(
                refused.to_string().contains("is not a library"),
                "{said} was refused for some other reason: {refused}"
            );
            assert!(!elsewhere.exists(), "{said} still made a directory");
        }

        // The two that read the same list again once it has been downloaded.
        let jar = version(serde_json::json!({
            "id": "1.21.1",
            "libraries": [{"name": "g:a:1:natives-linux", "downloads": {"artifact": at(Some(absolute))}}]
        }));
        assert!(classpath(paths, &jar, Path::new("client.jar"), &features).is_err());
        assert!(extract_natives(paths, &jar, &features, &progress).await.is_err());
    }

    /// The files beside the libraries are named by the same document, and one
    /// of them is written under the whole of the name it is given.
    #[tokio::test]
    async fn a_manifest_cannot_name_an_index_or_a_log_config_out_of_its_folder() {
        let scratch = Scratch::new("install-names");
        let paths = &scratch.paths;
        let client = reqwest::Client::new();
        let version = version(serde_json::json!({
            "id": "1.21.1",
            "assetIndex": {
                "id": "../../elsewhere/index", "sha1": "0", "size": 1, "url": "http://127.0.0.1:9/x"
            },
            "logging": {"client": {
                "argument": "", "type": "log4j2-xml",
                "file": {"id": "../../elsewhere/.profile", "sha1": "0", "size": 1, "url": "http://127.0.0.1:9/x"}
            }}
        }));
        let index = download_assets(&client, paths, &version, &Progress::silent("install"))
            .await
            .expect_err("an asset index was accepted under a path");
        assert!(index.to_string().contains("is not an asset index name"), "{index}");
        let log = download_log_config(&client, paths, &version)
            .await
            .expect_err("a log config was accepted under a path");
        assert!(log.to_string().contains("is not a log configuration name"), "{log}");
        assert!(!paths.root.exists(), "a refused name still made directories");
    }

    /// A hash that is not one is refused when the index is read.
    ///
    /// It is sliced to its first two characters and joined onto the object
    /// store, so an empty one was a panic — the whole app gone, in a release
    /// build — and one with a `/` in it was a path. The index is planted with
    /// the hash its manifest states, so nothing is fetched to get this far.
    #[tokio::test]
    async fn an_asset_whose_hash_is_not_a_hash_is_refused() {
        let scratch = Scratch::new("install-asset-hash");
        let paths = &scratch.paths;
        let good = "a".repeat(40);
        for hash in ["", "a", "\u{20ac}x", "/etc/cron.d/evil", "../../../elsewhere/x"] {
            let index = serde_json::json!({"objects": {
                "minecraft/lang/en_us.json": {"hash": hash, "size": 1},
                "minecraft/lang/en_gb.json": {"hash": good, "size": 1}
            }})
            .to_string();
            let at = paths.asset_index("17").unwrap();
            std::fs::create_dir_all(at.parent().unwrap()).unwrap();
            std::fs::write(&at, &index).unwrap();
            let version = version(serde_json::json!({
                "id": "1.21.1",
                "assetIndex": {
                    "id": "17", "size": index.len(), "url": "http://127.0.0.1:9/x",
                    "sha1": crate::net::sha1_file(&at).await.unwrap()
                }
            }));
            let refused = download_assets(
                &reqwest::Client::new(),
                paths,
                &version,
                &Progress::silent("install"),
            )
            .await
            .expect_err(&format!("the hash {hash:?} was accepted"));
            assert!(
                refused.to_string().contains("which is not a SHA-1"),
                "{hash:?} was refused for some other reason: {refused}"
            );
        }
        assert!(!paths.asset_objects().exists(), "a refused hash still made directories");
    }

    /// Old versions read one tree of real files between them, so a launch waits
    /// for another that is still filling it, and does not take a file for done
    /// because it is there: a copy the disk ran out under is there as well.
    #[tokio::test]
    async fn a_legacy_asset_that_is_not_whole_is_copied_again() {
        use std::time::Duration;

        let scratch = Scratch::new("install-virtual");
        let paths = &scratch.paths;
        let hash = "a".repeat(40);
        let object = paths.asset_objects().join("aa").join(&hash);
        std::fs::create_dir_all(object.parent().unwrap()).unwrap();
        std::fs::write(&object, b"a whole sound").unwrap();
        let index: AssetIndex = serde_json::from_value(serde_json::json!({
            "virtual": true,
            "objects": {"sound/step.ogg": {"hash": hash, "size": 13}}
        }))
        .unwrap();
        let root = paths.virtual_assets("legacy").unwrap();
        let dest = root.join("sound/step.ogg");
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();

        let theirs = crate::net::turn(&root).await;
        std::fs::write(&dest, b"a whole").unwrap();
        let progress = Progress::silent("install");
        let ours = materialize_virtual_assets(paths, &index, "legacy", &progress);
        tokio::pin!(ours);
        tokio::time::timeout(Duration::from_millis(100), &mut ours)
            .await
            .expect_err("it did not wait for the launch that is filling the tree");
        drop(theirs);
        ours.await.unwrap();
        assert_eq!(std::fs::read(&dest).unwrap(), b"a whole sound");
    }

    /// Fabric's own hash reaches the download, which is the only thing that
    /// can tell a library that arrived damaged from one that arrived.
    #[test]
    fn a_library_with_no_downloads_block_is_still_checked_against_its_hash() {
        let lib: piston::Library = serde_json::from_value(serde_json::json!({
            "name": "org.ow2.asm:asm:9.7.1",
            "url": "https://maven.fabricmc.net/",
            "sha1": "f0ed132a49244b042cd0e15702ab9f2ce3cc8436",
            "size": 126093
        }))
        .unwrap();
        let scratch = Scratch::new("install-fabric-hash");
        let download = library_download(&lib, &scratch.paths).unwrap();
        assert_eq!(download.sha1, lib.sha1);
        assert_eq!(download.size, lib.size);
        assert_eq!(
            download.url,
            "https://maven.fabricmc.net/org/ow2/asm/asm/9.7.1/asm-9.7.1.jar"
        );
    }

    /// A native payload is read against a ceiling, not into whatever the jar
    /// asks for.
    ///
    /// Mojang's own libraries arrive sha1-pinned, so they are not the worry.
    /// A loader manifest lists its libraries as a coordinate plus a maven base
    /// with no digest at all ([`library_download`]), so what lands in the
    /// shared `libraries/` tree for one of those is whatever that host served
    /// — and `read_to_end` then allocated however much it inflated to.
    ///
    /// The honest payload beside it is the other half: a ceiling that refused
    /// a real native would break every launch.
    #[test]
    fn a_native_payload_larger_than_any_real_one_is_refused() {
        use std::io::Write;

        let scratch = Scratch::new("natives");
        std::fs::create_dir_all(&scratch.paths.root).unwrap();
        let jar = scratch.paths.root.join("lwjgl-natives-linux.jar");
        {
            let file = std::fs::File::create(&jar).unwrap();
            let mut zip = zip::ZipWriter::new(file);
            let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default()
                .compression_method(zip::CompressionMethod::Deflated);
            zip.start_file("libhonest.so", options).unwrap();
            zip.write_all(b"ELF, more or less").unwrap();
            // As big as the biggest there is: `libmfxsw64.dll`, which every
            // Minecraft from 1.7.3 to 1.8.9 has on Windows.
            zip.start_file("libmfxsw64.dll", options).unwrap();
            zip.write_all(&vec![0u8; 20_533_656]).unwrap();
            zip.start_file("libbomb.so", options).unwrap();
            zip.write_all(&vec![0u8; MAX_NATIVE_BYTES as usize + 1]).unwrap();
            zip.finish().unwrap();
        }
        let on_disk = std::fs::metadata(&jar).unwrap().len();
        assert!(
            on_disk < MAX_NATIVE_BYTES / 100,
            "the control is wrong: the jar is {on_disk} bytes, so a check on the file's \
             own size would have caught this and it proves nothing about inflation"
        );

        let dest = scratch.paths.natives("1.21.1").expect("a real version id");
        std::fs::create_dir_all(&dest).unwrap();
        let err = extract_native_jar(&jar, &dest, &[])
            .expect_err("a native larger than any real one is refused");
        assert!(
            err.to_string().contains("more than any native library is"),
            "refused for some other reason: {err}"
        );
        assert!(
            !dest.join("libbomb.so").exists(),
            "the oversized payload was written anyway"
        );
        // The honest entries before it still landed, and are intact.
        assert_eq!(std::fs::metadata(dest.join("libmfxsw64.dll")).unwrap().len(), 20_533_656);
        assert_eq!(
            std::fs::read(dest.join("libhonest.so")).unwrap(),
            b"ELF, more or less"
        );
    }

    /// The same second launch on Windows, which refuses the write rather than
    /// letting it through: what is in use stays, and the launch goes on.
    #[cfg(windows)]
    #[test]
    fn a_native_that_is_in_use_is_left_and_does_not_stop_the_launch() {
        use std::io::Write;
        use std::os::windows::fs::OpenOptionsExt;

        let scratch = Scratch::new("natives-in-use");
        std::fs::create_dir_all(&scratch.paths.root).unwrap();
        let jar = scratch.paths.root.join("lwjgl-natives-windows-arm64.jar");
        let mut zip = zip::ZipWriter::new(std::fs::File::create(&jar).unwrap());
        let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default();
        zip.start_file("windows/arm64/org/lwjgl/lwjgl.dll", options).unwrap();
        zip.write_all(b"for another processor").unwrap();
        zip.finish().unwrap();

        let native = scratch.paths.root.join("lwjgl.dll");
        std::fs::write(&native, b"for this one").unwrap();
        // Shared for reading and nothing else, as a loaded library is.
        let loaded = std::fs::OpenOptions::new().read(true).share_mode(1).open(&native).unwrap();
        extract_native_jar(&jar, &scratch.paths.root, &[]).expect("the launch was refused");
        drop(loaded);
        assert_eq!(std::fs::read(&native).unwrap(), b"for this one");
        assert!(!native.with_extension("part").exists(), "a half was left behind");
    }

    /// Launching a second instance leaves alone the natives the first is
    /// running from.
    ///
    /// They were written over where they lay, on every launch, and a game has
    /// them mapped: the bytes were the same, and the running game died with a
    /// segmentation fault all the same. An open handle stands in for the
    /// mapping, and sees the file it opened for as long as that is not written
    /// to.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_native_a_running_game_has_open_is_not_written_over() {
        use std::io::{Seek, Write};
        use std::os::unix::fs::MetadataExt;

        let scratch = Scratch::new("natives-loaded");
        std::fs::create_dir_all(&scratch.paths.root).unwrap();
        let unpack = |body: &[u8]| {
            let jar = scratch.paths.root.join("lwjgl-natives-linux.jar");
            let mut zip = zip::ZipWriter::new(std::fs::File::create(&jar).unwrap());
            let options: zip::write::FileOptions<'_, ()> = zip::write::FileOptions::default();
            zip.start_file("linux/x64/org/lwjgl/liblwjgl.so", options).unwrap();
            zip.write_all(body).unwrap();
            zip.finish().unwrap();
            extract_native_jar(&jar, &scratch.paths.root, &[]).unwrap();
        };
        let native = scratch.paths.root.join("liblwjgl.so");
        let as_it_is = || {
            let meta = std::fs::metadata(&native).unwrap();
            (meta.ino(), meta.mtime(), meta.mtime_nsec(), meta.mode() & 0o777)
        };

        unpack(b"LWJGL");
        let mut loaded = std::fs::File::open(&native).unwrap();
        let first = as_it_is();
        assert_eq!(first.3, 0o755);
        std::thread::sleep(std::time::Duration::from_millis(20));
        unpack(b"LWJGL");
        assert_eq!(as_it_is(), first, "the same native was written again");

        unpack(b"another LWJGL");
        assert_eq!(std::fs::read(&native).unwrap(), b"another LWJGL");
        let mut still = Vec::new();
        loaded.rewind().unwrap();
        loaded.read_to_end(&mut still).unwrap();
        assert_eq!(still, b"LWJGL", "the running game's own copy changed under it");
        assert!(!native.with_extension("part").exists(), "a half was left behind");

        // The name it is written under first is one name, so two launches at
        // once take turns.
        let theirs = crate::net::turn(&scratch.paths.natives("1.21.1").unwrap()).await;
        let version = version(serde_json::json!({"id": "1.21.1", "libraries": []}));
        let (features, progress) = (launch_features(), Progress::silent("install"));
        let ours = extract_natives(&scratch.paths, &version, &features, &progress);
        tokio::pin!(ours);
        let wait = std::time::Duration::from_millis(100);
        assert!(tokio::time::timeout(wait, &mut ours).await.is_err(), "it did not wait");
        drop(theirs);
        ours.await.unwrap();
    }
}
