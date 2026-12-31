use std::collections::BTreeSet;
use std::os::fd::{AsRawFd, FromRawFd};
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use tokio::process::Command;

use super::{joined, Reach};

/// The parts of `/etc` a program needs to find libraries, names, time
/// zones, fonts and certificates. Not the whole of it, which on some
/// machines holds things their owner forgot to close.
const ETC: [&str; 16] = [
    "alternatives",
    "ca-certificates",
    "crypto-policies",
    "fonts",
    "group",
    "gai.conf",
    "host.conf",
    "hosts",
    "ld.so.cache",
    "ld.so.conf",
    "ld.so.conf.d",
    "localtime",
    "nsswitch.conf",
    "passwd",
    "pki",
    "ssl",
];

/// What this bubblewrap has to be told, once it is known to work.
static WORKS: OnceLock<&[&str]> = OnceLock::new();

pub async fn unavailable() -> Option<&'static str> {
    if WORKS.get().is_some() {
        return None;
    }
    // Without the first, what is inside can make a sandbox of its own, and
    // be root in that: the way in to most holes found in Linux itself.
    // Bubblewrap before 0.8 does not know it.
    for flags in [&["--disable-userns"][..], &[]] {
        let mut trial = build(Path::new("/usr/bin/env"), &Reach::default(), flags);
        trial
            .arg("true")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        match trial.status().await {
            Ok(status) if status.success() => {
                let _ = WORKS.set(flags);
                return None;
            }
            Ok(_) => {}
            Err(_) if in_a_container() => break,
            Err(_) => {
                return Some(
                    "The program that makes sandboxes is missing. Install the package called \
                     bubblewrap.",
                )
            }
        }
    }
    Some(if in_a_container() {
        "Geode is running in a container that does not let it make one. The container still \
         keeps its servers away from the files on this computer, but not from each other or from \
         other devices at home. The docker-compose.yml that comes with Geode has the lines that \
         allow it, under security_opt."
    } else if std::fs::read_to_string("/proc/sys/kernel/apparmor_restrict_unprivileged_userns")
        .is_ok_and(|on| on.trim() == "1")
    {
        // Ubuntu, which has the rule that allows this and does not put it in
        // place itself before 25.04.
        "Ubuntu does not let programs make one until you allow it. Run this in a terminal and \
         start the server again: sudo apt install apparmor-profiles && sudo install -m 644 \
         /usr/share/apparmor/extra-profiles/bwrap-userns-restrict /etc/apparmor.d/ && sudo \
         apparmor_parser -r /etc/apparmor.d/bwrap-userns-restrict"
    } else {
        "This system does not let programs make one. Allow unprivileged user namespaces for \
         bubblewrap (bwrap)."
    })
}

fn in_a_container() -> bool {
    ["/.dockerenv", "/run/.containerenv"].iter().any(|file| Path::new(file).exists())
}

pub fn command(program: &Path, reach: &Reach) -> Command {
    let flags = if reach.makes_its_own { None } else { WORKS.get().copied() };
    build(program, reach, flags.unwrap_or_default())
}

fn build(program: &Path, reach: &Reach, flags: &[&str]) -> Command {
    let mut command = Command::new("bwrap");
    command.args(flags).args([
        "--unshare-user",
        "--unshare-ipc",
        "--unshare-pid",
        "--unshare-uts",
        "--unshare-cgroup-try",
        "--cap-drop",
        "ALL",
        "--ro-bind",
        "/usr",
        "/usr",
    ]);
    // Debian keeps each Java's own settings in a folder named for it.
    let javas = std::fs::read_dir("/etc").into_iter().flatten().flatten();
    let javas = javas.map(|entry| entry.path()).filter(|path| {
        path.file_name().is_some_and(|name| name.to_string_lossy().starts_with("java"))
    });
    for path in ["/bin", "/sbin", "/lib", "/lib32", "/lib64"]
        .map(PathBuf::from)
        .into_iter()
        .chain(ETC.map(|name| Path::new("/etc").join(name)))
        .chain(javas)
    {
        // A link into `/usr` is made again as one: what `/etc/localtime`
        // is a link to is the time zone's name.
        match std::fs::read_link(&path) {
            Ok(to) if std::fs::canonicalize(&path).is_ok_and(|at| at.starts_with("/usr")) => {
                command.arg("--symlink").arg(to).arg(path)
            }
            _ => command.arg("--ro-bind-try").arg(&path).arg(&path),
        };
    }
    // Often a link into `/run`, which is not here, so what it leads to is
    // put in its place.
    if let Ok(names) = std::fs::canonicalize("/etc/resolv.conf") {
        command.arg("--ro-bind").arg(names).arg("/etc/resolv.conf");
    }
    command.args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
    // Or it could type into the terminal Geode was started from. A session
    // of its own takes that away, and Ctrl-C there with it.
    if reach.outlives_geode {
        command.args(["--dev-bind", "/dev/null", "/dev/tty"]);
    } else {
        command.args(["--new-session", "--die-with-parent"]);
    }
    // First inside, so that Linux ends whatever it leaves running along with
    // it. Not for Geode's own host, which would have to bury what its servers
    // leave behind.
    if !reach.makes_its_own {
        command.arg("--as-pid-1");
    }
    // The second is where Java looks before it will use huge pages.
    for path in ["/nix/store", "/sys/kernel/mm/transparent_hugepage"] {
        command.args(["--ro-bind-try", path, path]);
    }
    // What may be changed comes second, so a folder that may be is not
    // covered by one around it that may only be read.
    let read = reach.read.iter().map(|path| ("--ro-bind", path));
    for (how, path) in read.chain(reach.write.iter().map(|path| ("--bind", path))) {
        command.arg(how).arg(path).arg(path);
        // And under its real name, which is what a working folder goes by.
        // They differ wherever a link is on the way, like `/home` on
        // Fedora Silverblue.
        if let Some(real) = std::fs::canonicalize(path).ok().filter(|real| real != path) {
            command.arg(how).arg(&real).arg(&real);
        }
    }
    // What may not be changed of that goes over it, and is a mount of its own,
    // which nothing in here can move or take away. So is every folder on the
    // way to it. Under each name its folder has, or the other would be a way
    // around.
    for folder in &reach.write {
        let (around, fixed) = reach.fixed.within(folder);
        let real = std::fs::canonicalize(folder).unwrap_or_default();
        for (how, all) in [("--bind", around), ("--ro-bind", fixed)] {
            for rel in &all {
                for name in BTreeSet::from([folder, &real]) {
                    command.arg(how).arg(joined(&real, rel)).arg(joined(name, rel));
                }
            }
        }
    }
    command.args(&reach.options);
    // The rest is empty folders in memory. A file written to one would seem
    // to be saved and be gone when the program ends.
    command.args(["--remount-ro", "/"]);
    // SAFETY: nothing but system calls, which is all that is allowed
    // between the fork and the exec.
    unsafe { command.pre_exec(shut_behind) };
    let no_sockets = reach.no_sockets && !can_shut_out_sockets();
    let rules = refused_calls(!reach.makes_its_own, no_sockets);
    if let Ok(rules) = &rules {
        command.arg("--seccomp").arg(rules.as_raw_fd().to_string());
    }
    let hand_over = move || {
        // Not started at all, rather than started without them.
        let Ok(rules) = &rules else { return Err(std::io::ErrorKind::OutOfMemory.into()) };
        // SAFETY: two system calls on a file this closure owns.
        unsafe {
            libc::lseek(rules.as_raw_fd(), 0, libc::SEEK_SET);
            libc::fcntl(rules.as_raw_fd(), libc::F_SETFD, 0);
        }
        Ok(())
    };
    // SAFETY: as above.
    unsafe { command.pre_exec(hand_over) };
    if reach.outlives_geode {
        unsafe { command.pre_exec(wait_for_what_is_inside) };
    }
    command.arg("--").arg(program);
    command
}

/// The first process inside, looking down from the one Geode started: the one
/// that has a number of its own in there. Linux ends the others with it.
pub fn first_inside(mut pid: u32) -> Option<i32> {
    loop {
        let children = std::fs::read_to_string(format!("/proc/{pid}/task/{pid}/children")).ok()?;
        pid = children.split_whitespace().next()?.parse().ok()?;
        let status = std::fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
        let numbers = status.lines().find_map(|line| line.strip_prefix("NSpid:"))?;
        if numbers.split_whitespace().count() > 1 {
            return Some(pid as i32);
        }
    }
}

/// Whether Linux can keep a program from the unix sockets that are in no folder.
///
/// Hiding folders does not hide those. X11 listens on one, and whoever reaches
/// it can type into every window. Landlock can forbid them from Linux 6.12 on.
/// Before that a program that needs no unix sockets is refused all of them,
/// and for one that does they stay open.
fn can_shut_out_sockets() -> bool {
    // SAFETY: with no rules and this flag, it only answers which version it is.
    unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, 0, 0, 1) >= 6 }
}

/// Close the ways past bubblewrap that are not in the filesystem.
fn shut_behind() -> std::io::Result<()> {
    // SAFETY: plain system calls on numbers and one array that outlives
    // them.
    unsafe {
        // A file some library in Geode left open would still be open
        // inside.
        libc::syscall(libc::SYS_close_range, 3, u32::MAX, libc::CLOSE_RANGE_CLOEXEC);
        // See `can_shut_out_sockets`. The three are files, network and
        // scope, and the scope is `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET`.
        let rules: [u64; 3] = [0, 0, 1];
        let size = std::mem::size_of_val(&rules);
        let ruleset = libc::syscall(libc::SYS_landlock_create_ruleset, &rules, size, 0);
        if ruleset >= 0
            && (libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0
                || libc::syscall(libc::SYS_landlock_restrict_self, ruleset, 0) != 0)
        {
            return Err(std::io::Error::last_os_error());
        }
    }
    Ok(())
}

/// Hold back what asks a program to stop, so bubblewrap is still there while
/// what is inside is stopping. Java lets them through to itself again as it
/// starts.
fn wait_for_what_is_inside() -> std::io::Result<()> {
    // SAFETY: plain system calls on a set that outlives them.
    unsafe {
        let mut stops = std::mem::zeroed();
        libc::sigemptyset(&mut stops);
        for signal in [libc::SIGTERM, libc::SIGINT, libc::SIGHUP] {
            libc::sigaddset(&mut stops, signal);
        }
        libc::sigprocmask(libc::SIG_BLOCK, &stops, std::ptr::null_mut());
    }
    Ok(())
}

/// A rule for the kernel that what is inside makes no symbolic links with
/// `no_links`, and with `no_sockets` no unix sockets.
///
/// Geode reads and writes the same folders from outside, where a link to
/// somebody's keys leads to their keys. A program that cannot make one
/// cannot send Geode anywhere, and a link that is there was put there by a
/// person. `io_uring` goes too, because it can be asked for the same thing
/// without a system call to refuse.
fn refused_calls(no_links: bool, no_sockets: bool) -> std::io::Result<std::fs::File> {
    use std::io::Write;

    #[cfg(target_arch = "x86_64")]
    const ARCH_AND_CALLS: (u32, &[libc::c_long]) =
        (0xC000_003E, &[libc::SYS_symlink, libc::SYS_symlinkat, libc::SYS_io_uring_setup]);
    #[cfg(target_arch = "aarch64")]
    const ARCH_AND_CALLS: (u32, &[libc::c_long]) =
        (0xC000_00B7, &[libc::SYS_symlinkat, libc::SYS_io_uring_setup]);
    let (arch, calls) = ARCH_AND_CALLS;

    // Each is an instruction, how many to skip when it is true and when it
    // is false, and its number.
    const LOAD: u16 = (libc::BPF_LD | libc::BPF_W | libc::BPF_ABS) as u16;
    const IS: u16 = (libc::BPF_JMP | libc::BPF_JEQ | libc::BPF_K) as u16;
    const AT_LEAST: u16 = (libc::BPF_JMP | libc::BPF_JGE | libc::BPF_K) as u16;
    const ANSWER: u16 = (libc::BPF_RET | libc::BPF_K) as u16;
    let refuse = libc::SECCOMP_RET_ERRNO | libc::EPERM as u32;
    let mut rules: Vec<(u16, u8, u8, u32)> = vec![
        // The same calls have other numbers for a 32-bit program, and a
        // third set starts at the last number here. Nothing here is one.
        (LOAD, 0, 0, 4),
        (IS, 1, 0, arch),
        (ANSWER, 0, 0, refuse),
        (LOAD, 0, 0, 0),
        (AT_LEAST, 0, 1, 0x4000_0000),
        (ANSWER, 0, 0, refuse),
    ];
    // Keys the login session holds, for a disk or a network drive, are in no
    // folder either.
    let keys = [libc::SYS_add_key, libc::SYS_request_key, libc::SYS_keyctl];
    for call in calls.iter().filter(|_| no_links).chain(&keys) {
        rules.extend([(IS, 0, 1, *call as u32), (ANSWER, 0, 0, refuse)]);
    }
    if no_sockets {
        rules.extend([
            (IS, 0, 3, libc::SYS_socket as u32),
            // The first thing it was given, which is the kind of socket.
            (LOAD, 0, 0, 16),
            (IS, 0, 1, libc::AF_UNIX as u32),
            (ANSWER, 0, 0, refuse),
        ]);
    }
    rules.push((ANSWER, 0, 0, libc::SECCOMP_RET_ALLOW));

    // SAFETY: makes a file in memory, and nothing else owns what it gives.
    let mut file = unsafe {
        let fd = libc::memfd_create(c"geode-seccomp".as_ptr(), libc::MFD_CLOEXEC);
        if fd < 0 {
            return Err(std::io::Error::last_os_error());
        }
        std::fs::File::from_raw_fd(fd)
    };
    for (code, yes, no, k) in rules {
        file.write_all(&code.to_ne_bytes())?;
        file.write_all(&[yes, no])?;
        file.write_all(&k.to_ne_bytes())?;
    }
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::paths::Scratch;

    /// What a shell inside says to `script`, or `None` when this machine
    /// cannot sandbox. CI must be able to, or these would pass by not running.
    async fn inside(reach: &Reach, script: &str) -> Option<(bool, String)> {
        if let Some(why) = unavailable().await {
            assert!(std::env::var_os("CI").is_none(), "nothing was tested: {why}");
            return None;
        }
        let out = command(Path::new("/bin/sh"), reach)
            .args(["-c", script])
            .output()
            .await
            .unwrap();
        let said = [out.stdout, out.stderr].concat();
        Some((out.status.success(), String::from_utf8_lossy(&said).into_owned()))
    }

    #[tokio::test]
    async fn a_program_inside_reaches_what_it_was_given_and_nothing_else() {
        let scratch = Scratch::new("sandbox-reach");
        let root = &scratch.paths.root;
        for dir in ["own", "shared", "secret"] {
            std::fs::create_dir_all(root.join(dir)).unwrap();
            std::fs::write(root.join(dir).join("file"), dir).unwrap();
        }
        let reach = Reach::default().write(root.join("own")).read(root.join("shared"));
        let at = root.display();

        for reach in [reach.clone(), reach.outlives_geode()] {
            let Some((ok, said)) =
                inside(&reach, &format!("cat {at}/own/file {at}/shared/file")).await
            else {
                return;
            };
            assert!(ok && said == "ownshared", "{said}");

            for (script, why) in [
                (format!("cat {at}/secret/file"), "it read what it was not given"),
                (format!("ls {at}/secret"), "it saw that a folder it was not given is there"),
                (format!("echo x > {at}/shared/file"), "it changed what it may only read"),
                ("echo x > /usr/x".into(), "it changed the system"),
                (format!("ls {}", env!("CARGO_MANIFEST_DIR")), "it saw the home folder"),
                ("cat /etc/machine-id".into(), "it read the rest of /etc"),
                (format!("ls /proc/{}", std::process::id()), "it saw another program running"),
                ("test -t 0 < /dev/tty".into(), "it has the terminal"),
            ] {
                let (ok, said) = inside(&reach, &script).await.unwrap();
                assert!(!ok, "{why}: {said}");
            }

            let (ok, said) = inside(&reach, &format!("printf own > {at}/own/new")).await.unwrap();
            assert!(ok, "{said}");
            assert_eq!(std::fs::read_to_string(root.join("own/new")).unwrap(), "own");
        }
    }

    /// Geode goes through the same folder from outside, where a link left in it
    /// would lead somewhere.
    #[tokio::test]
    async fn a_program_inside_makes_no_links() {
        let scratch = Scratch::new("sandbox-links");
        let at = scratch.paths.root.display();
        std::fs::create_dir_all(&scratch.paths.root).unwrap();
        let reach = Reach::default().write(&scratch.paths.root);
        let Some((ok, said)) = inside(&reach, &format!("ln -s /etc/passwd {at}/link")).await else {
            return;
        };
        assert!(!ok, "{said}");
        assert!(std::fs::symlink_metadata(scratch.paths.root.join("link")).is_err());
        // Anything else that makes a file is left alone.
        let (ok, said) = inside(&reach, &format!("cd {at} && touch a && ln a b && mv b c")).await.unwrap();
        assert!(ok, "{said}");
    }

    /// A file saved where nothing keeps it is one somebody loses.
    #[tokio::test]
    async fn a_program_inside_is_told_when_it_cannot_save() {
        if let Some((ok, said)) = inside(&Reach::default(), "mkdir /pictures").await {
            assert!(!ok, "{said}");
        }
    }

    #[tokio::test]
    async fn names_can_still_be_looked_up_inside() {
        if let Some((ok, said)) = inside(&Reach::default(), "grep -q nameserver /etc/resolv.conf").await {
            assert!(ok, "a server with no DNS cannot check who is joining: {said}");
        }
    }

    /// On a computer whose `/home` is a link, the working folder goes by a name
    /// that is not the one that was given, and a server that starts in `/`
    /// instead finds none of its files.
    #[tokio::test]
    async fn a_folder_given_through_a_link_is_there_by_both_its_names() {
        let scratch = Scratch::new("sandbox-link");
        let (real, link) = (scratch.paths.root.join("real"), scratch.paths.root.join("link"));
        std::fs::create_dir_all(real.join("run")).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        if unavailable().await.is_some() {
            return;
        }
        let out = command(Path::new("/bin/sh"), &Reach::default().write(link.join("run")))
            .args(["-c", "echo x > here && cat \"$1/run/here\"", "sh"])
            .arg(&link)
            .current_dir(link.join("run"))
            .output()
            .await
            .unwrap();
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(std::fs::read_to_string(real.join("run/here")).unwrap(), "x\n");
    }

    /// Whatever it started goes with it, and a server's own last minute does
    /// not: logging out sends this to every process there is.
    #[tokio::test]
    async fn killing_it_kills_what_it_started_and_asking_it_to_stop_waits() {
        use std::process::Stdio;
        use tokio::io::{AsyncBufReadExt, BufReader};

        if unavailable().await.is_some() {
            return;
        }
        let scratch = Scratch::new("sandbox-kill");
        let own = scratch.paths.root.join("own");
        std::fs::create_dir_all(&own).unwrap();
        let start = |script: &str| {
            command(Path::new("/bin/sh"), &Reach::default().write(&own).outlives_geode())
                .args(["-c", script])
                .current_dir(&own)
                .stdout(Stdio::piped())
                .spawn()
                .unwrap()
        };
        let ready = |child: &mut tokio::process::Child| {
            let mut lines = BufReader::new(child.stdout.take().unwrap()).lines();
            async move { lines.next_line().await.unwrap() }
        };

        // Holds the lock for as long as it is alive, which is what says it is.
        let mut child = start("(flock 9; echo ready; exec sleep 1000) 9> lock & sleep 1000");
        ready(&mut child).await;
        let held = || {
            let lock = std::fs::File::open(own.join("lock")).unwrap();
            lock.try_lock_shared().is_err()
        };
        assert!(held());
        crate::sandbox::kill(&mut child).unwrap();
        child.wait().await.unwrap();
        assert!(!held(), "it is said to be over and is not");

        // The same when it is over by itself.
        let mut child = start("(flock 9; echo ready; exec sleep 1000) 9> lock & sleep 1");
        ready(&mut child).await;
        assert!(held());
        child.wait().await.unwrap();
        assert!(!held(), "it is over and left something running");

        // The signal reaches bubblewrap as well as what is inside, which here
        // has something left to do.
        let mut child = start("echo ready; sleep 1; echo x > saved; exit 7");
        ready(&mut child).await;
        // SAFETY: only sends a signal, to a process that was just started.
        unsafe { libc::kill(child.id().unwrap() as i32, libc::SIGTERM) };
        assert_eq!(child.wait().await.unwrap().code(), Some(7));
        assert!(own.join("saved").exists(), "it was cut off before it had saved");
    }

    /// `ss -xl` shows what this closes, on any desktop: X11 is there twice,
    /// once as a file and once with a name that is no file.
    #[tokio::test]
    async fn a_socket_with_no_file_cannot_be_reached_from_inside() {
        use std::os::linux::net::SocketAddrExt;
        use std::os::unix::net::{SocketAddr, UnixListener};

        let python = Path::new("/usr/bin/python3");
        if unavailable().await.is_some() || !python.exists() {
            return;
        }
        let name = format!("geode-sandbox-{}", uuid::Uuid::new_v4());
        let _open = UnixListener::bind_addr(&SocketAddr::from_abstract_name(&name).unwrap());
        let ask = format!("import socket; socket.socket(socket.AF_UNIX).connect('\\0{name}')");
        let out = Command::new(python).args(["-c", &ask]).output().await.unwrap();
        assert!(out.status.success(), "it is not there to be reached at all");

        // Linux before 6.12 has no way to say so for the first of these.
        let reach = Reach { no_sockets: true, ..Reach::default() };
        for reach in [Reach::default(), reach].iter().skip(usize::from(!can_shut_out_sockets())) {
            let out = command(python, reach).args(["-c", &ask]).output().await.unwrap();
            let said = String::from_utf8_lossy(&out.stderr);
            assert!(said.contains("PermissionError"), "{said}");
        }
    }

    #[tokio::test]
    async fn the_keys_of_the_login_session_cannot_be_asked_for() {
        let python = Path::new("/usr/bin/python3");
        if unavailable().await.is_some() || !python.exists() {
            return;
        }
        // `KEYCTL_GET_KEYRING_ID` of `KEY_SPEC_SESSION_KEYRING`.
        let ask = format!(
            "import ctypes; print(ctypes.CDLL(None).syscall({}, 0, -3, 0))",
            libc::SYS_keyctl
        );
        for (mut command, refused) in
            [
                (Command::new(python), false),
                (command(python, &Reach::default()), true),
                (command(python, &Reach::default().makes_its_own()), true),
            ]
        {
            let out = command.args(["-c", &ask]).output().await.unwrap();
            assert_eq!(out.stdout == b"-1\n", refused, "{}", String::from_utf8_lossy(&out.stdout));
        }
    }

    /// And the way it is done where Linux is older, which on this computer may
    /// be nowhere: the same rule, asked of the sockets a server does need too.
    #[tokio::test]
    async fn a_program_refused_unix_sockets_still_has_the_network() {
        use std::process::Stdio;

        let python = Path::new("/usr/bin/python3");
        if unavailable().await.is_some() || !python.exists() {
            return;
        }
        let rules = refused_calls(true, true).unwrap();
        let out = Command::new("bwrap")
            .args(["--ro-bind", "/", "/", "--seccomp", "0", "--", "/usr/bin/python3", "-c"])
            .arg(
                "import socket as s\n\
                 s.socket(s.AF_INET); s.socket(s.AF_INET6); s.socketpair()\n\
                 try: s.socket(s.AF_UNIX)\n\
                 except PermissionError: print('refused')",
            )
            .stdin(Stdio::from({
                use std::io::Seek;
                let mut rules = rules;
                rules.rewind().unwrap();
                rules
            }))
            .output()
            .await
            .unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        assert_eq!(String::from_utf8_lossy(&out.stdout), "refused\n", "{said}");
    }

    /// A Java is given the folder it is in. A script that is only called
    /// `java` is given itself, or one in `~/bin` would open the home folder.
    #[tokio::test]
    async fn a_java_brings_its_own_folder_and_a_script_called_java_does_not() {
        use std::os::unix::fs::PermissionsExt;

        if unavailable().await.is_some() {
            return;
        }
        let scratch = Scratch::new("sandbox-java");
        let root = &scratch.paths.root;
        let java = root.join("bin/java");
        std::fs::create_dir_all(root.join("lib")).unwrap();
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(root.join("secret"), "secret").unwrap();
        std::fs::write(&java, format!("#!/bin/sh\ncat '{}/secret'\nenv", root.display())).unwrap();
        std::fs::set_permissions(&java, std::fs::Permissions::from_mode(0o755)).unwrap();
        std::os::unix::fs::symlink(&java, root.join("current")).unwrap();
        let run = |reach: Option<Reach>| {
            let (paths, at) = (&scratch.paths, root.join("current"));
            async move {
                let mut command = crate::sandbox::java(paths, &at, reach).await.unwrap();
                String::from_utf8(command.env("OWN", "1").output().await.unwrap().stdout).unwrap()
            }
        };

        let said = run(Some(Reach::default())).await;
        assert!(!said.contains("secret"), "the folder above a script was opened: {said}");
        assert!(said.contains("OWN=1") && said.contains("PATH="), "{said}");
        assert!(!said.contains("CARGO"), "it is told everything Geode is: {said}");

        std::fs::write(root.join("lib/jvm.cfg"), "").unwrap();
        let said = run(Some(Reach::default())).await;
        assert!(said.contains("secret"), "a Java cannot read its own folder: {said}");
        let said = run(None).await;
        assert!(said.contains("CARGO"), "turned off is still the way it was: {said}");
    }
}
