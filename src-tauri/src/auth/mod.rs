//! Microsoft account authentication.
//!
//! Signing in to Minecraft is a four-hop chain:
//!
//! 1. MSA OAuth (device code) -> Microsoft access + refresh token
//! 2. Xbox Live user authenticate -> XBL token + user hash
//! 3. XSTS authorize -> XSTS token scoped to Minecraft services
//! 4. `login_with_xbox` -> the Minecraft token the game actually wants
//!
//! We use the device code grant rather than an embedded webview: no browser
//! engine to babysit, no redirect URI to register, and the user signs in inside
//! their own browser where their password manager already works.

pub mod store;

use serde::{Deserialize, Serialize};
use serde_json::json;

use crate::error::{Context, Error, Result};

const DEVICE_CODE_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/devicecode";
const TOKEN_URL: &str = "https://login.microsoftonline.com/consumers/oauth2/v2.0/token";
const XBL_URL: &str = "https://user.auth.xboxlive.com/user/authenticate";
const XSTS_URL: &str = "https://xsts.auth.xboxlive.com/xsts/authorize";
const MC_LOGIN_URL: &str = "https://api.minecraftservices.com/authentication/login_with_xbox";
const MC_PROFILE_URL: &str = "https://api.minecraftservices.com/minecraft/profile";
const MC_ENTITLEMENTS_URL: &str = "https://api.minecraftservices.com/entitlements/mcstore";
const SCOPE: &str = "XboxLive.signin offline_access";

/// The Azure application id Geode signs in with.
///
/// Committed, like [`crate::config::default_curseforge_key`] and for the same
/// reasons. A client id is not a secret — it travels in cleartext in the
/// authorization URL every sign-in opens — and there is no box to paste one
/// into anywhere in the app, so withholding it would not protect anything. It
/// would only mean nobody could sign in to any build that is still this
/// software, including a distribution's.
///
/// This one is on Mojang's allow list, approved 30 October 2026 for Geode.
/// That approval is keyed to the id rather than to the name, and it is the
/// thing of value here: an id that is not on the list walks the whole OAuth
/// chain correctly and is refused at `login_with_xbox` with a 403.
///
/// **Fork or rebrand this and you must register your own and have it approved
/// in its own right.** Signing in with this one from something else is
/// impersonating this application, and Mojang answers abuse by taking an id
/// off the list — which signs out everybody using the real thing, at once,
/// rather than whoever misused it. Setting it to `""` compiles and turns
/// Microsoft sign-in off, which is a supported way to build.
///
/// By building with this id you accept the Microsoft Identity Platform terms
/// of use: <https://docs.microsoft.com/en-us/legal/microsoft-identity-platform/terms-of-use>
const DEFAULT_CLIENT_ID: &str = "7f70c2d8-5361-4c2e-817b-3ca971ab5a9b";

/// The id to sign in with: `GEODE_CLIENT_ID` at build time if it was given,
/// else [`DEFAULT_CLIENT_ID`]. Empty either way means no Microsoft sign-in.
pub fn default_client_id() -> Option<String> {
    let id = option_env!("GEODE_CLIENT_ID")
        .unwrap_or(DEFAULT_CLIENT_ID)
        .trim();
    (!id.is_empty()).then(|| id.to_string())
}

// ---------------------------------------------------------------------------
// Device code grant
// ---------------------------------------------------------------------------

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DeviceCodeStart {
    pub device_code: String,
    pub user_code: String,
    pub verification_uri: String,
    pub expires_in: u64,
    pub interval: u64,
    pub message: String,
}

#[derive(Debug, Deserialize)]
struct DeviceCodeResponse {
    device_code: String,
    user_code: String,
    verification_uri: String,
    expires_in: u64,
    #[serde(default = "default_interval")]
    interval: u64,
    #[serde(default)]
    message: String,
}

fn default_interval() -> u64 {
    5
}

pub async fn begin_device_code(
    client: &reqwest::Client,
    client_id: &str,
) -> Result<DeviceCodeStart> {
    let resp = client
        .post(DEVICE_CODE_URL)
        .form(&[("client_id", client_id), ("scope", SCOPE)])
        .send()
        .await?;

    let status = resp.status();
    let text = resp.text().await?;
    if !status.is_success() {
        return Err(Error::msg(format!(
            "Microsoft rejected the sign-in request ({status}). {}",
            describe_oauth_error(&text)
        )));
    }

    let r: DeviceCodeResponse =
        serde_json::from_str(&text).map_err(|e| Error::json("device code response", e))?;
    Ok(DeviceCodeStart {
        device_code: r.device_code,
        user_code: r.user_code,
        verification_uri: r.verification_uri,
        expires_in: r.expires_in,
        interval: r.interval.max(1),
        message: r.message,
    })
}

#[derive(Debug, Deserialize)]
struct TokenResponse {
    access_token: String,
    #[serde(default)]
    refresh_token: Option<String>,
    #[serde(default)]
    expires_in: Option<i64>,
}

#[derive(Debug, Clone)]
pub struct MsaTokens {
    pub access_token: String,
    pub refresh_token: Option<String>,
    pub expires_at: i64,
}

/// Poll the token endpoint until the user finishes signing in, or the code
/// expires. Honours `authorization_pending` and `slow_down` per RFC 8628.
pub async fn poll_device_code(
    client: &reqwest::Client,
    client_id: &str,
    start: &DeviceCodeStart,
) -> Result<MsaTokens> {
    // Bounded here rather than where Microsoft's answer is read, because this
    // arrives by way of the webview. A clock cannot hold every `u64` of seconds
    // and adding one it cannot hold is a panic, which ends a release build.
    // Real codes last minutes and ask for a few seconds between polls.
    let deadline = std::time::Instant::now()
        + std::time::Duration::from_secs(start.expires_in.clamp(60, 86_400));
    let mut interval = std::time::Duration::from_secs(start.interval.clamp(1, 60));

    loop {
        if std::time::Instant::now() >= deadline {
            return Err(Error::msg(
                "the sign-in code expired before it was used — start over",
            ));
        }
        tokio::time::sleep(interval).await;

        let resp = client
            .post(TOKEN_URL)
            .form(&[
                ("client_id", client_id),
                ("grant_type", "urn:ietf:params:oauth:grant-type:device_code"),
                ("device_code", &start.device_code),
            ])
            .send()
            .await?;

        let status = resp.status();
        let text = resp.text().await?;

        if status.is_success() {
            let t: TokenResponse =
                serde_json::from_str(&text).map_err(|e| Error::json("token response", e))?;
            return Ok(to_msa_tokens(t));
        }

        match oauth_error_code(&text).as_deref() {
            Some("authorization_pending") => continue,
            Some("slow_down") => {
                interval += std::time::Duration::from_secs(5);
                continue;
            }
            Some("authorization_declined") => {
                return Err(Error::msg("sign-in was declined"));
            }
            Some("expired_token") => {
                return Err(Error::msg("the sign-in code expired — start over"));
            }
            _ => {
                return Err(Error::msg(format!(
                    "sign-in failed ({status}). {}",
                    describe_oauth_error(&text)
                )))
            }
        }
    }
}

/// Renew a Microsoft sign-in.
///
/// The two ways this fails are not the same fact and must never be collapsed
/// into one error, because a caller acts differently on each:
///
/// * [`Error::AuthExpired`] means Microsoft answered, and the answer was that
///   this grant is gone — revoked, expired, or signed out somewhere else.
///   That is a verdict on the account, and only a new sign-in fixes it.
/// * Anything else means Geode never got an answer: no network, DNS, a
///   timeout, a 5xx, a 429, a captive portal. It says nothing at all about
///   the token, which may well work again in ten minutes.
///
/// This used to return `AuthExpired` for every non-success status, which made
/// a Microsoft outage indistinguishable from a revoked token.
pub async fn refresh_msa(
    client: &reqwest::Client,
    client_id: &str,
    refresh_token: &str,
) -> Result<MsaTokens> {
    let resp = client
        .post(TOKEN_URL)
        .form(&[
            ("client_id", client_id),
            ("grant_type", "refresh_token"),
            ("refresh_token", refresh_token),
            ("scope", SCOPE),
        ])
        .send()
        .await
        .ctx("could not reach Microsoft to renew this sign-in")?;

    let status = resp.status();
    let text = resp
        .text()
        .await
        .ctx("could not read Microsoft's answer while renewing this sign-in")?;

    if !status.is_success() {
        return Err(refresh_refusal(status, &text));
    }
    let t: TokenResponse =
        serde_json::from_str(&text).map_err(|e| Error::json("token response", e))?;
    Ok(to_msa_tokens(t))
}

/// What a non-success answer from the token endpoint actually means.
///
/// `invalid_grant` is the one authoritative "this token is finished" in RFC
/// 6749, and Microsoft returns it with a 4xx. Everything else — a 5xx, a 429,
/// a body that is not even JSON, `invalid_client` (this build's own problem,
/// not the player's) — is read as Microsoft not having answered the question,
/// so the account is left alone. Erring this way round is deliberate: being
/// told to sign in again when the token was fine is an annoyance, while
/// marking a good account because a server wobbled signs somebody out until
/// they notice.
fn refresh_refusal(status: reqwest::StatusCode, body: &str) -> Error {
    if status.is_client_error() && oauth_error_code(body).as_deref() == Some("invalid_grant") {
        return Error::AuthExpired;
    }
    Error::msg(format!(
        "Microsoft could not renew this sign-in right now ({status}). {}",
        describe_oauth_error(body)
    ))
}

fn to_msa_tokens(t: TokenResponse) -> MsaTokens {
    MsaTokens {
        expires_at: chrono::Utc::now().timestamp().saturating_add(t.expires_in.unwrap_or(3600)),
        access_token: t.access_token,
        refresh_token: t.refresh_token,
    }
}

/// The `error` code an OAuth endpoint returned, if it returned one.
///
/// Every OAuth endpoint in this chain answers failures the same shape, so one
/// reader serves all of them.
pub(crate) fn oauth_error_code(body: &str) -> Option<String> {
    serde_json::from_str::<serde_json::Value>(body)
        .ok()?
        .get("error")?
        .as_str()
        .map(str::to_string)
}

/// What an OAuth endpoint said went wrong, in something a player can read.
///
/// Only ever from the shape these endpoints promise: a JSON object with an
/// `error` code, and usually an `error_description` beside it. The description
/// is genuinely worth passing on — "AADSTS700082: the refresh token has
/// expired" is the whole answer — so it is, down to its first line, which is
/// the sentence; the rest is a trace id and a timestamp.
///
/// Anything else is not read out. This used to put 300 characters of the body
/// in, and a 5xx from Microsoft is frequently an HTML page, so the toast a
/// player saw was markup: it said nothing and looked broken. Error text here is
/// user-facing copy, and a body that is not the documented shape has nothing in
/// it to quote — so it says that, and what to do about it.
pub(crate) fn describe_oauth_error(body: &str) -> String {
    let parsed = serde_json::from_str::<serde_json::Value>(body).ok();
    let code = parsed
        .as_ref()
        .and_then(|v| v.get("error"))
        .and_then(|e| e.as_str());
    let Some(code) = code else {
        return "Microsoft did not say why, which is usually temporary — try again in a few \
                minutes."
            .to_string();
    };

    let described = parsed
        .as_ref()
        .and_then(|v| v.get("error_description"))
        .and_then(|d| d.as_str())
        .and_then(|d| d.lines().next())
        .map(str::trim)
        .filter(|d| !d.is_empty());

    match described {
        // Microsoft's own sentence, bounded: it is copy on a screen, not a log
        // line, and nothing says how long one of these can be.
        Some(d) => d.chars().take(300).collect(),
        None => format!("Microsoft called it '{code}'."),
    }
}

// ---------------------------------------------------------------------------
// Xbox Live -> Minecraft
// ---------------------------------------------------------------------------

#[derive(Debug, Deserialize)]
struct XboxResponse {
    #[serde(rename = "Token")]
    token: String,
    #[serde(rename = "DisplayClaims")]
    display_claims: DisplayClaims,
}

#[derive(Debug, Deserialize)]
struct DisplayClaims {
    xui: Vec<XuiClaim>,
}

#[derive(Debug, Deserialize)]
struct XuiClaim {
    uhs: String,
}

async fn xbl_authenticate(
    client: &reqwest::Client,
    msa_access_token: &str,
) -> Result<(String, String)> {
    let body = json!({
        "Properties": {
            "AuthMethod": "RPS",
            "SiteName": "user.auth.xboxlive.com",
            // The `d=` prefix marks this as an MSA (not Xbox) ticket.
            "RpsTicket": format!("d={msa_access_token}")
        },
        "RelyingParty": "http://auth.xboxlive.com",
        "TokenType": "JWT"
    });

    let resp = client
        .post(XBL_URL)
        .json(&body)
        .header("Accept", "application/json")
        .send()
        .await?;

    if !resp.status().is_success() {
        return Err(Error::msg(format!(
            "Xbox Live sign-in failed (HTTP {})",
            resp.status()
        )));
    }
    let r: XboxResponse = resp.json().await?;
    let uhs = r
        .display_claims
        .xui
        .first()
        .map(|c| c.uhs.clone())
        .ok_or_else(|| Error::msg("Xbox Live returned no user hash"))?;
    Ok((r.token, uhs))
}

async fn xsts_authorize(client: &reqwest::Client, xbl_token: &str) -> Result<(String, String)> {
    let body = json!({
        "Properties": { "SandboxId": "RETAIL", "UserTokens": [xbl_token] },
        "RelyingParty": "rp://api.minecraftservices.com/",
        "TokenType": "JWT"
    });

    let resp = client
        .post(XSTS_URL)
        .json(&body)
        .header("Accept", "application/json")
        .send()
        .await?;

    let status = resp.status();
    let text = resp.text().await?;

    if !status.is_success() {
        // XSTS reports account-level problems through a numeric XErr rather
        // than the HTTP status, and the raw codes mean nothing to a user.
        let xerr = serde_json::from_str::<serde_json::Value>(&text)
            .ok()
            .and_then(|v| v.get("XErr").and_then(|x| x.as_u64()));
        let message = match xerr {
            Some(2148916233) => {
                "this Microsoft account has no Xbox profile — create one at xbox.com and try again"
            }
            Some(2148916235) => "Xbox Live is not available in this account's country",
            Some(2148916236) | Some(2148916237) => {
                "this account needs adult verification before it can use Xbox Live"
            }
            Some(2148916238) => {
                "this is a child account — add it to a Microsoft Family group to sign in"
            }
            _ => "Xbox Live authorization failed",
        };
        return Err(Error::msg(message.to_string()));
    }

    let r: XboxResponse =
        serde_json::from_str(&text).map_err(|e| Error::json("XSTS response", e))?;
    let uhs = r
        .display_claims
        .xui
        .first()
        .map(|c| c.uhs.clone())
        .ok_or_else(|| Error::msg("XSTS returned no user hash"))?;
    Ok((r.token, uhs))
}

#[derive(Debug, Deserialize)]
struct McLoginResponse {
    access_token: String,
    #[serde(default)]
    expires_in: Option<i64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct McProfile {
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub skins: Vec<serde_json::Value>,
}

/// `items` has no default, on purpose: an answer without it is not one this
/// can read, and an empty list here is a statement that somebody owns nothing.
#[derive(Debug, Deserialize)]
struct Entitlements {
    items: Vec<serde_json::Value>,
}

/// Exchange a Microsoft access token for a Minecraft session.
pub async fn minecraft_session(
    client: &reqwest::Client,
    msa_access_token: &str,
) -> Result<(String, i64, McProfile)> {
    let (xbl_token, _) = xbl_authenticate(client, msa_access_token).await?;
    let (xsts_token, uhs) = xsts_authorize(client, &xbl_token).await?;

    let resp = client
        .post(MC_LOGIN_URL)
        .json(&json!({ "identityToken": format!("XBL3.0 x={uhs};{xsts_token}") }))
        .send()
        .await?;
    // A 403 here is Minecraft refusing this build's application id, which is
    // the developer's problem and not the player's: there is nothing they can
    // do about it, no setting that fixes it, and the detail only reads as
    // "this app is broken". So it says what it means for them — sign-in is
    // not available — and the reason goes in Geode's own log. See
    // `docs/releasing.md` for what actually causes it.
    if resp.status() == reqwest::StatusCode::FORBIDDEN {
        crate::ownlog::record("Minecraft refused this build's application id with a 403");
        return Err(Error::msg(
            "Microsoft sign-in is unavailable in this copy of Geode.",
        ));
    }
    if !resp.status().is_success() {
        return Err(Error::msg(format!(
            "Minecraft services rejected the sign-in (HTTP {})",
            resp.status()
        )));
    }
    let login: McLoginResponse = resp.json().await?;
    // A day is how long these last, and no answer is believed past it. A date
    // too soon costs a renewal; one too late is a launch with a dead token and
    // nothing to say so.
    let expires_at =
        chrono::Utc::now().timestamp() + login.expires_in.unwrap_or(86_400).min(86_400);

    // A valid session does not imply a licence — demo and Bedrock-only
    // accounts authenticate fine but have no Java Edition profile. Two things
    // are asked, and either one saying no is a no. An outage, a rate limit or a
    // page of HTML is neither: `refresh_refusal` above draws the same line, and
    // for the same reason. The profile below then decides on its own.
    let ent = client
        .get(MC_ENTITLEMENTS_URL)
        .bearer_auth(&login.access_token)
        .send()
        .await?;
    let ent: Option<Entitlements> = if ent.status().is_success() {
        ent.json().await.ok()
    } else {
        None
    };

    let profile_resp = client
        .get(MC_PROFILE_URL)
        .bearer_auth(&login.access_token)
        .send()
        .await?;

    if profile_resp.status() == reqwest::StatusCode::NOT_FOUND
        || ent.is_some_and(|e| e.items.is_empty())
    {
        return Err(Error::NoEntitlement);
    }
    if !profile_resp.status().is_success() {
        return Err(Error::msg(format!(
            "could not read the Minecraft profile (HTTP {})",
            profile_resp.status()
        )));
    }

    let profile: McProfile = profile_resp.json().await?;
    Ok((login.access_token, expires_at, profile))
}

/// Offline accounts get the same UUID vanilla derives for cracked servers, so
/// single-player worlds keep the same player data across launchers.
/// Vanilla calls `UUID.nameUUIDFromBytes("OfflinePlayer:<name>")`, which is an
/// MD5 digest stamped as a version-3 UUID.
pub fn offline_uuid(username: &str) -> String {
    let mut bytes = md5_digest(format!("OfflinePlayer:{username}").as_bytes());
    bytes[6] = (bytes[6] & 0x0f) | 0x30; // version 3
    bytes[8] = (bytes[8] & 0x3f) | 0x80; // RFC 4122 variant
    uuid::Uuid::from_bytes(bytes).to_string()
}

/// Minimal RFC 1321 MD5. Used only to reproduce Minecraft's offline UUIDs.
fn md5_digest(input: &[u8]) -> [u8; 16] {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14, 20, 5, 9, 14, 20, 5,
        9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10,
        15, 21, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10, 15, 21,
    ];
    let k: Vec<u32> = (0..64)
        .map(|i| ((i as f64 + 1.0).sin().abs() * 4_294_967_296.0) as u32)
        .collect();

    let mut msg = input.to_vec();
    let bit_len = (input.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bit_len.to_le_bytes());

    let (mut a0, mut b0, mut c0, mut d0) = (
        0x6745_2301u32,
        0xefcd_ab89u32,
        0x98ba_dcfeu32,
        0x1032_5476u32,
    );

    for chunk in msg.chunks(64) {
        let m: Vec<u32> = chunk
            .chunks(4)
            .map(|b| u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        let (mut a, mut b, mut c, mut d) = (a0, b0, c0, d0);

        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let tmp = d;
            d = c;
            c = b;
            let sum = a.wrapping_add(f).wrapping_add(k[i]).wrapping_add(m[g]);
            b = b.wrapping_add(sum.rotate_left(S[i]));
            a = tmp;
        }
        a0 = a0.wrapping_add(a);
        b0 = b0.wrapping_add(b);
        c0 = c0.wrapping_add(c);
        d0 = d0.wrapping_add(d);
    }

    let mut out = [0u8; 16];
    out[0..4].copy_from_slice(&a0.to_le_bytes());
    out[4..8].copy_from_slice(&b0.to_le_bytes());
    out[8..12].copy_from_slice(&c0.to_le_bytes());
    out[12..16].copy_from_slice(&d0.to_le_bytes());
    out
}

/// Microsoft, Xbox and Minecraft, as whatever a test says they are.
///
/// Every address in this file is a constant and https, so what a test can
/// change is the client: this one goes through a proxy, and the proxy keeps
/// each connection and answers it instead of passing it on.
#[cfg(test)]
pub(crate) mod upstream {
    use std::sync::Arc;

    use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
    use tokio_rustls::TlsAcceptor;

    /// A client whose every request is answered by `answer`, from the path it
    /// asked for.
    pub(crate) async fn client(
        paths: &crate::paths::Paths,
        answer: impl Fn(&str) -> (u16, String) + Send + Sync + 'static,
    ) -> reqwest::Client {
        let identity = crate::share::identity::Identity::load_or_create(paths)
            .await
            .unwrap();
        let tls = TlsAcceptor::from(identity.server_config().unwrap());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let proxy = format!("http://{}", listener.local_addr().unwrap());
        let answer = Arc::new(answer);
        tokio::spawn(async move {
            while let Ok((mut tcp, _)) = listener.accept().await {
                let (tls, answer) = (tls.clone(), answer.clone());
                tokio::spawn(async move {
                    request(&mut tcp).await;
                    tcp.write_all(b"HTTP/1.1 200 OK\r\n\r\n").await.unwrap();
                    let mut stream = tls.accept(tcp).await.unwrap();
                    let path = request(&mut stream).await;
                    let (status, body) = answer(&path);
                    let reply = format!(
                        "HTTP/1.1 {status} Said\r\ncontent-length: {}\r\n\
                         connection: close\r\n\r\n{body}",
                        body.len()
                    );
                    stream.write_all(reply.as_bytes()).await.unwrap();
                    let _ = stream.shutdown().await;
                });
            }
        });
        reqwest::Client::builder()
            .proxy(reqwest::Proxy::all(proxy).unwrap())
            .danger_accept_invalid_certs(true)
            .build()
            .unwrap()
    }

    /// Read one request, body and all, and hand back what it asked for.
    async fn request(stream: &mut (impl AsyncRead + Unpin)) -> String {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await.unwrap());
        }
        let head = String::from_utf8(head).unwrap().to_lowercase();
        let length = head
            .lines()
            .find_map(|l| l.strip_prefix("content-length: "))
            .map_or(0, |n| n.parse().unwrap());
        stream.read_exact(&mut vec![0; length]).await.unwrap();
        head.split(' ').nth(1).unwrap().to_string()
    }

    /// What all of them say about an account with nothing wrong with it.
    pub(crate) fn healthy(path: &str) -> (u16, String) {
        let body = match path {
            "/consumers/oauth2/v2.0/token" => {
                r#"{"access_token":"msa","refresh_token":"renewed","expires_in":3600}"#
            }
            "/user/authenticate" | "/xsts/authorize" => {
                r#"{"Token":"xbox","DisplayClaims":{"xui":[{"uhs":"hash"}]}}"#
            }
            "/authentication/login_with_xbox" => {
                r#"{"access_token":"minecraft","expires_in":86400}"#
            }
            "/entitlements/mcstore" => r#"{"items":[{"name":"product_minecraft"}]}"#,
            "/minecraft/profile" => {
                r#"{"id":"069a79f444e94726a5befca90e38aaf5","name":"Notch"}"#
            }
            other => panic!("nothing in the sign-in chain asks for {other}"),
        };
        (200, body.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Minecraft failing to say what an account owns is not Minecraft saying it
    /// owns nothing. All of these used to be read as an empty list of licences,
    /// so a bad minute at Mojang told somebody who had paid for the game that
    /// they did not own it — over the top of the Java profile that had just
    /// come back beside it.
    #[tokio::test]
    async fn an_ownership_check_nobody_answered_is_not_a_refusal() {
        let scratch = crate::paths::Scratch::new("entitlements-unread");
        let cases: [(u16, &str); 5] = [
            (503, "<html><body>Service Unavailable</body></html>"),
            (429, ""),
            // A maintenance page that calls itself a success.
            (200, "<html><body>Back soon</body></html>"),
            // The list under a name this build does not know.
            (200, r#"{"licences":[{"name":"product_minecraft"}]}"#),
            // Right shape, but an error's body rather than an answer.
            (500, r#"{"items":[]}"#),
        ];
        for (status, body) in cases {
            let client = upstream::client(&scratch.paths, move |path| match path {
                "/entitlements/mcstore" => (status, body.to_string()),
                _ => upstream::healthy(path),
            })
            .await;
            match minecraft_session(&client, "msa").await {
                Ok((_, _, profile)) => assert_eq!(profile.name, "Notch"),
                Err(e) => panic!("HTTP {status} with {body:?} was read as: {e}"),
            }
        }
    }

    /// And the two answers that do mean it, either one on its own.
    #[tokio::test]
    async fn an_account_without_java_edition_is_still_refused() {
        let scratch = crate::paths::Scratch::new("entitlements-none");
        for (path_answered, status, body) in [
            ("/entitlements/mcstore", 200, r#"{"items":[]}"#),
            ("/minecraft/profile", 404, r#"{"error":"NOT_FOUND"}"#),
        ] {
            let client = upstream::client(&scratch.paths, move |path| {
                if path == path_answered {
                    (status, body.to_string())
                } else {
                    upstream::healthy(path)
                }
            })
            .await;
            let said = minecraft_session(&client, "msa").await;
            assert!(
                matches!(said, Err(Error::NoEntitlement)),
                "{path_answered} saying {status} {body} gave {said:?}"
            );
        }
    }

    /// Neither question answered is an outage, and reads as one.
    #[tokio::test]
    async fn minecraft_services_being_down_does_not_accuse_anybody() {
        let scratch = crate::paths::Scratch::new("entitlements-down");
        let client = upstream::client(&scratch.paths, |path| match path {
            "/entitlements/mcstore" | "/minecraft/profile" => (503, String::new()),
            _ => upstream::healthy(path),
        })
        .await;
        let said = minecraft_session(&client, "msa").await.unwrap_err();
        assert!(!matches!(said, Error::NoEntitlement), "{said}");
        assert!(said.to_string().contains("503"), "{said}");
    }

    /// Both numbers come back from the webview with the rest of the sign-in
    /// code, and adding one of these to a clock panics - which in a release
    /// build is the whole app gone, with nothing said. Too long a wait between
    /// polls is quieter and no better: a sign-in that never finishes.
    #[tokio::test(start_paused = true)]
    async fn a_sign_in_code_with_absurd_numbers_still_signs_in() {
        let scratch = crate::paths::Scratch::new("device-code");
        let client = upstream::client(&scratch.paths, upstream::healthy).await;
        for (expires_in, interval) in [(u64::MAX, 5), (900, u64::MAX), (0, 0)] {
            let start = DeviceCodeStart {
                device_code: "device".into(),
                user_code: "USER".into(),
                verification_uri: "https://example.invalid".into(),
                expires_in,
                interval,
                message: String::new(),
            };
            let began = tokio::time::Instant::now();
            let tokens = poll_device_code(&client, "geode", &start).await.unwrap();
            assert_eq!(tokens.access_token, "msa");
            let waited = began.elapsed().as_secs();
            assert!(
                (1..=60).contains(&waited),
                "polled after {waited}s when told {interval}"
            );
        }
    }

    /// The same sum on the lifetime of the two tokens behind it, which panics in
    /// the build people develop against. Believing the number is no better: the
    /// Minecraft token's date is what decides whether a launch renews, and one
    /// that never comes round is a launch with a dead token every time.
    #[tokio::test]
    async fn a_token_that_claims_to_last_for_ever_is_still_renewed() {
        let scratch = crate::paths::Scratch::new("token-lifetime");
        let client = upstream::client(&scratch.paths, |path| {
            let (status, body) = upstream::healthy(path);
            let ever = i64::MAX.to_string();
            (status, body.replace("86400", &ever).replace("3600", &ever))
        })
        .await;

        let msa = refresh_msa(&client, "geode", "refresh").await.unwrap();
        let (_, expires_at, _) = minecraft_session(&client, &msa.access_token).await.unwrap();

        let left = expires_at - chrono::Utc::now().timestamp();
        assert!((1..=86_400).contains(&left), "good for another {left}s");
    }

    #[test]
    fn md5_matches_known_vectors() {
        assert_eq!(
            hex::encode(md5_digest(b"")),
            "d41d8cd98f00b204e9800998ecf8427e"
        );
        assert_eq!(
            hex::encode(md5_digest(b"abc")),
            "900150983cd24fb0d6963f7d28e17f72"
        );
        assert_eq!(
            hex::encode(md5_digest(b"The quick brown fox jumps over the lazy dog")),
            "9e107d9d372bb6826bd81d3542a419d6"
        );
    }

    #[test]
    fn offline_uuid_matches_vanilla() {
        // Vanilla derives this for the name "Notch" in offline mode.
        assert_eq!(
            offline_uuid("Notch"),
            "b50ad385-829d-3141-a216-7e7d7539ba7f"
        );
    }

    #[test]
    fn offline_uuid_is_stable() {
        assert_eq!(offline_uuid("Steve"), offline_uuid("Steve"));
        assert_ne!(offline_uuid("Steve"), offline_uuid("Alex"));
    }

    /// Microsoft's own verdict: this grant is gone and nothing but a fresh
    /// sign-in brings it back.
    #[test]
    fn microsoft_saying_the_grant_is_gone_is_a_sign_in_to_redo() {
        let body = r#"{"error":"invalid_grant","error_description":"AADSTS700082: The refresh token has expired."}"#;
        assert!(matches!(
            refresh_refusal(reqwest::StatusCode::BAD_REQUEST, body),
            Error::AuthExpired
        ));
    }

    /// The bug this separation exists for. None of these is Microsoft saying
    /// no — they are Microsoft not answering, or answering about something
    /// other than the player's token — and treating any of them as a verdict
    /// would sign somebody out over a wifi blip.
    #[test]
    fn microsoft_having_a_bad_day_is_not_a_verdict_on_the_account() {
        let cases: [(u16, &str); 5] = [
            (500, r#"{"error":"temporarily_unavailable"}"#),
            (503, "<html><body>Service Unavailable</body></html>"),
            (429, r#"{"error":"slow_down"}"#),
            // The application id, not the player: nothing they can re-sign to fix.
            (400, r#"{"error":"invalid_client"}"#),
            (502, ""),
        ];
        for (code, body) in cases {
            let status = reqwest::StatusCode::from_u16(code).unwrap();
            assert!(
                !matches!(refresh_refusal(status, body), Error::AuthExpired),
                "HTTP {code} was read as Microsoft refusing the account"
            );
        }
    }

    /// What a player reads when a sign-in fails. An OAuth endpoint's own
    /// description is the useful half and goes through; a body that is not one
    /// is not quoted at a person, because a 503 from Microsoft is an HTML page
    /// and 300 characters of it made the toast a sheet of markup.
    #[test]
    fn only_a_real_oauth_error_is_read_out_to_the_player() {
        // The shape these endpoints promise: the sentence, without the trace
        // id and timestamp Microsoft appends on the lines below it.
        assert_eq!(
            describe_oauth_error(
                "{\"error\":\"invalid_grant\",\"error_description\":\"AADSTS700082: The refresh \
                 token has expired.\\r\\nTrace ID: 0000\\r\\nTimestamp: now\"}"
            ),
            "AADSTS700082: The refresh token has expired.",
        );
        // A code with no description still says something specific.
        assert_eq!(
            describe_oauth_error(r#"{"error":"temporarily_unavailable"}"#),
            "Microsoft called it 'temporarily_unavailable'.",
        );

        for body in [
            "<html><head><title>503</title></head><body>Service Unavailable</body></html>",
            "",
            "null",
            r#"{"error_description":"no code beside it"}"#,
            r#"{"error":{"code":5}}"#,
        ] {
            let said = describe_oauth_error(body);
            assert!(
                !said.contains('<') && !said.contains("no code beside it"),
                "a response body reached a player's screen: {said}"
            );
            assert!(said.contains("try again"), "{said}");
        }

        // And however long Microsoft's own sentence is, what lands on screen
        // is bounded.
        let long = format!(
            "{{\"error\":\"invalid_grant\",\"error_description\":\"{}\"}}",
            "a".repeat(900)
        );
        assert_eq!(describe_oauth_error(&long).chars().count(), 300);
    }
}
