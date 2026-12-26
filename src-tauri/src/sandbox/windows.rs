//! Windows: an AppContainer, which is what apps from Microsoft's store run in.
//!
//! A program in one can open only what lets the container in by name, whoever
//! is running it, and Windows lets it into its own files and the installed
//! programs and nowhere else. So a folder it was given is one where its name
//! has been added to the folder's list, and that is the only change made: what
//! everybody else may do there stays as it was. The list is on every file, so
//! adding a name takes about a second for each six thousand of them, once.
//!
//! None of this can be said on a command line, so [`command`] is this program
//! again, which makes the container, starts the real one inside with its own
//! stdin, stdout and stderr, waits, and answers with the same exit code. What
//! is inside is in a job that ends when this helper does, however it ends.
//!
//! No step needs an administrator.
//!
//! Windows keeps a container and the rest of the computer from connecting to
//! each other, and only an administrator can say otherwise. That would leave
//! somebody unable to join the server on their own computer, so for every port
//! a program inside opens the helper opens the same one for this computer
//! alone, and hands it to a second program in the container, which passes on
//! what comes in. See [`doors`]. A game wants the other direction, to join a
//! server on the computer it is on: see [`way_out`]. Both are there for
//! connections and for datagrams, which voice chat is made of.
//!
//! A Java wants to look at the drive its files are on, which nothing in a
//! container may, so it is told the answers instead: see `boxed_arg` in
//! `server/probe.rs`.
//!
//! What to ask Windows for was learned from Modrinth's sandbox
//! (`packages/modrinth-sandbox` in modrinth/code, MIT or Apache-2.0).
//!
//! What Windows hands out here is never given back: the helper asks for a
//! handful of things and then ends.

use std::ffi::{c_void, OsStr, OsString};
use std::io::{self, Read, Write};
use std::mem::{size_of, zeroed};
use std::net::{Shutdown, SocketAddr, TcpListener, TcpStream, UdpSocket};
use std::os::windows::ffi::{OsStrExt, OsStringExt};
use std::os::windows::fs::OpenOptionsExt;
use std::os::windows::io::{
    AsRawHandle, AsRawSocket, FromRawHandle, FromRawSocket, OwnedHandle, OwnedSocket,
};
use std::path::{Path, PathBuf};
use std::ptr::{null, null_mut};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tokio::process::Command;
use windows_sys::Win32::Foundation::*;
use windows_sys::Win32::NetworkManagement::IpHelper::{
    GetExtendedTcpTable, GetExtendedUdpTable, TCP_TABLE_OWNER_PID_LISTENER, UDP_TABLE_OWNER_PID,
};
use windows_sys::Win32::Security::Authorization::*;
use windows_sys::Win32::Security::Isolation::*;
use windows_sys::Win32::Security::*;
use windows_sys::Win32::Storage::FileSystem::{
    DELETE, FILE_FLAG_BACKUP_SEMANTICS, FILE_GENERIC_EXECUTE, FILE_GENERIC_READ,
    FILE_GENERIC_WRITE, FILE_WRITE_DATA, READ_CONTROL, WRITE_DAC,
};
use windows_sys::Win32::System::Console::{
    GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
};
use windows_sys::Win32::System::Environment::GetCommandLineW;
use windows_sys::Win32::System::JobObjects::*;
use windows_sys::Win32::System::Registry::*;
use windows_sys::Win32::System::StationsAndDesktops::OpenWindowStationW;
use windows_sys::Win32::System::SystemServices::{
    JOB_OBJECT_QUERY, JOB_OBJECT_TERMINATE, SE_GROUP_ENABLED,
};
use windows_sys::Win32::System::Threading::*;
use windows_sys::Win32::UI::WindowsAndMessaging::{
    AllowSetForegroundWindow, WINSTA_WRITEATTRIBUTES,
};

use super::{datagrams, joined, Fixed, Reach};
use crate::error::{Context, Error, Result};

/// The first argument of this program when it is the helper, and when it is
/// what the helper hands a port to, for one direction and for the other.
const HELPER: &str = "--geode-sandbox";
const RELAY: &str = "--geode-sandbox-relay";
const RELAY_HERE: &str = "--geode-sandbox-relay-here";
const RELAY_DATAGRAMS: &str = "--geode-sandbox-relay-datagrams";
const WAY_OUT: &str = "--geode-sandbox-way-out";

const READ: u32 = FILE_GENERIC_READ | FILE_GENERIC_EXECUTE;
const WRITE: u32 = READ | FILE_GENERIC_WRITE | DELETE;

/// What of that puts another file or folder in the place of one, and what
/// changes what is in it as well.
const MOVE: u32 = DELETE;
const CHANGE: u32 = WRITE & !READ;

/// What a container may use besides its files, by the names Windows has for
/// them: the internet, being reached from it, the same two for the local
/// network, and reading the system's settings, which the network needs.
const CAPABILITIES: [&str; 4] = [
    "S-1-15-3-1",
    "S-1-15-3-2",
    "S-1-15-3-3",
    "S-1-15-3-1024-1065365936-1281604716-3511738428-1654721687-432734479-3232135806-4053264122-3456934681",
];

/// A name of Geode's own for being let hold the mouse, which is what Windows
/// makes of `geode.holdsTheMouse`: see [`lend_the_mouse`].
const HOLDS_THE_MOUSE: &str = "S-1-15-3-1024-922876363-3834815600-805544659-16038250-2282001452-4030223138-350840438-1945001428";

/// Every program in a container of the strict kind made here, which is who
/// Windows lets into its own files and Program Files.
const ANY_CONTAINER: &str = "S-1-15-2-2";

/// What the helper is told: whose container, and what it may reach.
#[derive(Serialize, Deserialize)]
struct Order {
    name: String,
    read: Vec<PathBuf>,
    write: Vec<PathBuf>,
    fixed: Fixed,
    plays: bool,
    told: Vec<(OsString, OsString)>,
    /// The Geode it is not to outlive.
    geode: Option<u32>,
}

impl Order {
    /// The folders that have to stay where they are, and what may not be
    /// changed: see [`Fixed::within`].
    fn kept(&self) -> (Vec<PathBuf>, Vec<PathBuf>) {
        let (mut around, mut fixed) = (Vec::new(), Vec::new());
        for folder in &self.write {
            let (on_the_way, there) = self.fixed.within(folder);
            let real = std::fs::canonicalize(folder).unwrap_or_default();
            around.extend(on_the_way.iter().map(|rel| joined(&real, rel)));
            fixed.extend(there.iter().map(|rel| joined(&real, rel)));
        }
        (around, fixed)
    }
}

pub async fn unavailable() -> Option<&'static str> {
    static WORKS: AtomicBool = AtomicBool::new(false);
    if WORKS.load(Ordering::Relaxed) {
        return None;
    }
    let mut trial = command(Path::new(r"C:\Windows\System32\cmd.exe"), &Reach::default());
    trial.args(["/c", "exit 0"]).stdin(std::process::Stdio::null());
    match trial.output().await {
        Ok(out) if out.status.success() => {
            WORKS.store(true, Ordering::Relaxed);
            None
        }
        Ok(out) => {
            crate::ownlog::say(String::from_utf8_lossy(&out.stderr).trim());
            Some(
                "Windows, or a program that guards this computer, did not let Geode make one. \
                 The reason is in Geode's own log.",
            )
        }
        Err(_) => Some(
            "Geode could not start itself a second time, which is how it makes one. A program \
             that guards this computer may have stopped it.",
        ),
    }
}

pub fn command(program: &Path, reach: &Reach) -> Command {
    let order = Order {
        name: reach.name(),
        read: reach.read.clone(),
        write: reach.write.clone(),
        fixed: reach.fixed.clone(),
        plays: reach.plays,
        told: reach.told.clone(),
        geode: (!reach.outlives_geode).then(std::process::id),
    };
    let mut command = Command::new(std::env::current_exe().unwrap_or_else(|_| "geode.exe".into()));
    // In hex, so that where it ends on the command line is never in doubt.
    let order = hex::encode(serde_json::to_vec(&order).unwrap_or_default());
    command.arg(HELPER).arg(order).arg(program);
    // A console of its own, or Ctrl+C meant for Geode would end this first and
    // everything inside with it, before a world is saved.
    command.creation_flags(CREATE_NO_WINDOW);
    command
}

/// End everything in the job of the helper that is process `helper`, and leave
/// it to tidy up and end by itself. Whether there was such a job.
pub fn end(helper: u32) -> bool {
    // SAFETY: a string that ends in a NUL, and a handle that is closed again.
    unsafe {
        let job = OpenJobObjectW(JOB_OBJECT_TERMINATE, 0, wide(job_name(helper)).as_ptr());
        let ended = !job.is_null() && TerminateJobObject(job, 1) != 0;
        CloseHandle(job);
        ended
    }
}

/// Whether the game that the helper with this process id holds listens to other
/// computers.
pub fn listens(helper: u32) -> bool {
    // SAFETY: a string that ends in a NUL, and a handle that is closed again.
    let job = unsafe {
        let job = OpenJobObjectW(JOB_OBJECT_QUERY, 0, wide(job_name(helper)).as_ptr());
        if job.is_null() {
            return false;
        }
        OwnedHandle::from_raw_handle(job)
    };
    // One is the way out, which every game has.
    listening(&job).iter().filter(|(_, at, _)| *at == At::Everywhere).count() > 1
}

fn job_name(helper: u32) -> String {
    format!("geode.sandbox.{helper}")
}

/// See [`super::helper`].
pub fn helper() {
    let mut args = std::env::args_os().skip(1);
    match args.next() {
        Some(what) if what == HELPER => {}
        // By an address of this computer that nothing outside has open.
        Some(what) if what == RELAY => relay(args, "127.0.0.2"),
        Some(what) if what == RELAY_HERE => relay(args, "127.0.0.1"),
        Some(what) if what == RELAY_DATAGRAMS => {
            let (outside, port) = handed(args);
            let _ = datagrams::relay(outside.into(), port);
            std::process::exit(0)
        }
        Some(what) if what == WAY_OUT => way_out_inside(args),
        _ => return,
    }
    let order = args.next().and_then(|order| hex::decode(order.as_encoded_bytes()).ok());
    let order = order.and_then(|order| serde_json::from_slice(&order).ok());
    let order = order.ok_or_else(|| Error::msg("what it may reach could not be read"));
    let code = order.and_then(|mut order| hold(&mut order)).unwrap_or_else(|why| {
        crate::ownlog::say(format!("Nothing was started, because its sandbox failed: {why}"));
        1
    });
    std::process::exit(code as i32)
}

/// Make the container, run what is on the rest of the command line inside it,
/// and take away again what it alone needed.
fn hold(order: &mut Order) -> Result<u32> {
    // The last to be told when somebody logs out. What is inside is told as
    // any program is, and has a world to save before this ends and it with it.
    // SAFETY: a number, about this process alone.
    unsafe { SetProcessShutdownParameters(0x100, 0) };
    // Windows starts nothing in a container without this, which it changes to
    // the container's own, and a caller that clears the environment takes it
    // away.
    if let (None, Some(local)) = (std::env::var_os("LOCALAPPDATA"), dirs::data_local_dir()) {
        // SAFETY: nothing else runs in this process yet.
        unsafe { std::env::set_var("LOCALAPPDATA", local) };
    }
    let (container, in_use);
    {
        let _turn = turn()?;
        tidy();
        in_use = event(&order.name)?;
        let (around, fixed) = order.kept();
        remember(&order.name, order.read.iter().chain(&order.fixed.whole).chain(&around))?;
        container = profile(&order.name)?;
        for path in &order.read {
            let_in(path, container, READ)?;
        }
        for path in &order.write {
            let_in(path, container, WRITE)?;
        }
        for path in &around {
            keep_from(path, container, MOVE)?;
        }
        let mut fixed = fixed;
        while let Some(path) = fixed.pop() {
            keep_from(&path, container, CHANGE)?;
            fixed.extend(std::fs::read_dir(&path).into_iter().flatten().flatten().map(|e| e.path()));
        }
    }
    let job = job()?;
    let mut open: Vec<Door> = Vec::new();
    if order.plays {
        // Neither is worth more than playing without it.
        if let Err(why) = lend_the_mouse() {
            crate::ownlog::say(format!("The game may not be able to hold the mouse: {why}"));
        }
        match way_out(order, container, &job) {
            Ok(port) => {
                order.told.push(("GEODE_LOCALHOST".into(), port.to_string().into()));
                // Which is for the game, and for nobody out here.
                open.extend(["127.0.0.1", "::1"].map(|at| (Talk::Connections, at, port)));
            }
            Err(why) => crate::ownlog::say(format!(
                "The game cannot join a server on this computer: {why}"
            )),
        }
    }
    let code = start(order, container, &job, command_line(), None)
        .and_then(|child| wait(&child, order, container, &job, open));
    // SAFETY: a job this process made. Whatever the program left running goes
    // before its permissions do.
    unsafe { TerminateJobObject(job.as_raw_handle(), 1) };

    let _turn = turn()?;
    drop(in_use);
    tidy();
    code
}

/// A program, started inside, with this one's stdin, stdout and stderr or else
/// with `port`.
fn start(
    order: &Order,
    container: PSID,
    job: &OwnedHandle,
    mut line: Vec<u16>,
    port: Option<&OwnedSocket>,
) -> Result<OwnedHandle> {
    let mut capabilities = capabilities(CAPABILITIES)?;
    if order.plays {
        capabilities.extend(self::capabilities([HOLDS_THE_MOUSE])?);
    }
    let security = SECURITY_CAPABILITIES {
        AppContainerSid: container,
        Capabilities: capabilities.as_mut_ptr(),
        CapabilityCount: capabilities.len() as u32,
        Reserved: 0,
    };
    // The strict kind, which is not let into what other apps left open for
    // every app there is. Not for a game: graphics drivers are made for games
    // from the store, which are in the other kind, and leave open what those
    // need.
    let strict = u32::from(!order.plays);
    let jobs = [job.as_raw_handle()];
    let streams = match port {
        Some(_) => [null_mut(); 3],
        // SAFETY: plain calls.
        None => [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .map(|which| unsafe { GetStdHandle(which) }),
    };
    // Those and no other handle of this process, each named once.
    let mut handed: Vec<HANDLE> = streams
        .into_iter()
        .chain(port.map(|port| port.as_raw_socket() as HANDLE))
        .filter(|handle| !handle.is_null() && *handle != INVALID_HANDLE_VALUE)
        .collect();
    handed.sort();
    handed.dedup();
    for handle in &handed {
        // SAFETY: handles that are open.
        unsafe { SetHandleInformation(*handle, HANDLE_FLAG_INHERIT, HANDLE_FLAG_INHERIT) };
    }

    let attributes: [(u32, *const c_void, usize); 4] = [
        (
            PROC_THREAD_ATTRIBUTE_SECURITY_CAPABILITIES,
            (&raw const security).cast(),
            size_of::<SECURITY_CAPABILITIES>(),
        ),
        (
            PROC_THREAD_ATTRIBUTE_ALL_APPLICATION_PACKAGES_POLICY,
            (&raw const strict).cast(),
            size_of::<u32>(),
        ),
        (PROC_THREAD_ATTRIBUTE_JOB_LIST, jobs.as_ptr().cast(), size_of::<HANDLE>()),
        (
            PROC_THREAD_ATTRIBUTE_HANDLE_LIST,
            handed.as_ptr().cast(),
            handed.len() * size_of::<HANDLE>(),
        ),
    ];
    let count = if handed.is_empty() { 3 } else { 4 };
    let told = match port {
        None if !order.told.is_empty() => environment(&order.told),
        _ => Vec::new(),
    };
    let mut size = 0;
    // SAFETY: asked with nothing to write to, this answers with the size.
    unsafe { InitializeProcThreadAttributeList(null_mut(), count, 0, &mut size) };
    let mut list = vec![0u64; size.div_ceil(size_of::<u64>())];
    let list: LPPROC_THREAD_ATTRIBUTE_LIST = list.as_mut_ptr().cast();
    // SAFETY: `list` is as long as was asked for, and everything it is made to
    // point at outlives the call that reads it.
    unsafe {
        yes(InitializeProcThreadAttributeList(list, count, 0, &mut size))?;
        for (what, value, size) in &attributes[..count as usize] {
            let what = *what as usize;
            yes(UpdateProcThreadAttribute(list, 0, what, *value, *size, null_mut(), null()))?;
        }
        let mut startup: STARTUPINFOEXW = zeroed();
        startup.StartupInfo.cb = size_of::<STARTUPINFOEXW>() as u32;
        startup.StartupInfo.dwFlags = STARTF_USESTDHANDLES;
        [startup.StartupInfo.hStdInput, startup.StartupInfo.hStdOutput, startup.StartupInfo.hStdError] =
            streams;
        startup.lpAttributeList = list;
        let mut child: PROCESS_INFORMATION = zeroed();
        yes(CreateProcessW(
            null(),
            line.as_mut_ptr(),
            null(),
            null(),
            1,
            EXTENDED_STARTUPINFO_PRESENT | CREATE_NO_WINDOW | CREATE_UNICODE_ENVIRONMENT,
            if told.is_empty() { null() } else { told.as_ptr().cast() },
            null(),
            &startup.StartupInfo,
            &mut child,
        ))
        .ctx("starting the program inside its container")?;
        CloseHandle(child.hThread);
        if order.plays {
            // What Geode starts may open its window in front of Geode, and what
            // that starts in turn only when it says so.
            AllowSetForegroundWindow(child.dwProcessId);
        }
        Ok(OwnedHandle::from_raw_handle(child.hProcess))
    }
}

/// This process's own environment with `told` set in it, as Windows wants one:
/// in order, whatever the case of a letter, and a NUL after each and at the end.
fn environment(told: &[(OsString, OsString)]) -> Vec<u16> {
    let told_already = |name: &OsStr| told.iter().any(|(told, _)| told.eq_ignore_ascii_case(name));
    let mut all: Vec<_> = std::env::vars_os().filter(|(name, _)| !told_already(name)).collect();
    all.extend(told.iter().cloned());
    all.sort_by_cached_key(|(name, _)| name.to_ascii_uppercase());
    let lines = all.into_iter().flat_map(|(mut line, value)| {
        line.push("=");
        line.push(value);
        wide(line)
    });
    lines.chain([0]).collect()
}

/// The command line this helper was given, without its own part. As it came,
/// so that nothing is quoted a second time.
fn command_line() -> Vec<u16> {
    // SAFETY: Windows keeps this string, which ends in a NUL, for as long as
    // the process lives.
    let line = unsafe {
        let line = GetCommandLineW();
        let len = (0..).take_while(|&at| *line.add(at) != 0).count();
        std::slice::from_raw_parts(line, len)
    };
    let mut quoted = false;
    let mut skipped = 0;
    let mut from = line.len();
    for (at, &unit) in line.iter().enumerate() {
        match char::from_u32(unit.into()) {
            Some('"') => quoted = !quoted,
            Some(' ') if !quoted => skipped += 1,
            _ => {}
        }
        // This program, HELPER and the order, and a space after each.
        if skipped == 3 {
            from = at + 1;
            break;
        }
    }
    line[from..].iter().copied().chain([0]).collect()
}

/// Wait for the program inside to end, or for a Geode it does not outlive.
fn wait(
    child: &OwnedHandle,
    order: &Order,
    container: PSID,
    job: &OwnedHandle,
    mut open: Vec<Door>,
) -> Result<u32> {
    // SAFETY: handles this process owns, and a number that is only an answer.
    unsafe {
        let mut ends = vec![child.as_raw_handle()];
        if let Some(geode) = order.geode {
            let geode = OpenProcess(PROCESS_SYNCHRONIZE, 0, geode);
            yes(!geode.is_null() as i32).ctx("looking for the Geode that started this")?;
            ends.push(geode);
        }
        while WaitForMultipleObjects(ends.len() as u32, ends.as_ptr(), 0, 500) == WAIT_TIMEOUT {
            doors(order, container, job, &mut open);
        }
        let mut code = 0;
        yes(GetExitCodeProcess(child.as_raw_handle(), &mut code))?;
        Ok(code)
    }
}

/// Which addresses something inside has a port open on.
#[derive(Clone, Copy, PartialEq)]
enum At {
    Everywhere = 1,
    ThisComputer,
    /// The same, for a server, which left the usual address to this helper.
    /// See `Nearby` in `agent/`.
    NextToIt,
}

/// `127.0.0.1` and the one next to it, as Windows has them in its lists.
const HERE: u32 = u32::from_ne_bytes([127, 0, 0, 1]);
const NEXT: u32 = u32::from_ne_bytes([127, 0, 0, 2]);

/// The two ways there are to talk to a port.
#[derive(Clone, Copy, PartialEq)]
enum Talk {
    Connections,
    Datagrams,
}

/// What has been opened for this computer, at which of its addresses.
type Door = (Talk, &'static str, u16);

/// Open every port that is open inside for this computer as well, unless it is
/// in `open` already. One that somebody else still has, like the server that ran
/// here a moment ago, is tried again the next time.
///
/// For the first few of them, because each is one more program running, and
/// what is inside can open as many ports as it likes.
///
/// Not for the rest of the network, which reaches the program itself. What
/// comes through here comes from this computer whatever the program thinks,
/// and there it would be everybody a server is asked to ban.
fn doors(order: &Order, container: PSID, job: &OwnedHandle, open: &mut Vec<Door>) {
    for (talk, at, port) in listening(job) {
        // Not when the program said nobody else may have the port, which Java
        // does unless it is told not to. `localhost` is two addresses, and a
        // game with a newer Forge tries only the first one Windows names, as a
        // browser may. What is open for this computer alone has the usual one
        // for itself.
        let (role, addresses): (_, &[_]) = match (talk, at) {
            (Talk::Connections, At::ThisComputer) => (RELAY_HERE, &["::1"]),
            (Talk::Connections, _) => (RELAY, &["127.0.0.1", "::1"]),
            (Talk::Datagrams, _) => (RELAY_DATAGRAMS, &["127.0.0.1", "::1"]),
        };
        for &at in addresses {
            if open.contains(&(talk, at, port)) || open.len() == 32 {
                continue;
            }
            let socket = match talk {
                Talk::Connections => TcpListener::bind((at, port)).map(OwnedSocket::from),
                Talk::Datagrams => UdpSocket::bind((at, port)).map(OwnedSocket::from),
            };
            let Ok(socket) = socket else { continue };
            if hand_over(order, container, job, role, &socket, port).is_ok() {
                open.push((talk, at, port));
            }
        }
    }
}

/// Start this program inside to be a `role`, with a socket of this process
/// and a number.
fn hand_over(
    order: &Order,
    container: PSID,
    job: &OwnedHandle,
    role: &str,
    socket: &OwnedSocket,
    port: u16,
) -> Result<OwnedHandle> {
    let mut line = OsString::from("\"");
    line.push(std::env::current_exe()?);
    line.push(format!("\" {role} {} {port}", socket.as_raw_socket()));
    start(order, container, job, wide(line), Some(socket))
}

/// Let a game reach what listens on this computer, and answer with the port
/// that it does so at.
///
/// Nothing in a container can connect to anything outside on the same computer.
/// Taking a connection from there is another matter, when what it is taken with
/// was handed in. So a second program in the container listens for the game, and
/// this process keeps one connection to it waiting. When the game comes, that
/// program sends the port it is after down the one that waits, and from there
/// it is this process that connects, and passes on what comes.
///
/// The game says which port by the address it uses, because it can say nothing
/// else before a connection is made: `127.1.99.221` is port 25565. Connecting
/// to `127.2.99.221` is asking for the way to send datagrams there, and once
/// that is answered they go to the same address and port. And `127.3.99.221`
/// answers with one byte whether that port is one of the game's own: a mod that
/// lets friends join puts one there for the game to connect to, and nothing out
/// here could. See `Outside` in `agent/`, which does all of that for it.
fn way_out(order: &Order, container: PSID, job: &OwnedHandle) -> Result<u16> {
    let port = datagrams::free_port()?;
    let listener = TcpListener::bind("127.0.0.1:0")?;
    let inside = listener.local_addr()?;
    hand_over(order, container, job, WAY_OUT, &listener.into(), port)?;
    let job = job.try_clone()?;
    // What connects before that program listens gets no answer, not even once it
    // does. Windows decides then whether the two belong together.
    let open = (Talk::Connections, At::Everywhere, port);
    let from = Instant::now();
    while option_env!("GEODE_TRY_NO_WAIT").is_none() && !listening(&job).contains(&open) && from.elapsed() < Duration::from_secs(10) {
        std::thread::sleep(Duration::from_millis(5));
    }
    std::thread::spawn(move || {
        while let Ok(mut waiting) = TcpStream::connect(inside) {
            let mut asked = [0; 3];
            if waiting.read_exact(&mut asked).is_err() {
                continue;
            }
            let [talk, port @ ..] = asked;
            let port = u16::from_be_bytes(port);
            // Those below are Windows' own, and never a Minecraft server.
            if port < 1024 {
                continue;
            }
            if talk == WHERE {
                let its = |&(talk, _, its): &(Talk, At, u16)| talk == Talk::Connections && its == port;
                let at = listening(&job).into_iter().find(its).map(|(_, at, _)| at);
                let _ = waiting.write_all(&[at.map_or(0, |at| at as u8)]);
                continue;
            }
            std::thread::spawn(move || match talk {
                DATAGRAMS => datagrams::pass(waiting, port),
                _ => pass_both(waiting, TcpStream::connect(("127.0.0.1", port))?),
            });
        }
    });
    Ok(port)
}

/// The second number of the address a game uses, for each way to talk.
const CONNECTIONS: u8 = 1;
const DATAGRAMS: u8 = 2;
const WHERE: u8 = 3;

/// The other end of [`way_out`], in the container.
fn way_out_inside(args: impl Iterator<Item = OsString>) -> ! {
    let (waiting, port) = handed(args);
    let waiting = TcpListener::from(waiting);
    // TEMPORARY
    std::thread::sleep(Duration::from_millis(option_env!("GEODE_TRY_SLOW").map_or(0, |ms| ms.parse().unwrap())));
    let games = TcpListener::bind(("0.0.0.0", port));
    for mut game in games.iter().flat_map(TcpListener::incoming).flatten() {
        let Ok(SocketAddr::V4(asked)) = game.local_addr() else { continue };
        let [127, begin @ ..] = asked.ip().octets() else { continue };
        match begin[0] {
            CONNECTIONS | WHERE => {
                let Ok((mut outside, _)) = waiting.accept() else { break };
                std::thread::spawn(move || {
                    outside.write_all(&begin)?;
                    pass_both(game, outside)
                });
            }
            DATAGRAMS => {
                // One that is there already is as good.
                if let (Ok(socket), Ok(waiting)) = (UdpSocket::bind(asked), waiting.try_clone()) {
                    std::thread::spawn(move || datagrams::way_out(socket, &begin, waiting));
                }
                let _ = game.write_all(&begin);
            }
            _ => {}
        }
    }
    std::process::exit(0)
}

/// The ports that something in `job` answers on.
fn listening(job: &OwnedHandle) -> Vec<(Talk, At, u16)> {
    let mut ports = Vec::new();
    // Both kinds of address, by the number Windows has for each, how long an
    // entry is, and where in it the address, the port and the program are.
    for (talk, kind, len, address, port, program) in [
        (Talk::Connections, 2, 6, 1..2, 2, 5),
        (Talk::Connections, 23, 14, 0..4, 5, 13),
        (Talk::Datagrams, 2, 3, 0..1, 1, 2),
        (Talk::Datagrams, 23, 7, 0..4, 5, 6),
    ] {
        let mut table = vec![0u32; 16384];
        let mut size = size_of_val(&table[..]) as u32;
        let at = table.as_mut_ptr().cast();
        // SAFETY: `size` is how much room there is.
        let status = unsafe {
            match talk {
                Talk::Connections => {
                    GetExtendedTcpTable(at, &mut size, 0, kind, TCP_TABLE_OWNER_PID_LISTENER, 0)
                }
                Talk::Datagrams => {
                    GetExtendedUdpTable(at, &mut size, 0, kind, UDP_TABLE_OWNER_PID, 0)
                }
            }
        };
        if status != ERROR_SUCCESS {
            continue;
        }
        for entry in table[1..].chunks_exact(len).take(table[0] as usize) {
            let port = u16::from_be(entry[port] as u16);
            // A program that only asks has a port as well, which Windows picks
            // for it from these up.
            if talk == Talk::Datagrams && port >= 49152 {
                continue;
            }
            let at = match entry[address.clone()] {
                [0] | [0, 0, 0, 0] => At::Everywhere,
                [HERE] | [0, 0, 0xffff_0000, HERE] if talk == Talk::Connections => At::ThisComputer,
                [NEXT] | [0, 0, 0xffff_0000, NEXT] => At::NextToIt,
                _ => continue,
            };
            if is_in(job, entry[program]) {
                ports.push((talk, at, port));
            }
        }
    }
    ports
}

fn is_in(job: &OwnedHandle, program: u32) -> bool {
    let mut is = 0;
    // SAFETY: a handle that is closed again, and a number that is only an
    // answer.
    unsafe {
        let program = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, program);
        if !program.is_null() {
            IsProcessInJob(program, job.as_raw_handle(), &mut is);
            CloseHandle(program);
        }
    }
    is != 0
}

/// Pass on what comes in at a port that was opened outside to the program that
/// has the same one open in here, until the job ends.
fn relay(args: impl Iterator<Item = OsString>, at: &'static str) -> ! {
    let (listener, port) = handed(args);
    let listener = TcpListener::from(listener);
    for outside in listener.incoming().flatten() {
        std::thread::spawn(move || pass_both(outside, TcpStream::connect((at, port))?));
    }
    std::process::exit(0)
}

/// What [`hand_over`] gave this program: a socket, and a port.
fn handed(mut args: impl Iterator<Item = OsString>) -> (OwnedSocket, u16) {
    let mut number = || args.next().and_then(|arg| arg.to_str()?.parse::<u64>().ok()).unwrap_or(0);
    let (socket, port) = (number(), number() as u16);
    // Making one is what gets Windows' networking going in a program, and the
    // one that was handed over does not.
    let _started = TcpListener::bind("127.0.0.1:0");
    // SAFETY: the helper started this with a socket by that number, and
    // nothing else in here knows of it.
    (unsafe { OwnedSocket::from_raw_socket(socket) }, port)
}

fn pass_both(one: TcpStream, other: TcpStream) -> io::Result<()> {
    let (from, to) = (one.try_clone()?, other.try_clone()?);
    std::thread::spawn(move || pass(from, to));
    pass(other, one)
}

fn pass(mut from: TcpStream, mut to: TcpStream) -> io::Result<()> {
    to.set_nodelay(true)?;
    let went = io::copy(&mut from, &mut to);
    to.shutdown(Shutdown::Write)?;
    went.map(drop)
}

/// A job that takes everything in it along when its last handle is closed.
fn job() -> Result<OwnedHandle> {
    // SAFETY: `limits` is the struct this kind of limit is documented to be.
    unsafe {
        let job = CreateJobObjectW(null(), wide(job_name(std::process::id())).as_ptr());
        yes(!job.is_null() as i32)?;
        let mut limits: JOBOBJECT_EXTENDED_LIMIT_INFORMATION = zeroed();
        limits.BasicLimitInformation.LimitFlags = JOB_OBJECT_LIMIT_KILL_ON_JOB_CLOSE;
        yes(SetInformationJobObject(
            job,
            JobObjectExtendedLimitInformation,
            (&raw const limits).cast(),
            size_of::<JOBOBJECT_EXTENDED_LIMIT_INFORMATION>() as u32,
        ))?;
        Ok(OwnedHandle::from_raw_handle(job))
    }
}

fn capabilities<const N: usize>(names: [&str; N]) -> Result<Vec<SID_AND_ATTRIBUTES>> {
    let one =
        |sid| Ok(SID_AND_ATTRIBUTES { Sid: sid_of(sid)?, Attributes: SE_GROUP_ENABLED as u32 });
    names.into_iter().map(one).collect()
}

/// Let a game hold the mouse where it is, without which nobody can look around
/// in one. Windows takes that for changing something about the screen everybody
/// shares, and lets nothing in a container do it. What is added is a name that
/// only a game started here goes by, and it is gone when somebody logs out.
///
/// That a name is better than the container itself, which some browsers fall
/// over, was learned from Modrinth's sandbox too.
fn lend_the_mouse() -> Result<()> {
    let who = sid_of(HOLDS_THE_MOUSE)?;
    let mut list = List { entries: null_mut(), whole: null_mut() };
    // SAFETY: a string that ends in a NUL, a handle that is open, and two
    // places for an answer.
    unsafe {
        let screen = OpenWindowStationW(wide("winsta0").as_ptr(), 0, READ_CONTROL | WRITE_DAC);
        yes(!screen.is_null() as i32)?;
        done(GetSecurityInfo(
            screen,
            SE_WINDOW_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            &mut list.entries,
            null_mut(),
            &mut list.whole,
        ))?;
        let access = WINSTA_WRITEATTRIBUTES as u32;
        if list.lets(who, access) {
            return Ok(());
        }
        done(SetSecurityInfo(
            screen,
            SE_WINDOW_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            list.with(who, GRANT_ACCESS, access, NO_INHERITANCE)?,
            null(),
        ))
    }
}

/// The container called `name`, made if it is not there. Making it is also
/// what tells the firewall that it may be reached from the network.
fn profile(name: &str) -> Result<PSID> {
    let capabilities = capabilities(CAPABILITIES)?;
    let name = wide(name);
    let mut sid = null_mut();
    // SAFETY: strings that end in a NUL, and a list as long as it is said to be.
    unsafe {
        let made = CreateAppContainerProfile(
            name.as_ptr(),
            name.as_ptr(),
            name.as_ptr(),
            capabilities.as_ptr(),
            capabilities.len() as u32,
            &mut sid,
        );
        if made < 0 {
            let known = DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid);
            if made as u32 & 0xffff != ERROR_ALREADY_EXISTS || known < 0 {
                return Err(io::Error::from_raw_os_error(made & 0xffff))
                    .ctx("asking Windows for a container");
            }
        }
    }
    Ok(sid)
}

/// Who a program with this reach is to Windows, in the words that Windows has
/// for it, whether or not it runs yet.
pub fn who(reach: &Reach) -> Result<String> {
    let name = wide(reach.name());
    let (mut sid, mut text) = (null_mut(), null_mut());
    // SAFETY: a string that ends in a NUL, and two answers that are given back
    // to Windows, the second once it has been read.
    unsafe {
        let known = DeriveAppContainerSidFromAppContainerName(name.as_ptr(), &mut sid);
        if known < 0 {
            return Err(io::Error::from_raw_os_error(known & 0xffff).into());
        }
        let done = yes(ConvertSidToStringSidW(sid, &mut text));
        FreeSid(sid);
        done?;
        let length = (0..).take_while(|&at| *text.add(at) != 0).count();
        let who = String::from_utf16_lossy(std::slice::from_raw_parts(text, length));
        LocalFree(text.cast());
        Ok(who)
    }
}

/// Whether a container can be let into `path`, or is already.
pub fn could_let_in(path: &Path) -> bool {
    let Ok(real) = std::fs::canonicalize(path) else { return false };
    let any = sid_of(ANY_CONTAINER);
    let Ok(list) = List::of(&real) else { return false };
    any.is_ok_and(|any| list.lets(any, READ))
        // With no list it is on a drive that keeps none: see [`List::change`].
        || !list.entries.is_null()
            && std::fs::OpenOptions::new()
                .access_mode(READ_CONTROL | WRITE_DAC)
                .custom_flags(FILE_FLAG_BACKUP_SEMANTICS)
                .open(&real)
                .is_ok()
}

/// Whether any container may write to `path`, or could have before now: its
/// name stays on the list. See [`tidy`].
pub fn could_change(path: &Path) -> bool {
    let Ok(list) = std::fs::canonicalize(path).map_err(Error::from).and_then(|real| List::of(&real))
    else {
        return true;
    };
    // With no list there is nothing that says it could not.
    list.entries.is_null()
        || list.any(|entry, who| {
            // SAFETY: a SID, which is what `any` hands over.
            let by = unsafe { (*GetSidIdentifierAuthority(who)).Value };
            // What every name for a container or for what one is capable of
            // begins with.
            by == SECURITY_APP_PACKAGE_AUTHORITY.Value && entry.Mask & FILE_WRITE_DATA != 0
        })
}

/// Let `container` do what `access` says with `path` and everything in it.
fn let_in(path: &Path, container: PSID, access: u32) -> Result<()> {
    let real = std::fs::canonicalize(path).ctx(format!("looking for {}", path.display()))?;
    let list = List::of(&real)?;
    if access == READ && list.lets(sid_of(ANY_CONTAINER)?, READ) {
        return Ok(());
    }
    if !list.lets(container, access) {
        return list.change(&real, container, GRANT_ACCESS, access).ctx(format!(
            "Geode may not change who can open {}. If it is a Java, use the one that Geode \
             downloads",
            path.display()
        ));
    }
    // It was let in before. A file moved here since brought the list it had
    // where it came from, and is given this folder's.
    let mut folders = vec![real];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).into_iter().flatten().flatten() {
            let path = entry.path();
            // Never a link, which something inside may have made and could
            // lead anywhere.
            match entry.file_type() {
                Ok(kind) if kind.is_symlink() => continue,
                Ok(kind) if kind.is_dir() => folders.push(path.clone()),
                _ => {}
            }
            if let Ok(list) = List::of(&path) {
                if !list.lets(container, access) {
                    let _ = set(&path, list.entries);
                }
            }
        }
    }
    Ok(())
}

/// Take `access` off what `container` may do with `path` alone. What is made in
/// a folder from here on is still handed all of it.
///
/// An entry against the container would be no use, since Windows looks only for
/// one that lets a container in. And the entry goes on saying that it came from
/// the folder around it, which is no longer so. The next time Windows works out
/// what is handed down, for [`tidy`] or for [`let_in`], it is as it was.
fn keep_from(path: &Path, container: PSID, access: u32) -> Result<()> {
    let list = List::of(path)?;
    let why = || format!("Geode may not change who can write to {}", path.display());
    // SAFETY: the entries came from Windows, which wrote each one to be as long
    // as it says. `new` has room for every one of them twice.
    unsafe {
        let Some(old) = list.entries.as_ref() else { return Ok(()) };
        let mut new = vec![0u32; old.AclSize as usize / 2];
        let (entries, size) = (new.as_mut_ptr().cast(), size_of_val(&new[..]) as u32);
        yes(InitializeAcl(entries, size, ACL_REVISION))?;
        for nth in 0..old.AceCount {
            let mut entry = null_mut();
            yes(GetAce(list.entries, nth.into(), &mut entry))?;
            let add = || {
                let len = (*entry.cast::<ACE_HEADER>()).AceSize;
                yes(AddAce(entries, ACL_REVISION, u32::MAX, entry, len.into()))
            };
            let ace: *mut ACCESS_ALLOWED_ACE = entry.cast();
            let flags = u32::from((*ace).Header.AceFlags);
            let sid = (&raw const (*ace).SidStart).cast_mut().cast();
            // Zero is the kind that allows something.
            if (*ace).Header.AceType == 0
                && flags & INHERIT_ONLY_ACE == 0
                && EqualSid(sid, container) != 0
            {
                let down = CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE;
                if flags & down != 0 {
                    (*ace).Header.AceFlags = (flags | INHERIT_ONLY_ACE) as u8;
                    add()?;
                }
                (*ace).Header.AceFlags = (flags & !down) as u8;
                (*ace).Mask &= !access;
            }
            add()?;
        }
        // As it is, with nothing handed down to it first: that would be all of
        // what was just taken off.
        let (mut control, mut revision) = (0, 0);
        yes(GetSecurityDescriptorControl(list.whole, &mut control, &mut revision))?;
        let mut whole: SECURITY_DESCRIPTOR = zeroed();
        let at: PSECURITY_DESCRIPTOR = (&raw mut whole).cast();
        yes(InitializeSecurityDescriptor(at, 1))?;
        yes(SetSecurityDescriptorDacl(at, 1, entries, 0))?;
        let stays = SE_DACL_PROTECTED | SE_DACL_AUTO_INHERITED;
        let asked = SE_DACL_AUTO_INHERIT_REQ;
        yes(SetSecurityDescriptorControl(at, stays | asked, control & stays | asked))?;
        yes(SetFileSecurityW(wide(path).as_ptr(), DACL_SECURITY_INFORMATION, at)).ctx(why())
    }
}

/// Who may do what with a file or folder.
struct List {
    entries: *mut ACL,
    /// What `entries` is a part of.
    whole: PSECURITY_DESCRIPTOR,
}

impl Drop for List {
    fn drop(&mut self) {
        // SAFETY: from the call in `of`, which says to free it like this.
        unsafe { LocalFree(self.whole) };
    }
}

impl List {
    fn of(path: &Path) -> Result<Self> {
        let name = wide(path);
        let mut list = Self { entries: null_mut(), whole: null_mut() };
        // SAFETY: a string that ends in a NUL, and two places for an answer.
        done(unsafe {
            GetNamedSecurityInfoW(
                name.as_ptr(),
                SE_FILE_OBJECT,
                DACL_SECURITY_INFORMATION,
                null_mut(),
                null_mut(),
                &mut list.entries,
                null_mut(),
                &mut list.whole,
            )
        })
        .ctx(format!("reading who may open {}", path.display()))?;
        Ok(list)
    }

    /// Whether it lets `who` do all of `access`.
    fn lets(&self, who: PSID, access: u32) -> bool {
        self.any(|entry, whose| {
            // SAFETY: two SIDs.
            entry.Mask & access == access && unsafe { EqualSid(whose, who) } != 0
        })
    }

    /// Whether `fits` says so of any entry that lets somebody do something
    /// here, and of who that is.
    fn any(&self, fits: impl Fn(&ACCESS_ALLOWED_ACE, PSID) -> bool) -> bool {
        // SAFETY: `entries` is null or came from Windows, which wrote each one
        // to be as long as its kind is.
        unsafe {
            (0..self.entries.as_ref().map_or(0, |list| list.AceCount)).any(|nth| {
                let mut entry = null_mut();
                if GetAce(self.entries, nth.into(), &mut entry) == 0 {
                    return false;
                }
                let entry: *const ACCESS_ALLOWED_ACE = entry.cast();
                // Zero is the kind that allows something.
                (*entry).Header.AceType == 0
                    && u32::from((*entry).Header.AceFlags) & INHERIT_ONLY_ACE == 0
                    && fits(&*entry, (&raw const (*entry).SidStart).cast_mut().cast())
            })
        }
    }

    /// The same with `who` added or taken off, put on `path` and all that is
    /// in it.
    fn change(&self, path: &Path, who: PSID, how: ACCESS_MODE, access: u32) -> Result<()> {
        // No list is everybody being let in, as on a USB stick, and one with a
        // single name on it would shut out everybody else.
        if self.entries.is_null() {
            return Err(Error::msg("the drive it is on does not keep who may open what"));
        }
        let handed_down = match path.is_dir() {
            true => CONTAINER_INHERIT_ACE | OBJECT_INHERIT_ACE,
            false => NO_INHERITANCE,
        };
        set(path, self.with(who, how, access, handed_down)?)
    }

    /// The same with `who` added or taken off.
    fn with(
        &self,
        who: PSID,
        how: ACCESS_MODE,
        access: u32,
        handed_down: ACE_FLAGS,
    ) -> Result<*mut ACL> {
        let entry = EXPLICIT_ACCESS_W {
            grfAccessPermissions: access,
            grfAccessMode: how,
            grfInheritance: handed_down,
            Trustee: TRUSTEE_W {
                pMultipleTrustee: null_mut(),
                MultipleTrusteeOperation: NO_MULTIPLE_TRUSTEE,
                TrusteeForm: TRUSTEE_IS_SID,
                TrusteeType: TRUSTEE_IS_UNKNOWN,
                ptstrName: who.cast(),
            },
        };
        let mut changed = null_mut();
        // SAFETY: one entry, whose name is a SID as it says.
        done(unsafe { SetEntriesInAclW(1, &entry, self.entries, &mut changed) })?;
        Ok(changed)
    }
}

/// Put `list` on `path`. Windows adds what the folder around it hands down,
/// and hands down in turn to everything inside.
fn set(path: &Path, list: *const ACL) -> Result<()> {
    let name = wide(path);
    // SAFETY: a string that ends in a NUL, and a list from Windows.
    done(unsafe {
        SetNamedSecurityInfoW(
            name.as_ptr(),
            SE_FILE_OBJECT,
            DACL_SECURITY_INFORMATION,
            null_mut(),
            null_mut(),
            list,
            null(),
        )
    })
}

/// Where every container there is, and what it was let read or kept from
/// changing, is written down for [`tidy`], which a helper that was killed never
/// got to.
const MADE: &str = r"Software\Geode\Sandboxes";

/// Write down that `name` is about to get other rights to these than what is
/// around them gives it, before it does.
fn remember<'a>(name: &str, paths: impl Iterator<Item = &'a PathBuf>) -> Result<()> {
    let mut text = OsString::from_wide(&remembered(name));
    for path in paths.filter_map(|path| std::fs::canonicalize(path).ok()) {
        text.push(path);
        // No path has one of these in it.
        text.push("|");
    }
    let text = wide(text);
    // SAFETY: strings that end in a NUL, and a length in bytes.
    done(unsafe {
        RegSetKeyValueW(
            HKEY_CURRENT_USER,
            wide(MADE).as_ptr(),
            wide(name).as_ptr(),
            REG_SZ,
            text.as_ptr().cast(),
            size_of_val(&text[..]) as u32,
        )
    })
    .ctx("writing down what the container was given")
}

/// What was written down for `name`, without the NUL at its end.
fn remembered(name: &str) -> Vec<u16> {
    let read = |text: *mut u16, mut size: u32| {
        // SAFETY: `size` is how much room there is at `text`, and is answered
        // with how much is wanted when that is null.
        let status = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                wide(MADE).as_ptr(),
                wide(name).as_ptr(),
                RRF_RT_REG_SZ,
                null_mut(),
                text.cast(),
                &mut size,
            )
        };
        if status == ERROR_SUCCESS { size } else { 0 }
    };
    let size = read(null_mut(), 0);
    let mut text = vec![0u16; size as usize / 2];
    read(text.as_mut_ptr(), size);
    text.into_iter().take_while(|&unit| unit != 0).collect()
}

/// Undo every container nothing is running in: the end of this one, and of any
/// whose helper was killed before it could.
///
/// What it was let write keeps its name on the list. That is the server's own
/// folder, and nobody else ever goes by that name; taking it off and putting
/// it on again would be a wait at every start of a server with a big world.
fn tidy() {
    let mut names = Vec::new();
    // SAFETY: `name` has room for the longest name there can be, and `len`
    // says so each time.
    unsafe {
        let mut key = null_mut();
        if RegOpenKeyExW(HKEY_CURRENT_USER, wide(MADE).as_ptr(), 0, KEY_READ, &mut key) != 0 {
            return;
        }
        let mut name = vec![0u16; 16384];
        let mut len = name.len() as u32;
        while RegEnumValueW(
            key,
            names.len() as u32,
            name.as_mut_ptr(),
            &mut len,
            null(),
            null_mut(),
            null_mut(),
            null_mut(),
        ) == ERROR_SUCCESS
        {
            names.push(String::from_utf16_lossy(&name[..len as usize]));
            len = name.len() as u32;
        }
        RegCloseKey(key);
    }
    for name in names.iter().filter(|name| !in_use(name)) {
        let given = remembered(name);
        let wide_name = wide(name);
        let mut container = null_mut();
        // SAFETY: strings that end in a NUL.
        unsafe {
            DeriveAppContainerSidFromAppContainerName(wide_name.as_ptr(), &mut container);
            for path in given.split(|&unit| unit == u16::from(b'|')).filter(|path| !path.is_empty()) {
                let path = PathBuf::from(OsString::from_wide(path));
                if let Ok(list) = List::of(&path) {
                    let _ = list.change(&path, container, REVOKE_ACCESS, 0);
                }
            }
            DeleteAppContainerProfile(wide_name.as_ptr());
            RegDeleteKeyValueW(HKEY_CURRENT_USER, wide(MADE).as_ptr(), wide_name.as_ptr());
        }
    }
}

/// Something that exists for as long as this process holds it, for others to
/// see that `name` is in use. Nothing inside a container can make one: names
/// there are its own.
fn event(name: &str) -> Result<OwnedHandle> {
    // SAFETY: a string that ends in a NUL, and a handle nothing else owns.
    unsafe {
        let event = CreateEventW(null(), 1, 0, wide(name).as_ptr());
        yes(!event.is_null() as i32)?;
        Ok(OwnedHandle::from_raw_handle(event))
    }
}

fn in_use(name: &str) -> bool {
    // SAFETY: as above.
    unsafe {
        let event = OpenEventW(SYNCHRONIZATION_SYNCHRONIZE, 0, wide(name).as_ptr());
        if !event.is_null() {
            CloseHandle(event);
        }
        !event.is_null()
    }
}

/// Changing who may open a folder is reading a list and writing it back, so
/// two servers starting with one Java have to take turns.
fn turn() -> Result<Turn> {
    // SAFETY: a string that ends in a NUL, and a handle nothing else owns.
    unsafe {
        let mutex = CreateMutexW(null(), 0, wide("geode.sandbox").as_ptr());
        yes(!mutex.is_null() as i32)?;
        let turn = Turn(OwnedHandle::from_raw_handle(mutex));
        WaitForSingleObject(mutex, INFINITE);
        Ok(turn)
    }
}

struct Turn(OwnedHandle);

impl Drop for Turn {
    fn drop(&mut self) {
        // SAFETY: taken in `turn`, by this thread.
        unsafe { ReleaseMutex(self.0.as_raw_handle()) };
    }
}

fn sid_of(text: &str) -> Result<PSID> {
    let mut sid = null_mut();
    // SAFETY: a string that ends in a NUL.
    yes(unsafe { ConvertStringSidToSidW(wide(text).as_ptr(), &mut sid) })?;
    Ok(sid)
}

fn wide(text: impl AsRef<OsStr>) -> Vec<u16> {
    text.as_ref().encode_wide().chain([0]).collect()
}

/// For the calls that answer with nothing when they fail and leave the reason
/// to be asked for.
fn yes(answer: i32) -> Result<()> {
    if answer == 0 {
        return Err(io::Error::last_os_error().into());
    }
    Ok(())
}

/// For the calls that answer with the reason.
fn done(status: WIN32_ERROR) -> Result<()> {
    if status != ERROR_SUCCESS {
        return Err(io::Error::from_raw_os_error(status as i32).into());
    }
    Ok(())
}
