//! Who gets in: the devices on the list, and the window in which one gets on it.
//!
//! What is kept is one file, `manage/manage.json`: the switch, the port, the
//! password's hash and the devices. [`Door`] is the only thing that reads or
//! writes it, so what the listener asks of it is always what the file says.
//!
//! A device is asked about three times over, because it can be taken off the
//! list at any moment. In the TLS handshake ([`Door::server_config`]), so that a
//! stranger is hung up on before a request of theirs is read. At every request
//! ([`crate::daemon::api`]). And for as long as a connection or a console is
//! open ([`Door::gone`]), so that it is cut there and then.

use std::collections::HashMap;
use std::num::NonZeroU32;
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{Duration, Instant};

use chrono::{DateTime, Utc};
use ring::pbkdf2;
use rustls::client::danger::HandshakeSignatureValid;
use rustls::crypto::{verify_tls13_signature, WebPkiSupportedAlgorithms};
use rustls::pki_types::{CertificateDer, PrivateKeyDer, PrivatePkcs8KeyDer, UnixTime};
use rustls::server::danger::{ClientCertVerified, ClientCertVerifier};
use rustls::server::NoServerSessionStorage;
use rustls::{CertificateError, DigitallySignedStruct, DistinguishedName, SignatureScheme};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tokio::sync::watch;

use crate::error::{Error, Result};
use crate::paths::Paths;
use crate::share::identity::Identity;
use crate::share::link::Pin;

use super::link::PairCode;
use super::DEFAULT_PORT;

/// The shortest password taken. It is only ever good for ten minutes and five
/// tries, beside a code nobody can guess.
const MIN_PASSWORD: usize = 8;

/// How often the password is hashed over, which is what makes trying one slow
/// for whoever got hold of the file. OWASP's number for this hash.
const ROUNDS: u32 = 600_000;

/// How many wrong tries close the window.
const MAX_MISSES: u8 = 5;

/// The longest name a device is listed under.
const MAX_NAME: usize = 60;

/// How old the time a device was last seen may get on disk while it goes on
/// connecting.
const SEEN_IS_NEWS: chrono::Duration = chrono::Duration::minutes(1);

/// What `manage/manage.json` holds.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase", default)]
pub struct Kept {
    pub enabled: bool,
    pub port: u16,
    password: Option<Password>,
    pub devices: Vec<Device>,
}

impl Default for Kept {
    fn default() -> Self {
        Self {
            enabled: false,
            port: DEFAULT_PORT,
            password: None,
            devices: Vec::new(),
        }
    }
}

impl Kept {
    pub fn has_password(&self) -> bool {
        self.password.is_some()
    }

    /// Nobody is known while this is off, so turning it off cuts everybody.
    fn knows(&self, shown: Pin) -> bool {
        self.enabled && self.devices.iter().any(|device| device.fingerprint == shown)
    }
}

/// One of the owner's devices.
#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Device {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    /// Of the certificate it shows, and all that lets it in.
    fingerprint: Pin,
    pub added_at: DateTime<Utc>,
    pub last_seen: Option<DateTime<Utc>>,
    /// Whether it is to have the same instances as this computer: see
    /// [`crate::sync`].
    #[serde(default)]
    pub instances: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Phone,
    Computer,
}

/// The password, as good as gone.
#[derive(Clone, Serialize, Deserialize)]
struct Password {
    #[serde(with = "hex::serde")]
    salt: [u8; 16],
    #[serde(with = "hex::serde")]
    hash: [u8; 32],
    rounds: NonZeroU32,
}

impl Password {
    /// Slow on purpose, so off the async threads.
    async fn new(typed: String) -> Result<Self> {
        let work = move || {
            let mut salt = [0u8; 16];
            getrandom::fill(&mut salt).expect("the OS always has randomness");
            let rounds = NonZeroU32::new(ROUNDS).expect("not zero");
            let mut hash = [0u8; 32];
            pbkdf2::derive(pbkdf2::PBKDF2_HMAC_SHA256, rounds, &salt, typed.as_bytes(), &mut hash);
            Self { salt, hash, rounds }
        };
        tokio::task::spawn_blocking(work)
            .await
            .map_err(|e| Error::msg(format!("the password could not be kept: {e}")))
    }

    async fn is(&self, typed: String) -> bool {
        let Self { salt, hash, rounds } = self.clone();
        // Compared by `ring` without saying how much of it was right.
        let work = move || {
            pbkdf2::verify(pbkdf2::PBKDF2_HMAC_SHA256, rounds, &salt, typed.as_bytes(), &hash).is_ok()
        };
        tokio::task::spawn_blocking(work).await.unwrap_or(false)
    }
}

/// What to change about this computer being managed. What is left out stays.
#[derive(Default, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    pub enabled: Option<bool>,
    pub password: Option<String>,
    pub port: Option<u16>,
}

/// What a device sends to be paired.
#[derive(Deserialize)]
pub struct Asked {
    pub code: String,
    pub password: String,
    pub name: String,
    pub kind: Kind,
}

/// The ten minutes in which one device can be added.
struct Window {
    code: PairCode,
    until: Instant,
    misses: u8,
}

pub struct Door {
    paths: Paths,
    /// In a channel, so that whatever is open can wait to be taken off it.
    kept: watch::Sender<Kept>,
    /// One change to the file, or one try at pairing, at a time. Tries that ran
    /// side by side would each be checked before any had been counted.
    turn: tokio::sync::Mutex<()>,
    window: Mutex<Option<Window>>,
    /// What each device has open. See [`Here`].
    open: Mutex<HashMap<Pin, usize>>,
    /// Where this computer can be reached, home first. The service knows.
    addresses: Mutex<Vec<String>>,
    /// Told when anything a status says may have changed.
    news: watch::Sender<()>,
}

impl Door {
    pub async fn load(paths: &Paths) -> Result<Self> {
        let kept = match tokio::fs::read(paths.manage_file()).await {
            Ok(bytes) => {
                serde_json::from_slice(&bytes).map_err(|e| Error::json("manage.json", e))?
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Kept::default(),
            Err(e) => return Err(e.into()),
        };
        Ok(Self {
            paths: paths.clone(),
            kept: watch::Sender::new(kept),
            turn: Default::default(),
            window: Default::default(),
            open: Default::default(),
            addresses: Default::default(),
            news: watch::Sender::new(()),
        })
    }

    pub fn kept(&self) -> Kept {
        self.kept.borrow().clone()
    }

    /// Whether whoever showed this certificate is on the list, now.
    pub fn knows(&self, shown: Pin) -> bool {
        self.kept.borrow().knows(shown)
    }

    /// The device that showed this certificate.
    pub fn device(&self, shown: Pin) -> Option<Device> {
        let kept = self.kept.borrow();
        kept.devices.iter().find(|device| device.fingerprint == shown).cloned()
    }

    /// Wait until whoever showed this certificate is not on the list. Over at
    /// once for somebody who is not.
    pub async fn gone(&self, shown: Pin) {
        // An error is the door itself having gone.
        let _ = self.kept.subscribe().wait_for(|kept| !kept.knows(shown)).await;
    }

    /// Something a status says may have changed.
    pub fn tell(&self) {
        self.news.send_replace(());
    }

    pub fn news(&self) -> watch::Receiver<()> {
        self.news.subscribe()
    }

    pub fn addresses(&self) -> Vec<String> {
        lock(&self.addresses).clone()
    }

    pub fn reached_at(&self, addresses: Vec<String>) {
        *lock(&self.addresses) = addresses;
    }

    // -----------------------------------------------------------------------
    // Changing it, from this computer
    // -----------------------------------------------------------------------

    pub async fn set(&self, change: Change) -> Result<()> {
        if change.port.is_some_and(|port| port < 1024) {
            return Err(Error::msg("pick a port from 1024 to 65535"));
        }
        let password = match change.password {
            None => None,
            Some(typed) if typed.chars().count() < MIN_PASSWORD => {
                return Err(Error::msg(format!(
                    "Choose a longer password. It needs at least {MIN_PASSWORD} characters."
                )));
            }
            Some(typed) => Some(Password::new(typed).await?),
        };
        let _turn = self.turn.lock().await;
        let mut kept = self.kept();
        kept.enabled = change.enabled.unwrap_or(kept.enabled);
        kept.port = change.port.unwrap_or(kept.port);
        kept.password = password.or(kept.password);
        if kept.enabled && !kept.has_password() {
            return Err(Error::msg("Choose a password first. A device is asked for it when you add it."));
        }
        if !kept.enabled {
            self.close_window();
        }
        self.keep(kept).await
    }

    /// Have a computer on the list get the same instances as this one, or no
    /// longer. Only from here: no route does this.
    pub async fn share_instances(&self, id: &str, on: bool) -> Result<()> {
        let _turn = self.turn.lock().await;
        let mut kept = self.kept();
        let device = kept
            .devices
            .iter_mut()
            .find(|device| device.id == id && device.kind == Kind::Computer)
            .ok_or_else(|| Error::msg("That computer is no longer on the list."))?;
        device.instances = on;
        self.keep(kept).await
    }

    /// Take a device off the list. What it has open is cut before this returns,
    /// even when the list could not be written.
    pub async fn remove(&self, id: &str) -> Result<()> {
        let _turn = self.turn.lock().await;
        let mut kept = self.kept();
        kept.devices.retain(|device| device.id != id);
        self.kept.send_replace(kept.clone());
        self.keep(kept).await
    }

    /// Write it down, and then go by it. With a turn taken.
    async fn keep(&self, kept: Kept) -> Result<()> {
        tokio::fs::create_dir_all(self.paths.manage_dir()).await?;
        let bytes = serde_json::to_vec_pretty(&kept)?;
        crate::auth::store::write_private(&self.paths.manage_file(), &bytes).await?;
        self.kept.send_replace(kept);
        self.tell();
        Ok(())
    }

    // -----------------------------------------------------------------------
    // Pairing
    // -----------------------------------------------------------------------

    /// Let one more device be added, for so long. Any code given out before is
    /// no longer good.
    pub fn open_window(&self, lasts: Duration) -> PairCode {
        let code = PairCode::generate();
        *lock(&self.window) = Some(Window {
            code,
            until: Instant::now() + lasts,
            misses: 0,
        });
        self.tell();
        code
    }

    pub fn close_window(&self) {
        *lock(&self.window) = None;
        self.tell();
    }

    pub fn window_open(&self) -> bool {
        self.window().is_some()
    }

    /// The window, if there is one that has not run out.
    fn window(&self) -> MutexGuard<'_, Option<Window>> {
        let mut window = lock(&self.window);
        if window.as_ref().is_some_and(|open| Instant::now() >= open.until) {
            *window = None;
        }
        window
    }

    fn is_the_code(&self, said: &str) -> bool {
        let said = PairCode::from_hex(said);
        self.window().as_ref().zip(said).is_some_and(|(open, said)| open.code.matches(said))
    }

    /// Add whoever showed this certificate, if the window is open and they know
    /// the code and the password. `None` is a miss, and says nothing of why.
    ///
    /// One already on the list is put in the same place again. A device that
    /// forgot this computer still has the key it had.
    pub async fn pair(&self, shown: Pin, asked: Option<Asked>) -> Result<Option<String>> {
        let _turn = self.turn.lock().await;
        let Some(asked) = asked.filter(|asked| self.is_the_code(&asked.code)) else {
            self.missed();
            return Ok(None);
        };
        let mut kept = self.kept();
        let right = match &kept.password {
            Some(password) => password.is(asked.password).await,
            None => false,
        };
        // Asked again, because checking a password takes long enough for
        // somebody at this computer to have closed the window.
        if !right || !self.is_the_code(&asked.code) {
            self.missed();
            return Ok(None);
        }

        let name = name_of(&asked.name, asked.kind);
        let id = match kept.devices.iter_mut().find(|device| device.fingerprint == shown) {
            Some(device) => {
                (device.name, device.kind) = (name, asked.kind);
                device.id.clone()
            }
            None => {
                let device = Device {
                    id: uuid::Uuid::new_v4().to_string(),
                    name,
                    kind: asked.kind,
                    fingerprint: shown,
                    added_at: Utc::now(),
                    last_seen: None,
                    instances: false,
                };
                let id = device.id.clone();
                kept.devices.push(device);
                id
            }
        };
        self.keep(kept).await?;
        self.close_window();
        Ok(Some(id))
    }

    fn missed(&self) {
        let mut window = self.window();
        if let Some(open) = window.as_mut() {
            open.misses += 1;
            if open.misses >= MAX_MISSES {
                *window = None;
                drop(window);
                self.tell();
            }
        }
    }

    // -----------------------------------------------------------------------
    // Who is here
    // -----------------------------------------------------------------------

    pub fn is_here(&self, device: &Device) -> bool {
        lock(&self.open).contains_key(&device.fingerprint)
    }

    /// Count something a device has open, for as long as what this returns is
    /// held.
    pub async fn here(self: &Arc<Self>, shown: Pin) -> Here {
        *lock(&self.open).entry(shown).or_default() += 1;
        let here = Here { door: self.clone(), shown };
        let recent = |was: Option<DateTime<Utc>>| was.is_some_and(|was| Utc::now() - was < SEEN_IS_NEWS);
        // Written down now and then, and otherwise along with whatever else is.
        if self.seen(shown).is_some_and(|was| !recent(was)) {
            let _turn = self.turn.lock().await;
            if let Err(e) = self.keep(self.kept()).await {
                crate::ownlog::failed(Some("remote management"), &e.to_string());
            }
        }
        self.tell();
        here
    }

    /// Note that a device was here just now. Returns when it last was, or `None`
    /// for one that is not on the list.
    fn seen(&self, shown: Pin) -> Option<Option<DateTime<Utc>>> {
        let mut was = None;
        self.kept.send_if_modified(|kept| {
            if let Some(device) = kept.devices.iter_mut().find(|device| device.fingerprint == shown) {
                was = Some(device.last_seen.replace(Utc::now()));
            }
            // Nobody waits to hear this.
            false
        });
        was
    }

    // -----------------------------------------------------------------------
    // The handshake
    // -----------------------------------------------------------------------

    /// What the listener shows, and whom it goes on with.
    ///
    /// No session is ever picked up again. One that was would skip the question
    /// of who it is, so a device taken off the list could come back on an old
    /// one.
    pub fn server_config(self: &Arc<Self>, identity: &Identity) -> Result<Arc<rustls::ServerConfig>> {
        let provider = Arc::new(rustls::crypto::ring::default_provider());
        let asked = Arc::new(Devices {
            door: self.clone(),
            algorithms: provider.signature_verification_algorithms,
        });
        let mut config = rustls::ServerConfig::builder_with_provider(provider)
            .with_protocol_versions(&[&rustls::version::TLS13])
            .map(|config| config.with_client_cert_verifier(asked))
            .and_then(|config| {
                config.with_single_cert(
                    vec![CertificateDer::from(identity.cert_der.clone())],
                    PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(identity.key_der.clone())),
                )
            })
            .map_err(|e| Error::msg(format!("the certificate cannot be used: {e}")))?;
        config.session_storage = Arc::new(NoServerSessionStorage {});
        config.send_tls13_tickets = 0;
        Ok(Arc::new(config))
    }
}

/// Something a device has open: see [`Door::here`].
pub struct Here {
    door: Arc<Door>,
    shown: Pin,
}

impl Drop for Here {
    fn drop(&mut self) {
        let mut open = lock(&self.door.open);
        if let Some(count) = open.get_mut(&self.shown) {
            *count -= 1;
            if *count == 0 {
                open.remove(&self.shown);
            }
        }
        drop(open);
        self.door.seen(self.shown);
        self.door.tell();
    }
}

/// The fingerprint of a certificate, which is all that is ever asked of it.
pub fn fingerprint(certificate: &CertificateDer<'_>) -> Pin {
    Pin(Sha256::digest(certificate).into())
}

/// Asks everybody who connects for a certificate, and goes on only with the
/// ones on the list, or with anybody while a device can be added: what somebody
/// new may then do is [`crate::daemon::api`]'s to say, and it is one thing.
struct Devices {
    door: Arc<Door>,
    algorithms: WebPkiSupportedAlgorithms,
}

impl std::fmt::Debug for Devices {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("Devices")
    }
}

impl ClientCertVerifier for Devices {
    fn client_auth_mandatory(&self) -> bool {
        true
    }

    fn root_hint_subjects(&self) -> &[DistinguishedName] {
        &[]
    }

    /// Nothing an authority would check: a device made this certificate itself,
    /// and its fingerprint is what the owner said yes to.
    fn verify_client_cert(
        &self,
        end_entity: &CertificateDer<'_>,
        _intermediates: &[CertificateDer<'_>],
        _now: UnixTime,
    ) -> std::result::Result<ClientCertVerified, rustls::Error> {
        if self.door.knows(fingerprint(end_entity)) || self.door.window_open() {
            return Ok(ClientCertVerified::assertion());
        }
        // Told to the device as `access_denied`.
        Err(CertificateError::ApplicationVerificationFailure.into())
    }

    /// Never asked, with TLS 1.3 alone on offer.
    fn verify_tls12_signature(
        &self,
        _message: &[u8],
        _cert: &CertificateDer<'_>,
        _dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        Err(CertificateError::BadSignature.into())
    }

    /// The half that makes a fingerprint worth anything. A certificate is no
    /// secret, and this is where a device proves it has the key to it.
    fn verify_tls13_signature(
        &self,
        message: &[u8],
        cert: &CertificateDer<'_>,
        dss: &DigitallySignedStruct,
    ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
        verify_tls13_signature(message, cert, dss, &self.algorithms)
    }

    fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
        self.algorithms.supported_schemes()
    }
}

/// What a device is listed under: what it called itself, as one short line.
fn name_of(said: &str, kind: Kind) -> String {
    let name: String = said.trim().chars().filter(|c| !c.is_control()).take(MAX_NAME).collect();
    match (name.is_empty(), kind) {
        (false, _) => name,
        (true, Kind::Phone) => "Phone".into(),
        (true, Kind::Computer) => "Computer".into(),
    }
}

fn lock<T>(what: &Mutex<T>) -> MutexGuard<'_, T> {
    what.lock().unwrap_or_else(|p| p.into_inner())
}

#[cfg(test)]
pub(crate) mod tests {
    //! Against a real listener on a port the system chose, with a client of
    //! `rustls`'s own, so that what is asserted is what a device meets.

    use std::io::{Read, Write};
    use std::net::{SocketAddr, TcpStream};

    use rustls::client::danger::{ServerCertVerified, ServerCertVerifier};
    use rustls::client::ResolvesClientCert;
    use rustls::pki_types::ServerName;
    use rustls::sign::CertifiedKey;
    use rustls::{ClientConfig, ClientConnection, StreamOwned};

    use crate::daemon::serve::Listener;
    use crate::daemon::{Console, Guard, Host, Shared};
    use crate::manage::PAIRING_LASTS;
    use crate::paths::Scratch;

    use super::*;

    pub(crate) const PASSWORD: &str = "correct horse";

    /// A computer that is being managed, and what it answers on.
    pub(crate) struct Managed {
        pub scratch: Scratch,
        pub door: Arc<Door>,
        pub host: Arc<Host>,
        pub listener: Listener,
    }

    impl Managed {
        pub fn at(&self) -> SocketAddr {
            self.listener.local_addr
        }
    }

    pub(crate) async fn managed(name: &str) -> Managed {
        let scratch = Scratch::new(name);
        let door = Arc::new(Door::load(&scratch.paths).await.unwrap());
        door.set(Change {
            enabled: Some(true),
            password: Some(PASSWORD.into()),
            port: None,
        })
        .await
        .unwrap();
        let state = crate::state::AppState::new(scratch.paths.clone(), Default::default());
        let console = Arc::new(Console::default());
        let guard = Guard::Devices(door.clone());
        let host = Arc::new(Host::over(Shared::of(&state), guard, console.clone(), console));
        let identity = Identity::for_managing(&scratch.paths).await.unwrap();
        let tls = door.server_config(&identity).unwrap();
        let listener = Listener::start(([127, 0, 0, 1], 0).into(), host.clone(), Some(tls))
            .await
            .unwrap();
        Managed { scratch, door, host, listener }
    }

    /// Takes any computer for the right one. Which one a device is talking to is
    /// for its own side to check.
    #[derive(Debug)]
    struct Anybody(WebPkiSupportedAlgorithms);

    impl ServerCertVerifier for Anybody {
        fn verify_server_cert(
            &self,
            _: &CertificateDer<'_>,
            _: &[CertificateDer<'_>],
            _: &ServerName<'_>,
            _: &[u8],
            _: UnixTime,
        ) -> std::result::Result<ServerCertVerified, rustls::Error> {
            Ok(ServerCertVerified::assertion())
        }
        fn verify_tls12_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        fn verify_tls13_signature(
            &self,
            _: &[u8],
            _: &CertificateDer<'_>,
            _: &DigitallySignedStruct,
        ) -> std::result::Result<HandshakeSignatureValid, rustls::Error> {
            Ok(HandshakeSignatureValid::assertion())
        }
        fn supported_verify_schemes(&self) -> Vec<SignatureScheme> {
            self.0.supported_schemes()
        }
    }

    /// Shows what it was given, whether or not the key goes with it.
    #[derive(Debug)]
    struct Shows(Arc<CertifiedKey>);

    impl ResolvesClientCert for Shows {
        fn resolve(&self, _: &[&[u8]], _: &[SignatureScheme]) -> Option<Arc<CertifiedKey>> {
            Some(self.0.clone())
        }
        fn has_certs(&self) -> bool {
            true
        }
    }

    fn a_key() -> CertifiedKey {
        let made = rcgen::generate_simple_self_signed(vec!["device.invalid".to_string()]).unwrap();
        let key = PrivateKeyDer::Pkcs8(made.signing_key.serialize_der().into());
        CertifiedKey::new(
            vec![made.cert.der().clone()],
            rustls::crypto::ring::sign::any_supported_type(&key).unwrap(),
        )
    }

    /// A device, as far as this port can tell one: a certificate and its key.
    pub(crate) struct Client {
        tls: Arc<ClientConfig>,
        pub pin: Pin,
    }

    impl Client {
        pub fn new() -> Self {
            Self::showing(a_key())
        }

        fn showing(key: CertifiedKey) -> Self {
            let pin = fingerprint(&key.cert[0]);
            let tls = Self::over(&[&rustls::version::TLS13])
                .with_client_cert_resolver(Arc::new(Shows(Arc::new(key))));
            Self { tls: Arc::new(tls), pin }
        }

        fn without_a_certificate(versions: &[&'static rustls::SupportedProtocolVersion]) -> Self {
            Self { tls: Arc::new(Self::over(versions).with_no_client_auth()), pin: Pin([0; 32]) }
        }

        fn over(
            versions: &[&'static rustls::SupportedProtocolVersion],
        ) -> rustls::ConfigBuilder<ClientConfig, rustls::client::WantsClientCert> {
            let provider = Arc::new(rustls::crypto::ring::default_provider());
            let algorithms = provider.signature_verification_algorithms;
            ClientConfig::builder_with_provider(provider)
                .with_protocol_versions(versions)
                .unwrap()
                .dangerous()
                .with_custom_certificate_verifier(Arc::new(Anybody(algorithms)))
        }

        fn connect(&self, at: SocketAddr) -> StreamOwned<ClientConnection, TcpStream> {
            let tcp = TcpStream::connect(at).expect("the listener is up");
            tcp.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
            let name = ServerName::try_from("computer.invalid").unwrap();
            StreamOwned::new(ClientConnection::new(self.tls.clone(), name).unwrap(), tcp)
        }

        /// One request on a connection of its own. An `Err` is a connection that
        /// ended without an answer, and what it ended with.
        pub fn ask(
            &self,
            at: SocketAddr,
            method: &str,
            path: &str,
            body: &str,
        ) -> std::result::Result<String, String> {
            let mut to = self.connect(at);
            let asked = write!(
                to,
                "{method} {path} HTTP/1.1\r\nHost: computer\r\nConnection: close\r\n\
                 Content-Length: {}\r\n\r\n{body}",
                body.len()
            );
            let mut answer = Vec::new();
            let read = to.read_to_end(&mut answer);
            if !answer.is_empty() {
                return Ok(String::from_utf8_lossy(&answer).into_owned());
            }
            Err(match asked.and(read) {
                Err(e) => e.to_string(),
                Ok(_) => "hung up".into(),
            })
        }

        pub fn get(&self, at: SocketAddr, path: &str) -> std::result::Result<String, String> {
            self.ask(at, "GET", path, "")
        }

        pub fn pair(
            &self,
            at: SocketAddr,
            code: PairCode,
            password: &str,
        ) -> std::result::Result<String, String> {
            let asked = serde_json::json!({
                "code": code.to_hex(), "password": password, "name": "My phone", "kind": "phone",
            });
            self.ask(at, "POST", "/v1/pair", &asked.to_string())
        }
    }

    /// Paired the way a device is.
    pub(crate) fn paired(with: &Managed) -> Client {
        let client = Client::new();
        let code = with.door.open_window(PAIRING_LASTS);
        let answer = client.pair(with.at(), code, PASSWORD).expect("an answer");
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        client
    }

    fn refused(answer: &std::result::Result<String, String>) -> bool {
        answer.as_ref().is_ok_and(|answer| answer.starts_with("HTTP/1.1 401 "))
    }

    /// Hung up on, and told that it is about who they are.
    fn turned_away(answer: &std::result::Result<String, String>) -> bool {
        answer.as_ref().is_err_and(|why| why.contains("AccessDenied"))
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn nobody_without_a_certificate_gets_as_far_as_an_answer() {
        let computer = managed("manage-no-certificate").await;
        // Even while a device can be added.
        computer.door.open_window(PAIRING_LASTS);

        let bare = Client::without_a_certificate(&[&rustls::version::TLS13]);
        let old = Client::without_a_certificate(&[&rustls::version::TLS12]);
        for path in ["/health", "/v1/host", "/v1/servers", "/v1/pair", "/"] {
            let answer = bare.get(computer.at(), path);
            assert!(
                answer.as_ref().is_err_and(|why| why.contains("CertificateRequired")),
                "{path}: {answer:?}"
            );
            assert!(old.get(computer.at(), path).is_err(), "{path} over TLS 1.2");
        }
        // And in the clear.
        let mut plain = TcpStream::connect(computer.at()).unwrap();
        plain.set_read_timeout(Some(Duration::from_secs(5))).unwrap();
        plain.write_all(b"GET /health HTTP/1.1\r\nHost: computer\r\n\r\n").unwrap();
        let mut said = Vec::new();
        let _ = plain.read_to_end(&mut said);
        assert!(!said.starts_with(b"HTTP"), "{}", String::from_utf8_lossy(&said));
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_strange_device_is_refused_and_can_only_pair_while_the_window_is_open() {
        let computer = managed("manage-stranger").await;
        let (at, stranger) = (computer.at(), Client::new());
        for path in ["/health", "/v1/servers"] {
            let answer = stranger.get(at, path);
            assert!(turned_away(&answer), "{path}: {answer:?}");
        }

        let code = computer.door.open_window(PAIRING_LASTS);
        for path in ["/health", "/v1/host", "/v1/servers", "/v1/nothing"] {
            let answer = stranger.get(at, path);
            assert!(refused(&answer), "{path}: {answer:?}");
        }
        // Told once, and hung up on without having asked for that.
        let mut to = stranger.connect(at);
        write!(to, "GET /v1/servers HTTP/1.1\r\nHost: computer\r\n\r\n").unwrap();
        let mut said = String::new();
        let _ = to.read_to_string(&mut said);
        assert!(said.contains("connection: close"), "{said}");

        let answer = stranger.pair(at, code, PASSWORD).expect("an answer");
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        let body: serde_json::Value =
            serde_json::from_str(answer.split("\r\n\r\n").nth(1).unwrap()).unwrap();
        let listed = computer.door.kept().devices;
        assert_eq!(body["id"], listed[0].id.as_str());
        assert!(body["name"].as_str().is_some_and(|name| !name.is_empty()), "{body}");
        assert_eq!((listed[0].name.as_str(), listed[0].kind), ("My phone", Kind::Phone));
        assert!(listed[0].last_seen.is_none(), "it has only been added");

        // It is a device now, and the window is shut behind it.
        let answer = stranger.get(at, "/v1/servers").expect("an answer");
        assert!(answer.starts_with("HTTP/1.1 200 "), "{answer}");
        assert!(computer.door.kept().devices[0].last_seen.is_some());
        let other = Client::new();
        assert!(turned_away(&other.pair(at, code, PASSWORD)));
    }

    /// Everybody a device connects to is shown its certificate.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_paired_devices_certificate_is_nothing_without_its_key() {
        let computer = managed("manage-copied").await;
        let theirs = a_key();
        let shown = theirs.cert.clone();
        let code = computer.door.open_window(PAIRING_LASTS);
        let device = Client::showing(theirs);
        device.pair(computer.at(), code, PASSWORD).expect("an answer");

        let copied = Client::showing(CertifiedKey::new(shown, a_key().key));
        assert_eq!(copied.pin, device.pin);
        let answer = copied.get(computer.at(), "/v1/servers");
        assert!(answer.is_err(), "{answer:?}");
        assert!(device.get(computer.at(), "/v1/servers").is_ok());
    }

    /// What `geoded` is opened with is only words here.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_token_opens_nothing_here_and_pairing_nothing_on_a_host() {
        use crate::daemon::serve::tests;

        let computer = managed("manage-token").await;
        computer.door.open_window(PAIRING_LASTS);
        let mut to = Client::new().connect(computer.at());
        write!(
            to,
            "GET /v1/servers HTTP/1.1\r\nHost: computer\r\nAuthorization: Bearer {}\r\n\r\n",
            tests::TOKEN
        )
        .unwrap();
        let mut said = String::new();
        let _ = to.read_to_string(&mut said);
        assert!(said.starts_with("HTTP/1.1 401 "), "{said}");

        let scratch = Scratch::new("manage-token-host");
        let geoded = tests::started(tests::host(&scratch)).await;
        let answer = tests::signed(geoded.local_addr, "POST", "/v1/pair", Some("{}"));
        assert!(answer.starts_with("HTTP/1.1 404 "), "{answer}");
        let answer = tests::ask(
            geoded.local_addr,
            "POST /v1/pair HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
        );
        assert!(answer.starts_with("HTTP/1.1 401 "), "{answer}");
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn every_miss_is_the_same_and_the_fifth_closes_the_window() {
        let computer = managed("manage-misses").await;
        let (at, device) = (computer.at(), Client::new());
        let code = computer.door.open_window(PAIRING_LASTS);

        let started = Instant::now();
        let said = [
            device.pair(at, PairCode::generate(), PASSWORD),
            device.pair(at, code, "correct house"),
            device.ask(at, "POST", "/v1/pair", "{}"),
            device.pair(at, code, ""),
        ];
        assert!(started.elapsed() >= Duration::from_millis(1600), "{:?}", started.elapsed());
        let bodies: Vec<_> = said.iter().map(|answer| answer.as_ref().unwrap().split("\r\n\r\n").nth(1)).collect();
        assert!(said.iter().all(refused) && bodies.iter().all(|body| *body == bodies[0]), "{said:?}");
        assert!(computer.door.window_open(), "four misses are not five");

        // Looking whether this computer answers is not a try.
        drop(device.connect(at));
        assert!(refused(&device.get(at, "/v1/host")));
        assert!(computer.door.window_open());

        assert!(refused(&device.pair(at, code, "correct house")));
        assert!(!computer.door.window_open());
        assert!(turned_away(&device.pair(at, code, PASSWORD)));
        assert!(computer.door.kept().devices.is_empty());
    }

    /// Asked of the door itself: past a closed window nobody gets a request in.
    #[tokio::test]
    async fn a_window_is_good_for_one_device_and_for_so_long() {
        let scratch = Scratch::new("manage-window");
        let door = Arc::new(Door::load(&scratch.paths).await.unwrap());
        door.set(Change { enabled: Some(true), password: Some(PASSWORD.into()), port: None })
            .await
            .unwrap();
        let asked = |code: PairCode| Some(Asked {
            code: code.to_hex(),
            password: PASSWORD.into(),
            name: " \u{7} ".into(),
            kind: Kind::Computer,
        });
        let pin = |n| Pin([n; 32]);

        let code = door.open_window(Duration::ZERO);
        assert!(door.pair(pin(1), asked(code)).await.unwrap().is_none(), "it had run out");

        let old = door.open_window(PAIRING_LASTS);
        let code = door.open_window(PAIRING_LASTS);
        assert!(door.pair(pin(1), asked(old)).await.unwrap().is_none(), "there is a new code");
        let id = door.pair(pin(1), asked(code)).await.unwrap().expect("paired");
        assert!(door.pair(pin(2), asked(code)).await.unwrap().is_none(), "it was used");
        assert_eq!(door.kept().devices[0].name, "Computer", "it did not say");

        // One that forgot this computer and is added again is the same device.
        let code = door.open_window(PAIRING_LASTS);
        assert_eq!(door.pair(pin(1), asked(code)).await.unwrap(), Some(id));
        assert_eq!(door.kept().devices.len(), 1);

        // And a password that was right is no use once somebody pressed stop.
        let code = door.open_window(PAIRING_LASTS);
        door.close_window();
        assert!(door.pair(pin(3), asked(code)).await.unwrap().is_none());
    }

    /// Everything a device has open, and every way back in.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_device_taken_off_the_list_is_cut_there_and_then() {
        for (how, off) in [("removed", false), ("turned off", true)] {
            let computer = managed("manage-removed").await;
            let server = crate::server::create(
                &computer.scratch.paths,
                "Survival".into(),
                crate::server::ServerKind::Paper,
                "1.21.1".into(),
            )
            .await
            .unwrap();
            let (at, device) = (computer.at(), paired(&computer));
            let answered = |to: &mut StreamOwned<ClientConnection, TcpStream>, status: &str| {
                let mut said = [0u8; 4096];
                let read = to.read(&mut said).expect("an answer");
                let said = String::from_utf8_lossy(&said[..read]).into_owned();
                assert!(said.starts_with(status), "{said}");
            };

            let mut idle = device.connect(at);
            write!(idle, "GET /v1/servers HTTP/1.1\r\nHost: computer\r\n\r\n").unwrap();
            answered(&mut idle, "HTTP/1.1 200 ");
            let mut console = device.connect(at);
            write!(
                console,
                "GET /v1/servers/{}/console HTTP/1.1\r\nHost: computer\r\nUpgrade: websocket\r\n\
                 Connection: Upgrade\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n\
                 Sec-WebSocket-Version: 13\r\n\r\n",
                server.id
            )
            .unwrap();
            answered(&mut console, "HTTP/1.1 101 ");
            let listed = computer.door.kept().devices.remove(0);
            assert!(computer.door.is_here(&listed));

            let cut = Instant::now();
            if off {
                computer.door.set(Change { enabled: Some(false), ..Default::default() }).await.unwrap();
            } else {
                computer.door.remove(&listed.id).await.unwrap();
            }
            for (what, open) in [("a connection", &mut idle), ("a console", &mut console)] {
                let after = open.read(&mut [0u8; 64]);
                let waiting = matches!(&after, Err(e) if matches!(
                    e.kind(),
                    std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
                ));
                assert!(!waiting && !matches!(after, Ok(read) if read > 0), "{how}: {what} was left open: {after:?}");
            }
            assert!(cut.elapsed() < Duration::from_secs(3), "{how}: {:?}", cut.elapsed());
            // With the same client, which would pick its old session up again.
            let answer = device.get(at, "/v1/servers");
            assert!(turned_away(&answer), "{how}: {answer:?}");
            // And with the handshake no obstacle.
            if !off {
                computer.door.open_window(PAIRING_LASTS);
                assert!(refused(&device.get(at, "/v1/servers")), "{how}");
            }
        }
    }

    /// Filling the listener with connections that say nothing costs a device
    /// neither the one it has nor the next.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_device_is_not_cut_to_make_room_for_a_crowd() {
        let computer = managed("manage-crowd").await;
        let (at, device) = (computer.at(), paired(&computer));
        let mut open = device.connect(at);
        // Only the handshake: whose this is, is known from then on.
        open.conn.complete_io(&mut open.sock).unwrap();
        tokio::time::sleep(Duration::from_millis(200)).await;

        let crowd: Vec<_> = (0..70).map(|_| TcpStream::connect(at).unwrap()).collect();
        write!(open, "GET /v1/servers HTTP/1.1\r\nHost: computer\r\n\r\n").unwrap();
        let mut said = [0u8; 1024];
        let read = open.read(&mut said).expect("an answer");
        assert!(said[..read].starts_with(b"HTTP/1.1 200 "));
        assert!(device.get(at, "/v1/servers").is_ok_and(|answer| answer.starts_with("HTTP/1.1 200 ")));
        drop(crowd);
    }

    #[tokio::test]
    async fn what_is_kept_comes_back_and_holds_no_password() {
        let scratch = Scratch::new("manage-kept");
        let door = Arc::new(Door::load(&scratch.paths).await.unwrap());
        assert_eq!((door.kept().enabled, door.kept().port), (false, DEFAULT_PORT));
        let set = |change| door.set(change);

        assert!(set(Change { enabled: Some(true), ..Default::default() }).await.is_err(), "no password");
        assert!(set(Change { password: Some("short".into()), ..Default::default() }).await.is_err());
        assert!(set(Change { port: Some(80), ..Default::default() }).await.is_err());
        assert!(!scratch.paths.manage_file().exists());

        set(Change { enabled: Some(true), password: Some(PASSWORD.into()), port: Some(30000) }).await.unwrap();
        set(Change { port: Some(30001), ..Default::default() }).await.unwrap();
        let code = door.open_window(PAIRING_LASTS);
        let asked = Asked { code: code.to_hex(), password: PASSWORD.into(), name: "Laptop".into(), kind: Kind::Computer };
        door.pair(Pin([4; 32]), Some(asked)).await.unwrap().expect("paired");

        let written = std::fs::read_to_string(scratch.paths.manage_file()).unwrap();
        assert!(!written.contains(PASSWORD) && !written.contains(&code.to_hex()), "{written}");
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(scratch.paths.manage_file()).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        #[cfg(windows)]
        crate::auth::store::winacl::assert_owner_only(&scratch.paths.manage_file());

        let again = Door::load(&scratch.paths).await.unwrap();
        assert!(again.knows(Pin([4; 32])) && !again.window_open());
        assert_eq!(again.kept().port, 30001);

        // A list that cannot be read is not an empty one.
        std::fs::write(scratch.paths.manage_file(), b"{").unwrap();
        assert!(Door::load(&scratch.paths).await.is_err());
    }
}
