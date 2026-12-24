//! Finding and provisioning Java runtimes.
//!
//! Minecraft is strict about its JVM: 1.16 and below need Java 8, 1.17 needs
//! 16, 1.18–1.20.4 need 17, and 1.20.5+ need 21. Users rarely have the right
//! one, so we detect what is installed and download a matching Temurin JRE when
//! nothing fits.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::error::{Context, Error, Result};
use crate::net::{Download, Progress};
use crate::paths::Paths;

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct JavaInstall {
    pub path: PathBuf,
    pub major: u32,
    /// Full version string, e.g. `21.0.5+11`.
    pub version: String,
    pub vendor: String,
    /// True when Geode downloaded it, meaning we may also delete it.
    pub managed: bool,
}

fn java_binary_name() -> &'static str {
    if cfg!(windows) {
        "javaw.exe"
    } else {
        "java"
    }
}

/// Directories that commonly hold JVMs on each platform.
fn search_roots() -> Vec<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();

    if cfg!(target_os = "linux") {
        roots.extend(
            [
                "/usr/lib/jvm",
                "/usr/lib64/jvm",
                "/usr/java",
                "/opt/java",
                "/opt/jdk",
                "/var/lib/flatpak/runtime",
            ]
            .iter()
            .map(PathBuf::from),
        );
        if let Some(home) = dirs::home_dir() {
            roots.push(home.join(".sdkman/candidates/java"));
            roots.push(home.join(".jdks"));
            roots.push(home.join(".gradle/jdks"));
        }
    } else if cfg!(target_os = "macos") {
        roots.push(PathBuf::from("/Library/Java/JavaVirtualMachines"));
        if let Some(home) = dirs::home_dir() {
            roots.push(home.join("Library/Java/JavaVirtualMachines"));
        }
    } else {
        for base in [
            "C:\\Program Files\\Java",
            "C:\\Program Files\\Eclipse Adoptium",
        ] {
            roots.push(PathBuf::from(base));
        }
    }
    roots
}

/// Written into a runtime Geode downloaded once all of it is there.
///
/// A `java` that answers `-version` is not proof of that: an unpack cut short
/// can leave one that starts and is missing what a game will ask it for.
const WHOLE: &str = ".geode-unpacked";

/// Candidate `java` executables: the search roots (one level deep, plus the
/// macOS `Contents/Home` layout), `JAVA_HOME`, and whatever is on `PATH`.
fn candidate_binaries(paths: &Paths) -> Vec<PathBuf> {
    let mut out = Vec::new();
    let bin = java_binary_name();

    let mut roots = search_roots();
    roots.push(paths.java());
    // Temurin's archives hold everything under one directory named for the
    // exact build, so a runtime Geode unpacked is one level further down than
    // the others: `java/temurin-21/jdk-21.0.5+11-jre/bin/java`.
    if let Ok(managed) = std::fs::read_dir(paths.java()) {
        roots.extend(
            managed
                .flatten()
                .map(|dir| dir.path())
                .filter(|dir| dir.join(WHOLE).is_file()),
        );
    }

    for root in roots {
        let Ok(entries) = std::fs::read_dir(&root) else {
            continue;
        };
        for entry in entries.flatten() {
            let dir = entry.path();
            if !dir.is_dir() {
                continue;
            }
            for rel in ["bin", "jre/bin", "Contents/Home/bin"] {
                let candidate = dir.join(rel).join(bin);
                if candidate.is_file() {
                    out.push(candidate);
                }
            }
        }
    }

    if let Some(home) = std::env::var_os("JAVA_HOME") {
        let candidate = PathBuf::from(home).join("bin").join(bin);
        if candidate.is_file() {
            out.push(candidate);
        }
    }

    if let Some(path_var) = std::env::var_os("PATH") {
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(bin);
            if candidate.is_file() {
                out.push(candidate);
            }
        }
    }
    out
}

/// Ask a JVM what it is. `java -version` writes to stderr, and the first line
/// looks like `openjdk version "21.0.5" 2024-10-15`.
async fn probe(binary: &Path) -> Option<JavaInstall> {
    let out = tokio::process::Command::new(binary)
        .arg("-version")
        .output()
        .await
        .ok()?;
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stderr),
        String::from_utf8_lossy(&out.stdout)
    );

    let first = text.lines().next()?;
    let version = first.split('"').nth(1)?.to_string();
    let major = parse_major(&version)?;

    let vendor = text
        .lines()
        .nth(1)
        .and_then(|l| l.split_whitespace().next())
        .unwrap_or("Unknown")
        .to_string();

    Some(JavaInstall {
        path: binary.to_path_buf(),
        major,
        version,
        vendor,
        managed: false,
    })
}

/// `1.8.0_412` -> 8, `21.0.5` -> 21.
pub fn parse_major(version: &str) -> Option<u32> {
    let mut parts = version.split(['.', '_', '-', '+']);
    let first = parts.next()?;
    if first == "1" {
        parts.next()?.parse().ok()
    } else {
        first.parse().ok()
    }
}

/// Where a path leads once every link in it is followed, or the path as it
/// stands when that cannot be asked.
///
/// Windows answers with `\\?\` in front, which is taken off again: nobody
/// writes a path that way, [`Paths`] included. `\\?\UNC\`, a network share,
/// is another shape and is left as it came.
pub(crate) fn resolved(path: &Path) -> PathBuf {
    let Ok(real) = std::fs::canonicalize(path) else {
        return path.to_path_buf();
    };
    match real.to_str().and_then(|p| p.strip_prefix(r"\\?\")) {
        Some(plain) if !plain.starts_with("UNC") => PathBuf::from(plain),
        _ => real,
    }
}

/// The folder of each Java that is not one of the system's, by its real name
/// and by the one it was found under, for a program that is to be shown the
/// system and those.
pub(crate) fn homes(paths: &Paths) -> Vec<PathBuf> {
    candidate_binaries(paths)
        .into_iter()
        .flat_map(|java| [resolved(&java), java])
        .filter_map(|java| Some(java.parent()?.parent()?.to_path_buf()))
        .filter(|home| !home.starts_with("/usr") && crate::sandbox::is_java(home))
        .collect()
}

/// Every distinct JVM we can find, sorted newest-major first.
pub async fn detect(paths: &Paths) -> Vec<JavaInstall> {
    // Resolved because what it is compared with is: a data folder reached
    // through a link would otherwise hold no runtime of Geode's own.
    let managed_root = resolved(&paths.java());
    let mut seen = HashSet::new();
    let mut found = Vec::new();

    for binary in candidate_binaries(paths) {
        // Resolve symlinks so `/usr/bin/java` and the JVM it points at do not
        // both show up in the picker.
        let canonical = resolved(&binary);
        if !seen.insert(canonical.clone()) {
            continue;
        }
        if let Some(mut install) = probe(&canonical).await {
            install.managed = canonical.starts_with(&managed_root);
            found.push(install);
        }
    }

    found.sort_by(|a, b| b.major.cmp(&a.major).then(a.path.cmp(&b.path)));
    found
}

/// The Java major version a given Minecraft version needs. The version JSON
/// states this directly for 1.17+; older versions predate the field and want 8.
pub fn required_major(version: &crate::meta::piston::VersionJson) -> u32 {
    version
        .java_version
        .as_ref()
        .map(|j| j.major_version)
        .unwrap_or(8)
}

// ---------------------------------------------------------------------------
// Provisioning
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct AdoptiumAsset {
    binary: AdoptiumBinary,
    #[serde(default)]
    release_name: String,
}

#[derive(Debug, Deserialize)]
struct AdoptiumBinary {
    package: AdoptiumPackage,
}

#[derive(Debug, Deserialize)]
struct AdoptiumPackage {
    link: String,
    /// The archive's SHA-256, which Adoptium publishes beside every binary.
    /// Read because the same response hands us the URL: without it, nothing
    /// about these bytes is checked beyond their length.
    #[serde(default)]
    checksum: Option<String>,
    #[serde(default)]
    size: Option<u64>,
}

/// The SHA-256 Adoptium published for a download, or the refusal to install a
/// runtime there is no way to check.
///
/// A missing checksum refuses rather than falling back to the size check. What
/// this guards against is a tampered answer from Adoptium — a proxy, a CDN, a
/// CA — and that same answer can leave the `checksum` field out as easily as
/// it can swap the bytes, so a fallback would hand the whole check back to
/// whoever wanted it gone. An empty string counts as absent: it is a hash that
/// can never match, and "expected ''" is not something to show anybody. The
/// value itself is passed on exactly as it arrived, because that is what
/// `Download::sha256` compares against.
///
/// A function of its own so that [`tests::a_download_with_no_checksum_is_refused`]
/// can reach the refusal without a stub of the API to ask.
fn published_checksum(package: &AdoptiumPackage, major: u32) -> Result<String> {
    package
        .checksum
        .clone()
        .filter(|c| !c.trim().is_empty())
        .ok_or_else(|| {
            Error::msg(format!(
                "Pick a Java {major} already on this machine under Settings → Java & Memory, or \
                 try again later. Adoptium published no checksum for its Java {major} download, \
                 and Geode will not install a runtime it cannot check against one."
            ))
        })
}

fn adoptium_os() -> &'static str {
    if cfg!(target_os = "windows") {
        "windows"
    } else if cfg!(target_os = "macos") {
        "mac"
    } else {
        "linux"
    }
}

fn adoptium_arch() -> Result<&'static str> {
    Ok(match std::env::consts::ARCH {
        "x86_64" => "x64",
        "aarch64" => "aarch64",
        "arm" => "arm",
        "x86" => "x86",
        other => {
            return Err(Error::msg(format!(
                "no prebuilt Java runtime for this CPU architecture ({other})"
            )))
        }
    })
}

/// Geode's own Temurin JRE for the requested major version, whatever else the
/// machine has.
pub async fn provision(
    client: &reqwest::Client,
    paths: &Paths,
    major: u32,
    progress: &Progress,
) -> Result<JavaInstall> {
    ensure_from(client, ADOPTIUM_API, paths, major, "jre", progress, |j| j.managed).await
}

const ADOPTIUM_API: &str = "https://api.adoptium.net/v3";

/// Where Geode keeps the runtime of one major version it downloaded.
///
/// A JDK is kept apart from the JRE of the same version: they are different
/// downloads, and letting one overwrite the other would mean whichever was
/// fetched last decides whether compiling works.
fn managed_dir(paths: &Paths, major: u32, image: &str) -> PathBuf {
    paths.java().join(if image == "jdk" {
        format!("temurin-{major}-jdk")
    } else {
        format!("temurin-{major}")
    })
}

/// Download and unpack a Temurin runtime, choosing Adoptium's image type.
///
/// `jre` runs things and is all a Minecraft server needs. `jdk` additionally
/// carries a compiler, which SpigotMC's BuildTools requires because it builds
/// Spigot from source rather than downloading it.
///
/// For [`ensure_from`] alone, which has taken the turn this needs: it deletes
/// the directory it is about to fill.
async fn download_runtime(
    client: &reqwest::Client,
    api: &str,
    paths: &Paths,
    major: u32,
    image: &str,
    progress: &Progress,
) -> Result<JavaInstall> {
    progress.stage(&format!("Finding Java {major}"), 1).await;

    let (arch, os) = (adoptium_arch()?, adoptium_os());
    let builds = |image: &str| {
        format!(
            "{api}/assets/latest/{major}/hotspot?architecture={arch}&image_type={image}&os={os}&vendor=eclipse"
        )
    };
    // Not when the request went nowhere, which is this computer's connection
    // and says so itself.
    let down = |why| match why {
        Error::Http(_) => why,
        why => Error::msg(format!(
            "Try again later, or pick a Java {major} already on this machine under Settings → \
             Java & Memory. The download is down at Adoptium, where Geode gets Java from: {why}"
        )),
    };
    let mut assets: Vec<AdoptiumAsset> =
        crate::net::get_json(client, &builds(image)).await.map_err(down)?;
    // Some majors only ever came out as a JDK. 16 is one, and it is the Java
    // Minecraft 1.17 asks for. A JDK runs whatever a JRE does.
    if assets.is_empty() && image == "jre" {
        assets = crate::net::get_json(client, &builds("jdk")).await.map_err(down)?;
    }
    let asset = assets.into_iter().next().ok_or_else(|| {
        Error::msg(format!(
            "Adoptium has no Java {major} build for this system"
        ))
    })?;

    // Read before anything is removed or downloaded: a refusal must not first
    // delete an install that was working. Why it is a refusal rather than a
    // fallback is at [`published_checksum`], and the ordering is pinned by
    // [`tests::the_checksum_is_read_before_the_destination_is_cleared`].
    let checksum = published_checksum(&asset.binary.package, major)?;

    let dest_dir = managed_dir(paths, major, image);
    // A previous half-finished attempt would otherwise shadow the new one.
    let _ = tokio::fs::remove_dir_all(&dest_dir).await;
    tokio::fs::create_dir_all(&dest_dir).await?;

    let is_zip = asset.binary.package.link.ends_with(".zip");
    // Named for the runtime inside it, because two majors can be on their way
    // at once — one for the game and one for a server — and under one name the
    // second would replace the first before it was unpacked.
    let archive = paths.cache().join(format!(
        "temurin-{major}-{image}.{}",
        if is_zip { "zip" } else { "tar.gz" }
    ));

    progress
        .stage(&format!("Downloading Java {major}"), 1)
        .await;
    let download = Download::new(asset.binary.package.link.clone(), archive.clone())
        // Adoptium's `checksum` is SHA-256, and `Download::sha256` verifies it
        // as the bytes stream past. The size stays beside it because it is
        // free, not because it proves anything: a hash is what decides whether
        // this archive gets unpacked.
        .sha256(Some(checksum))
        .size(asset.binary.package.size)
        .label(format!("Temurin {major}"));
    crate::net::fetch_one(client, &download).await?;
    progress.advance(1, "downloaded").await;

    progress.stage("Unpacking Java", 1).await;
    let dest_for_unpack = dest_dir.clone();
    let archive_for_unpack = archive.clone();
    tokio::task::spawn_blocking(move || {
        if is_zip {
            unpack_zip(&archive_for_unpack, &dest_for_unpack)
        } else {
            unpack_targz(&archive_for_unpack, &dest_for_unpack)
        }
    })
    .await
    .map_err(|e| Error::msg(format!("unpacking Java panicked: {e}")))??;
    let _ = tokio::fs::remove_file(&archive).await;
    progress.advance(1, "unpacked").await;

    let binary = find_java_binary(&dest_dir)
        .ok_or_else(|| Error::msg("downloaded Java archive contained no java binary"))?;

    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mut perms = std::fs::metadata(&binary)?.permissions();
        perms.set_mode(0o755);
        std::fs::set_permissions(&binary, perms)?;
    }
    tokio::fs::write(dest_dir.join(WHOLE), b"").await?;

    let mut install = probe(&binary).await.unwrap_or(JavaInstall {
        path: binary.clone(),
        major,
        version: asset.release_name.clone(),
        vendor: "Eclipse Temurin".into(),
        managed: true,
    });
    install.managed = true;
    Ok(install)
}

/// Archives nest everything under a single top-level directory whose name we
/// do not know ahead of time, so walk for the binary instead of guessing. A
/// level at a time, because a Java 8 JDK has a runtime of its own further in.
fn find_java_binary(root: &Path) -> Option<PathBuf> {
    let bin = java_binary_name();
    let mut dirs = std::collections::VecDeque::from([root.to_path_buf()]);
    while let Some(dir) = dirs.pop_front() {
        let Ok(entries) = std::fs::read_dir(&dir) else {
            continue;
        };
        for entry in entries.flatten() {
            let path = entry.path();
            if path.is_dir() {
                dirs.push_back(path);
            } else if path.file_name().and_then(|n| n.to_str()) == Some(bin)
                && path.parent().and_then(|p| p.file_name()) == Some(std::ffi::OsStr::new("bin"))
            {
                return Some(path);
            }
        }
    }
    None
}

fn unpack_targz(archive: &Path, dest: &Path) -> Result<()> {
    let file = std::fs::File::open(archive)?;
    let decoder = flate2::read::GzDecoder::new(file);
    let mut tar = tar::Archive::new(decoder);
    // No `set_preserve_permissions(true)`: the rwx bits in an entry's mode are
    // applied either way, so `bin/java` still comes out executable without it.
    // All the flag adds is honouring setuid, setgid and the sticky bit from the
    // archive, and an archive is not something that gets to hand this machine a
    // setuid binary.
    for entry in tar.entries()? {
        let mut entry = entry?;
        let path = entry.path()?.into_owned();
        if !crate::paths::is_safe_relative(&path) {
            continue;
        }
        // `unpack_in` rather than `unpack`, and the check above is not a
        // substitute for it: `is_safe_relative` reads the entry's own name, and
        // a name can be innocent while the place it lands is not. Temurin
        // tarballs really do carry symlinks, so `jdk/lib` can arrive as a link
        // pointing anywhere on disk and `jdk/lib/authorized_keys` then writes
        // through it — both names pass the guard above and the file lands
        // outside `dest`. `unpack_in` canonicalises each entry's parent and
        // refuses when it leaves `dest`, which is the only check here that can
        // see a symlink at all. The name check stays as the cheaper first pass.
        entry.unpack_in(dest).ctx("unpacking the Java runtime")?;
    }
    Ok(())
}

pub(crate) fn unpack_zip(archive: &Path, dest: &Path) -> Result<()> {
    let file = std::fs::File::open(archive)?;
    let mut zip = zip::ZipArchive::new(file)?;
    for i in 0..zip.len() {
        let mut entry = zip.by_index(i)?;
        let Some(rel) = entry.enclosed_name() else {
            continue;
        };
        let out = dest.join(&rel);
        if entry.is_dir() {
            std::fs::create_dir_all(&out)?;
            continue;
        }
        if let Some(parent) = out.parent() {
            std::fs::create_dir_all(parent)?;
        }
        let mut writer = std::fs::File::create(&out)?;
        std::io::copy(&mut entry, &mut writer)?;
    }
    Ok(())
}

/// Pick a runtime for `major`: an explicit override wins, then any detected
/// install with a matching major, then a fresh download.
pub async fn ensure(
    client: &reqwest::Client,
    paths: &Paths,
    major: u32,
    override_path: Option<&Path>,
    progress: &Progress,
) -> Result<PathBuf> {
    if let Some(explicit) = override_path {
        if explicit.is_file() {
            return Ok(explicit.to_path_buf());
        }
        return Err(Error::msg(format!(
            "configured Java path does not exist: {}",
            explicit.display()
        )));
    }

    let java = ensure_from(client, ADOPTIUM_API, paths, major, "jre", progress, |_| true).await?;
    Ok(java.path)
}

/// A runtime of this major version that `fits`, downloaded when there is none.
/// The one way in for a launch, for a server that is built from source and for
/// the button in Settings, so that none of them can do it without looking.
async fn ensure_from(
    client: &reqwest::Client,
    api: &str,
    paths: &Paths,
    major: u32,
    image: &str,
    progress: &Progress,
    fits: impl Fn(&JavaInstall) -> bool,
) -> Result<JavaInstall> {
    // Taken before looking rather than after. Two instances started together
    // both find nothing, and the second would then delete the runtime the
    // first had just unpacked and handed to its game.
    let _turn = crate::net::turn_for(
        &managed_dir(paths, major, image),
        progress,
        &format!("Waiting for another Java {major} install"),
    )
    .await?;
    let found = detect(paths)
        .await
        .into_iter()
        .find(|j| j.major == major && fits(j) && crate::sandbox::could_use(&j.path));
    match found {
        Some(found) => Ok(found),
        None => download_runtime(client, api, paths, major, image, progress).await,
    }
}

/// Whether this `java` has a compiler beside it, making it a JDK.
fn has_compiler(java: &Path) -> bool {
    let name = if cfg!(windows) { "javac.exe" } else { "javac" };
    java.parent().map(|d| d.join(name).is_file()).unwrap_or(false)
}

/// A JDK of exactly this major version, installed if the machine has none.
///
/// Distinct from [`ensure`] because a JRE cannot compile: BuildTools checks for
/// a compiler and stops. Most systems that have Java at all have a JDK, so the
/// download is a fallback rather than the usual path.
pub async fn ensure_jdk(
    client: &reqwest::Client,
    paths: &Paths,
    major: u32,
    progress: &Progress,
) -> Result<PathBuf> {
    let java = ensure_from(client, ADOPTIUM_API, paths, major, "jdk", progress, |j| {
        has_compiler(&j.path)
    })
    .await?;
    Ok(java.path)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One entry of a tarball built for a test. Modes are spelled out because
    /// every claim below is about what mode reaches the disk.
    #[cfg(unix)]
    enum Item<'a> {
        Dir(&'a str),
        /// Path, mode, contents.
        File(&'a str, u32, &'a [u8]),
        /// Path, and what the symlink points at.
        Link(&'a str, &'a str),
    }

    #[cfg(unix)]
    fn tarball(archive: &Path, items: &[Item<'_>]) {
        let out = std::fs::File::create(archive).unwrap();
        let gz = flate2::write::GzEncoder::new(out, flate2::Compression::default());
        let mut tar = tar::Builder::new(gz);
        for item in items {
            let mut header = tar::Header::new_gnu();
            header.set_mtime(0);
            match *item {
                Item::Dir(path) => {
                    header.set_entry_type(tar::EntryType::Directory);
                    header.set_mode(0o755);
                    header.set_size(0);
                    tar.append_data(&mut header, path, &[][..]).unwrap();
                }
                Item::File(path, mode, body) => {
                    header.set_entry_type(tar::EntryType::Regular);
                    header.set_mode(mode);
                    header.set_size(body.len() as u64);
                    tar.append_data(&mut header, path, body).unwrap();
                }
                Item::Link(path, target) => {
                    header.set_entry_type(tar::EntryType::Symlink);
                    header.set_mode(0o777);
                    header.set_size(0);
                    tar.append_link(&mut header, path, target).unwrap();
                }
            }
        }
        tar.into_inner().unwrap().finish().unwrap();
    }

    #[cfg(unix)]
    fn mode_of(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        std::fs::metadata(path).unwrap().permissions().mode() & 0o7777
    }

    /// A Java 8 JDK carries a whole runtime inside it, and that one's `bin` has
    /// no compiler beside its `java`. BuildTools was handed whichever of the two
    /// the folder listing happened to give last.
    #[test]
    fn a_jdk_is_found_by_its_own_java_and_not_the_runtime_inside_it() {
        // Both ways round, since a listing comes in no promised order.
        for order in [["bin", "jre/bin"], ["jre/bin", "bin"]] {
            let scratch = crate::paths::Scratch::new("java-jdk8");
            let jdk = scratch.paths.root.join("jdk8u462-b08");
            for bin in order {
                std::fs::create_dir_all(jdk.join(bin)).unwrap();
                std::fs::write(jdk.join(bin).join(java_binary_name()), b"").unwrap();
            }
            assert_eq!(
                find_java_binary(&scratch.paths.root),
                Some(jdk.join("bin").join(java_binary_name()))
            );
        }
    }

    /// The whole reason `unpack_in` is used rather than `unpack`.
    ///
    /// Neither entry name here is suspect — `is_safe_relative` sees no `..` and
    /// no root in either — so the name check passes both and cannot be what
    /// stops this. What stops it is the destination check inside `unpack_in`,
    /// and with plain `unpack` the file really did land two directories above
    /// `dest`: this test was written against that code and watched it happen.
    #[cfg(unix)]
    #[test]
    fn a_symlink_cannot_carry_a_file_out_of_the_destination() {
        let scratch = crate::paths::Scratch::new("java-escape");
        let root = scratch.paths.root.clone();
        let dest = root.join("dest");
        let outside = root.join("outside");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let archive = root.join("temurin.tar.gz");
        tarball(
            &archive,
            &[
                Item::Dir("jdk/"),
                Item::Link("jdk/lib", "../../outside"),
                Item::File("jdk/lib/authorized_keys", 0o644, b"pwned"),
            ],
        );

        let refused = unpack_targz(&archive, &dest).expect_err("the archive escaped");
        assert!(
            refused.to_string().contains("unpacking the Java runtime"),
            "{refused}"
        );
        let landed = outside.join("authorized_keys");
        assert!(
            !landed.exists(),
            "{} was written outside the destination",
            landed.display()
        );
    }

    /// The same escape aimed with an absolute path instead of `..`, since that
    /// is the other way to write a link target and the name check sees neither.
    #[cfg(unix)]
    #[test]
    fn an_absolute_symlink_target_cannot_either() {
        let scratch = crate::paths::Scratch::new("java-escape-abs");
        let root = scratch.paths.root.clone();
        let dest = root.join("dest");
        let outside = root.join("outside");
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::create_dir_all(&outside).unwrap();

        let archive = root.join("temurin.tar.gz");
        tarball(
            &archive,
            &[
                Item::Dir("jdk/"),
                Item::Link("jdk/lib", outside.to_str().unwrap()),
                Item::File("jdk/lib/authorized_keys", 0o644, b"pwned"),
            ],
        );

        assert!(unpack_targz(&archive, &dest).is_err());
        assert!(!outside.join("authorized_keys").exists());
    }

    /// The containment check refuses an escape, not symlinks — real Temurin
    /// tarballs are full of them, and a fix that turned every one of them into
    /// a failed install would break every install there is. `bin/java` also has
    /// to come out executable, which is what the archive's own mode is for.
    #[cfg(unix)]
    #[test]
    fn a_tarball_shaped_like_a_real_jdk_still_unpacks() {
        let scratch = crate::paths::Scratch::new("java-normal");
        let root = scratch.paths.root.clone();
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        let archive = root.join("temurin.tar.gz");
        tarball(
            &archive,
            &[
                Item::Dir("jdk-21.0.5+11-jre/"),
                Item::Dir("jdk-21.0.5+11-jre/bin/"),
                Item::File("jdk-21.0.5+11-jre/bin/java", 0o755, b"#!/bin/false\n"),
                Item::Dir("jdk-21.0.5+11-jre/lib/"),
                Item::File("jdk-21.0.5+11-jre/lib/libjvm.so", 0o644, b"elf"),
                // A link pointing back inside the archive, and a file written
                // through it. Both are ordinary and both must still work.
                Item::Link("jdk-21.0.5+11-jre/lib/server", "../lib"),
                Item::File("jdk-21.0.5+11-jre/lib/server/classlist", 0o644, b"java/lang/Object"),
            ],
        );

        unpack_targz(&archive, &dest).unwrap();

        let java = find_java_binary(&dest).expect("no java binary came out");
        assert_eq!(java, dest.join("jdk-21.0.5+11-jre/bin/java"));
        assert_eq!(mode_of(&java), 0o755, "bin/java came out non-executable");
        assert_eq!(
            std::fs::read_to_string(dest.join("jdk-21.0.5+11-jre/lib/classlist")).unwrap(),
            "java/lang/Object",
            "a file written through an inward symlink did not arrive"
        );
    }

    /// Why `set_preserve_permissions(true)` is gone. It was never what made
    /// `bin/java` executable — the test above pins that the rwx bits arrive
    /// without it — and the one thing it did add was letting an archive set
    /// setuid on a binary this machine is about to run.
    #[cfg(unix)]
    #[test]
    fn a_setuid_bit_in_the_archive_does_not_reach_the_disk() {
        let scratch = crate::paths::Scratch::new("java-setuid");
        let root = scratch.paths.root.clone();
        let dest = root.join("dest");
        std::fs::create_dir_all(&dest).unwrap();

        let archive = root.join("temurin.tar.gz");
        tarball(
            &archive,
            &[
                Item::Dir("jdk/"),
                Item::Dir("jdk/bin/"),
                Item::File("jdk/bin/java", 0o4755, b"#!/bin/false\n"),
            ],
        );

        unpack_targz(&archive, &dest).unwrap();

        let java = dest.join("jdk/bin/java");
        assert_eq!(mode_of(&java), 0o755, "the setuid bit survived extraction");
    }

    /// A JSON package, the shape Adoptium's answer carries one in.
    fn package(json: &str) -> AdoptiumPackage {
        serde_json::from_str(json).unwrap_or_else(|e| panic!("{json}: {e}"))
    }

    const LINK: &str = r#""link": "https://example.invalid/OpenJDK21.tar.gz", "size": 1234"#;

    /// A download Adoptium published no checksum for is refused, and not
    /// quietly downgraded to the size check — which was the whole point of
    /// reading the field, and had nothing exercising it.
    ///
    /// Four shapes of absent, because this is deserialised from somebody
    /// else's JSON and all four really describe the same answer: the field
    /// gone, `null`, empty, and whitespace. A fallback would make a tampered
    /// answer able to turn the check off by dropping a key, which is cheaper
    /// than swapping the bytes.
    #[test]
    fn a_download_with_no_checksum_is_refused() {
        for json in [
            format!("{{{LINK}}}"),
            format!(r#"{{{LINK}, "checksum": null}}"#),
            format!(r#"{{{LINK}, "checksum": ""}}"#),
            format!(r#"{{{LINK}, "checksum": " \t "}}"#),
        ] {
            let refused = published_checksum(&package(&json), 21)
                .expect_err(&format!("a runtime nothing can check was accepted: {json}"));
            let said = refused.to_string();
            assert!(
                said.contains("published no checksum"),
                "the refusal should say what is missing: {said}"
            );
            // And it is not a dead end: a Java already on the machine can be
            // pointed at, which is the only thing a person can do about this.
            assert!(
                said.contains("Settings → Java & Memory"),
                "the refusal should say what to do instead: {said}"
            );
        }

        // And a published one is handed on exactly as it arrived, because
        // `Download::sha256` compares against it byte for byte.
        let real = "a07e4e2f43d9e2b1f4d5c6b7a8998a0b1c2d3e4f50617283940a5b6c7d8e9f01";
        assert_eq!(
            published_checksum(&package(&format!(r#"{{{LINK}, "checksum": "{real}"}}"#)), 21)
                .expect("a published checksum is what this is for"),
            real
        );
    }

    /// The ordering the comment at that refusal's call site claims: it is read
    /// before the destination is cleared, so a Java that cannot be checked
    /// never first deletes the install that was working.
    ///
    /// Asked of a stand-in for Adoptium that answers with the field left out,
    /// which is as far as the refusal can be reached from outside.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_checksum_is_read_before_the_destination_is_cleared() {
        let scratch = crate::paths::Scratch::new("java-unchecked");
        let paths = &scratch.paths;
        let working = managed_dir(paths, 97, "jre").join("jdk-97/bin/java");
        std::fs::create_dir_all(working.parent().unwrap()).unwrap();
        std::fs::write(&working, b"the one that was working").unwrap();

        let adoptium = Adoptium::start(false, 1);
        let refused = download_runtime(
            &crate::net::client(),
            &adoptium.api,
            paths,
            97,
            "jre",
            &Progress::silent("java"),
        )
        .await
        .expect_err("a runtime nothing can check was accepted");
        assert!(refused.to_string().contains("published no checksum"), "{refused}");
        assert!(
            working.is_file(),
            "the refusal deleted a working install on its way out"
        );
    }

    /// Java 16 was never published as a JRE, and Minecraft 1.17 needs it, so
    /// neither it nor a server of it could start on a machine without one.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_java_published_only_as_a_jdk_is_still_installed() {
        let scratch = crate::paths::Scratch::new("java-jdk-only");
        let adoptium = Adoptium::start(true, 1);
        let got = download_runtime(
            &crate::net::client(),
            // The stand-in has no JRE of anything asked for under this name.
            &format!("{}/only-jdk", adoptium.api),
            &scratch.paths,
            97,
            "jre",
            &Progress::silent("java"),
        )
        .await
        .expect("the JDK does the same job");
        assert_eq!(got.major, 97);
    }

    /// Just enough of Adoptium: an answer for any major, and a tarball holding
    /// a `java` that says it is that major. No real Java is version 97, so the
    /// ones on the machine running the test cannot answer for these.
    #[cfg(unix)]
    struct Adoptium {
        api: String,
        /// How many times it was asked which build to install, which is the
        /// first thing an install does.
        lookups: std::sync::Arc<std::sync::atomic::AtomicUsize>,
    }

    #[cfg(unix)]
    impl Adoptium {
        /// `together` archives are each held half-sent until that many have
        /// been asked for. When a second says they never will be, that one and
        /// every one after it is cut off, so a retry cannot make up the number.
        fn start(with_checksum: bool, together: usize) -> Self {
            use sha2::Digest;
            use std::io::{BufRead, BufReader, Write};
            use std::sync::atomic::Ordering::SeqCst;

            let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
            let host = format!("http://{}", listener.local_addr().unwrap());
            let this = Self {
                api: host.clone(),
                lookups: Default::default(),
            };
            let lookups = this.lookups.clone();
            let archives = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
            let gave_up = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(false));
            std::thread::spawn(move || {
                for stream in listener.incoming() {
                    let mut stream = stream.unwrap();
                    let (host, lookups) = (host.clone(), lookups.clone());
                    let (archives, gave_up) = (archives.clone(), gave_up.clone());
                    std::thread::spawn(move || {
                        let mut request = String::new();
                        let mut lines = BufReader::new(stream.try_clone().unwrap());
                        lines.read_line(&mut request).unwrap();
                        let mut header = String::new();
                        while lines.read_line(&mut header).unwrap_or(0) > 2 {
                            header.clear();
                        }
                        let path = request.split(' ').nth(1).unwrap_or_default();
                        let major = if path.contains("98") { 98 } else { 97 };
                        let jdk = path.contains("image_type=jdk") || path.ends_with("-jdk.tar.gz");
                        let absent = path.starts_with("/only-jdk/") && !jdk;
                        let archive = runtime_archive(major, jdk);
                        let is_archive = path.ends_with(".tar.gz");
                        let body = if is_archive {
                            archive
                        } else if absent {
                            b"[]".to_vec()
                        } else {
                            lookups.fetch_add(1, SeqCst);
                            let checksum = hex::encode(sha2::Sha256::digest(&archive));
                            let mut package = serde_json::json!({
                                "link": format!(
                                    "{host}/{major}-{}.tar.gz",
                                    if jdk { "jdk" } else { "jre" }
                                ),
                                "size": archive.len(),
                            });
                            if with_checksum {
                                package["checksum"] = checksum.into();
                            }
                            serde_json::json!([{"binary": {"package": package}}])
                                .to_string()
                                .into_bytes()
                        };
                        let head = format!(
                            "HTTP/1.1 200 OK\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                            body.len()
                        );
                        let (first, rest) = body.split_at(body.len() / 2);
                        stream.write_all(head.as_bytes()).unwrap();
                        stream.write_all(first).unwrap();
                        if is_archive {
                            let before = archives.fetch_add(1, SeqCst) as u64;
                            let from = std::time::Instant::now();
                            while archives.load(SeqCst) < together {
                                if from.elapsed().as_secs() >= 1 {
                                    gave_up.store(true, SeqCst);
                                    break;
                                }
                                std::thread::sleep(std::time::Duration::from_millis(5));
                            }
                            if gave_up.load(SeqCst) {
                                return;
                            }
                            // Asked for is not yet opened for writing, and the
                            // first to start is the first to finish.
                            let wait = 50 * (before + 1);
                            std::thread::sleep(std::time::Duration::from_millis(wait));
                        }
                        let _ = stream.write_all(rest);
                    });
                }
            });
            this
        }
    }

    /// A Temurin-shaped tarball: everything under one directory named for the
    /// build, which is not a name anybody can predict from the major.
    #[cfg(unix)]
    fn runtime_archive(major: u32, jdk: bool) -> Vec<u8> {
        let script = format!("#!/bin/sh\necho 'openjdk version \"{major}.0.1\"' >&2\n");
        // Padded with something that does not compress, so the two archives are
        // the same length and half of one is not most of the other.
        let ballast: Vec<u8> = (0..200_000u32)
            .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8 ^ major as u8)
            .collect();
        let gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
        let mut tar = tar::Builder::new(gz);
        let mut files = vec![
            (format!("jdk-{major}.0.1+9-jre/bin/java"), 0o755, script.as_bytes()),
            (format!("jdk-{major}.0.1+9-jre/lib/modules"), 0o644, &ballast[..]),
        ];
        if jdk {
            files.push((format!("jdk-{major}.0.1+9-jre/bin/javac"), 0o755, b"#!/bin/sh"));
        }
        for (path, mode, body) in files {
            let mut header = tar::Header::new_gnu();
            header.set_mode(mode);
            header.set_size(body.len() as u64);
            tar.append_data(&mut header, path, body).unwrap();
        }
        tar.into_inner().unwrap().finish().unwrap()
    }

    /// Two jobs that need the same Java, started together on a machine that
    /// has none: two launches, a launch and the Install button in Settings,
    /// and two servers that are each built from source.
    ///
    /// Both looked, both found nothing, and both provisioned: the second began
    /// by deleting the directory the first was unpacking into or had already
    /// launched its game from. One lookup is the proof that the second looked
    /// at the disk again after waiting, and could see what the first left. One
    /// download would not be: two installs at once can share an archive.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn two_jobs_that_need_one_java_install_it_once() {
        type Fits = fn(&JavaInstall) -> bool;
        let (any, ours): (Fits, Fits) = (|_| true, |j| j.managed);
        let compiles: Fits = |j| has_compiler(&j.path);
        for (image, one, other) in [
            ("jre", any, any),
            ("jre", any, ours),
            ("jdk", compiles, compiles),
        ] {
            let scratch = crate::paths::Scratch::new("java-together");
            let paths = &scratch.paths;
            let adoptium = Adoptium::start(true, 1);
            let (client, progress) = (crate::net::client(), Progress::silent("java"));

            let get = |fits| ensure_from(&client, &adoptium.api, paths, 97, image, &progress, fits);
            let (first, second) = tokio::join!(get(one), get(other));
            let first = first.expect("the first job gets its Java").path;
            let second = second.expect("the second job gets one too").path;

            assert!(first.starts_with(paths.java()) && first.is_file(), "{first:?}");
            assert_eq!(resolved(&first), second);
            assert_eq!(
                adoptium.lookups.load(std::sync::atomic::Ordering::SeqCst),
                1,
                "the second job installed over the {image} the first was handed"
            );
        }
    }

    /// The runtime Geode installed is the one it finds next time, and one it
    /// only half installed is not.
    ///
    /// Neither used to be found. The archive's own top directory put `java` a
    /// level deeper than anything looked, so on a machine with no Java of its
    /// own every launch deleted the runtime and downloaded it again. Reached
    /// through a link, as the data folder is here, it was then found and taken
    /// for somebody else's.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn a_runtime_geode_installed_is_found_and_half_of_one_is_not() {
        let scratch = crate::paths::Scratch::new("java-again");
        std::fs::create_dir_all(scratch.paths.root.join("data")).unwrap();
        std::os::unix::fs::symlink("data", scratch.paths.root.join("link")).unwrap();
        let paths = &Paths { root: scratch.paths.root.join("link") };
        let adoptium = Adoptium::start(true, 1);
        let (client, progress) = (crate::net::client(), Progress::silent("java"));

        let any = |_: &JavaInstall| true;
        let installed = ensure_from(&client, &adoptium.api, paths, 97, "jre", &progress, any)
            .await
            .expect("the first launch installs it");
        let found = detect(paths).await.into_iter().find(|j| j.major == 97);
        let found = found.expect("the runtime Geode just installed is not detected");
        assert_eq!(found.path, resolved(&installed.path));
        assert!(found.managed, "it is listed as somebody else's");

        std::fs::remove_file(managed_dir(paths, 97, "jre").join(WHOLE)).unwrap();
        assert!(
            !detect(paths).await.iter().any(|j| j.major == 97),
            "a runtime whose unpack never finished was offered as a working one"
        );
    }

    /// Adoptium turned everybody away for hours, and pressing Play answered
    /// with an address and "403 Forbidden".
    #[tokio::test]
    async fn a_download_that_is_down_says_to_try_again_later() {
        use std::io::{Read, Write};
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let api = format!("http://{}", listener.local_addr().unwrap());
        std::thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let _ = stream.read(&mut [0; 2000]);
            let page = "HTTP/1.1 403 Forbidden\r\nContent-Length: 7\r\nConnection: close\r\n\r\noffline";
            stream.write_all(page.as_bytes()).unwrap();
        });
        let scratch = crate::paths::Scratch::new("java-down");
        let (client, progress) = (crate::net::client(), Progress::silent("java"));
        let got = download_runtime(&client, &api, &scratch.paths, 97, "jre", &progress).await;
        let why = got.unwrap_err().to_string();
        assert!(why.starts_with("Try again later") && why.contains("403"), "{why}");
    }

    /// Two majors at once are two downloads that do not touch each other.
    ///
    /// They shared one cache file name, so one archive was written through two
    /// handles and each was checked against its own stream: both passed, and
    /// what was on the disk was neither. Neither archive here is sent whole
    /// until both have been asked for, because one download waiting for the
    /// other would hide a shared name rather than fix it.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread")]
    async fn two_java_versions_at_once_do_not_share_a_file() {
        let scratch = crate::paths::Scratch::new("java-two");
        let paths = &scratch.paths;
        let adoptium = Adoptium::start(true, 2);
        let (client, progress) = (crate::net::client(), Progress::silent("java"));

        let any = |_: &JavaInstall| true;
        let get = |major| ensure_from(&client, &adoptium.api, paths, major, "jre", &progress, any);
        // The second begins once half the first is on the disk, so that under
        // one name the first is always verified and never whole.
        let (older, newer) = tokio::join!(get(97), async {
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
            get(98).await
        });
        for (major, got) in [(97, older), (98, newer)] {
            let path = got.unwrap_or_else(|e| panic!("Java {major}: {e}")).path;
            let said = std::fs::read_to_string(&path).unwrap();
            assert!(
                path.starts_with(managed_dir(paths, major, "jre"))
                    && said.contains(&format!("{major}.0.1")),
                "asked for Java {major} and got {path:?}, which says {said}"
            );
        }
    }

    /// A path Windows has resolved starts `\\?\`, which Settings would show
    /// and every launch would hand to Java.
    #[cfg(windows)]
    #[test]
    fn a_resolved_path_is_still_one_a_person_would_write() {
        let real = resolved(&std::env::temp_dir());
        assert!(real.is_dir() && real.is_absolute(), "{real:?}");
        assert!(!real.to_string_lossy().starts_with(r"\\?\"), "{real:?}");
    }

    #[test]
    fn parses_legacy_and_modern_versions() {
        assert_eq!(parse_major("1.8.0_412"), Some(8));
        assert_eq!(parse_major("21.0.5"), Some(21));
        assert_eq!(parse_major("17"), Some(17));
        assert_eq!(parse_major("21.0.5+11"), Some(21));
    }

    #[test]
    fn rejects_garbage() {
        assert_eq!(parse_major("not-a-version"), None);
    }
}
