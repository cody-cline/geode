//! CurseForge (api.curseforge.com/v1).
//!
//! Needs an API key, and Geode ships one: `DEFAULT_CURSEFORGE_KEY` in
//! `config.rs` is committed, the way Prism Launcher and PolyMC commit theirs,
//! and there is no box anywhere in the app to paste a different one into — so
//! nothing here is waiting on the user for anything.
//!
//! **The fork notice above that constant is what makes shipping it
//! legitimate, and it is the thing to read before this file travels
//! anywhere.** In short: a key is non-transferable, CurseForge requires a
//! derivative work to use its own, and this one was issued for Geode, so a
//! fork or a rebrand must request its own — free, at
//! <https://console.curseforge.com/>. Revocation lands on everybody using the
//! real Geode rather than on whoever misused the key, which is why the notice
//! is worded as a requirement.
//!
//! Building with the key set to `""` compiles and turns CurseForge off, which
//! is a supported way to build: Modrinth needs no key and keeps working. That
//! is the one state in which anything here is inert, and the refusals below
//! say so plainly rather than sending somebody to a setting that does not
//! exist.

use serde::Deserialize;

use crate::error::{Error, Result};

use super::{
    Dependency, DependencyKind, Project, ProjectKind, Provider, SearchQuery, SortBy, Version,
    VersionFile,
};

pub(crate) const API: &str = "https://api.curseforge.com/v1";
const MINECRAFT_GAME_ID: u32 = 432;

/// CurseForge's per-game "class" taxonomy.
fn class_id(kind: ProjectKind) -> u32 {
    match kind {
        ProjectKind::Mod => 6,
        ProjectKind::ResourcePack => 12,
        ProjectKind::Modpack => 4471,
        ProjectKind::Shader => 6552,
        ProjectKind::DataPack => 6945,
        ProjectKind::World => 17,
        // Bukkit Plugins — what dev.bukkit.org became once CurseForge absorbed
        // it. Unverified against the live API, which needs the user's key.
        ProjectKind::Plugin => 5,
    }
}

/// What a project is, from the class CurseForge files it under.
///
/// An unknown or absent class reads as a mod, which is what every other
/// launcher does with one it cannot place: leaving a file in `mods/` is
/// recoverable, and inventing a folder for it is not.
fn kind_from_class(class_id: Option<u32>) -> ProjectKind {
    match class_id {
        Some(5) => ProjectKind::Plugin,
        Some(12) => ProjectKind::ResourcePack,
        // Worlds. Absent here until a pack import needed somewhere other than
        // `mods/` to put one.
        Some(17) => ProjectKind::World,
        Some(4471) => ProjectKind::Modpack,
        Some(6552) => ProjectKind::Shader,
        Some(6945) => ProjectKind::DataPack,
        _ => ProjectKind::Mod,
    }
}

fn mod_loader_type(loader: &str) -> Option<u32> {
    match loader.to_ascii_lowercase().as_str() {
        "forge" => Some(1),
        "fabric" => Some(4),
        "quilt" => Some(5),
        "neoforge" => Some(6),
        _ => None,
    }
}

fn loader_name(id: Option<u32>) -> Option<&'static str> {
    match id? {
        1 => Some("forge"),
        3 => Some("liteloader"),
        4 => Some("fabric"),
        5 => Some("quilt"),
        6 => Some("neoforge"),
        _ => None,
    }
}

fn sort_field(sort: SortBy) -> u32 {
    match sort {
        SortBy::Relevance => 1, // Featured
        SortBy::Downloads => 6, // TotalDownloads
        SortBy::Follows => 2,   // Popularity
        SortBy::Newest => 11,   // ReleasedDate
        SortBy::Updated => 3,   // LastUpdated
    }
}

fn release_type(id: u32) -> &'static str {
    match id {
        1 => "release",
        2 => "beta",
        _ => "alpha",
    }
}

async fn get<T: serde::de::DeserializeOwned>(
    client: &reqwest::Client,
    url: &str,
    api_key: &str,
) -> Result<T> {
    finish(client.get(url), api_key).await
}

/// The batch endpoints take their ids in a JSON body rather than the query
/// string, so they cannot go through [`get`].
async fn post<T: serde::de::DeserializeOwned, B: serde::Serialize>(
    client: &reqwest::Client,
    url: &str,
    body: &B,
    api_key: &str,
) -> Result<T> {
    finish(client.post(url).json(body), api_key).await
}

async fn finish<T: serde::de::DeserializeOwned>(
    request: reqwest::RequestBuilder,
    api_key: &str,
) -> Result<T> {
    let resp = request
        .header("x-api-key", api_key)
        .header("Accept", "application/json")
        .send()
        .await?;

    let status = resp.status();
    if status == reqwest::StatusCode::UNAUTHORIZED || status == reqwest::StatusCode::FORBIDDEN {
        return Err(Error::msg(format!(
            "the CurseForge API key was rejected. {}",
            key_shape_hint(api_key)
        )));
    }
    if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        return Err(Error::msg(
            "CurseForge rate limit reached — try again shortly",
        ));
    }
    if !status.is_success() {
        return Err(Error::msg(format!("CurseForge returned HTTP {status}")));
    }

    let text = resp.text().await?;
    serde_json::from_str(&text).map_err(|e| Error::json("CurseForge response", e))
}

/// Guess *why* a key was refused, from its shape alone.
///
/// CurseForge keys are bcrypt-format: `$2a$10$` followed by 53 characters of
/// `./A-Za-z0-9`. The dollar signs make them a trap in a shell — writing
/// `GEODE_CURSEFORGE_KEY=$2a$10$… cargo build` unquoted lets the shell expand
/// `$2a` and `$10` to nothing, baking in a truncated key that fails exactly
/// like a wrong one. Telling the two apart saves a lot of staring.
fn key_shape_hint(key: &str) -> String {
    let looks_bcrypt = key.starts_with("$2") && key.matches('$').count() >= 3;
    let len = key.chars().count();

    if len < 20 {
        return "That key looks far too short — if you set it on a command line, \
                the shell probably ate the `$` characters. Quote it: \
                GEODE_CURSEFORGE_KEY='$2a$10$...', or put it in .env where no \
                shell is involved."
            .into();
    }
    if !looks_bcrypt {
        return "That does not look like a CurseForge key — they start with \
                `$2a$10$`. If you set it on a command line, quote it so the \
                shell cannot expand the `$` parts."
            .into();
    }
    if let Some(problem) = key_charset_problem(key) {
        return problem;
    }
    if len != CF_KEY_LEN {
        return format!(
            "The key is {len} characters; CurseForge keys are exactly \
             {CF_KEY_LEN}. It looks like {} — copy the whole value from \
             console.curseforge.com.",
            if len < CF_KEY_LEN {
                "part is missing"
            } else {
                "something extra got included"
            }
        );
    }
    "The length and prefix are both correct, so the value itself is being \
     refused — regenerate it at console.curseforge.com. If `config.json` \
     holds a `curseforgeApiKey`, that saved value is the one being used, \
     whatever this build was compiled with."
        .into()
}

/// `$2a$10$` plus a 53-character bcrypt payload.
const CF_KEY_LEN: usize = 60;

/// Find any character that cannot legally appear in a bcrypt-format key.
///
/// A key pasted out of a web page can carry look-alike Unicode — a Cyrillic
/// `а`, a non-breaking space, a zero-width joiner — that is invisible on screen
/// and leaves the *character* count at 60 while making the value wrong. Nothing
/// else in this file can tell that apart from a revoked key.
fn key_charset_problem(key: &str) -> Option<String> {
    for (index, ch) in key.chars().enumerate() {
        let legal = ch.is_ascii_alphanumeric() || matches!(ch, '$' | '.' | '/');
        if !legal {
            let described = if ch.is_whitespace() {
                "whitespace".to_string()
            } else if !ch.is_ascii() {
                format!("the non-ASCII character {ch:?}")
            } else {
                format!("{ch:?}")
            };
            return Some(format!(
                "Character {} of the key is {described} (U+{:04X}). CurseForge \
                 keys only contain A-Z, a-z, 0-9, `.`, `/` and `$` — this looks \
                 like it came along from copying. Retype or re-copy the key.",
                index + 1,
                ch as u32
            ));
        }
    }
    None
}

/// A description of a key safe to show on screen: the fixed bcrypt prefix,
/// which carries no secret, plus the length. Enough to spot a truncated or
/// padded key without ever displaying the value.
pub fn fingerprint(key: &str) -> String {
    let prefix: String = key.chars().take(7).collect();
    format!("{prefix}… · {} characters", key.chars().count())
}

#[derive(Debug, Deserialize)]
struct Envelope<T> {
    data: T,
}

/// What a key check found. Reported verbatim so a surprising status is visible
/// rather than flattened into "something went wrong".
#[derive(Debug, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct KeyCheck {
    pub ok: bool,
    pub status: u16,
    pub message: String,
    /// Where the key came from, so a stale saved key shadowing a compiled-in
    /// one is visible rather than baffling.
    pub source: String,
    /// Safe-to-display shape summary; never the key itself.
    pub fingerprint: String,
}

/// Make one cheap request to see whether a key works.
pub async fn check_key(client: &reqwest::Client, api_key: &str, source: &str) -> KeyCheck {
    check_key_at(client, API, api_key, source).await
}

/// The body of [`check_key`], with the base URL injectable so the request it
/// builds can be inspected on the wire by a test.
pub async fn check_key_at(
    client: &reqwest::Client,
    base: &str,
    api_key: &str,
    source: &str,
) -> KeyCheck {
    let url = format!("{base}/mods/search?gameId={MINECRAFT_GAME_ID}&classId=6&pageSize=1");
    let source = source.to_string();
    let fingerprint = fingerprint(api_key);

    let resp = match client
        .get(&url)
        .header("x-api-key", api_key)
        .header("Accept", "application/json")
        .send()
        .await
    {
        Ok(r) => r,
        Err(e) => {
            return KeyCheck {
                ok: false,
                status: 0,
                message: format!("Could not reach CurseForge: {e}"),
                source,
                fingerprint,
            }
        }
    };

    let status = resp.status();
    if status.is_success() {
        return KeyCheck {
            ok: true,
            status: status.as_u16(),
            message: "Key works — CurseForge is enabled.".into(),
            source,
            fingerprint,
        };
    }

    // Quote CurseForge rather than paraphrasing it: their body distinguishes a
    // missing key from a rejected one, and any wording we invent can only lose
    // information.
    let body = resp.text().await.unwrap_or_default();
    let said: String = body.trim().chars().take(200).collect();

    let message = if status == reqwest::StatusCode::UNAUTHORIZED
        || status == reqwest::StatusCode::FORBIDDEN
    {
        let quoted = if said.is_empty() {
            String::new()
        } else {
            format!(" CurseForge said: \u{201c}{said}\u{201d}.")
        };
        format!("Rejected ({status}).{quoted} {}", key_shape_hint(api_key))
    } else if status == reqwest::StatusCode::TOO_MANY_REQUESTS {
        "Rate limited — the key may be fine, try again shortly.".into()
    } else if said.is_empty() {
        format!("CurseForge returned HTTP {status}.")
    } else {
        format!("CurseForge returned HTTP {status}: \u{201c}{said}\u{201d}.")
    };

    KeyCheck {
        ok: false,
        status: status.as_u16(),
        message,
        source,
        fingerprint,
    }
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CfMod {
    id: u32,
    name: String,
    slug: String,
    #[serde(default)]
    summary: String,
    #[serde(default)]
    links: Option<CfLinks>,
    #[serde(default)]
    download_count: f64,
    #[serde(default)]
    thumbs_up_count: u64,
    #[serde(default)]
    logo: Option<CfLogo>,
    #[serde(default)]
    authors: Vec<CfAuthor>,
    #[serde(default)]
    categories: Vec<CfCategory>,
    #[serde(default)]
    class_id: Option<u32>,
    #[serde(default)]
    date_modified: Option<String>,
    #[serde(default)]
    latest_files_indexes: Vec<CfFileIndex>,
    #[serde(default)]
    screenshots: Vec<CfScreenshot>,
    /// False when the author opted out of third-party downloads.
    #[serde(default = "default_true")]
    allow_mod_distribution: bool,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CfLinks {
    #[serde(default)]
    website_url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CfLogo {
    #[serde(default)]
    thumbnail_url: Option<String>,
    #[serde(default)]
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
struct CfAuthor {
    name: String,
}

#[derive(Debug, Deserialize)]
struct CfCategory {
    #[serde(default)]
    slug: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CfScreenshot {
    #[serde(default)]
    url: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CfFileIndex {
    game_version: String,
    #[serde(default)]
    mod_loader: Option<u32>,
}

fn to_project(m: CfMod) -> Project {
    let mut game_versions: Vec<String> = m
        .latest_files_indexes
        .iter()
        .map(|i| i.game_version.clone())
        .collect();
    game_versions.sort();
    game_versions.dedup();

    let mut loaders: Vec<String> = m
        .latest_files_indexes
        .iter()
        .filter_map(|i| loader_name(i.mod_loader))
        .map(str::to_string)
        .collect();
    loaders.sort();
    loaders.dedup();

    let kind = kind_from_class(m.class_id);
    Project {
        provider: Provider::CurseForge,
        page_url: m
            .links
            .and_then(|l| l.website_url)
            .unwrap_or_else(|| format!("https://www.curseforge.com/minecraft/mc-mods/{}", m.slug)),
        id: m.id.to_string(),
        slug: m.slug,
        name: m.name,
        summary: m.summary,
        icon_url: m.logo.and_then(|l| l.thumbnail_url.or(l.url)),
        // CurseForge reports downloads as a float; it exceeds u32 routinely and
        // JSON has no integer type, so it arrives as 1.234e9.
        downloads: m.download_count.max(0.0) as u64,
        follows: m.thumbs_up_count,
        author: m
            .authors
            .first()
            .map(|a| a.name.clone())
            .unwrap_or_default(),
        kind,
        categories: m.categories.into_iter().filter_map(|c| c.slug).collect(),
        loaders,
        game_versions,
        updated: m.date_modified,
        // CurseForge has no dedicated banner, but the first screenshot is
        // conventionally the promo image.
        banner_url: m.screenshots.into_iter().find_map(|s| s.url),
        distribution_allowed: m.allow_mod_distribution,
        // CurseForge does not publish which sides a mod runs on, and guessing
        // from categories would be inventing an answer.
        client_side: None,
        server_side: None,
        also_on: Vec::new(),
    }
}

pub async fn search(
    client: &reqwest::Client,
    query: &SearchQuery,
    api_key: &str,
) -> Result<Vec<Project>> {
    let mut url = format!(
        "{API}/mods/search?gameId={MINECRAFT_GAME_ID}&classId={}&sortField={}&sortOrder=desc&index={}&pageSize={}",
        class_id(query.kind),
        sort_field(query.sort),
        query.offset,
        query.limit.min(50),
    );

    if !query.query.is_empty() {
        url.push_str(&format!(
            "&searchFilter={}",
            urlencoding::encode(&query.query)
        ));
    }
    if let Some(v) = &query.game_version {
        url.push_str(&format!("&gameVersion={}", urlencoding::encode(v)));
    }
    if let Some(loader) = &query.loader {
        if matches!(query.kind, ProjectKind::Mod | ProjectKind::Modpack) {
            if let Some(t) = mod_loader_type(loader) {
                url.push_str(&format!("&modLoaderType={t}"));
            }
        }
    }

    let resp: Envelope<Vec<CfMod>> = get(client, &url, api_key).await?;
    Ok(resp.data.into_iter().map(to_project).collect())
}

pub async fn project(client: &reqwest::Client, id: &str, api_key: &str) -> Result<Project> {
    let resp: Envelope<CfMod> = get(
        client,
        &format!("{API}/mods/{}", urlencoding::encode(id)),
        api_key,
    )
    .await?;
    Ok(to_project(resp.data))
}

/// Every (loader, game version) pair this project has a file for.
///
/// Read from `latestFilesIndexes`, CurseForge's own index of the newest file
/// per game version and loader. The files endpoint pages at fifty, so deriving
/// this from [`versions`] would describe a long-lived mod by its fifty most
/// recent files — JEI would come back supporting 1.21 and nothing before it.
///
/// Index entries with no `modLoader` are skipped: the pair is the point, and a
/// version with an unknown loader cannot make one. Guessing a loader from the
/// game version would be inventing support the files may not have.
pub async fn support_pairs(
    client: &reqwest::Client,
    id: &str,
    api_key: &str,
) -> Result<Vec<(String, String)>> {
    let resp: Envelope<CfMod> = get(
        client,
        &format!("{API}/mods/{}", urlencoding::encode(id)),
        api_key,
    )
    .await?;
    Ok(resp
        .data
        .latest_files_indexes
        .into_iter()
        .filter_map(|index| {
            loader_name(index.mod_loader).map(|l| (l.to_string(), index.game_version))
        })
        .collect())
}

/// How many ids one batch request carries. The endpoints document no cap;
/// this is a conservative chunk rather than a published limit.
const IDS_PER_REQUEST: usize = 200;

/// Resolve many projects at once.
///
/// A CurseForge pack manifest identifies its contents by numeric id alone, so
/// without this, listing a pack's mods would mean one request per mod.
pub async fn projects_by_ids(
    client: &reqwest::Client,
    ids: &[u32],
    api_key: &str,
) -> Result<Vec<Project>> {
    projects_by_ids_at(client, API, ids, api_key).await
}

/// The same, against a given base URL. Injectable for the reason
/// [`check_key_at`] is: a test serves the answers itself rather than reaching
/// the real API with a key no test has.
pub async fn projects_by_ids_at(
    client: &reqwest::Client,
    base: &str,
    ids: &[u32],
    api_key: &str,
) -> Result<Vec<Project>> {
    let mut out = Vec::new();
    for chunk in ids.chunks(IDS_PER_REQUEST) {
        let body = serde_json::json!({ "modIds": chunk });
        let resp: Envelope<Vec<CfMod>> =
            post(client, &format!("{base}/mods"), &body, api_key).await?;
        out.extend(resp.data.into_iter().map(to_project));
    }
    Ok(out)
}

#[derive(Debug, Deserialize)]
struct CfDescription {
    data: String,
}

pub async fn description(client: &reqwest::Client, id: &str, api_key: &str) -> Result<String> {
    let resp: CfDescription = get(
        client,
        &format!("{API}/mods/{}/description", urlencoding::encode(id)),
        api_key,
    )
    .await?;
    Ok(resp.data)
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CfFile {
    id: u32,
    mod_id: u32,
    display_name: String,
    file_name: String,
    #[serde(default = "default_release_type")]
    release_type: u32,
    #[serde(default)]
    file_date: Option<String>,
    #[serde(default)]
    file_length: Option<u64>,
    #[serde(default)]
    download_count: f64,
    #[serde(default)]
    download_url: Option<String>,
    #[serde(default)]
    game_versions: Vec<String>,
    #[serde(default)]
    hashes: Vec<CfHash>,
    #[serde(default)]
    dependencies: Vec<CfDependency>,
    /// The murmur2 CurseForge knows this file's bytes by. Only a fingerprint
    /// lookup sends it back, and it is how a match is tied to the local jar
    /// that asked about it.
    #[serde(default)]
    file_fingerprint: Option<u64>,
    /// Whether CurseForge will serve this file at all. A file that has been
    /// withdrawn is not a name for anyone's bytes.
    #[serde(default = "available_unless_said_otherwise")]
    is_available: bool,
}

fn default_release_type() -> u32 {
    1
}

fn available_unless_said_otherwise() -> bool {
    true
}

#[derive(Debug, Deserialize)]
struct CfHash {
    value: String,
    /// 1 = SHA-1, 2 = MD5.
    algo: u32,
}

#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct CfDependency {
    mod_id: u32,
    relation_type: u32,
}

fn to_version(f: CfFile) -> Version {
    // `gameVersions` mixes Minecraft versions and loader names in one array.
    let (loaders, game_versions): (Vec<String>, Vec<String>) = f
        .game_versions
        .into_iter()
        .partition(|v| mod_loader_type(v).is_some());

    let blocked_reason = if f.download_url.is_none() {
        Some(
            "The author has disabled third-party downloads for this file. \
             Download it from the CurseForge page and drop it into the mods folder."
                .to_string(),
        )
    } else {
        None
    };

    // CurseForge publishes sha1 (algo 1) and md5 (algo 2), nothing else.
    let sha1 = f
        .hashes
        .iter()
        .find(|h| h.algo == 1)
        .map(|h| h.value.clone());

    // A blocked file carries no `VersionFile` at all — there is no URL to put
    // in one, and an empty `url` would be read by `install::content` as
    // somewhere to fetch from. So the sha1 goes on the version itself, which
    // is where `install::blocked` looks for it: that hash, published by
    // CurseForge about its own file, is the only way to find the author's own
    // release of those exact bytes on Modrinth, since the file cannot be
    // fetched to hash it here.
    let files = match f.download_url {
        Some(url) => vec![VersionFile {
            url,
            filename: f.file_name,
            sha1: sha1.clone(),
            sha512: None,
            size: f.file_length,
            primary: true,
        }],
        None => Vec::new(),
    };

    Version {
        provider: Provider::CurseForge,
        id: f.id.to_string(),
        project_id: f.mod_id.to_string(),
        name: f.display_name.clone(),
        version_number: f.display_name,
        game_versions,
        loaders: loaders.into_iter().map(|l| l.to_lowercase()).collect(),
        release_type: release_type(f.release_type).to_string(),
        published: f.file_date,
        downloads: f.download_count.max(0.0) as u64,
        files,
        dependencies: f
            .dependencies
            .into_iter()
            .filter_map(|d| {
                let kind = match d.relation_type {
                    1 => DependencyKind::Embedded,
                    2 => DependencyKind::Optional,
                    3 => DependencyKind::Required,
                    5 => DependencyKind::Incompatible,
                    // 4 (Tool) and 6 (Include) are not things to install.
                    _ => return None,
                };
                Some(Dependency {
                    project_id: Some(d.mod_id.to_string()),
                    version_id: None,
                    kind,
                })
            })
            .collect(),
        // Only where it is the one thing left to go on. For a fetchable file
        // the same hash is already on its `VersionFile`, and two homes for one
        // fact is two places to read it from.
        blocked_sha1: blocked_reason.as_ref().and(sha1),
        blocked_reason,
    }
}

pub async fn versions(
    client: &reqwest::Client,
    project_id: &str,
    game_version: Option<&str>,
    loader: Option<&str>,
    api_key: &str,
) -> Result<Vec<Version>> {
    let mut url = format!(
        "{API}/mods/{}/files?pageSize=50",
        urlencoding::encode(project_id)
    );
    if let Some(v) = game_version {
        url.push_str(&format!("&gameVersion={}", urlencoding::encode(v)));
    }
    if let Some(t) = loader.and_then(mod_loader_type) {
        url.push_str(&format!("&modLoaderType={t}"));
    }

    let resp: Envelope<Vec<CfFile>> = get(client, &url, api_key).await?;
    Ok(resp.data.into_iter().map(to_version).collect())
}

/// Fetch one specific file. Modpack manifests reference files by id, so this is
/// how a CurseForge pack import resolves its contents.
pub async fn file(
    client: &reqwest::Client,
    project_id: u32,
    file_id: u32,
    api_key: &str,
) -> Result<Version> {
    file_at(client, API, project_id, file_id, api_key).await
}

/// The same, against a given base URL.
pub async fn file_at(
    client: &reqwest::Client,
    base: &str,
    project_id: u32,
    file_id: u32,
    api_key: &str,
) -> Result<Version> {
    let resp: Envelope<CfFile> = get(
        client,
        &format!("{base}/mods/{project_id}/files/{file_id}"),
        api_key,
    )
    .await?;
    Ok(to_version(resp.data))
}

/// Resolve many files at once, by file id alone.
///
/// The batch counterpart to [`file`], and what a pack import uses: a manifest
/// names its contents by `{projectID, fileID}` pairs, so resolving them one at
/// a time made a three-hundred-mod pack three hundred round trips.
///
/// A file id the answer leaves out is simply absent from the result — it is
/// not an error, because one withdrawn file is not a reason to refuse the rest,
/// and the caller is the only one that knows what it asked for. A refused
/// *request*, though, fails the whole call: a short answer and "CurseForge
/// does not have these" are indistinguishable to a caller, and reading a
/// rejection the second way is how an import ends up quietly short of mods.
pub async fn files_by_ids(
    client: &reqwest::Client,
    file_ids: &[u32],
    api_key: &str,
) -> Result<Vec<Version>> {
    files_by_ids_at(client, API, file_ids, api_key).await
}

/// The same, against a given base URL.
pub async fn files_by_ids_at(
    client: &reqwest::Client,
    base: &str,
    file_ids: &[u32],
    api_key: &str,
) -> Result<Vec<Version>> {
    let mut out = Vec::new();
    for chunk in file_ids.chunks(IDS_PER_REQUEST) {
        let body = serde_json::json!({ "fileIds": chunk });
        let resp: Envelope<Vec<CfFile>> =
            post(client, &format!("{base}/mods/files"), &body, api_key).await?;
        out.extend(resp.data.into_iter().map(to_version));
    }
    Ok(out)
}

/// What CurseForge is asked in one request. The endpoint documents no cap and
/// Prism sends every fingerprint it has in one go, so this is the same
/// conservative chunk `projects_by_ids` uses rather than a published limit.
const FINGERPRINTS_PER_REQUEST: usize = 200;

/// Only `exactMatches` is read. A fingerprint that matched nothing comes back
/// in `unmatchedFingerprints`, which is the same fact as its absence here and
/// so is not modelled: a miss is a miss, not an error and not a 404.
#[derive(Debug, Deserialize)]
#[serde(rename_all = "camelCase")]
struct FingerprintMatches {
    /// `Option` because the real API sends JSON `null` for these lists, not an
    /// empty array and not an absent field, and `serde(default)` covers only
    /// the absent case — a null would otherwise fail the whole lookup.
    #[serde(default)]
    exact_matches: Option<Vec<FingerprintMatch>>,
    /// The fingerprints CurseForge looked for and does not have. This is the
    /// only thing that makes an absence an answer: a fingerprint listed here
    /// is one CurseForge has accounted for, and anything neither matched nor
    /// listed is a question it did not answer. Null for the reason above, and
    /// a null here is precisely the case that matters: nothing matched and
    /// nothing accounted for.
    #[serde(default)]
    unmatched_fingerprints: Option<Vec<u64>>,
    /// Whether the fingerprint index was ready to be asked. Measured against
    /// the real API: it answers HTTP 200 with no matches and nothing listed as
    /// unmatched for a file it demonstrably knows, roughly one call in four
    /// under load.
    #[serde(default = "built_unless_said_otherwise")]
    is_cache_built: bool,
}

fn built_unless_said_otherwise() -> bool {
    true
}

/// What a fingerprint lookup came back with.
///
/// The same shape, and the same reason, as [`crate::providers::modrinth::Answered`]:
/// a file CurseForge said it does not have and a file CurseForge did not
/// answer about are different facts, and only the first is a miss. Reading the
/// second as a miss throws away a stored link that was never wrong.
#[derive(Debug, Default)]
pub struct Fingerprinted {
    /// What CurseForge named, by the fingerprint that was asked about.
    pub found: std::collections::HashMap<u32, Version>,
    /// Asked about, and neither named nor listed as absent. Nothing is known
    /// about these.
    pub unanswered: Vec<u32>,
}

#[derive(Debug, Deserialize)]
struct FingerprintMatch {
    file: CfFile,
}

/// Ask CurseForge which of these files it holds, by the murmur2 it knows them
/// by ([`crate::net::murmur2`]).
///
/// This is the one direction that needs a fingerprint. The other is free: a
/// CurseForge file object carries its own sha1, so a CurseForge jar can be
/// looked up on Modrinth with an ordinary hash.
pub async fn match_fingerprints(
    client: &reqwest::Client,
    fingerprints: &[u32],
    api_key: &str,
) -> Result<Fingerprinted> {
    match_fingerprints_at(client, API, fingerprints, api_key).await
}

/// The same, against a given base URL.
///
/// Injectable for the same reason [`check_key_at`] is: the wire form below is
/// the one claim in this file with no primary source behind it, so a test
/// serves the request itself rather than trusting it by eye, and no test ever
/// reaches the real API.
pub async fn match_fingerprints_at(
    client: &reqwest::Client,
    base: &str,
    fingerprints: &[u32],
    api_key: &str,
) -> Result<Fingerprinted> {
    let mut out = Fingerprinted::default();
    if fingerprints.is_empty() {
        return Ok(out);
    }

    // Game-scoped rather than the bare `/fingerprints`: the fingerprint is 32
    // bits over whitespace-stripped bytes, and a collision with a file from
    // another CurseForge game would produce a confident wrong match rather
    // than a miss. If the scoped path ever answers 404, dropping the id is the
    // whole fix — same body, same correlation.
    let url = format!("{base}/fingerprints/{MINECRAFT_GAME_ID}");

    for chunk in fingerprints.chunks(FINGERPRINTS_PER_REQUEST) {
        // Decimal strings, not JSON numbers. CurseForge's published schema
        // types this `integer[]`, but the same schema types `downloadUrl` as
        // non-nullable when it is null for every author-blocked file, and
        // Prism sends strings against the live API. Copying the proven form is
        // the only way to be right without a key to test with: if a real key
        // answers HTTP 400, this line and the test that pins it are where to
        // look.
        let decimals: Vec<String> = chunk.iter().map(|f| f.to_string()).collect();
        let body = serde_json::json!({ "fingerprints": decimals });
        // A refused chunk fails the whole lookup rather than coming back as a
        // short answer. A caller cannot tell a short answer from "CurseForge
        // does not have these", and reading it the second way would disown
        // every stored CurseForge link in the chunk at once.
        let resp: Envelope<FingerprintMatches> = post(client, &url, &body, api_key).await?;
        let built = resp.data.is_cache_built;
        let unmatched = resp.data.unmatched_fingerprints.unwrap_or_default();

        for matched in resp.data.exact_matches.unwrap_or_default() {
            // Correlated by the fingerprint the answer itself carries, never
            // by position: the response is neither ordered by the request nor
            // keyed to it, and correlating by index would attach one mod's ids
            // to another's jar — a pack that installs the wrong mods and looks
            // perfectly fine.
            let Some(fingerprint) = matched.file.file_fingerprint else {
                continue;
            };
            let Ok(fingerprint) = u32::try_from(fingerprint) else {
                // Wider than the value anything here asked about, so it names
                // no candidate.
                continue;
            };
            // A withdrawn file is not a name for these bytes. Distinct from
            // one whose author turned third-party downloads off, which is a
            // real match that simply cannot be fetched — `to_version` records
            // that as `blocked_reason` and the caller decides.
            if !matched.file.is_available {
                continue;
            }
            out.found.insert(fingerprint, to_version(matched.file));
        }

        // Whatever this chunk asked about and CurseForge neither named nor
        // listed as absent. A cache that was not built accounts for nothing at
        // all, so the whole chunk is unanswered — which is the case measured
        // against the real API, where an unbuilt index answers 200 with two
        // empty lists for a file it knows perfectly well.
        let accounted: std::collections::HashSet<u32> = unmatched
            .iter()
            .filter_map(|f| u32::try_from(*f).ok())
            .collect();
        for fingerprint in chunk {
            if out.found.contains_key(fingerprint) {
                continue;
            }
            if built && accounted.contains(fingerprint) {
                continue;
            }
            out.unanswered.push(*fingerprint);
        }
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The sentences at the top of this file, which is where a forker reads
    /// about the key while they are in the file that uses it.
    fn module_doc() -> String {
        include_str!("curseforge.rs")
            .lines()
            .take_while(|l| l.starts_with("//!") || l.trim().is_empty())
            .collect::<Vec<_>>()
            .join("\n")
    }

    /// This file agrees with the fork notice in `config.rs` rather than
    /// contradicting it.
    ///
    /// It used to say the key "CurseForge issues per developer and explicitly
    /// forbids sharing, so Geode ships without one and asks the user for
    /// theirs. Everything here is inert until that key is set." All three
    /// claims are false — `DEFAULT_CURSEFORGE_KEY` is committed,
    /// `default_curseforge_key` returns it, and there is no box in the app to
    /// paste one into — and the notice above that constant says so in terms.
    /// A forker reading the file that *uses* the key was being told the
    /// opposite of the one thing that makes shipping it legitimate, which is
    /// exactly the belief that ends in Geode's key going out under another
    /// name.
    #[test]
    fn the_module_doc_points_at_the_fork_notice_rather_than_denying_the_key() {
        let doc = module_doc();
        assert!(
            doc.contains("DEFAULT_CURSEFORGE_KEY") && doc.contains("config.rs"),
            "the doc does not say where the shipped key is: {doc}"
        );
        assert!(
            doc.contains("fork notice"),
            "the doc does not send a forker to the notice that licenses the key: {doc}"
        );
        assert!(
            doc.contains("fork") && doc.contains("console.curseforge.com"),
            "the doc does not say a fork must request its own: {doc}"
        );
        assert!(
            doc.contains(r#"`""`"#),
            "the doc does not say an empty key is a build that works: {doc}"
        );
        assert!(
            !doc.contains("ships without"),
            "the doc still says Geode ships without a key: {doc}"
        );
    }

    /// Nothing in either provider file sends anybody to a CurseForge key field
    /// in Settings, because there is none.
    ///
    /// `src/views/Settings.tsx` has no such control and the removal was
    /// deliberate — a person who wants to play Minecraft should never read the
    /// word "key". In a fork built with an empty key these refusals are the
    /// strings that are actually reached, and every one of them used to
    /// instruct an impossible action.
    #[test]
    fn no_refusal_sends_anybody_to_a_control_that_does_not_exist() {
        for (name, text) in [
            ("providers/curseforge.rs", include_str!("curseforge.rs")),
            ("providers/mod.rs", include_str!("mod.rs")),
            ("commands.rs", include_str!("../commands.rs")),
            ("install/identity.rs", include_str!("../install/identity.rs")),
            ("instance/modpack.rs", include_str!("../instance/modpack.rs")),
            ("instance/pack_update.rs", include_str!("../instance/pack_update.rs")),
            ("plan/pack.rs", include_str!("../plan/pack.rs")),
            ("plan/resolve.rs", include_str!("../plan/resolve.rs")),
        ] {
            // Only the half of the file that can be read on screen. A test
            // naming the words it is looking for is still a test.
            let shipped = text.split("\n#[cfg(test)]").next().unwrap_or(text);
            assert!(
                !shipped.contains("in Settings"),
                "{name} still points at a CurseForge key field in Settings"
            );
        }
    }

    /// Every id this file splices into a URL *path* is either wrapped in
    /// `urlencoding::encode` or is an integer by type.
    ///
    /// `modrinth.rs` encodes all of its; this file encoded none of them, and
    /// the next endpoint added here copies whichever neighbour it sits beside.
    /// The host is fixed by [`API`], so the authority cannot be moved, but an
    /// id holding `?`, `#` or `..` addresses a different path or query on that
    /// same host while still carrying the `x-api-key` header.
    ///
    /// Asserted as the whole set of names rather than per call site, so an
    /// endpoint added later is either in the set or breaks the test. The two
    /// names allowed in it are [`file_at`]'s, which settles the question the
    /// other way: both are `u32`, so there is nothing a caller could put in
    /// them.
    #[test]
    fn an_id_in_a_url_path_is_encoded_unless_its_type_makes_that_pointless() {
        let text = include_str!("curseforge.rs");
        let mut spliced: Vec<&str> = Vec::new();
        for prefix in ["{API}/", "{base}/"] {
            for (at, _) in text.match_indices(prefix) {
                let rest = &text[at + prefix.len()..];
                // As far as the URL path goes: a quote, a `?` or anything else
                // that cannot be in one ends it. A query string is a place for
                // an encoded value, not a place an id can address something
                // else from.
                let end = rest
                    .find(|c: char| !(c.is_ascii_alphanumeric() || "{}/_-.".contains(c)))
                    .unwrap_or(rest.len());
                // `{}` is a positional argument — the `encode` call beside it.
                spliced.extend(
                    rest[..end]
                        .split('{')
                        .skip(1)
                        .filter_map(|after| after.split('}').next())
                        .filter(|name| !name.is_empty()),
                );
            }
        }
        spliced.sort_unstable();
        spliced.dedup();
        assert_eq!(
            spliced,
            ["MINECRAFT_GAME_ID", "file_id", "project_id"],
            "an id reaches a URL path unencoded: wrap it in urlencoding::encode the \
             way modrinth.rs does, or take it as a u32 the way file_at does"
        );
    }

    #[test]
    fn flags_a_shell_mangled_key() {
        // `$2a$10$abc...` with the shell having eaten the variable-looking parts.
        let hint = key_shape_hint("abc");
        assert!(hint.contains("shell"), "{hint}");
    }

    #[test]
    fn flags_a_key_that_is_not_bcrypt_shaped() {
        let hint = key_shape_hint("a-perfectly-long-but-wrong-looking-key-value");
        assert!(hint.contains("CurseForge key"), "{hint}");
    }

    #[test]
    fn accepts_a_well_shaped_key() {
        let key = format!("$2a$10${}", "a".repeat(53));
        assert_eq!(key.len(), CF_KEY_LEN);
        let hint = key_shape_hint(&key);
        assert!(
            hint.contains("length and prefix are both correct"),
            "{hint}"
        );
    }

    #[test]
    fn flags_a_truncated_key() {
        // Right prefix, wrong length — a partial paste.
        let key = format!("$2a$10${}", "a".repeat(20));
        let hint = key_shape_hint(&key);
        assert!(hint.contains("part is missing"), "{hint}");
    }

    #[test]
    fn flags_an_overlong_key() {
        let key = format!("$2a$10${}", "a".repeat(80));
        let hint = key_shape_hint(&key);
        assert!(hint.contains("something extra"), "{hint}");
    }

    #[test]
    fn flags_a_lookalike_unicode_character() {
        // Cyrillic \u{430} in place of ASCII 'a' — same width on screen, same char count.
        let key = format!("$2a$10$\u{430}{}", "a".repeat(52));
        assert_eq!(key.chars().count(), CF_KEY_LEN);
        let hint = key_shape_hint(&key);
        assert!(hint.contains("non-ASCII"), "{hint}");
        assert!(hint.contains("Character 8"), "{hint}");
    }

    #[test]
    fn flags_embedded_whitespace() {
        let key = format!("$2a$10$ {}", "a".repeat(52));
        let hint = key_shape_hint(&key);
        assert!(hint.contains("whitespace"), "{hint}");
    }

    #[test]
    fn clean_key_has_no_charset_problem() {
        let key = format!("$2a$10${}", "aB3./".repeat(10) + "aaa");
        assert!(key_charset_problem(&key).is_none());
    }

    #[test]
    fn fingerprint_hides_the_secret() {
        let key = format!("$2a$10${}", "s".repeat(53));
        let fp = fingerprint(&key);
        assert!(fp.starts_with("$2a$10$"), "{fp}");
        assert!(fp.contains("60 characters"), "{fp}");
        assert!(!fp.contains(&"s".repeat(10)), "payload leaked: {fp}");
    }

    #[test]
    fn maps_loader_ids_both_ways() {
        assert_eq!(mod_loader_type("NeoForge"), Some(6));
        assert_eq!(loader_name(Some(4)), Some("fabric"));
        assert_eq!(mod_loader_type("not-a-loader"), None);
    }

    #[test]
    fn splits_loaders_out_of_game_versions() {
        let file = CfFile {
            id: 1,
            mod_id: 2,
            display_name: "Cool Mod 1.0".into(),
            file_name: "coolmod-1.0.jar".into(),
            release_type: 1,
            file_date: None,
            file_length: Some(100),
            download_count: 5.0,
            download_url: Some("https://example.invalid/coolmod.jar".into()),
            game_versions: vec!["1.21.1".into(), "Fabric".into()],
            hashes: vec![CfHash {
                value: "abc".into(),
                algo: 1,
            }],
            dependencies: vec![],
            file_fingerprint: None,
            is_available: true,
        };
        let v = to_version(file);
        assert_eq!(v.game_versions, vec!["1.21.1"]);
        assert_eq!(v.loaders, vec!["fabric"]);
        assert_eq!(v.files[0].sha1.as_deref(), Some("abc"));
        assert!(v.blocked_reason.is_none());
    }

    #[test]
    fn marks_undistributable_files_blocked() {
        let file = CfFile {
            id: 1,
            mod_id: 2,
            display_name: "Blocked".into(),
            file_name: "blocked.jar".into(),
            release_type: 1,
            file_date: None,
            file_length: None,
            download_count: 0.0,
            download_url: None,
            game_versions: vec!["1.21.1".into()],
            hashes: vec![],
            dependencies: vec![],
            file_fingerprint: None,
            is_available: true,
        };
        let v = to_version(file);
        assert!(v.blocked_reason.is_some());
        assert!(v.files.is_empty());
    }
}
