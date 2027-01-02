use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::paths::Paths;

fn default_memory() -> u32 {
    4096
}

/// A conservative, widely-recommended G1 tuning. Users can replace it wholesale
/// in Settings; we never merge or second-guess what they type.
fn default_java_args() -> String {
    "-XX:+UnlockExperimentalVMOptions -XX:+UseG1GC -XX:G1NewSizePercent=20 \
     -XX:G1ReservePercent=20 -XX:MaxGCPauseMillis=50 -XX:G1HeapRegionSize=32M"
        .to_string()
}

fn default_concurrency() -> usize {
    12
}

fn default_theme() -> String {
    "dark".into()
}

fn default_accent() -> String {
    "#4ade80".into()
}

/// A `#rrggbb` accent, else [`default_accent`].
///
/// The frontend writes this straight into the `--accent` custom property and
/// reads it back to pick readable ink for the buttons filled with it. Nothing
/// downstream re-checks the string, so anything that is not six hex digits
/// leaves the page with a colour the browser may not accept and an ink colour
/// chosen for whatever the parse failed on. The app itself can only produce
/// hex — the swatches are literals and the picker is `<input type="color">` —
/// so this is about a `config.json` someone edited by hand, which is the one
/// way a value nobody wrote in the UI gets in.
pub fn valid_accent(raw: &str) -> String {
    let hex = raw.trim();
    if hex.len() == 7
        && hex.starts_with('#')
        && hex[1..].bytes().all(|b| b.is_ascii_hexdigit())
    {
        hex.to_ascii_lowercase()
    } else {
        default_accent()
    }
}

/// The CurseForge key Geode searches with.
///
/// Committed, the way Prism Launcher and PolyMC commit theirs. There is no
/// box to paste one into any more, so withholding it would not protect a key
/// — it would only mean CurseForge did not work, for everyone, in every build
/// that is still this software.
///
/// **If you fork or rebrand Geode you must request your own and put it here.**
/// CurseForge's terms say a key is non-transferable and must not be disclosed
/// to a third party, and they require a derivative work to use its own; this
/// one was issued for Geode. Keys are free to request at
/// <https://console.curseforge.com/>. Setting this to `""` compiles fine and
/// turns CurseForge off, which is a supported way to build — Modrinth needs no
/// key and keeps working.
///
/// The bill for misuse does not arrive at the forker's address. A key is
/// revoked by CurseForge, and revoking this one takes CurseForge away from
/// everybody using the real thing at once.
const DEFAULT_CURSEFORGE_KEY: &str = "$2a$10$Y16nsLYwkM9oHOxqf8J2tOCyUudDxritcaeGWPrq/CWoqoL3ni5Mi";

/// The key to search CurseForge with: `GEODE_CURSEFORGE_KEY` at build time if
/// it was given, else [`DEFAULT_CURSEFORGE_KEY`]. Empty either way means no
/// CurseForge, which is a build that works.
pub fn default_curseforge_key() -> Option<String> {
    let key = option_env!("GEODE_CURSEFORGE_KEY")
        .unwrap_or(DEFAULT_CURSEFORGE_KEY)
        .trim();
    (!key.is_empty()).then(|| key.to_string())
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Config {
    /// Default heap size for new instances, in MiB.
    pub memory_mb: u32,
    pub java_args: String,
    /// Explicit JVM to use instead of auto-detection.
    pub java_path: Option<String>,
    /// Azure application id for Microsoft sign-in.
    pub client_id: Option<String>,
    /// CurseForge API key. Falls back to one baked in at build time; see
    /// [`default_curseforge_key`].
    pub curseforge_api_key: Option<String>,
    pub theme: String,
    pub accent: String,
    /// Hide the launcher window while the game runs.
    pub hide_on_launch: bool,
    /// Leave Geode in the system tray when its window is closed, instead of
    /// exiting.
    pub close_to_tray: bool,
    /// Whether the one-time "Geode will keep running in the tray" question has
    /// been answered.
    ///
    /// Not a setting anybody sets: [`crate::tray`] writes it the first time a
    /// close would hide the window, and never clears it. It is in `config.json`
    /// rather than in memory because a question asked once a session is a
    /// question asked for ever, and because the case it exists for — a tray
    /// icon no host renders, which cannot be detected — is one the person has
    /// to be able to answer before the window goes anywhere.
    pub tray_explained: bool,
    pub concurrent_downloads: usize,
    /// Ask, when a server's page is opened, about what it was kept from on the
    /// home network. Its Settings tell of it either way.
    pub ask_about_refused: bool,
    /// Show snapshots and other non-release versions in the version picker.
    pub show_snapshots: bool,
    /// The one Geode version the person pressed "Skip this one" for.
    ///
    /// Kept here rather than in memory because the point of a skip is that it
    /// outlives the sitting it was made in; and kept as the single version
    /// rather than a list because a skip is not a way to turn updates off —
    /// the next release replaces it. See [`crate::update::offer`].
    pub skipped_update: Option<String>,
    /// How players reach this machine to fetch a shared server's pack.
    pub share: ShareConfig,
}

/// How this machine serves shared servers' packs to players.
///
/// One port for every shared server: the secret in a link, not the port, picks
/// which server's pack a request gets, so an admin with five servers opens one
/// port, once.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct ShareConfig {
    pub port: u16,
    pub mapping: PortMapping,
    /// Used in links instead of the address Geode detects: a domain, a tunnel's
    /// `host:port`, or an `https://` URL in front of this machine.
    pub public_address: Option<String>,
}

/// Whether Geode opens the pack port on the router itself.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum PortMapping {
    /// Ask the router over UPnP, renew the lease, and remove it on exit.
    #[default]
    Auto,
    /// Leave the router alone; the admin forwards the port themselves.
    Manual,
}

impl Default for ShareConfig {
    fn default() -> Self {
        Self {
            // Beside Minecraft's own range rather than in it: admins running
            // several servers count up from 25565, and this should not be the
            // port one of them lands on.
            port: 25590,
            mapping: PortMapping::Auto,
            public_address: None,
        }
    }
}

impl Default for Config {
    fn default() -> Self {
        Self {
            memory_mb: default_memory(),
            java_args: default_java_args(),
            java_path: None,
            // Not seeded from the build-time id, for the same reason as the
            // key below — and this one had to learn it the hard way. Seeding
            // it here only reaches a config.json that does not exist yet: a
            // file written before the id was baked in holds `"clientId":
            // null`, `#[serde(default)]` fills absent fields and not explicit
            // nulls, so the compiled-in id stayed shadowed for ever and the
            // app asked for an id it already had. `effective_client_id`
            // layers instead.
            client_id: None,
            // Deliberately not seeded from the build-time key: that would get
            // written into config.json on first save, and a later `null` there
            // would then shadow it. `effective_curseforge_key` layers instead.
            curseforge_api_key: None,
            theme: default_theme(),
            accent: default_accent(),
            hide_on_launch: false,
            // On, so the everyday "I'm done with the launcher" click stops
            // nothing. With no appindicator library there is no tray, and
            // `tray::close_should_hide` then falls through to exiting with the
            // warning, exactly as before this existed — but a library that
            // loads is not a tray anyone can see, and that case cannot be
            // detected, so the default is only safe because of the field
            // below: the first close asks before it hides anything.
            close_to_tray: true,
            tray_explained: false,
            concurrent_downloads: default_concurrency(),
            ask_about_refused: true,
            show_snapshots: false,
            skipped_update: None,
            share: ShareConfig::default(),
        }
    }
}

impl Config {
    pub async fn load(paths: &Paths) -> Result<Self> {
        match tokio::fs::read(paths.config_file()).await {
            Ok(bytes) => {
                let mut config: Self =
                    serde_json::from_slice(&bytes).map_err(|e| Error::json("config.json", e))?;
                // Checked on the way in rather than at every reader: a
                // hand-edited file is the only way a non-hex accent arrives,
                // and once it is in memory the frontend has it. Dropping it
                // here means it is also gone from the next save.
                config.accent = valid_accent(&config.accent);
                Ok(config)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    /// Written owner-only, like `accounts.json` beside it. Nothing in Geode
    /// can save a CurseForge key today — the box to paste one into was taken
    /// out on purpose — but `curseforge_api_key` and `client_id` are still
    /// fields in this file, and a config that can hold a credential is not one
    /// to leave at 0644 waiting for the day one arrives.
    pub async fn save(&self, paths: &Paths) -> Result<()> {
        tokio::fs::create_dir_all(&paths.root).await?;
        crate::auth::store::write_private(&paths.config_file(), &serde_json::to_vec_pretty(self)?)
            .await
    }

    /// The Azure application id to actually sign in with: whatever the user
    /// saved, else whatever was compiled in from `GEODE_CLIENT_ID`. Every
    /// caller that is about to talk to Microsoft reads this rather than the
    /// field, so a private build signs in without anyone typing anything.
    pub fn effective_client_id(&self) -> Option<String> {
        self.client_id
            .as_ref()
            .map(|id| id.trim())
            .filter(|id| !id.is_empty())
            .map(str::to_string)
            .or_else(crate::auth::default_client_id)
    }

    /// The key to actually send to CurseForge: whatever the user saved, else
    /// whatever was compiled in.
    pub fn effective_curseforge_key(&self) -> Option<String> {
        self.curseforge_api_key
            .as_ref()
            .map(|k| k.trim())
            .filter(|k| !k.is_empty())
            .map(str::to_string)
            .or_else(default_curseforge_key)
    }

    /// The config as the frontend sees it — the CurseForge key is replaced with
    /// booleans so a secret never has to round-trip through the webview.
    pub fn redacted(&self) -> serde_json::Value {
        let mut v = serde_json::to_value(self).unwrap_or_default();
        if let Some(obj) = v.as_object_mut() {
            let from_config = self
                .curseforge_api_key
                .as_ref()
                .is_some_and(|k| !k.trim().is_empty());
            obj.remove("curseforgeApiKey");
            obj.insert(
                "hasCurseforgeKey".into(),
                serde_json::Value::Bool(self.effective_curseforge_key().is_some()),
            );
            // Lets Settings explain where the key came from, and hide a
            // "Remove" button that could not actually remove a compiled-in one.
            obj.insert(
                "curseforgeKeyFromBuild".into(),
                serde_json::Value::Bool(!from_config && default_curseforge_key().is_some()),
            );
            // `clientId` itself stays as the user typed it, so the Settings
            // field keeps meaning "what you saved". Whether sign-in *works*
            // is a different question once a build can carry its own id.
            obj.insert(
                "hasClientId".into(),
                serde_json::Value::Bool(self.effective_client_id().is_some()),
            );
            obj.insert(
                "clientIdFromBuild".into(),
                serde_json::Value::Bool(
                    !self
                        .client_id
                        .as_ref()
                        .is_some_and(|id| !id.trim().is_empty())
                        && crate::auth::default_client_id().is_some(),
                ),
            );
        }
        v
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Every credential compiled in with `option_env!` has to be listed in
    /// `build.rs`'s `BAKED`, or Cargo never learns that the build depends on
    /// it: setting the value and rebuilding then reuses the cached binary and
    /// appears to do nothing at all, with no error anywhere.
    ///
    /// That is not hypothetical. `GEODE_GOOGLE_CLIENT_ID` was once added
    /// with the Drive sharing and never listed, so a private build could carry
    /// a client id in `.env` and still behave as though it had none. Drive is
    /// gone and so is that key, but the trap is not: this reads both sides and
    /// makes the next omission a test failure instead.
    #[test]
    fn every_compiled_in_credential_is_one_cargo_watches() {
        let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR"));
        let build = std::fs::read_to_string(root.join("build.rs")).expect("build.rs");
        let baked = build
            .split("const BAKED")
            .nth(1)
            .and_then(|rest| rest.split(';').next())
            .expect("build.rs has no BAKED list");

        // Every compile-time credential read anywhere under src/, which is the
        // only way a value reaches the binary. The needle is spelled in two
        // halves so this test does not find its own source.
        let needle = concat!("option", "_env!(", "\"");
        let mut used: Vec<String> = Vec::new();
        let mut walk = vec![root.join("src")];
        while let Some(dir) = walk.pop() {
            for entry in std::fs::read_dir(&dir).expect("src is readable").flatten() {
                let path = entry.path();
                if path.is_dir() {
                    walk.push(path);
                    continue;
                }
                if path.extension().is_none_or(|e| e != "rs") {
                    continue;
                }
                let text = std::fs::read_to_string(&path).expect("a source file");
                for after in text.split(needle).skip(1) {
                    if let Some(name) = after.split('"').next() {
                        used.push(name.to_string());
                    }
                }
            }
        }
        assert!(!used.is_empty(), "found no option_env! at all, so this proves nothing");

        let missing: Vec<&String> = used.iter().filter(|name| !baked.contains(*name)).collect();
        assert!(
            missing.is_empty(),
            "compiled in but not in build.rs's BAKED, so Cargo will not rebuild when they \
             change and the value silently never arrives: {missing:?}"
        );
    }

    fn with_key(key: &str) -> Config {
        Config {
            curseforge_api_key: Some(key.into()),
            ..Config::default()
        }
    }

    #[test]
    fn user_key_wins_over_build_key() {
        let config = with_key("user-key");
        assert_eq!(
            config.effective_curseforge_key().as_deref(),
            Some("user-key")
        );
    }

    #[test]
    fn blank_user_key_falls_through() {
        let config = with_key("   ");
        // Whitespace is not a key; it must not mask a compiled-in one.
        assert_eq!(config.effective_curseforge_key(), default_curseforge_key());
    }

    #[test]
    fn effective_key_matches_build_when_unset() {
        let config = Config::default();
        assert_eq!(config.effective_curseforge_key(), default_curseforge_key());
    }

    /// The accent goes into a CSS custom property as it stands, and the ink
    /// colour for everything filled with it is read back off the same string.
    /// Nothing in the app can produce anything but `#rrggbb`, so what this
    /// guards is a hand-edited config.json — and a value that gets past here
    /// is one the page cannot do anything sensible with.
    #[test]
    fn only_a_six_digit_hex_accent_is_kept() {
        assert_eq!(valid_accent("#38BDF8"), "#38bdf8");
        assert_eq!(valid_accent("  #38bdf8  "), "#38bdf8");
        for bad in ["", "   ", "red", "#fff", "38bdf8", "#38bdf", "#38bdf8g"] {
            assert_eq!(
                valid_accent(bad),
                default_accent(),
                "{bad:?} was kept as an accent"
            );
        }
    }


    #[test]
    fn redacted_never_leaks_the_key() {
        let config = with_key("super-secret");
        let v = config.redacted();
        let text = serde_json::to_string(&v).unwrap();
        assert!(!text.contains("super-secret"), "key leaked to the frontend");
        assert_eq!(v["hasCurseforgeKey"], serde_json::json!(true));
        assert_eq!(v["curseforgeKeyFromBuild"], serde_json::json!(false));
    }

    /// The bug this guards: seeding `Default` with the compiled-in id put it
    /// into config.json on first save, and a config.json written *before* the
    /// id existed holds `"clientId": null` instead. `#[serde(default)]` fills
    /// fields that are *absent*, never ones that are explicitly null, so that
    /// file turned the id back into `None` on every load and the app asked
    /// for an id it was already carrying. The id has to come from the
    /// layering in `effective_client_id` and never from here.
    ///
    /// Asserted on `Default` rather than on a loaded file because this holds
    /// with or without the `.env` that CI does not have.
    #[test]
    fn the_build_time_client_id_is_never_written_into_the_config() {
        assert_eq!(Config::default().client_id, None);
    }

    /// The default the owner asked for, pinned so a later afternoon cannot
    /// quietly flip it to false "to be safe" — that would ship the feature off
    /// and bury it three levels down in Settings where nobody finds it.
    ///
    /// The second half is what makes the first half safe: a tray icon nothing
    /// renders is indistinguishable from a working one, so the default is on
    /// *and* the first close asks before it hides anything.
    #[test]
    fn closing_the_window_keeps_geode_running_by_default_and_asks_first() {
        assert!(Config::default().close_to_tray);
        assert!(!Config::default().tray_explained);
    }

    /// The serde migration, proved rather than reasoned about: the container
    /// `#[serde(default)]` on `Config` fills an absent field from
    /// `Config::default()`, not from `bool::default()`, so every config.json
    /// already on disk gets the new behaviour and there is no silent split
    /// between old and new installs. Fails loudly if anyone ever adds a
    /// field-level `#[serde(default)]` or moves the container attribute, which
    /// is the change that would hand old installs `false`.
    #[test]
    fn a_config_written_before_the_tray_existed_still_closes_to_the_tray() {
        let config: Config =
            serde_json::from_str(r#"{"memoryMb": 2048, "theme": "dark", "showSnapshots": true}"#)
                .expect("a config.json from before close-to-tray existed");
        assert!(config.close_to_tray);
        // And is asked about it, once, like a fresh install: an existing
        // config.json is exactly the case where the window would otherwise
        // disappear into a tray the person has never thought about.
        assert!(!config.tray_explained);
        assert_eq!(config.memory_mb, 2048);
    }

    #[test]
    fn an_id_saved_in_settings_wins_over_the_compiled_in_one() {
        let config = Config {
            client_id: Some("typed-into-settings".into()),
            ..Config::default()
        };
        assert_eq!(
            config.effective_client_id().as_deref(),
            Some("typed-into-settings")
        );
    }

    /// `config.json` has fields for a CurseForge key and an application id, so
    /// it is written on the same terms as the accounts beside it rather than
    /// on the terms of a file holding only a theme.
    ///
    /// The mode this would otherwise come out at is the umask's, so that is
    /// measured first — see
    /// [`crate::paths::insist_others_could_read_a_plain_file`], without which
    /// this passes on a machine at `umask 077` whatever `save` does.
    #[cfg(unix)]
    #[tokio::test]
    async fn the_config_is_readable_only_by_its_owner() {
        use std::os::unix::fs::PermissionsExt;

        let scratch = crate::paths::Scratch::new("config-mode");
        crate::paths::insist_others_could_read_a_plain_file(&scratch.paths.root);
        Config::default().save(&scratch.paths).await.unwrap();

        let mode = std::fs::metadata(scratch.paths.config_file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// The same claim on Windows, where it is an access list rather than a
    /// mode.
    #[cfg(windows)]
    #[tokio::test]
    async fn the_config_carries_an_owner_only_access_list() {
        let scratch = crate::paths::Scratch::new("config-acl");
        Config::default().save(&scratch.paths).await.unwrap();

        crate::auth::store::winacl::assert_owner_only(&scratch.paths.config_file());
    }

    /// A field cleared to spaces is a field with nothing in it, not an id
    /// that happens to be blank — otherwise clearing the box would turn
    /// sign-in off in a build that can sign in perfectly well.
    #[test]
    fn a_blank_client_id_falls_back_rather_than_disabling_sign_in() {
        let config = Config {
            client_id: Some("   ".into()),
            ..Config::default()
        };
        assert_eq!(config.effective_client_id(), crate::auth::default_client_id());
    }
}
