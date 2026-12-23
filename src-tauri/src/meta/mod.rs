pub mod fabric;
pub mod forge;
pub mod piston;

use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::time::Duration;

use serde::{Deserialize, Serialize};
use tokio::sync::RwLock;

use crate::error::{Error, Result};
use crate::net::get_json;
use crate::paths::Paths;

/// Which mod loader an instance runs. `Vanilla` means none.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Loader {
    #[default]
    Vanilla,
    Fabric,
    Quilt,
    NeoForge,
    Forge,
}

impl Loader {
    pub fn as_str(self) -> &'static str {
        match self {
            Loader::Vanilla => "vanilla",
            Loader::Fabric => "fabric",
            Loader::Quilt => "quilt",
            Loader::NeoForge => "neoforge",
            Loader::Forge => "forge",
        }
    }

    pub fn display_name(self) -> &'static str {
        match self {
            Loader::Vanilla => "Vanilla",
            Loader::Fabric => "Fabric",
            Loader::Quilt => "Quilt",
            Loader::NeoForge => "NeoForge",
            Loader::Forge => "Forge",
        }
    }

    /// Loaders that can load mods from a `mods/` folder.
    pub fn supports_mods(self) -> bool {
        !matches!(self, Loader::Vanilla)
    }

    pub fn parse(s: &str) -> Option<Self> {
        match s.to_ascii_lowercase().as_str() {
            "vanilla" | "minecraft" | "" => Some(Loader::Vanilla),
            "fabric" => Some(Loader::Fabric),
            "quilt" => Some(Loader::Quilt),
            "neoforge" => Some(Loader::NeoForge),
            "forge" => Some(Loader::Forge),
            _ => None,
        }
    }
}

/// The launcher-side id for a resolved (game, loader) pair. This is the
/// directory name under `versions/` and the `--version` argument passed to the
/// game, which some mods surface in the F3 screen.
pub fn version_id(mc_version: &str, loader: Loader, loader_version: &str) -> String {
    match loader {
        Loader::Vanilla => mc_version.to_string(),
        Loader::Fabric => format!("fabric-loader-{loader_version}-{mc_version}"),
        Loader::Quilt => format!("quilt-loader-{loader_version}-{mc_version}"),
        Loader::NeoForge => forge::version_id(forge::Flavor::NeoForge, mc_version, loader_version),
        Loader::Forge => forge::version_id(forge::Flavor::Forge, mc_version, loader_version),
    }
}

// ---------------------------------------------------------------------------
// Manifest cache
// ---------------------------------------------------------------------------

/// The version manifest is ~200 KB and changes only when Mojang publishes.
/// Cache it in memory for the session and on disk as an offline fallback.
pub struct ManifestCache {
    inner: RwLock<Option<(std::time::Instant, piston::VersionManifest)>>,
}

impl ManifestCache {
    pub fn new() -> Self {
        Self {
            inner: RwLock::new(None),
        }
    }

    pub async fn get(
        &self,
        client: &reqwest::Client,
        paths: &Paths,
    ) -> Result<piston::VersionManifest> {
        if let Some((at, manifest)) = self.inner.read().await.as_ref() {
            if at.elapsed() < Duration::from_secs(600) {
                return Ok(manifest.clone());
            }
        }

        let disk = paths.cache().join("version_manifest_v2.json");
        match piston::fetch_manifest(client).await {
            Ok(manifest) => {
                if let Ok(bytes) = serde_json::to_vec(&manifest) {
                    let _ = tokio::fs::create_dir_all(&paths.cache()).await;
                    let _ = tokio::fs::write(&disk, bytes).await;
                }
                *self.inner.write().await = Some((std::time::Instant::now(), manifest.clone()));
                Ok(manifest)
            }
            Err(net_err) => {
                // Offline: an instance that is already installed should still
                // be launchable, so fall back to whatever we saw last.
                match tokio::fs::read(&disk).await {
                    Ok(bytes) => serde_json::from_slice(&bytes)
                        .map_err(|e| Error::json("cached version manifest", e)),
                    Err(_) => Err(net_err),
                }
            }
        }
    }
}

impl Default for ManifestCache {
    fn default() -> Self {
        Self::new()
    }
}

/// Fetch (and cache on disk) the vanilla version JSON for one Minecraft version.
pub async fn vanilla_version_json(
    client: &reqwest::Client,
    paths: &Paths,
    manifest: &piston::VersionManifest,
    mc_version: &str,
) -> Result<piston::VersionJson> {
    // Mojang's manifest decides which ids exist, and it decides that *above*
    // the cache rather than below it. Read the other way round, any file on
    // disk that happens to parse as a version JSON answered for an id Mojang
    // never listed, and the only thing standing between a pack-supplied
    // `mc_version` and a path was `paths`' own check — which is a check, not
    // the only one this should have.
    let entry = manifest
        .versions
        .iter()
        .find(|v| v.id == mc_version)
        .ok_or_else(|| Error::msg(format!("unknown Minecraft version '{mc_version}'")))?;

    let cached = paths.version_json(mc_version)?;
    if let Ok(bytes) = tokio::fs::read(&cached).await {
        if let Ok(v) = serde_json::from_slice::<piston::VersionJson>(&bytes) {
            return Ok(v);
        }
    }

    let json: piston::VersionJson = get_json(client, &entry.url).await?;
    tokio::fs::create_dir_all(paths.version_dir(mc_version)?).await?;
    tokio::fs::write(&cached, serde_json::to_vec_pretty(&json)?).await?;
    Ok(json)
}

/// Every file in the shared library store that Mojang pins to a SHA-1, from
/// the manifest of each Minecraft version this machine has.
///
/// All of them rather than the one being installed, because the store is
/// shared: a loader for 1.21.1 writing over a jar that 1.20.1 pins would break
/// an instance nobody is touching. The names under `versions/` are matched
/// against Mojang's list, which leaves out the merged manifests kept in the
/// same place — half of one of those is the loader's own account of itself.
pub async fn pinned_libraries(
    paths: &Paths,
    manifest: &piston::VersionManifest,
) -> Result<HashMap<PathBuf, String>> {
    let listed: HashSet<&str> = manifest.versions.iter().map(|v| v.id.as_str()).collect();
    let mut pinned = HashMap::new();
    let mut versions = tokio::fs::read_dir(paths.versions()).await?;
    while let Some(entry) = versions.next_entry().await? {
        let name = entry.file_name();
        let Some(id) = name.to_str().filter(|id| listed.contains(id)) else {
            continue;
        };
        let Ok(bytes) = tokio::fs::read(paths.version_json(id)?).await else {
            continue;
        };
        let Ok(version) = serde_json::from_slice::<piston::VersionJson>(&bytes) else {
            continue;
        };
        for downloads in version.libraries.into_iter().filter_map(|l| l.downloads) {
            for art in downloads.artifact.into_iter().chain(downloads.classifiers.into_values()) {
                let at = art.path.and_then(|path| paths.library(&path).ok());
                if let (Some(at), Some(sha1)) = (at, art.sha1) {
                    pinned.insert(at, sha1);
                }
            }
        }
    }
    Ok(pinned)
}

/// Loader builds available for a Minecraft version, newest first.
pub async fn loader_versions(
    client: &reqwest::Client,
    loader: Loader,
    mc_version: &str,
) -> Result<Vec<String>> {
    Ok(match loader {
        Loader::Vanilla => vec![],
        Loader::Fabric => fabric::loader_versions(client, fabric::Flavor::Fabric, mc_version)
            .await?
            .into_iter()
            .map(|v| v.version)
            .collect(),
        Loader::Quilt => fabric::loader_versions(client, fabric::Flavor::Quilt, mc_version)
            .await?
            .into_iter()
            .map(|v| v.version)
            .collect(),
        Loader::NeoForge => forge::versions(client, forge::Flavor::NeoForge, mc_version).await?,
        Loader::Forge => forge::versions(client, forge::Flavor::Forge, mc_version).await?,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Scratch;

    /// The pins cover every Minecraft version on the machine and nothing a
    /// loader said about itself.
    ///
    /// A merged manifest sits beside the vanilla ones under `versions/` and
    /// parses the same way, so the only thing telling them apart is whether
    /// Mojang lists the name. Counting one would let an installer pin its own
    /// bytes over somebody else's jar.
    #[tokio::test]
    async fn pins_come_from_every_minecraft_version_and_from_no_loader() {
        let scratch = Scratch::new("meta-pins");
        let paths = &scratch.paths;
        for (id, jar, sha1) in [
            ("1.21.1", "com/google/guava/guava/32.1.2-jre/guava-32.1.2-jre.jar", "aa"),
            ("1.20.1", "com/google/guava/guava/31.1-jre/guava-31.1-jre.jar", "bb"),
            ("neoforge-21.1.248", "net/neoforged/neoforge/21.1.248/neoforge.jar", "cc"),
        ] {
            let version = serde_json::json!({
                "id": id,
                "libraries": [{
                    "name": "a:b:1",
                    "downloads": {
                        "artifact": {"path": jar, "sha1": sha1, "url": "https://example.invalid/"},
                        "classifiers": {"natives-linux": {
                            "path": format!("{jar}.natives"), "sha1": sha1, "url": "https://example.invalid/"
                        }}
                    }
                }]
            });
            tokio::fs::create_dir_all(paths.version_dir(id).unwrap())
                .await
                .unwrap();
            tokio::fs::write(paths.version_json(id).unwrap(), version.to_string())
                .await
                .unwrap();
        }

        let pinned = pinned_libraries(paths, &manifest_listing(&["1.21.1", "1.20.1", "1.19.4"]))
            .await
            .expect("the pins are read off the disk");

        let mut found: Vec<(String, &str)> = pinned
            .iter()
            .map(|(path, sha1)| {
                let rel = path.strip_prefix(paths.libraries()).unwrap();
                (rel.to_string_lossy().replace('\\', "/"), sha1.as_str())
            })
            .collect();
        found.sort();
        assert_eq!(
            found,
            [
                ("com/google/guava/guava/31.1-jre/guava-31.1-jre.jar".into(), "bb"),
                ("com/google/guava/guava/31.1-jre/guava-31.1-jre.jar.natives".into(), "bb"),
                ("com/google/guava/guava/32.1.2-jre/guava-32.1.2-jre.jar".into(), "aa"),
                ("com/google/guava/guava/32.1.2-jre/guava-32.1.2-jre.jar.natives".into(), "aa"),
            ]
        );
    }

    fn manifest_listing(ids: &[&str]) -> piston::VersionManifest {
        piston::VersionManifest {
            latest: piston::LatestVersions {
                release: ids.first().unwrap_or(&"").to_string(),
                snapshot: ids.first().unwrap_or(&"").to_string(),
            },
            versions: ids
                .iter()
                .map(|id| piston::ManifestVersion {
                    id: (*id).to_string(),
                    kind: "release".into(),
                    // Nothing here is fetched: every assertion below is about
                    // what happens before a request would be made. A URL that
                    // could not be reached anyway says so.
                    url: "http://127.0.0.1:9/never-fetched.json".into(),
                    time: "2026-01-01T00:00:00+00:00".into(),
                    release_time: "2026-01-01T00:00:00+00:00".into(),
                    sha1: String::new(),
                })
                .collect(),
        }
    }

    /// The cache never answers for an id Mojang does not list.
    ///
    /// `mc_version` arrives from a modpack's `dependencies` map, and for a
    /// vanilla instance it *is* the name of the directory under `versions/`
    /// and the file inside it. The manifest lookup is the thing that says an
    /// id is real; below the cache read it was skipped entirely whenever a
    /// file at that path already parsed, so a file planted once answered for
    /// every launch afterwards. Moved above, the lookup refuses first and the
    /// cache is only consulted for an id Mojang published.
    #[tokio::test]
    async fn an_id_the_manifest_does_not_list_is_refused_even_with_a_file_in_the_cache() {
        let scratch = Scratch::new("meta-unlisted");
        let paths = &scratch.paths;
        let planted = paths.version_json("1.21.1").expect("a real id resolves");
        tokio::fs::create_dir_all(planted.parent().unwrap())
            .await
            .unwrap();
        tokio::fs::write(
            &planted,
            serde_json::to_vec(&piston::VersionJson {
                id: "1.21.1".into(),
                main_class: "net.minecraft.client.main.Main".into(),
                ..Default::default()
            })
            .unwrap(),
        )
        .await
        .unwrap();

        // A control: the same cache does answer once the manifest lists it.
        let listed = vanilla_version_json(
            &reqwest::Client::new(),
            paths,
            &manifest_listing(&["1.21.1"]),
            "1.21.1",
        )
        .await
        .expect("a listed id reads its cached file");
        assert_eq!(listed.main_class, "net.minecraft.client.main.Main");

        let refusal = vanilla_version_json(
            &reqwest::Client::new(),
            paths,
            &manifest_listing(&["1.21.4"]),
            "1.21.1",
        )
        .await
        .expect_err("an unlisted id is refused however the cache reads");
        assert!(
            refusal.to_string().contains("unknown Minecraft version"),
            "the cache answered for an id the manifest does not list: {refusal}"
        );
    }
}
