//! This computer being managed, while it runs: the listener, the port on the
//! router, and what the screen is told about both.
//!
//! Nothing listens until somebody turns this on. From then on one loop
//! ([`ManageService::begin`]) keeps what runs in step with what [`Door`] has
//! written down: it opens the port as Geode starts if it was left on, tries
//! again when the port is taken, and looks now and then at this computer's own
//! address, which nothing announces. Every change goes to the window as
//! [`STATUS_EVENT`].

use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::{Arc, OnceLock};
use std::time::Duration;

use chrono::{DateTime, Utc};
use serde::Serialize;
use tokio::sync::{watch, Mutex, OnceCell};

use crate::config::{Config, ShareConfig};
use crate::daemon::serve::Listener;
use crate::daemon::{Console, Guard, Host, Shared};
use crate::error::{Error, Result};
use crate::events::{self, EventSink};
use crate::share::identity::Identity;
use crate::share::link::Address;
use crate::share::portmap::{self, Failure, PortMapper, Reachability, Status};
use crate::share::service::{Detected, Detection, ShareService};
use crate::sync::SyncService;

use super::door::{Change, Door, Kind};
use super::link::PairLink;
use super::PAIRING_LASTS;

/// Sent with a [`ManageStatus`] whenever it is not the one sent before.
pub const STATUS_EVENT: &str = "geode://manage-status";

/// How often this computer's own address is looked at, and a port that was
/// taken tried again. The likeliest thing to hold the port is a Geode that has
/// just quit and is still asking the router to close it.
const LOOK_AGAIN: Duration = Duration::from_secs(15);

/// Everything the screen shows about it. Mirrored in `src/manage/types.ts`.
#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ManageStatus {
    pub enabled: bool,
    pub port: u16,
    pub has_password: bool,
    pub listening: bool,
    pub problem: Option<String>,
    pub local: Option<String>,
    pub outside: Option<String>,
    pub router: Router,
    /// Whether a device can be added now. The fifth wrong try ends that, and
    /// nothing else would tell the screen with the picture on it.
    pub pairing: bool,
    pub devices: Vec<PairedDevice>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Router {
    /// It let the port through.
    Open,
    /// It did not, so somebody has to forward the port by hand.
    Manual,
    Checking,
}

#[derive(Clone, Debug, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PairedDevice {
    pub id: String,
    pub name: String,
    pub kind: Kind,
    pub added_at: DateTime<Utc>,
    pub last_seen: Option<DateTime<Utc>>,
    pub connected: bool,
}

/// An open pairing window, for the screen that shows it.
#[derive(Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Pairing {
    pub link: String,
    pub qr: String,
    pub expires_at: DateTime<Utc>,
}

#[derive(Default)]
pub struct ManageService {
    /// Everything that happens in the app is passed on to this, for the devices
    /// watching a console, and it remembers what each server said last.
    pub console: Arc<Console>,
    app: OnceLock<App>,
    door: OnceCell<Arc<Door>>,
    now: Mutex<Now>,
    /// Listen on this computer alone, and never contact the router. Only tests
    /// set this.
    quiet: bool,
}

/// What the app hands over once, as it starts.
struct App {
    state: Shared,
    share: Arc<ShareService>,
    sync: Arc<SyncService>,
    sink: EventSink,
}

#[cfg(test)]
impl ManageService {
    /// One that listens on this computer alone.
    pub(crate) fn quietly() -> Self {
        Self { quiet: true, ..Default::default() }
    }
}

#[derive(Default)]
struct Now {
    running: Option<Running>,
    /// Why nothing listens although it should.
    problem: Option<String>,
    /// The status the window was last sent.
    told: Option<ManageStatus>,
    /// Geode is going away, and nothing is opened again.
    closing: bool,
}

struct Running {
    listener: Listener,
    mapper: Option<PortMapper>,
    /// The public address, asked of a router that would not open the port, for
    /// somebody who forwards it by hand.
    detected: Option<watch::Receiver<Detection>>,
    /// What tells the loop that either of those has something new.
    tasks: Vec<tokio::task::JoinHandle<()>>,
}

impl Running {
    fn port(&self) -> u16 {
        self.listener.local_addr.port()
    }
}

impl ManageService {
    /// Start keeping it in step, for as long as the app runs. Called once.
    pub fn begin(
        self: &Arc<Self>,
        state: Shared,
        share: Arc<ShareService>,
        sync: Arc<SyncService>,
        sink: EventSink,
    ) {
        if self.app.set(App { state, share, sync, sink }).is_err() {
            return;
        }
        let service = self.clone();
        crate::rt::spawn(async move {
            let door = match service.door().await {
                Ok(door) => door.clone(),
                Err(e) => return crate::ownlog::failed(Some("remote management"), &e.to_string()),
            };
            let mut news = door.news();
            loop {
                let _ = service.settle().await;
                tokio::select! {
                    changed = news.changed() => if changed.is_err() { return },
                    () = tokio::time::sleep(LOOK_AGAIN), if door.kept().enabled => {}
                }
            }
        });
    }

    fn app(&self) -> Result<&App> {
        self.app.get().ok_or_else(|| Error::msg("Geode is still starting. Try again in a moment."))
    }

    pub(crate) async fn door(&self) -> Result<&Arc<Door>> {
        let app = self.app()?;
        self.door
            .get_or_try_init(|| async { Door::load(&app.state.paths).await.map(Arc::new) })
            .await
    }

    pub async fn status(&self) -> Result<ManageStatus> {
        self.settle().await
    }

    pub async fn set(&self, change: Change) -> Result<ManageStatus> {
        let sharing = Config::load(&self.app()?.state.paths).await.unwrap_or_default().share;
        if change.port == Some(sharing.port) {
            return Err(Error::msg(format!(
                "Pick another port. Geode shares packs with your players on {}.",
                sharing.port
            )));
        }
        self.door().await?.set(change).await?;
        self.settle().await
    }

    pub async fn remove(&self, id: &str) -> Result<ManageStatus> {
        self.door().await?.remove(id).await?;
        self.settle().await
    }

    /// Let one more device be added, and say how.
    pub async fn pair(&self) -> Result<Pairing> {
        let status = self.settle().await?;
        if !status.listening {
            return Err(Error::msg(match status.problem {
                Some(problem) => problem,
                None => "Turn this on first.".into(),
            }));
        }
        let door = self.door().await?;
        let addresses = door.addresses();
        if addresses.is_empty() {
            return Err(Error::msg(
                "Connect this computer to your network first. Geode does not know an address a \
                 device could reach it at.",
            ));
        }
        let pin = Identity::for_managing(&self.app()?.state.paths).await?.pin();
        let expires_at = Utc::now() + PAIRING_LASTS;
        let link = PairLink { addresses, pin, code: door.open_window(PAIRING_LASTS) }.to_url();
        // The loop has nothing else to wake it when the ten minutes are over.
        let watching = door.clone();
        tokio::spawn(async move {
            tokio::time::sleep(PAIRING_LASTS + Duration::from_secs(1)).await;
            watching.tell();
        });
        Ok(Pairing { qr: picture_of(&link)?, link, expires_at })
    }

    pub async fn stop_pairing(&self) -> Result<()> {
        self.door().await?.close_window();
        self.settle().await.map(drop)
    }

    /// Stop everything and give the port back, for when the app exits. Bounded,
    /// as [`PortMapper::stop`] is.
    pub async fn shutdown(&self) {
        let mut now = self.now.lock().await;
        now.closing = true;
        if let Some(running) = now.running.take() {
            stop(running).await;
        }
    }

    /// Bring what runs in line with what is written down, and tell the window
    /// if that came to anything new.
    async fn settle(&self) -> Result<ManageStatus> {
        let (app, door) = (self.app()?, self.door().await?);
        let mut now = self.now.lock().await;
        let kept = door.kept();
        let stale = |running: &Running| !kept.enabled || running.port() != kept.port;
        if now.running.as_ref().is_some_and(stale) {
            if let Some(running) = now.running.take() {
                stop(running).await;
            }
        }
        if !kept.enabled {
            now.problem = None;
        } else if now.running.is_none() && !now.closing {
            match self.open(app, door, kept.port).await {
                Ok(running) => {
                    now.running = Some(running);
                    now.problem = None;
                }
                Err(e) => {
                    let why = e.to_string();
                    // Once, and not at every try.
                    if now.problem.as_ref() != Some(&why) {
                        crate::ownlog::failed(Some("remote management"), &why);
                    }
                    now.problem = Some(why);
                }
            }
        }

        let (mut local, mut router, mut outside) = (None, Router::Checking, Vec::new());
        if let Some(running) = now.running.as_mut() {
            let port = running.port();
            let mapped = running.mapper.as_ref().map(|mapper| mapper.status().borrow().clone());
            // It answered, so it can say what its address is.
            if matches!(&mapped, Some(Status::Failed(why)) if *why != Failure::NoGateway)
                && running.detected.is_none()
            {
                let (detected, _) = crate::share::service::detect();
                running.tasks.push(news_of(detected.clone(), door));
                running.detected = Some(detected);
            }
            let detected = running.detected.as_ref().and_then(|detected| detected.borrow().found);
            let sharing = Config::load(&app.state.paths).await.unwrap_or_default().share;
            (router, outside) = from_outside(mapped, detected, &sharing, port);
            let gateway = running.mapper.as_ref().and_then(|mapper| *mapper.gateway().borrow());
            local = self.home(gateway).map(|ip| SocketAddr::new(ip, port).to_string());
        }
        door.reached_at(local.iter().chain(&outside).cloned().collect());

        let status = ManageStatus {
            enabled: kept.enabled,
            port: kept.port,
            has_password: kept.has_password(),
            listening: now.running.is_some(),
            problem: now.problem.clone(),
            local,
            outside: outside.into_iter().next(),
            router,
            pairing: door.window_open(),
            devices: door
                .kept()
                .devices
                .into_iter()
                .map(|device| PairedDevice {
                    connected: door.is_here(&device),
                    id: device.id,
                    name: device.name,
                    kind: device.kind,
                    added_at: device.added_at,
                    last_seen: device.last_seen,
                })
                .collect(),
        };
        if now.told.as_ref() != Some(&status) {
            events::emit(&Some(app.sink.clone()), STATUS_EVENT, &status);
            now.told = Some(status.clone());
        }
        Ok(status)
    }

    async fn open(&self, app: &App, door: &Arc<Door>, port: u16) -> Result<Running> {
        let identity = Identity::for_managing(&app.state.paths).await?;
        let tls = door.server_config(&identity)?;
        let mut host = Host::over(
            app.state.clone(),
            Guard::Devices(door.clone()),
            app.sink.clone(),
            self.console.clone(),
        );
        host.share = Some(app.share.clone());
        host.sync = Some(app.sync.clone());
        host.unlocked = Some("This is the Geode app, which is in no sandbox.".into());

        let socket = match self.quiet {
            true => std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port))
                .and_then(|socket| socket.set_nonblocking(true).map(|()| socket)),
            false => crate::share::host::listen(port),
        };
        let socket = socket.map_err(|e| {
            Error::msg(format!(
                "Geode could not listen on port {port} ({e}). Another program may be using it."
            ))
        })?;
        let listener = Listener::over(socket, Arc::new(host), Some(tls))?;
        let mapper = (!self.quiet).then(|| PortMapper::start(port));
        let tasks = mapper.iter().flat_map(|mapper| {
            [news_of(mapper.status(), door), news_of(mapper.gateway(), door)]
        });
        Ok(Running { listener, tasks: tasks.collect(), mapper, detected: None })
    }

    /// This computer's address at home.
    ///
    /// Toward the router, once it has been found. Until then, and where it never
    /// is, toward anywhere: with a VPN on that may be the VPN's, which sharing
    /// would not hand to a player. A device holds whoever answers to a
    /// certificate and tries every address it has, so here it costs one try, and
    /// having none to give would mean that nothing could be paired.
    fn home(&self, gateway: Option<IpAddr>) -> Option<IpAddr> {
        if self.quiet {
            return Some(Ipv4Addr::LOCALHOST.into());
        }
        // An address set aside for documentation. Nothing is sent to it.
        let anywhere = Ipv4Addr::new(192, 0, 2, 1).into();
        portmap::local_address(gateway).or_else(|| portmap::local_address(Some(anywhere)))
    }
}

/// What the router came to, and where this computer is reached from outside: the
/// address somebody typed for sharing, if one works for this port too, and the
/// one the router gave.
///
/// One that let the port through and has no public address of its own counts as
/// one that did not: there is another router in front of it, or a provider's.
fn from_outside(
    mapped: Option<Status>,
    detected: Option<Detected>,
    sharing: &ShareConfig,
    port: u16,
) -> (Router, Vec<String>) {
    let (router, ip) = match mapped {
        None | Some(Status::Off | Status::Searching) => (Router::Checking, None),
        Some(Status::Mapped { external_ip, reachability: Reachability::Public, .. }) => {
            (Router::Open, Some(external_ip))
        }
        Some(Status::Mapped { .. }) => (Router::Manual, None),
        Some(Status::Failed(_)) => {
            let public = detected.filter(|found| found.reachability == Reachability::Public);
            (Router::Manual, public.map(|found| found.ip))
        }
    };
    // One with a port of its own is a tunnel to the packs, and to nothing else.
    let typed = sharing.public_address.as_deref().and_then(|typed| {
        match Address::parse(typed.trim(), sharing.port) {
            Ok(Address::Direct { host, port: theirs }) if theirs == sharing.port => {
                Some(Address::Direct { host, port }.display())
            }
            _ => None,
        }
    });
    let given = ip.map(|ip| SocketAddr::new(ip, port).to_string());
    let mut outside: Vec<String> = typed.into_iter().chain(given).collect();
    outside.dedup();
    (router, outside)
}

/// Have the loop look again whenever `from` has something new.
fn news_of<T: Send + Sync + 'static>(
    mut from: watch::Receiver<T>,
    door: &Arc<Door>,
) -> tokio::task::JoinHandle<()> {
    let door = door.clone();
    tokio::spawn(async move {
        while from.changed().await.is_ok() {
            door.tell();
        }
    })
}

async fn stop(running: Running) {
    // The listener first: the router can take seconds.
    running.listener.stop().await;
    for task in running.tasks {
        task.abort();
    }
    if let Some(mapper) = running.mapper {
        mapper.stop().await;
    }
}

/// The link as a QR code, black on white whatever the theme, because a camera
/// has to read it.
fn picture_of(link: &str) -> Result<String> {
    use qrcodegen::{QrCode, QrCodeEcc};

    /// The empty edge the standard asks for.
    const EDGE: i32 = 4;

    let code = QrCode::encode_text(link, QrCodeEcc::Medium)
        .map_err(|e| Error::msg(format!("could not draw the code to scan: {e}")))?;
    let dark: String = (0..code.size())
        .flat_map(|y| (0..code.size()).map(move |x| (x, y)))
        .filter(|(x, y)| code.get_module(*x, *y))
        .map(|(x, y)| format!("M{},{}h1v1h-1z", x + EDGE, y + EDGE))
        .collect();
    let size = code.size() + 2 * EDGE;
    Ok(format!(
        "<svg xmlns=\"http://www.w3.org/2000/svg\" viewBox=\"0 0 {size} {size}\" \
         shape-rendering=\"crispEdges\"><path fill=\"#fff\" d=\"M0,0h{size}v{size}h-{size}z\"/>\
         <path fill=\"#000\" d=\"{dark}\"/></svg>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::events::Recorder;
    use crate::manage::door::tests::{Client, PASSWORD};
    use crate::paths::Scratch;

    /// The service as the app starts it, minus any contact with the router.
    fn begun(scratch: &Scratch) -> (Arc<ManageService>, Arc<Recorder>) {
        let state = crate::state::AppState::new(scratch.paths.clone(), Default::default());
        let service = Arc::new(ManageService { quiet: true, ..Default::default() });
        let window = Arc::new(Recorder::default());
        service.begin(Shared::of(&state), state.share.clone(), state.sync.clone(), window.clone());
        (service, window)
    }

    /// A port nothing else is on. Held until it is dropped.
    fn a_port() -> (std::net::TcpListener, u16) {
        let held = std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = held.local_addr().unwrap().port();
        (held, port)
    }

    /// Asked until it listens, or for ten seconds. Every other test takes ports
    /// too, and may be given this one in the moment it is free.
    async fn listening(service: &ManageService) -> ManageStatus {
        for _ in 0..100 {
            let status = service.status().await.unwrap();
            if status.listening {
                return status;
            }
            tokio::time::sleep(Duration::from_millis(100)).await;
        }
        panic!("it never listened: {:?}", service.status().await);
    }

    fn on(port: u16) -> Change {
        Change { enabled: Some(true), password: Some(PASSWORD.into()), port: Some(port) }
    }

    /// Until a status the window was sent is what `is` says, or for ten seconds.
    async fn told(window: &Recorder, is: impl Fn(&serde_json::Value) -> bool) {
        for _ in 0..200 {
            let last = window.events().into_iter().rfind(|(topic, _)| topic == STATUS_EVENT);
            if last.is_some_and(|(_, status)| is(&status)) {
                return;
            }
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
        panic!("the window was never told: {:?}", window.events().last());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_device_is_added_with_the_link_and_the_window_hears_of_it() {
        let scratch = Scratch::new("manage-service");
        let (service, window) = begun(&scratch);
        let status = service.status().await.unwrap();
        assert!(!status.enabled && !status.listening && status.local.is_none(), "{status:?}");
        assert!(service.pair().await.is_err(), "it is off");
        assert!(!scratch.paths.manage_dir().exists(), "off is nothing at all");

        let (held, port) = a_port();
        drop(held);
        service.set(on(port)).await.unwrap();
        let status = listening(&service).await;
        assert!(status.problem.is_none(), "{status:?}");
        let at = format!("127.0.0.1:{port}");
        assert_eq!((status.local.as_ref(), status.router), (Some(&at), Router::Checking));

        let pairing = service.pair().await.unwrap();
        let link = PairLink::parse(&pairing.link).unwrap();
        assert_eq!(link.addresses, std::slice::from_ref(&at));
        assert_eq!(link.pin, Identity::for_managing(&scratch.paths).await.unwrap().pin());
        assert!(pairing.expires_at > Utc::now());
        told(&window, |status| status["pairing"] == true).await;

        let device = Client::new();
        let at = at.parse().unwrap();
        assert!(device.pair(at, link.code, PASSWORD).unwrap().starts_with("HTTP/1.1 200 "));
        told(&window, |status| status["devices"][0]["name"] == "My phone" && status["pairing"] == false).await;
        let host = device.get(at, "/v1/host").unwrap();
        assert!(host.contains(&format!(r#""addresses":["{at}"]"#)), "{host}");
        assert!(host.contains(concat!(r#""version":""#, env!("CARGO_PKG_VERSION"))), "{host}");
        told(&window, |status| {
            let device = &status["devices"][0];
            device["lastSeen"].is_string() && device["connected"] == false
        })
        .await;

        let id = service.status().await.unwrap().devices[0].id.clone();
        assert!(service.remove(&id).await.unwrap().devices.is_empty());
        let off = service.set(Change { enabled: Some(false), ..Default::default() }).await.unwrap();
        assert!(!off.listening && off.has_password && off.local.is_none(), "{off:?}");
        let answers = || device.get(at, "/v1/host").is_ok();
        assert!(std::net::TcpStream::connect(at).is_err() || !answers(), "it still listens");
    }

    /// As when Geode is started again while the last one is still closing.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn one_left_on_comes_back_and_a_port_that_is_taken_is_tried_again() {
        let scratch = Scratch::new("manage-service-again");
        let (held, port) = a_port();
        let (last, _) = begun(&scratch);
        let status = last.set(on(port)).await.unwrap();
        assert!(!status.listening, "{status:?}");
        assert!(status.problem.is_some_and(|why| why.contains(&port.to_string())));
        // Or it would go on trying, and take the port from the next one.
        last.shutdown().await;

        let (service, window) = begun(&scratch);
        told(&window, |status| status["enabled"] == true && status["problem"].is_string()).await;
        assert!(service.pair().await.is_err(), "nobody could reach it");
        drop(held);
        let status = listening(&service).await;
        assert!(status.problem.is_none(), "{status:?}");

        service.shutdown().await;
        assert!(!service.status().await.unwrap().listening, "it came back while Geode was closing");
    }

    #[tokio::test]
    async fn it_is_not_put_on_the_port_packs_are_shared_on() {
        let scratch = Scratch::new("manage-service-port");
        let (service, _) = begun(&scratch);
        assert!(service.set(on(ShareConfig::default().port)).await.is_err());
        assert!(!service.status().await.unwrap().enabled);
    }

    #[test]
    fn only_an_address_that_can_be_reached_is_given_out() {
        let sharing = |typed: Option<&str>| ShareConfig {
            public_address: typed.map(str::to_string),
            ..Default::default()
        };
        let ip = IpAddr::from([203, 0, 113, 7]);
        let mapped = |reachability| {
            Some(Status::Mapped { external_ip: ip, port: 25591, reachability })
        };
        let refused = || Some(Status::Failed(Failure::Refused));
        let found = |reachability| Some(Detected { ip, reachability });
        let given = |mapped, detected, typed| from_outside(mapped, detected, &sharing(typed), 25591);
        let one = vec!["203.0.113.7:25591".to_string()];

        assert_eq!(given(Some(Status::Searching), None, None), (Router::Checking, vec![]));
        assert_eq!(given(mapped(Reachability::Public), None, None), (Router::Open, one.clone()));
        assert_eq!(given(mapped(Reachability::Cgnat), None, None), (Router::Manual, vec![]));
        assert_eq!(given(refused(), None, None), (Router::Manual, vec![]));
        assert_eq!(given(refused(), found(Reachability::Public), None), (Router::Manual, one.clone()));
        assert_eq!(given(refused(), found(Reachability::DoubleNat), None), (Router::Manual, vec![]));

        // What somebody typed for sharing, if it is this computer and not a tunnel.
        let home = vec!["home.example:25591".to_string()];
        assert_eq!(given(refused(), None, Some("home.example")), (Router::Manual, home.clone()));
        assert_eq!(given(refused(), None, Some("tunnel.example:4000")), (Router::Manual, vec![]));
        assert_eq!(given(refused(), None, Some("https://tunnel.example")), (Router::Manual, vec![]));
        let both = [home, one].concat();
        assert_eq!(given(mapped(Reachability::Public), None, Some("home.example")), (Router::Open, both));
    }

    /// The longest link there can be still makes a picture.
    #[test]
    fn a_link_is_drawn_as_a_picture() {
        let addresses = vec![format!("[{}]:25591", ["2001"; 8].join(":")); 6];
        let link = PairLink {
            addresses,
            pin: crate::share::link::Pin([7; 32]),
            code: super::super::link::PairCode::generate(),
        };
        let picture = picture_of(&link.to_url()).unwrap();
        assert!(picture.starts_with("<svg xmlns=") && picture.ends_with("</svg>"));
    }
}
