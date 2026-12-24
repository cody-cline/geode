//! Getting players past the firewall Windows has.
//!
//! Windows lets nobody in from another computer until somebody has answered its
//! question about the program they want to reach. It never asks about one in a
//! container, which is where a server, a game and the pack host run (see
//! `sandbox/windows.rs`): players are turned away and nobody hears of it. The
//! answer counts for the program wherever it runs, though. So the same program
//! listens outside a container for a moment, to nobody, and Windows asks about
//! that.
//!
//! Causing the question and reading the answer is all there is here. Geode
//! never adds, changes or removes a rule, and needs no administrator.

use std::ffi::OsStr;
use std::net::{Ipv4Addr, TcpListener};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant};

use windows::core::{Interface, VARIANT};
use windows::Win32::NetworkManagement::WindowsFirewall::*;
use windows::Win32::System::Com::*;
use windows::Win32::System::Ole::IEnumVARIANT;

use crate::events::EventSink;
use crate::java::resolved;
use crate::paths::Paths;
use crate::sandbox::joined_at;
use crate::server::run::ServerRegistry;
use crate::server::{self, Server};

/// How long the question is given before the host is told that nobody can join.
const TIME_TO_ANSWER: Duration = Duration::from_secs(60);

/// What Windows' question calls a Java.
const JAVA_IS_ASKED_AS: &str = "OpenJDK Platform binary";

/// A program the firewall lets nobody reach.
struct KeptOut {
    /// What its entry in Windows' list of allowed apps is called, if it is on it.
    listed_as: Option<String>,
}

/// Whether the firewall keeps other computers from `program` on `port`, over
/// every network this one is on right now.
///
/// No when Windows would not say. Nobody is told on a guess that something is
/// wrong.
async fn kept_out(program: &Path, port: u16) -> Option<KeptOut> {
    let program = program.to_string_lossy().into_owned();
    let asked = tokio::task::spawn_blocking(move || {
        // SAFETY: undone below, on this same thread.
        let ready = unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) };
        let answer = read_the_rules(&program, port);
        if ready.is_ok() {
            // SAFETY: nothing of what was made in between is left.
            unsafe { CoUninitialize() };
        }
        answer
    });
    asked.await.ok()?.ok()?
}

/// What the rules add up to: one that blocks beats any that allow, and with
/// neither it is whatever happens by default.
///
/// Windows has a call that answers this in one go, `IsPortAllowed`. On Server
/// 2025, which is Windows 11 underneath, it said yes of programs nobody could
/// reach, and of ones that were not there.
fn read_the_rules(program: &str, port: u16) -> windows::core::Result<Option<KeptOut>> {
    // SAFETY: only reads, of what Windows hands over and counts by itself.
    unsafe {
        let firewall: INetFwPolicy2 = CoCreateInstance(&NetFwPolicy2, None, CLSCTX_INPROC_SERVER)?;
        let now = firewall.CurrentProfileTypes()?;
        let (mut off, mut allowed, mut blocked, mut listed_as) = (0, 0, 0, None);
        for kind in [NET_FW_PROFILE2_DOMAIN, NET_FW_PROFILE2_PRIVATE, NET_FW_PROFILE2_PUBLIC] {
            if !firewall.get_FirewallEnabled(kind)?.as_bool() {
                off |= kind.0;
            }
            if firewall.get_BlockAllInboundTraffic(kind)?.as_bool() {
                blocked |= kind.0;
            }
            if firewall.get_DefaultInboundAction(kind)? == NET_FW_ACTION_ALLOW {
                allowed |= kind.0;
            }
        }
        let rules: IEnumVARIANT = firewall.Rules()?._NewEnum()?.cast()?;
        loop {
            let (mut next, mut got) = ([VARIANT::default()], 0);
            rules.Next(&mut next, &mut got).ok()?;
            if got == 0 {
                let open = off | (allowed & !blocked);
                return Ok((now & open == 0).then_some(KeptOut { listed_as }));
            }
            let rule = next[0].as_raw().Anonymous.Anonymous.Anonymous.pdispVal;
            let Some(rule) = IDispatch::from_raw_borrowed(&rule) else { continue };
            let rule: INetFwRule3 = rule.cast()?;
            if !is_about(&rule, program, port)? {
                continue;
            }
            if listed_as.is_none() && !rule.ApplicationName()?.is_empty() {
                listed_as = Some(rule.Name()?.to_string());
            }
            match rule.Action()? {
                NET_FW_ACTION_ALLOW => allowed |= rule.Profiles()?,
                _ => blocked |= rule.Profiles()?,
            }
        }
    }
}

/// Whether `rule` has a say in who reaches `program` on `port`.
///
/// # Safety
/// COM is ready on this thread.
unsafe fn is_about(rule: &INetFwRule3, program: &str, port: u16) -> windows::core::Result<bool> {
    let whose = rule.ApplicationName()?.to_string();
    let protocol = rule.Protocol()?;
    Ok(rule.Enabled()?.as_bool()
        && rule.Direction()? == NET_FW_RULE_DIR_IN
        && [NET_FW_IP_PROTOCOL_TCP.0, NET_FW_IP_PROTOCOL_ANY.0].contains(&protocol)
        && (whose.is_empty() || whose.to_lowercase() == program.to_lowercase())
        && covers(&rule.LocalPorts()?.to_string(), port)
        // Those of a service or of an app from the store are for it alone.
        && rule.ServiceName()?.is_empty()
        && rule.LocalAppPackageId()?.is_empty()
        && rule.LocalUserOwner()?.is_empty())
}

/// Whether `port` is among `ports`, as Windows writes them: `25565,25570-25580`,
/// or `*` or nothing for every one there is.
fn covers(ports: &str, port: u16) -> bool {
    ports.is_empty()
        || ports.split(',').any(|some| {
            let (first, last) = some.split_once('-').unwrap_or((some, some));
            some == "*"
                || matches!((first.parse(), last.parse()), (Ok(first), Ok(last))
                    if (first..=last).contains(&port))
        })
}

/// Have Windows ask whether players may reach the `java` that `server` has just
/// been started in, unless they may already, and say so in its console when
/// nobody lets them.
///
/// A host with nobody at its screen is only told, and in its log as well.
pub fn let_players_in(
    sink: &EventSink,
    paths: &Paths,
    registry: &ServerRegistry,
    server: &Server,
    java: &Path,
    contained: bool,
) {
    if server.kind.is_proxy() {
        return;
    }
    let (sink, paths, registry) = (sink.clone(), paths.clone(), registry.clone());
    let (id, java) = (server.id.clone(), resolved(java));
    tokio::spawn(async move {
        let Some(at) = server::properties::game_socket(&paths, &id).await else { return };
        if at.ip().is_loopback() {
            return;
        }
        let Some(mut kept) = kept_out(&java, at.port()).await else { return };
        let here = sink.at_a_screen();
        if here {
            // One that is in no container is asked about without any help.
            if contained {
                ask_about_java(&paths, &java).await;
            }
            match still_kept_out(&java, at.port(), || registry.is_running(&id)).await {
                Some(still) => kept = still,
                None => return,
            }
        }
        let who = "players on other computers from joining this server";
        let line = kept.what_to_do(who, here.then_some(JAVA_IS_ASKED_AS), &java);
        if !here {
            crate::ownlog::say(format!("{id}: {line}"));
        }
        server::schedule::announce(&sink, &id, line);
    });
}

/// The same for a world that is opened to LAN in the sandboxed game that
/// `helper` holds, for as long as this is awaited. `say` is told when nobody
/// lets them in.
///
/// Windows is asked nothing before there is such a world: most people never
/// open one.
pub async fn let_guests_in(paths: Paths, java: PathBuf, helper: u32, say: impl Fn(String)) {
    let java = resolved(&java);
    let port = loop {
        tokio::time::sleep(Duration::from_secs(1)).await;
        if let Some(port) = joined_at(helper).first() {
            break *port;
        }
    };
    if kept_out(&java, port).await.is_none() {
        return;
    }
    ask_about_java(&paths, &java).await;
    let open = || joined_at(helper).contains(&port);
    if let Some(kept) = still_kept_out(&java, port, open).await {
        let who = "players on other computers from joining your world";
        say(kept.what_to_do(who, Some(JAVA_IS_ASKED_AS), &java));
    }
}

/// Give somebody [`TIME_TO_ANSWER`], and say whether `java` is still kept out
/// after it. Not when nothing is `open` any more.
async fn still_kept_out(java: &Path, port: u16, open: impl Fn() -> bool) -> Option<KeptOut> {
    let asked = Instant::now();
    loop {
        tokio::time::sleep(Duration::from_secs(2)).await;
        let kept = kept_out(java, port).await.filter(|_| open())?;
        if asked.elapsed() >= TIME_TO_ANSWER {
            return Some(kept);
        }
    }
}

/// Run `java` outside a container, for as long as one class of Geode's own
/// listens.
///
/// Whatever a server can change is kept out of it: its folder, its settings, and
/// what the environment has to say to a Java. A Java it can change is not run at
/// all, which one that came with its files would be.
async fn ask_about_java(paths: &Paths, java: &Path) {
    let home = java.parent().and_then(Path::parent).unwrap_or(java);
    if [java, home].into_iter().any(crate::sandbox::could_change) {
        return;
    }
    let Some(jar) = server::probe::ensure(paths).await else { return };
    let mut command = tokio::process::Command::new(java);
    command
        .args([OsStr::new("-cp"), jar.as_os_str(), OsStr::new("geode.probe.Listen")])
        .current_dir(paths.tools())
        .env_clear()
        // Which Windows' networking is found by.
        .envs(std::env::var_os("SystemRoot").map(|root| ("SystemRoot", root)))
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .creation_flags(windows_sys::Win32::System::Threading::CREATE_NO_WINDOW)
        .kill_on_drop(true);
    if let Ok(mut child) = command.spawn() {
        let _ = tokio::time::timeout(TIME_TO_ANSWER, child.wait()).await;
    }
}

/// Have Windows ask whether players may reach the pack host, unless they may
/// already. That is this same program, in a container.
pub async fn let_joiners_in(port: u16) {
    if geode_is_kept_from(port).await.is_none() {
        return;
    }
    let listening = TcpListener::bind((Ipv4Addr::UNSPECIFIED, 0));
    tokio::time::sleep(Duration::from_secs(1)).await;
    drop(listening);
}

/// What to tell the admin when players' Geode cannot reach this one on `port`,
/// or `None` when Windows lets them.
pub async fn geode_is_kept_from(port: u16) -> Option<String> {
    let geode = std::env::current_exe().ok()?;
    let who = "players' Geode from reaching this one, so nobody can download a pack";
    Some(kept_out(&geode, port).await?.what_to_do(who, Some("Geode"), &geode))
}

impl KeptOut {
    /// What is wrong and what to do about it, for somebody who has never seen a
    /// firewall. `asked_as` is what Windows' question calls the program, when
    /// there is somebody to see one.
    fn what_to_do(&self, who: &str, asked_as: Option<&str>, program: &Path) -> String {
        let open = match asked_as {
            Some(name) => {
                format!("If Windows is asking about \"{name}\", choose Allow. If it is not, open")
            }
            None => "Open".into(),
        };
        let then = match &self.listed_as {
            Some(name) => format!("tick every box beside every \"{name}\""),
            None => format!(
                "then Allow another app, then Browse, and open {}. Choose Add, tick every box \
                 beside it",
                program.display()
            ),
        };
        format!(
            "Windows' firewall keeps {who}. {open} Windows Security, then Firewall & network \
             protection, then Allow an app through firewall. Choose Change settings, {then}, and \
             choose OK."
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_ports_of_a_rule_are_read_the_way_windows_writes_them() {
        for ports in ["", "*", "25565", "80,25565", "25560-25570", "RPC,25565-25565"] {
            assert!(covers(ports, 25565), "{ports}");
        }
        for ports in ["80", "RPC", "25566-25570", "2556", "80,443"] {
            assert!(!covers(ports, 25565), "{ports}");
        }
    }

    /// The runner changes from one image to the next, so what the answer is
    /// cannot be held here. That there is one, for somebody with no rights over
    /// the computer, can: an error reads as "let in".
    #[test]
    fn windows_says_what_its_firewall_lets_in() {
        // SAFETY: once, on a thread that ends with this test.
        unsafe { CoInitializeEx(None, COINIT_MULTITHREADED) }.unwrap();
        read_the_rules(r"C:\nobody\made\this.exe", 25565).unwrap();
    }
}
