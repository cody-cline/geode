//! Account persistence.
//!
//! Tokens live in `accounts.json` with owner-only permissions. This is the same
//! posture as the official launcher and Prism: a plain file readable by the
//! user's own processes. It is not protection against local malware — anything
//! running as the user could equally read a keyring-unlocked secret.

use std::path::Path;

use serde::{Deserialize, Serialize};

use crate::error::{Error, Result};
use crate::paths::Paths;

/// How [`create_private`] asks for the same thing on Windows, where there is no
/// mode. Lives under this file because `create_private` is what every
/// credential file Geode rewrites goes through; `share::identity` and
/// `server::transfer`, which each create one once, reach it from here.
#[cfg(windows)]
pub(crate) mod winacl;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum AccountKind {
    Microsoft,
    Offline,
    /// A session borrowed from another launcher, which Geode no longer does.
    ///
    /// The variant stays only so an `accounts.json` written before that was
    /// removed still parses: drop it and serde fails the whole file, which
    /// would lose every account on the install rather than the one that is
    /// obsolete. [`AccountsFile::load`] discards these as it reads them, and
    /// nothing ever writes one.
    Imported,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Account {
    /// The Minecraft profile UUID (dashed).
    pub id: String,
    pub username: String,
    pub kind: AccountKind,
    #[serde(default)]
    pub mc_access_token: Option<String>,
    #[serde(default)]
    pub mc_expires_at: i64,
    #[serde(default)]
    pub msa_refresh_token: Option<String>,
    /// Whether Microsoft has refused to renew this sign-in.
    ///
    /// Set only when Microsoft answered and the answer was no — the
    /// `invalid_grant` of [`crate::auth::refresh_msa`] — and never when a
    /// renewal simply could not reach it. Without this, an account whose
    /// token was revoked server-side still holds the string on disk and the
    /// Accounts screen calls it healthy while every launch fails.
    ///
    /// The refresh token itself is deliberately left alone: a stored flag
    /// cleared by the next successful renewal costs nothing, where throwing
    /// the token away is unrecoverable, and a renewal is the only thing that
    /// can tell the difference.
    #[serde(default)]
    pub msa_rejected: bool,
    #[serde(default)]
    pub added_at: i64,
    /// Left on the struct so an old file still parses; never written.
    #[serde(default, skip_serializing)]
    pub source_path: Option<String>,
    #[serde(default, skip_serializing)]
    pub source_label: Option<String>,
}

impl Account {
    pub fn offline(username: String) -> Self {
        Self {
            id: super::offline_uuid(&username),
            username,
            kind: AccountKind::Offline,
            mc_access_token: None,
            mc_expires_at: 0,
            msa_refresh_token: None,
            msa_rejected: false,
            added_at: chrono::Utc::now().timestamp(),
            source_path: None,
            source_label: None,
        }
    }

    /// Refresh a little early so a token cannot expire between the check and
    /// the game actually contacting the session server.
    pub fn token_expired(&self) -> bool {
        self.mc_expires_at - 300 <= chrono::Utc::now().timestamp()
    }
}

/// What the frontend sees. Never includes tokens.
#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountView {
    pub id: String,
    pub username: String,
    pub kind: AccountKind,
    pub active: bool,
    pub needs_reauth: bool,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct AccountsFile {
    #[serde(default)]
    pub accounts: Vec<Account>,
    #[serde(default)]
    pub active: Option<String>,
}

impl AccountsFile {
    pub async fn load(paths: &Paths) -> Result<Self> {
        let path = paths.accounts_file();
        match tokio::fs::read(&path).await {
            Ok(bytes) => {
                let mut file: Self =
                    serde_json::from_slice(&bytes).map_err(|e| Error::json("accounts.json", e))?;
                // Borrowed sessions are gone. They could never be renewed
                // here, so one in an old file is at best hours from useless;
                // dropping it quietly beats offering an account that cannot
                // play. `active` is repaired rather than left pointing at
                // something no longer in the list.
                file.accounts.retain(|a| a.kind != AccountKind::Imported);
                if !file
                    .active
                    .as_deref()
                    .is_some_and(|id| file.accounts.iter().any(|a| a.id == id))
                {
                    file.active = file.accounts.first().map(|a| a.id.clone());
                }
                Ok(file)
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Self::default()),
            Err(e) => Err(e.into()),
        }
    }

    pub async fn save(&self, paths: &Paths) -> Result<()> {
        let path = paths.accounts_file();
        if let Some(parent) = path.parent() {
            tokio::fs::create_dir_all(parent).await?;
        }
        write_private(&path, &serde_json::to_vec_pretty(self)?).await
    }

    pub fn views(&self) -> Vec<AccountView> {
        self.accounts
            .iter()
            .map(|a| AccountView {
                id: a.id.clone(),
                username: a.username.clone(),
                kind: a.kind,
                active: self.active.as_deref() == Some(a.id.as_str()),
                // Two ways a Microsoft account needs signing in again, and the
                // second is the common one: a token that was never there, and
                // one Microsoft has since refused. Reading only the first
                // called a revoked account healthy, badge and all, while every
                // launch it made failed.
                needs_reauth: a.kind == AccountKind::Microsoft
                    && (a.msa_refresh_token.is_none() || a.msa_rejected),
            })
            .collect()
    }

    /// Whether this install has an account that has proved it owns Minecraft:
    /// Java Edition.
    ///
    /// One kind qualifies, and it was checked against Minecraft itself rather
    /// than taken on trust: a Microsoft sign-in is refused with
    /// [`crate::error::Error::NoEntitlement`] when Minecraft lists nothing the
    /// account owns or has no Java profile for it. Borrowed sessions used to
    /// count too; with those gone this is simply "somebody signed in here".
    ///
    /// This is what an offline account is allowed behind. An offline account
    /// exists to play a copy you already own — single-player, or a LAN or
    /// private server with authentication off — and not to play without
    /// owning one. Mojang's rule for any launcher that talks to their APIs is
    /// that ownership is verified before gameplay "regardless of server
    /// configuration", so the check cannot live in the server's settings; it
    /// has to be here. Asked once per install, which is the shape Prism
    /// Launcher settled on for the same reason.
    ///
    /// Asked when an offline account is added and again whenever one is played,
    /// in [`resolve`], so taking the last Microsoft account away stops the
    /// offline ones until there is one here again. They stay in the list.
    pub fn owns_the_game(&self) -> bool {
        self.accounts
            .iter()
            .any(|a| a.kind == AccountKind::Microsoft)
    }

    pub fn active_account(&self) -> Option<&Account> {
        let id = self.active.as_deref()?;
        self.accounts.iter().find(|a| a.id == id)
    }

    /// Add or replace by profile id, and select it.
    pub fn upsert(&mut self, account: Account) {
        self.active = Some(account.id.clone());
        match self.accounts.iter_mut().find(|a| a.id == account.id) {
            Some(existing) => *existing = account,
            None => self.accounts.push(account),
        }
    }

    pub fn remove(&mut self, id: &str) {
        self.accounts.retain(|a| a.id != id);
        if self.active.as_deref() == Some(id) {
            self.active = self.accounts.first().map(|a| a.id.clone());
        }
    }
}

/// Replace a file only the owning user may read: `accounts.json`,
/// `config.json`, `hosts.json`.
///
/// Whole or not at all, through [`crate::server::write_atomic_private`]. Each
/// of these is the only copy of what it holds, and a save that empties the
/// file before filling it in turns a full disk or a killed process into a lost
/// sign-in: a refresh token nothing can work out again, and an `accounts.json`
/// that no account command can read until somebody deletes it by hand. This did
/// exactly that until it went the way `share.json` already did.
///
/// Replacing also repairs. A file left at 0644 by a Geode older than any of
/// this takes the new file's protection with its contents, so there is no
/// chmod here to land late.
///
/// Through a link, though, and not over it. A rename replaces the link itself,
/// and `config.json` is a file people keep in a dotfiles folder and link to
/// from here. Followed a link at a time rather than by asking for the real
/// path, which there is none of until the file at the end exists.
pub(crate) async fn write_private(path: &Path, bytes: &[u8]) -> Result<()> {
    let mut target = path.to_path_buf();
    // As many as Linux follows, so links that go round in a circle end too.
    for _ in 0..40 {
        let Ok(to) = tokio::fs::read_link(&target).await else {
            break;
        };
        // Relative to the folder the link is in, unless it is absolute, which
        // `push` replaces the whole path with.
        target.pop();
        target.push(to);
    }
    crate::server::write_atomic_private(&target, bytes).await
}

/// Create a file only the owning user can read, for a secret about to be
/// written into it.
///
/// The protection is asked for as the file is created, never widened first and
/// narrowed after — which is what a plain create does, and what left a refresh
/// token and every host's token sitting at 0644 for the two awaits it took a
/// chmod to land. The folders above these files are traversable, so that
/// window needs no guessing to hit: one watch on the directory and whatever is
/// watching reads the whole file. `share::identity::write_new` says the same
/// thing about the sharing key, one module over.
///
/// `path` is a temporary name, and whatever is there already is what a save
/// that died left behind, under a process id that has come round again. It is
/// cleared rather than opened, because neither a mode nor an access list does
/// anything for a file that already exists.
///
/// Two platforms, two mechanisms. On Unix that is the mode. On Windows there is
/// none, so [`winacl`] asks instead for an access list naming this account,
/// Local System and the Administrators group, with inheritance off. CI's
/// Windows runner tests that; the module says what it leaves unproved.
pub(crate) async fn create_private(path: &Path) -> std::io::Result<tokio::fs::File> {
    let _ = tokio::fs::remove_file(path).await;

    #[cfg(windows)]
    {
        // Off the async threads, where `tokio::fs` puts every call of its own:
        // a `GEODE_HOME` on a network drive is where it tells.
        let path = path.to_path_buf();
        tokio::task::spawn_blocking(move || winacl::create_new(&path))
            .await
            .map_err(std::io::Error::other)?
            .map(tokio::fs::File::from_std)
    }
    #[cfg(not(windows))]
    {
        let mut options = tokio::fs::OpenOptions::new();
        options.write(true).create_new(true);
        #[cfg(unix)]
        options.mode(0o600);
        options.open(path).await
    }
}

/// A ready-to-launch session.
#[derive(Debug, Clone)]
pub struct Session {
    pub username: String,
    pub uuid: String,
    pub access_token: String,
    pub user_type: &'static str,
}

/// Said when an offline account is added or played with no Microsoft account
/// here. See [`AccountsFile::owns_the_game`].
pub const NEEDS_OWNER: &str = "Add a Microsoft account first. An offline account plays a copy of \
     Minecraft you already own, so it only works while the account that owns it is here too.";

/// The account a launch is for: the one it named, else the active one. An
/// offline one is refused while nothing here owns the game.
fn resolve(file: &AccountsFile, account_id: Option<&str>) -> Result<Account> {
    let id = account_id
        .map(str::to_string)
        .or_else(|| file.active.clone())
        .ok_or(Error::NoAccount)?;
    let account = file
        .accounts
        .iter()
        .find(|a| a.id == id)
        .cloned()
        .ok_or(Error::NoAccount)?;
    if account.kind == AccountKind::Offline && !file.owns_the_game() {
        return Err(Error::msg(NEEDS_OWNER));
    }
    Ok(account)
}

/// A session that plays as this account without a sign-in behind it.
///
/// Minecraft identifies a player by UUID and by nothing else — a world's
/// character lives at `playerdata/<uuid>.dat` — so this substitutes the token
/// and leaves the UUID exactly as it is. For a Microsoft account
/// [`Account::id`] *is* the real dashed Mojang UUID, which is what makes this
/// the player walking back into their own world as themselves.
///
/// The alternative, and the bug: adding an offline account instead hands them
/// `super::offline_uuid(name)`, derived from the name rather than taken from
/// the profile. That is a different player. Their own character is still in
/// the same world, keyed by the real UUID, intact and unreachable. Prism
/// Launcher substitutes name and token and leaves the UUID alone; so does
/// this.
pub fn offline_session(account: &Account) -> Session {
    Session {
        username: account.username.clone(),
        uuid: account.id.clone(),
        // Vanilla accepts any placeholder here; the session server is never
        // contacted because there is nothing to validate.
        access_token: "0".into(),
        // Matching the offline accounts this sits beside. There is no valid
        // token, so there is nothing for "msa" to claim.
        user_type: "legacy",
    }
}

/// Resolve the active account into a launchable session, silently refreshing an
/// expired Microsoft token when we still hold a refresh token.
pub async fn session_for(
    client: &reqwest::Client,
    paths: &Paths,
    client_id: Option<&str>,
    account_id: Option<&str>,
) -> Result<Session> {
    let file = AccountsFile::load(paths).await?;
    let account = resolve(&file, account_id)?;

    if account.kind == AccountKind::Offline {
        return Ok(offline_session(&account));
    }

    if !account.token_expired() {
        if let Some(token) = account.mc_access_token.clone() {
            return Ok(Session {
                username: account.username,
                uuid: account.id,
                access_token: token,
                user_type: "msa",
            });
        }
    }

    let refresh = account
        .msa_refresh_token
        .clone()
        .ok_or(Error::AuthExpired)?;
    let client_id = client_id
        .ok_or_else(|| Error::msg("This account cannot be refreshed in this copy of Geode."))?;

    let msa = match super::refresh_msa(client, client_id, &refresh).await {
        Ok(msa) => msa,
        Err(e) => return Err(renewal_failed(paths, &account.id, &refresh, e).await),
    };
    let (token, expires_at, profile) = super::minecraft_session(client, &msa.access_token).await?;

    amend(paths, &account.id, |stored| {
        stored.username = profile.name.clone();
        stored.mc_access_token = Some(token.clone());
        stored.mc_expires_at = expires_at;
        if msa.refresh_token.is_some() {
            stored.msa_refresh_token = msa.refresh_token;
        }
        // A renewal that worked settles any earlier refusal, so the badge goes
        // away on its own rather than waiting for somebody to sign in again.
        stored.msa_rejected = false;
    })
    .await?;

    Ok(Session {
        username: profile.name,
        uuid: account.id,
        access_token: token,
        user_type: "msa",
    })
}

/// Change one stored account, and nothing else in the file.
///
/// The file is read again rather than taken from [`session_for`], which read
/// it before asking Microsoft anything. The Accounts screen works all through
/// a renewal, so saving that older copy would drop an account signed in to
/// meanwhile and bring back one that was removed. An account no longer there
/// is left that way.
///
/// Not [`AccountsFile::upsert`], which would also make this the active account
/// as a side effect of news about its sign-in.
async fn amend(paths: &Paths, id: &str, change: impl FnOnce(&mut Account)) -> Result<()> {
    let mut file = AccountsFile::load(paths).await?;
    if let Some(account) = file.accounts.iter_mut().find(|a| a.id == id) {
        change(account);
        file.save(paths).await?;
    }
    Ok(())
}

/// Apply a failed renewal to the stored account, and hand back the error the
/// player reads.
///
/// This is the one place that decides what a failure to renew *means*.
/// [`Error::AuthExpired`] is Microsoft's own refusal and the only thing worth
/// remembering; everything else is Geode not having reached Microsoft and must
/// leave the account exactly as it was, token and all. Marking a good account
/// because somebody's wifi blipped would sign them out until they noticed,
/// which is a worse bug than the one that brought us here.
///
/// It is also a refusal of `refresh` and of no other token, so an account that
/// has been signed in to again since is not marked by it.
async fn renewal_failed(paths: &Paths, id: &str, refresh: &str, e: Error) -> Error {
    if matches!(e, Error::AuthExpired) {
        // If this cannot be written the player still has to read about the
        // sign-in, which is the problem they can do something about.
        let _ = amend(paths, id, |stored| {
            if stored.msa_refresh_token.as_deref() == Some(refresh) {
                stored.msa_rejected = true;
            }
        })
        .await;
    }
    e
}

/// A launchable session for an account whose Microsoft sign-in could not be
/// renewed, keeping that account's own name and UUID.
///
/// Only ever reached because somebody asked for it: see
/// [`crate::commands::launch_instance`]. Falling back here on a failure would
/// tell a player they are signed in when they are not, and let them believe
/// they can join servers they cannot.
pub async fn offline_session_for(paths: &Paths, account_id: Option<&str>) -> Result<Session> {
    let file = AccountsFile::load(paths).await?;
    Ok(offline_session(&resolve(&file, account_id)?))
}

/// Whether playing offline is worth offering for this account, and the name it
/// would play under.
///
/// `Some` only for a Microsoft account that cannot produce an online session
/// without the network: no Minecraft token, or an expired one. That is a fact
/// about the account and not a verdict on anything that just happened, which
/// is why the only caller is [`session_for`]'s own failure path in
/// `launch_instance`: asked there, it answers "could this account have played
/// offline instead" about the step that actually failed. Asked after any
/// failure it answered for launches that never reached a sign-in at all.
///
/// An offline account answers `None` too: it already is one.
///
/// No [`AccountsFile::owns_the_game`] check, and none is missing: the account
/// being offered is itself the Microsoft sign-in that proof is made of. This
/// opens nothing that was shut — it lets somebody who signed in here play the
/// copy they signed in with, as themselves, while the network is down.
pub async fn offline_offer(paths: &Paths, account_id: Option<&str>) -> Result<Option<String>> {
    let file = AccountsFile::load(paths).await?;
    let Ok(account) = resolve(&file, account_id) else {
        return Ok(None);
    };
    let stuck = account.kind == AccountKind::Microsoft
        && (account.mc_access_token.is_none() || account.token_expired());
    Ok(stuck.then(|| account.username.clone()))
}

/// Minecraft profile ids come back undashed; the game wants them dashed.
pub fn dash_uuid(raw: &str) -> String {
    let clean: String = raw.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if clean.len() != 32 {
        return raw.to_string();
    }
    format!(
        "{}-{}-{}-{}-{}",
        &clean[0..8],
        &clean[8..12],
        &clean[12..16],
        &clean[16..20],
        &clean[20..32]
    )
}

#[cfg(test)]
mod tests {
    use super::super::upstream;
    use super::*;

    fn with(kinds: &[AccountKind]) -> AccountsFile {
        let mut file = AccountsFile::default();
        for (n, kind) in kinds.iter().enumerate() {
            let mut account = Account::offline(format!("Player{n}"));
            account.kind = *kind;
            file.upsert(account);
        }
        file
    }

    /// An offline account plays a copy you already own, so something on this
    /// install has to have proved that once. Nothing has, on a fresh one.
    #[test]
    fn a_fresh_install_owns_nothing() {
        assert!(!AccountsFile::default().owns_the_game());
    }

    /// The case the rule is actually about: offline accounts cannot vouch for
    /// each other, or the check would be one click away from meaning nothing.
    #[test]
    fn offline_accounts_do_not_prove_ownership_between_themselves() {
        assert!(!with(&[AccountKind::Offline, AccountKind::Offline]).owns_the_game());
    }

    /// Microsoft sign-in is refused without a Java entitlement, so reaching
    /// the accounts file at all is the proof.
    #[test]
    fn a_microsoft_account_proves_it() {
        assert!(with(&[AccountKind::Microsoft]).owns_the_game());
    }

    /// A borrowed session does not, and cannot: Geode no longer takes one, so
    /// the only way an account of this kind exists is an `accounts.json`
    /// written before that changed — and `load` drops those on the way in.
    #[test]
    fn a_borrowed_session_does_not_prove_it() {
        assert!(!with(&[AccountKind::Imported]).owns_the_game());
    }

    /// The migration, and the reason `AccountKind::Imported` is still a
    /// variant at all. An install that had one before account import was
    /// removed must still be able to read its own file: dropping the variant
    /// outright makes serde reject the whole document, which would lose every
    /// account on that machine rather than the one that is obsolete.
    #[tokio::test]
    async fn a_file_holding_a_borrowed_session_still_loads_and_drops_it() {
        let scratch = crate::paths::Scratch::new("accounts-migrate");
        let written = serde_json::json!({
            "accounts": [
                { "id": "11111111-1111-1111-1111-111111111111", "username": "Borrowed",
                  "kind": "imported", "mcAccessToken": "t", "mcExpiresAt": 0 },
                { "id": "22222222-2222-2222-2222-222222222222", "username": "Real",
                  "kind": "microsoft", "msaRefreshToken": "r", "mcExpiresAt": 0 }
            ],
            "active": "11111111-1111-1111-1111-111111111111"
        });
        tokio::fs::create_dir_all(&scratch.paths.root).await.unwrap();
        tokio::fs::write(
            scratch.paths.accounts_file(),
            serde_json::to_vec(&written).unwrap(),
        )
        .await
        .unwrap();

        let file = AccountsFile::load(&scratch.paths).await.expect("the file still reads");
        assert_eq!(file.accounts.len(), 1, "the borrowed session should be gone");
        assert_eq!(file.accounts[0].username, "Real");
        assert_eq!(
            file.active.as_deref(),
            Some("22222222-2222-2222-2222-222222222222"),
            "active pointed at the dropped account and should have moved"
        );
    }

    /// The answer is read off the accounts that are here now and never
    /// remembered, so once the owner is removed no offline account can be added
    /// or played on the strength of it.
    #[test]
    fn taking_the_owning_account_away_takes_the_proof_with_it() {
        let mut file = with(&[AccountKind::Microsoft, AccountKind::Offline]);
        let owner = file
            .accounts
            .iter()
            .find(|a| a.kind == AccountKind::Microsoft)
            .map(|a| a.id.clone())
            .expect("the owning account is there");
        assert!(file.owns_the_game());
        file.remove(&owner);
        assert!(!file.owns_the_game());
    }

    /// Every way a launch gets a session, since either one alone would leave the
    /// other as the way round it.
    #[tokio::test]
    async fn an_offline_account_plays_only_beside_a_microsoft_one() {
        let scratch = crate::paths::Scratch::new("accounts-owner");
        tokio::fs::create_dir_all(&scratch.paths.root).await.unwrap();
        let client = reqwest::Client::new();
        let steve = super::super::offline_uuid("Steve");

        let mut file = AccountsFile::default();
        file.upsert(signed_in("Notch", "069a79f4-44e9-4726-a5be-fca90e38aaf5"));
        file.upsert(Account::offline("Steve".into()));
        file.save(&scratch.paths).await.unwrap();
        let session = session_for(&client, &scratch.paths, None, Some(&steve)).await;
        assert_eq!(session.unwrap().username, "Steve");

        file.remove("069a79f4-44e9-4726-a5be-fca90e38aaf5");
        file.save(&scratch.paths).await.unwrap();
        for refused in [
            session_for(&client, &scratch.paths, None, Some(&steve)).await,
            session_for(&client, &scratch.paths, None, None).await,
            offline_session_for(&scratch.paths, Some(&steve)).await,
        ] {
            let said = refused.map(|s| s.username).unwrap_err().to_string();
            assert!(said.starts_with("Add a Microsoft account first."), "{said}");
        }
    }

    #[test]
    fn dashes_undashed_uuid() {
        assert_eq!(
            dash_uuid("069a79f444e94726a5befca90e38aaf5"),
            "069a79f4-44e9-4726-a5be-fca90e38aaf5"
        );
    }

    #[test]
    fn leaves_dashed_uuid_alone() {
        let already = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
        assert_eq!(dash_uuid(already), already);
    }

    /// A Microsoft account as it sits on disk: `id` is the real dashed Mojang
    /// UUID, which is the whole reason the fix below is possible.
    fn signed_in(username: &str, uuid: &str) -> Account {
        Account {
            id: uuid.to_string(),
            username: username.to_string(),
            kind: AccountKind::Microsoft,
            mc_access_token: None,
            mc_expires_at: 0,
            msa_refresh_token: Some("refresh".into()),
            msa_rejected: false,
            added_at: 0,
            source_path: None,
            source_label: None,
        }
    }

    /// **The point of all of this.** Minecraft knows a player by UUID and by
    /// nothing else: a world's character lives at `playerdata/<uuid>.dat`. An
    /// offline session for a Microsoft account whose sign-in could not be
    /// renewed must therefore come back as *that player* — real name, real
    /// UUID — or the player opens their own world as a stranger with an empty
    /// inventory while their character sits in the same world, unreachable.
    #[test]
    fn an_offline_session_keeps_the_accounts_own_uuid() {
        let real = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
        let session = offline_session(&signed_in("Notch", real));

        assert_eq!(session.uuid, real, "the session must carry the real UUID");
        assert_eq!(session.username, "Notch");
        assert_ne!(
            session.uuid,
            super::super::offline_uuid("Notch"),
            "this is the bug: a name-derived UUID is a different player in the same world"
        );
        assert_eq!(session.user_type, "legacy");
        assert!(
            !session.access_token.is_empty(),
            "vanilla wants a placeholder, not an empty string"
        );
    }

    /// An offline account is unchanged by any of this: its id was always
    /// name-derived, and that is correct for it.
    #[test]
    fn an_offline_account_still_plays_as_its_derived_uuid() {
        let account = Account::offline("Steve".into());
        let session = offline_session(&account);
        assert_eq!(session.uuid, super::super::offline_uuid("Steve"));
    }

    /// Microsoft answered, and the answer was no. That is worth remembering:
    /// it is the only thing that can make `needs_reauth` true for an account
    /// that still holds a refresh token, and without it the Accounts screen
    /// shows a revoked account as healthy while every launch fails.
    #[tokio::test]
    async fn microsofts_own_refusal_is_remembered_and_shows_on_the_account() {
        let scratch = crate::paths::Scratch::new("accounts-refused");
        let mut file = AccountsFile::default();
        file.upsert(signed_in("Notch", "069a79f4-44e9-4726-a5be-fca90e38aaf5"));
        file.save(&scratch.paths).await.unwrap();

        let id = file.accounts[0].id.clone();
        assert!(!file.views()[0].needs_reauth, "healthy before the refusal");

        let back = renewal_failed(&scratch.paths, &id, "refresh", Error::AuthExpired).await;
        assert!(matches!(back, Error::AuthExpired), "the error is passed on");

        let reread = AccountsFile::load(&scratch.paths).await.unwrap();
        assert!(
            reread.views()[0].needs_reauth,
            "the Accounts screen has to say this account needs signing in again"
        );
        assert_eq!(
            reread.accounts[0].msa_refresh_token.as_deref(),
            Some("refresh"),
            "the token stays on disk — a flag is reversible, throwing it away is not"
        );
    }

    /// The bug not to introduce while fixing the other one. Geode could not
    /// reach Microsoft; Microsoft did not say anything. Nothing about the
    /// account is known, so nothing about it may be written — marking it here
    /// would sign somebody out over a wifi blip.
    #[tokio::test]
    async fn a_renewal_that_never_reached_microsoft_changes_nothing() {
        let scratch = crate::paths::Scratch::new("accounts-unreachable");
        let mut file = AccountsFile::default();
        file.upsert(signed_in("Notch", "069a79f4-44e9-4726-a5be-fca90e38aaf5"));
        tokio::fs::create_dir_all(&scratch.paths.root).await.unwrap();
        file.save(&scratch.paths).await.unwrap();

        let id = file.accounts[0].id.clone();
        let transport = Error::msg(
            "could not reach Microsoft to renew this sign-in: error sending request for url",
        );
        renewal_failed(&scratch.paths, &id, "refresh", transport).await;

        let reread = AccountsFile::load(&scratch.paths).await.unwrap();
        assert!(
            !reread.views()[0].needs_reauth,
            "an unreachable Microsoft is not a verdict on the account"
        );
        assert!(reread.accounts[0].msa_refresh_token.is_some());
    }

    /// Launching as an account is not choosing it. The one that is active is the
    /// one somebody picked on the Accounts screen, and renewing another's
    /// sign-in on the way to a launch must not pick for them.
    #[tokio::test]
    async fn renewing_a_sign_in_does_not_make_that_account_the_active_one() {
        let scratch = crate::paths::Scratch::new("accounts-renew-active");
        let (notch, jeb) = (
            "069a79f4-44e9-4726-a5be-fca90e38aaf5",
            "853c80ef-3c37-49fd-aa49-938b674adae6",
        );
        let mut file = AccountsFile::default();
        file.upsert(signed_in("Notch", notch));
        file.upsert(signed_in("Jeb", jeb));
        file.save(&scratch.paths).await.unwrap();
        let client = upstream::client(&scratch.paths, upstream::healthy).await;

        let session = session_for(&client, &scratch.paths, Some("geode"), Some(notch))
            .await
            .unwrap();

        assert_eq!(session.uuid, notch);
        assert_eq!(session.access_token, "minecraft");
        let now = AccountsFile::load(&scratch.paths).await.unwrap();
        assert_eq!(now.active.as_deref(), Some(jeb), "the launch switched accounts");
        // The renewal itself did land.
        assert_eq!(now.accounts[0].msa_refresh_token.as_deref(), Some("renewed"));
        assert_eq!(now.accounts[0].mc_access_token.as_deref(), Some("minecraft"));
    }

    /// Renewing is six requests one after another, and the Accounts screen works
    /// the whole time. Writing back the file as it was before any of them would
    /// drop an account somebody signed in to meanwhile, tokens and all, and
    /// bring back one they had removed.
    #[tokio::test]
    async fn accounts_changed_while_a_sign_in_renews_stay_changed() {
        for refused in [false, true] {
            let scratch = crate::paths::Scratch::new("accounts-renew-race");
            let notch = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
            let mut before = AccountsFile::default();
            before.upsert(signed_in("Notch", notch));
            before.save(&scratch.paths).await.unwrap();

            let mut meanwhile = AccountsFile::default();
            meanwhile.upsert(signed_in("Jeb", "853c80ef-3c37-49fd-aa49-938b674adae6"));
            let meanwhile = serde_json::to_vec(&meanwhile).unwrap();
            let path = scratch.paths.accounts_file();
            let client = upstream::client(&scratch.paths, move |asked| {
                if asked == "/consumers/oauth2/v2.0/token" {
                    std::fs::write(&path, &meanwhile).unwrap();
                    if refused {
                        return (400, r#"{"error":"invalid_grant"}"#.to_string());
                    }
                }
                upstream::healthy(asked)
            })
            .await;

            let session = session_for(&client, &scratch.paths, Some("geode"), Some(notch)).await;
            assert_eq!(session.is_err(), refused, "{session:?}");

            let now = AccountsFile::load(&scratch.paths).await.unwrap();
            let names: Vec<&str> = now.accounts.iter().map(|a| a.username.as_str()).collect();
            assert_eq!(names, ["Jeb"], "refused: {refused}");
        }
    }

    /// Microsoft refuses a token, not a player. Somebody who signed in again
    /// while a launch was still renewing the old sign-in holds a new token by
    /// the time the answer about the old one arrives, and it is not about them.
    #[tokio::test]
    async fn a_refusal_of_the_old_token_says_nothing_about_a_newer_sign_in() {
        let scratch = crate::paths::Scratch::new("accounts-renew-newer");
        let notch = "069a79f4-44e9-4726-a5be-fca90e38aaf5";
        let mut before = AccountsFile::default();
        before.upsert(signed_in("Notch", notch));
        before.save(&scratch.paths).await.unwrap();

        let mut again = before.clone();
        again.accounts[0].msa_refresh_token = Some("brand-new".into());
        let again = serde_json::to_vec(&again).unwrap();
        let path = scratch.paths.accounts_file();
        let client = upstream::client(&scratch.paths, move |_| {
            std::fs::write(&path, &again).unwrap();
            (400, r#"{"error":"invalid_grant"}"#.to_string())
        })
        .await;

        let session = session_for(&client, &scratch.paths, Some("geode"), Some(notch)).await;
        assert!(matches!(session, Err(Error::AuthExpired)), "{session:?}");

        let now = AccountsFile::load(&scratch.paths).await.unwrap();
        assert_eq!(now.accounts[0].msa_refresh_token.as_deref(), Some("brand-new"));
        assert!(!now.views()[0].needs_reauth, "asked to sign in again, having just done it");
    }

    /// Who could be offered a choice, and who could not. Read off the
    /// account's own state rather than the text of a launch error — and asked
    /// only where a sign-in has just failed, which is the caller's half of it.
    #[tokio::test]
    async fn playing_offline_is_offered_only_where_it_would_help() {
        let scratch = crate::paths::Scratch::new("accounts-offer");
        tokio::fs::create_dir_all(&scratch.paths.root).await.unwrap();

        let mut file = AccountsFile::default();
        let stale = signed_in("Notch", "069a79f4-44e9-4726-a5be-fca90e38aaf5");
        file.upsert(stale.clone());
        file.save(&scratch.paths).await.unwrap();
        assert_eq!(
            offline_offer(&scratch.paths, None).await.unwrap().as_deref(),
            Some("Notch"),
            "an expired Microsoft token is exactly the state this is for"
        );

        // A launch that got past the sign-in left a token good for a day, so
        // even if this were asked after a later failure there would be nothing
        // to offer.
        let mut fresh = stale.clone();
        fresh.mc_access_token = Some("token".into());
        fresh.mc_expires_at = chrono::Utc::now().timestamp() + 86_400;
        file.upsert(fresh);
        file.save(&scratch.paths).await.unwrap();
        assert_eq!(offline_offer(&scratch.paths, None).await.unwrap(), None);

        // An offline account already is one.
        let mut offline = AccountsFile::default();
        offline.upsert(Account::offline("Steve".into()));
        offline.save(&scratch.paths).await.unwrap();
        assert_eq!(offline_offer(&scratch.paths, None).await.unwrap(), None);

        // And an install with no accounts has nobody to offer.
        AccountsFile::default().save(&scratch.paths).await.unwrap();
        assert_eq!(offline_offer(&scratch.paths, None).await.unwrap(), None);
    }

    /// A credential file must never exist at a mode somebody else can read —
    /// not at rest, and not for the moment between its bytes landing and a
    /// chmod.
    ///
    /// `accounts.json` holds a Microsoft refresh token and `hosts.json` holds
    /// a host's management token, the path to both is fixed, and every
    /// directory above them is traversable, so "briefly" is long enough for
    /// anything watching that folder: the window is two awaits wide, not one
    /// instruction. Watched here by a thread doing nothing but stat the file,
    /// over enough fresh creations that missing the window every time is not
    /// how this passes. `share::identity` says the same thing about the
    /// sharing key, and asserts it the same way.
    ///
    /// The whole folder is watched rather than `accounts.json`, because the
    /// bytes are first written under another name and are the same secret
    /// there.
    ///
    /// What a mode-less create would give is the umask's business, so that is
    /// measured first — see
    /// [`crate::paths::insist_others_could_read_a_plain_file`]. Without it this
    /// passes on a machine at `umask 077` with the `mode(0o600)` and the chmod
    /// both taken out, since every create there is already owner-only.
    #[cfg(unix)]
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_credential_file_is_never_readable_by_anyone_else() {
        use std::os::unix::fs::PermissionsExt;
        use std::sync::atomic::{AtomicBool, Ordering};
        use std::sync::Arc;

        let scratch = crate::paths::Scratch::new("accounts-mode");
        tokio::fs::create_dir_all(&scratch.paths.root).await.unwrap();
        crate::paths::insist_others_could_read_a_plain_file(&scratch.paths.root);

        for attempt in 0..24 {
            let folder = scratch.paths.root.join(attempt.to_string());
            std::fs::create_dir(&folder).unwrap();
            let path = folder.join("accounts.json");
            let done = Arc::new(AtomicBool::new(false));
            let stop = done.clone();
            let watcher = std::thread::spawn(move || {
                let mut seen = Vec::new();
                while !stop.load(Ordering::Relaxed) {
                    for entry in std::fs::read_dir(&folder).unwrap().flatten() {
                        if let Ok(meta) = std::fs::metadata(entry.path()) {
                            let mode = meta.permissions().mode() & 0o777;
                            if !seen.contains(&mode) {
                                seen.push(mode);
                            }
                        }
                    }
                }
                seen
            });

            write_private(&path, br#"{"msa_refresh_token":"a-real-looking-token"}"#)
                .await
                .unwrap();
            done.store(true, Ordering::Relaxed);

            for mode in watcher.join().unwrap() {
                assert_eq!(
                    mode & 0o077,
                    0,
                    "the file existed at {mode:o}, which the rest of the machine can read"
                );
            }
        }
    }

    /// The login on disk is the only copy there is, so a save replaces the file
    /// and never writes into it.
    ///
    /// Emptying it first and filling it in after means a full disk or a killed
    /// process at the wrong moment leaves an `accounts.json` with nothing in
    /// it, and then the refresh token is gone and every account command fails
    /// on the file until somebody deletes it by hand. That moment is hard to
    /// arrange in a test and easy to see: a handle opened on the old file still
    /// reads the old file afterwards, whole, only if nothing wrote into it.
    #[tokio::test]
    async fn a_save_replaces_the_old_file_and_never_empties_it() {
        use std::io::Read;

        let scratch = crate::paths::Scratch::new("accounts-atomic");
        std::fs::create_dir_all(&scratch.paths.root).unwrap();
        let path = scratch.paths.accounts_file();
        let old = br#"{"msa_refresh_token":"the-only-copy-there-is"}"#;
        std::fs::write(&path, old).unwrap();
        let mut held = std::fs::File::open(&path).unwrap();

        write_private(&path, b"{}").await.unwrap();

        let mut still = Vec::new();
        held.read_to_end(&mut still).unwrap();
        assert_eq!(
            String::from_utf8_lossy(&still),
            String::from_utf8_lossy(old),
            "the save wrote into the file it was replacing"
        );
        assert_eq!(std::fs::read(&path).unwrap(), b"{}");
        // And the old file's 0644, from a Geode before any of this, went with
        // it, along with the temporary name the new one was written under.
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        assert_eq!(std::fs::read_dir(&scratch.paths.root).unwrap().count(), 1);
    }

    /// A save that died leaves its temporary file, and in a container the next
    /// process has the same id and counts from the same nought, so it asks for
    /// that very name. The secret must not go into whatever was left there, and
    /// must not be refused because something was.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_name_a_dead_save_left_behind_is_taken_over_not_reused() {
        use std::os::unix::fs::PermissionsExt;

        let scratch = crate::paths::Scratch::new("accounts-leftover");
        let path = scratch.paths.root.join(".accounts.json.7-0.tmp");
        std::fs::create_dir_all(&scratch.paths.root).unwrap();
        std::fs::write(&path, b"half a save").unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();

        drop(create_private(&path).await.unwrap());

        assert_eq!(std::fs::read(&path).unwrap(), b"");
        let mode = std::fs::metadata(&path).unwrap().permissions().mode();
        assert_eq!(mode & 0o777, 0o600);
    }

    /// Somebody who keeps `config.json` in a dotfiles folder has a link here,
    /// and a rename over a link replaces the link. The settings would go on
    /// working and the folder they are kept in would quietly stop getting them.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_save_through_a_link_reaches_the_file_it_points_at() {
        let scratch = crate::paths::Scratch::new("config-link");
        let kept = scratch.paths.root.join("dotfiles");
        std::fs::create_dir_all(&kept).unwrap();
        std::fs::write(kept.join("geode.json"), b"old").unwrap();
        let path = scratch.paths.config_file();
        std::os::unix::fs::symlink(kept.join("geode.json"), &path).unwrap();

        write_private(&path, b"new").await.unwrap();

        assert_eq!(std::fs::read(kept.join("geode.json")).unwrap(), b"new");
        assert!(std::fs::symlink_metadata(&path).unwrap().is_symlink());
    }

    /// The same link, made before there was a file for it to point at, or with
    /// the drive that holds the file not mounted. The first is a save that
    /// makes the file. The second cannot be done and has to say so, because
    /// saving over the link instead looks like it worked.
    #[cfg(unix)]
    #[tokio::test]
    async fn a_link_to_a_file_that_is_not_there_yet_is_still_followed() {
        let scratch = crate::paths::Scratch::new("config-dangling");
        let root = &scratch.paths.root;
        std::fs::create_dir_all(root.join("dotfiles")).unwrap();
        let path = scratch.paths.config_file();
        let is_link = || std::fs::symlink_metadata(&path).unwrap().is_symlink();

        // Relative and absolute, which are both ordinary ways to make one, and
        // one that goes by way of another in a different folder.
        std::os::unix::fs::symlink("last.json", root.join("dotfiles/hop.json")).unwrap();
        for (to, lands) in [
            ("dotfiles/near.json".into(), "dotfiles/near.json"),
            (root.join("dotfiles/far.json"), "dotfiles/far.json"),
            ("dotfiles/hop.json".into(), "dotfiles/last.json"),
        ] {
            std::os::unix::fs::symlink(&to, &path).unwrap();
            write_private(&path, b"new").await.unwrap();
            assert!(is_link(), "the link to {to:?} was saved over");
            assert_eq!(std::fs::read(root.join(lands)).unwrap(), b"new");
            std::fs::remove_file(&path).unwrap();
        }

        std::os::unix::fs::symlink(root.join("unmounted/geode.json"), &path).unwrap();
        assert!(write_private(&path, b"new").await.is_err());
        assert!(is_link(), "the link to a missing folder was saved over");
    }

    /// The same claim on Windows, which has no mode to watch: the file is
    /// readable by this account, Local System and the Administrators group,
    /// and inherits nothing from the folder it sits in.
    ///
    /// Asserted at rest rather than watched, because there is no cheap thing
    /// to poll — `winacl` asks for the access list as the file is created, so
    /// the window the Unix test above hunts for has nowhere to open. What is
    /// covered is that a rename brings that list with it, over a file from
    /// before any of this as well as over one of its own.
    #[cfg(windows)]
    #[tokio::test]
    async fn a_credential_file_carries_an_owner_only_access_list() {
        let scratch = crate::paths::Scratch::new("accounts-acl");
        tokio::fs::create_dir_all(&scratch.paths.root).await.unwrap();
        let path = scratch.paths.accounts_file();
        std::fs::write(&path, b"written the old way").unwrap();

        write_private(&path, br#"{"msa_refresh_token":"a-real-looking-token"}"#)
            .await
            .unwrap();
        winacl::assert_owner_only(&path);

        write_private(&path, br#"{"msa_refresh_token":"a-renewed-one"}"#)
            .await
            .unwrap();
        winacl::assert_owner_only(&path);
    }

    #[test]
    fn removing_active_selects_another() {
        let mut file = AccountsFile::default();
        file.upsert(Account::offline("One".into()));
        file.upsert(Account::offline("Two".into()));
        let two = file.active.clone().unwrap();
        file.remove(&two);
        assert_eq!(file.accounts.len(), 1);
        assert!(file.active.is_some());
    }
}
