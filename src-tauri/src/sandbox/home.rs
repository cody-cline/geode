//! Keeping a server away from the other devices in the house.
//!
//! Whoever breaks into a server could go on from there to the router, the
//! network drive and every other computer at home. The network itself cannot
//! be taken away: players come in over it, some of them from the same house.
//!
//! So one thing is different. Linux hands every connection the server wants to
//! open to Geode, which opens it or refuses. What comes in, and all that goes
//! through a connection once there is one, never passes here and is no slower.
//! What the admin allowed is asked about each time, so a yes counts at once and
//! not from the next start.
//!
//! It is for TCP. A packet sent over UDP to a device at home looks the same as
//! an answer to somebody playing there, so those are let through.

use std::collections::HashSet;
use std::io::{Error, Result};
use std::net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr, UdpSocket};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
use std::sync::{Arc, Mutex, OnceLock};

use tokio::process::{Child, Command};

/// How many connections one server can be waiting for at once. Each is a thread
/// in Geode.
const AT_ONCE: usize = 256;

/// How many refusals are told of. A program looking for devices tries them all.
const TOLD_OF: usize = 10;

/// What the thread is called that hears what one server asks.
const LISTENING: &str = "home-network";

/// The longest address there is, which is a unix socket's.
const LONGEST: usize = 128;

/// Whether this computer can do it. Linux before 5.6 cannot, and neither can
/// one set up so that no program may look into another.
pub fn possible() -> bool {
    static POSSIBLE: OnceLock<bool> = OnceLock::new();
    *POSSIBLE.get_or_init(|| {
        let looking = std::fs::read_to_string("/proc/sys/kernel/yama/ptrace_scope");
        // SAFETY: these are the numbers of no process and no file, so it is an
        // error either way, and which one says whether Linux knows the call.
        let known = owned(unsafe { libc::syscall(libc::SYS_pidfd_getfd, -1, -1, 0) })
            .is_err_and(|e| e.raw_os_error() != Some(libc::ENOSYS));
        known
            && !looking.is_ok_and(|scope| scope.trim() == "3")
            && std::thread::spawn(hand_over).join().is_ok_and(|asks| asks.is_ok())
    })
}

/// Start `command` with no way to open a connection to another device at home
/// but the `allowed` ones, and `say` where to, each time it tries a new one.
pub fn spawn(
    command: &mut Command,
    allowed: impl Fn(SocketAddr) -> bool + Send + Sync + 'static,
    say: impl Fn(SocketAddr) + Send + Sync + 'static,
) -> Result<Child> {
    let runtime = tokio::runtime::Handle::current();
    // The rule is for one thread and whatever it starts, for good. So that is
    // a thread of its own, which starts the server and is over.
    let started = std::thread::scope(|scope| {
        let start = || {
            let _runtime = runtime.enter();
            let asks = hand_over()?;
            Ok::<_, Error>((command.spawn()?, asks))
        };
        scope.spawn(start).join()
    });
    let (child, asks) = started.map_err(|_| Error::other("it could not be started"))??;
    let listening = std::thread::Builder::new().name(LISTENING.into());
    listening.spawn(move || answer(Arc::new(asks), Arc::new(allowed), Arc::new(say)))?;
    Ok(child)
}

/// Have Linux ask before this thread, or anything it starts, opens a
/// connection. What it gives is where the asking is done.
fn hand_over() -> Result<OwnedFd> {
    const LOAD: u32 = libc::BPF_LD | libc::BPF_W | libc::BPF_ABS;
    const IS: u32 = libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K;
    const HAS: u32 = libc::BPF_JMP | libc::BPF_JSET | libc::BPF_K;
    const ANSWER: u32 = libc::BPF_RET | libc::BPF_K;
    let mut rules = vec![
        (LOAD, 0, 0, 0),
        (IS, 0, 1, libc::SYS_connect as u32),
        (ANSWER, 0, 0, libc::SECCOMP_RET_USER_NOTIF),
    ];
    // Sending can open a connection too, when the flag for it is given. Then it
    // is told that this is not known here, and does it the other way. Flags are
    // the fourth thing each is given, or the third.
    for (call, flags) in [
        (libc::SYS_sendto, 40),
        (libc::SYS_sendmsg, 32),
        (libc::SYS_sendmmsg, 40),
    ] {
        rules.extend([
            (IS, 0, 4, call as u32),
            (LOAD, 0, 0, flags),
            (HAS, 0, 1, libc::MSG_FASTOPEN as u32),
            (ANSWER, 0, 0, libc::SECCOMP_RET_ERRNO | libc::EOPNOTSUPP as u32),
            (ANSWER, 0, 0, libc::SECCOMP_RET_ALLOW),
        ]);
    }
    rules.push((ANSWER, 0, 0, libc::SECCOMP_RET_ALLOW));
    let mut rules: Vec<_> = rules
        .into_iter()
        .map(|(code, jt, jf, k)| libc::sock_filter { code: code as u16, jt, jf, k })
        .collect();
    let program = libc::sock_fprog { len: rules.len() as u16, filter: rules.as_mut_ptr() };
    // SAFETY: plain system calls, and the rules outlive them.
    unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            return Err(Error::last_os_error());
        }
        owned(libc::syscall(
            libc::SYS_seccomp,
            libc::SECCOMP_SET_MODE_FILTER,
            libc::SECCOMP_FILTER_FLAG_NEW_LISTENER,
            &program,
        ))
    }
}

/// Answer everything asked, until there is nobody left to ask.
fn answer(
    asks: Arc<OwnedFd>,
    allowed: Arc<impl Fn(SocketAddr) -> bool + Send + Sync + 'static>,
    say: Arc<impl Fn(SocketAddr) + Send + Sync + 'static>,
) {
    let told = Arc::new(Mutex::new(HashSet::new()));
    loop {
        let mut ready = libc::pollfd { fd: asks.as_raw_fd(), events: libc::POLLIN, revents: 0 };
        // SAFETY: one of them, which outlives the call.
        if unsafe { libc::poll(&mut ready, 1, -1) } < 0 {
            continue;
        }
        if ready.revents & libc::POLLIN == 0 {
            return;
        }
        // SAFETY: numbers, which can all be zero, and Linux wants them so.
        let mut ask: libc::seccomp_notif = unsafe { std::mem::zeroed() };
        // SAFETY: filled in by the call, which is over before it is read.
        if unsafe { libc::ioctl(asks.as_raw_fd(), libc::SECCOMP_IOCTL_NOTIF_RECV, &mut ask) } != 0 {
            // Whoever asked is gone.
            continue;
        }
        let (at, allowed, say, told) = (asks.clone(), allowed.clone(), say.clone(), told.clone());
        let open = move || {
            let opened = open(&at, &ask, &*allowed, |to| {
                let mut told = told.lock().unwrap();
                if told.len() < TOLD_OF && told.insert(to) {
                    say(to);
                }
            });
            reply(&at, ask.id, opened);
        };
        // Each on a thread, because it can take minutes until one is open.
        if Arc::strong_count(&asks) > AT_ONCE || std::thread::Builder::new().spawn(open).is_err() {
            reply(&asks, ask.id, Err(Error::from_raw_os_error(libc::EAGAIN)));
        }
    }
}

fn reply(asks: &OwnedFd, id: u64, opened: Result<()>) {
    let error = opened.err().map_or(0, |e| -e.raw_os_error().unwrap_or(libc::EACCES));
    let reply = libc::seccomp_notif_resp { id, val: 0, error, flags: 0 };
    // SAFETY: only read by the call. It fails when nobody is waiting any more.
    unsafe { libc::ioctl(asks.as_raw_fd(), libc::SECCOMP_IOCTL_NOTIF_SEND, &reply) };
}

/// Open the connection `ask` is about, or refuse to and `say` where it leads
/// when that is at home and not `allowed`.
///
/// Opened from here and never by letting the call go on: Linux would read the
/// address again, and by then another thread of the server can have changed it.
fn open(
    asks: &OwnedFd,
    ask: &libc::seccomp_notif,
    allowed: &impl Fn(SocketAddr) -> bool,
    say: impl Fn(SocketAddr),
) -> Result<()> {
    let refused = |error| Err(Error::from_raw_os_error(error));
    let status = std::fs::read_to_string(format!("/proc/{}/status", ask.pid))?;
    let process = status.lines().find_map(|line| line.strip_prefix("Tgid:"));
    let process: libc::pid_t = process.and_then(|id| id.trim().parse().ok()).unwrap_or(-1);
    let [socket, address, length, ..] = ask.data.args;
    // SAFETY: two numbers, and what either call gives is nobody else's.
    let process = owned(unsafe { libc::syscall(libc::SYS_pidfd_open, process, 0) })?;
    // The server's own socket under a second number, so what is done to this
    // one is done to that.
    let socket = owned(unsafe {
        libc::syscall(libc::SYS_pidfd_getfd, process.as_raw_fd(), socket as libc::c_int, 0)
    })?;
    let mut to = [0u8; LONGEST];
    let length = length as u32 as usize;
    if length > LONGEST {
        return refused(libc::EINVAL);
    }
    let here = libc::iovec { iov_base: to.as_mut_ptr().cast(), iov_len: length };
    let there = libc::iovec { iov_base: address as *mut libc::c_void, iov_len: length };
    // SAFETY: writes no more than `length` into `to`, which has room for it.
    let read = unsafe { libc::process_vm_readv(ask.pid as i32, &here, 1, &there, 1, 0) };
    if read != length as isize {
        return refused(libc::EFAULT);
    }
    // Everything above went by the number of a process, and one that is over
    // gives its number to another.
    // SAFETY: only reads the number.
    if unsafe { libc::ioctl(asks.as_raw_fd(), libc::SECCOMP_IOCTL_NOTIF_ID_VALID, &ask.id) } != 0 {
        return Err(Error::last_os_error());
    }
    let port = u16::from_be_bytes([to[2], to[3]]);
    let ip: Option<IpAddr> = match i32::from(u16::from_ne_bytes([to[0], to[1]])) {
        libc::AF_INET => Some(<[u8; 4]>::try_from(&to[4..8]).unwrap().into()),
        libc::AF_INET6 => Some(<[u8; 16]>::try_from(&to[8..24]).unwrap().into()),
        // Which is how a socket is told to forget the last one.
        libc::AF_UNSPEC => None,
        // A unix socket's is a path, and it would be looked up out here.
        _ => return refused(libc::EACCES),
    };
    // Names are looked up at the router, and a long answer comes over TCP.
    if let Some(ip) = ip.filter(|ip| port != 53 && is_tcp(&socket) && at_home(*ip)) {
        let to = SocketAddr::new(ip.to_canonical(), port);
        if !allowed(to) {
            say(to);
            return refused(libc::EHOSTUNREACH);
        }
    }
    // SAFETY: only reads the address, of which there is as much as it is told.
    match unsafe { libc::connect(socket.as_raw_fd(), to.as_ptr().cast(), length as u32) } {
        0 => Ok(()),
        _ => Err(Error::last_os_error()),
    }
}

/// Anything that is not single packets counts, if there is anything else.
fn is_tcp(socket: &OwnedFd) -> bool {
    let (mut kind, mut size) = (0, std::mem::size_of::<libc::c_int>() as u32);
    // SAFETY: writes one number, of the size it is told.
    unsafe {
        let kind = (&raw mut kind).cast();
        libc::getsockopt(socket.as_raw_fd(), libc::SOL_SOCKET, libc::SO_TYPE, kind, &mut size);
    }
    kind != libc::SOCK_DGRAM
}

/// Whether this is the address of another device on the same network, going by
/// the ranges that are kept for that.
fn at_home(to: IpAddr) -> bool {
    let to = to.to_canonical();
    // The second is another way to say the first.
    if to.is_loopback() || to.is_unspecified() {
        return false;
    }
    // Which of its own addresses this computer would use. Nothing is sent.
    let from = |any: IpAddr| {
        let socket = UdpSocket::bind((any, 0)).ok()?;
        socket.connect((to, 9)).ok()?;
        Some(socket.local_addr().ok()?.ip())
    };
    match to {
        IpAddr::V4(ip) => {
            // The last is what Tailscale gives out.
            (ip.is_private() || ip.is_link_local() || matches!(ip.octets(), [100, 64..=127, ..]))
                && from(Ipv4Addr::UNSPECIFIED.into()) != Some(to)
        }
        // There every device can have an address the whole internet knows, and
        // the first half is the same for all that are in one house.
        IpAddr::V6(ip) => match from(Ipv6Addr::UNSPECIFIED.into()) {
            Some(IpAddr::V6(own)) if own == ip => false,
            Some(IpAddr::V6(own)) if own.segments()[..4] == ip.segments()[..4] => true,
            // What is only ever used at home, and what every device gives itself.
            _ => matches!(ip.segments()[0], 0xfc00..=0xfdff | 0xfe80..=0xfebf),
        },
    }
}

/// What a system call gave, when that is a file or an error.
fn owned(given: libc::c_long) -> Result<OwnedFd> {
    if given < 0 {
        return Err(Error::last_os_error());
    }
    // SAFETY: every call this is asked about gives a file nobody else has.
    Ok(unsafe { OwnedFd::from_raw_fd(given as libc::c_int) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sandbox::{command, unavailable, Reach};
    use std::path::Path;

    /// What python says to `script`, from a sandbox that is kept from home but
    /// for port 90, and what was told of. `None` where this computer cannot do
    /// it. CI must.
    async fn inside(script: &str) -> Option<(String, Vec<SocketAddr>)> {
        let python = Path::new("/usr/bin/python3");
        if unavailable().await.is_some() || !possible() || !python.exists() {
            assert!(std::env::var_os("CI").is_none(), "nothing was tested");
            return None;
        }
        let told = Arc::new(Mutex::new(Vec::new()));
        let kept = told.clone();
        let mut command = command(python, &Reach::default().outlives_geode());
        command.args(["-c", script]).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::piped());
        let child = spawn(&mut command, |to| to.port() == 90, move |to| kept.lock().unwrap().push(to)).unwrap();
        let out = child.wait_with_output().await.unwrap();
        let said = String::from_utf8_lossy(&[out.stdout, out.stderr].concat()).into_owned();
        let told = told.lock().unwrap().clone();
        Some((said, told))
    }

    #[test]
    fn what_is_at_home_is_told_from_the_internet() {
        for (address, home) in [
            ("192.168.255.254", true),
            ("10.255.255.254", true),
            ("172.31.255.254", true),
            ("169.254.169.254", true),
            ("100.127.255.254", true),
            ("::ffff:192.168.255.254", true),
            ("fd12:3456::1", true),
            ("fe80::1", true),
            ("127.0.0.1", false),
            ("0.0.0.0", false),
            ("::1", false),
            ("::", false),
            ("1.1.1.1", false),
            ("172.32.0.1", false),
            ("100.128.0.1", false),
            ("2606:4700:4700::1111", false),
            ("::ffff:1.1.1.1", false),
        ] {
            assert_eq!(at_home(address.parse().unwrap()), home, "{address}");
        }
        // This computer's own address there, when it has one, is itself.
        let own = UdpSocket::bind("0.0.0.0:0").unwrap();
        if own.connect("10.255.255.254:9").is_ok() {
            assert!(!at_home(own.local_addr().unwrap().ip()));
        }
    }

    /// Nothing is ever sent to the addresses in here that are at home: whether
    /// they would answer is not what is asked. The one that is allowed is tried
    /// from an address nothing can leave by, so it is Linux that says no.
    #[tokio::test]
    async fn a_server_connects_to_this_computer_and_not_to_the_house() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let script = format!(
            "import socket as s, threading, time\n\
             def to(*a, kind=s.SOCK_STREAM, family=s.AF_INET, wait=None):\n\
             \x20   with s.socket(family, kind) as c:\n\
             \x20       c.settimeout(wait)\n\
             \x20       try: c.connect(a); return 'in'\n\
             \x20       except OSError as e: return e.strerror\n\
             print(to('127.0.0.1', {port}), to('127.0.0.1', {port}, wait=5), sep='|')\n\
             print(to('::ffff:127.0.0.1', {port}, family=s.AF_INET6), to('127.0.0.1', 1), sep='|')\n\
             print(to('10.255.255.254', 80), to('10.255.255.254', 80, wait=5), sep='|')\n\
             print(to('::ffff:10.255.255.254', 81, family=s.AF_INET6))\n\
             print(to('10.255.255.254', 82, kind=s.SOCK_DGRAM))\n\
             c = s.socket(); c.bind(('127.0.0.1', 0))\n\
             try: c.connect(('10.255.255.254', 90))\n\
             except OSError as e: print(e.strerror)\n\
             c = s.socket()\n\
             try: c.sendto(b'x', s.MSG_FASTOPEN, ('10.255.255.254', 83))\n\
             except OSError as e: print(e.strerror)\n\
             u = s.socket(s.AF_UNIX)\n\
             try: u.connect('/run/user/1000/bus')\n\
             except OSError as e: print(e.strerror)\n\
             l = s.create_server(('127.0.0.1', 0)); got = []\n\
             t = threading.Thread(target=lambda: got.append(l.accept()[0].recv(9))); t.start()\n\
             c = s.create_connection(l.getsockname()); c.sendall(b'heard'); t.join(); print(got[0].decode())"
        );
        let Some((said, told)) = inside(&script).await else {
            return;
        };
        let no = std::io::Error::from_raw_os_error(libc::EHOSTUNREACH).to_string();
        let no = no.split(" (os").next().unwrap();
        assert_eq!(
            said,
            format!(
                "in|in\nin|Connection refused\n{no}|{no}\n{no}\nin\nInvalid argument\n\
                 Operation not supported\n\
                 Permission denied\nheard\n"
            )
        );
        // Each once, however often it is tried.
        assert_eq!(told, ["10.255.255.254:80".parse().unwrap(), "10.255.255.254:81".parse().unwrap()]);
    }

    /// Many at once, each of which waits for an answer on its own.
    #[tokio::test]
    async fn a_server_with_many_players_joining_opens_every_connection() {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        std::thread::spawn(move || listener.incoming().for_each(drop));
        let script = format!(
            "import socket\n\
             from concurrent.futures import ThreadPoolExecutor as P\n\
             def one(_): socket.create_connection(('127.0.0.1', {port})).close(); return 1\n\
             with P(100) as p: print(sum(p.map(one, range(2000))))"
        );
        if let Some((said, told)) = inside(&script).await {
            assert_eq!((said.as_str(), told.len()), ("2000\n", 0));
        }
    }

    /// Everything else a program does goes on as it was, and Geode does not go
    /// on listening for one that is over.
    #[tokio::test]
    async fn nothing_is_left_when_the_server_is_over() {
        if !possible() {
            return;
        }
        for _ in 0..20 {
            assert!(inside("print('x')").await.is_none_or(|(said, _)| said == "x\n"));
        }
        // The other tests in here start some too, and are over soon.
        let listening = || {
            let all = std::fs::read_dir("/proc/self/task").unwrap().flatten();
            all.filter(|one| {
                std::fs::read_to_string(one.path().join("comm"))
                    .is_ok_and(|name| name.trim() == LISTENING)
            })
            .count()
        };
        for _ in 0..200 {
            if listening() == 0 {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(100)).await;
        }
        panic!("{} are still listening", listening());
    }
}
