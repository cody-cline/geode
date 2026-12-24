//! Running somebody else's program where it can reach only what it was given.
//!
//! A Minecraft server is on the internet, and is as strong as the weakest
//! plugin in it. Run plainly, whoever breaks into one has everything the
//! person running it has. Run through here it has its own folder, the system's
//! programs to read, and nothing else: no home folder, no other server, no
//! account. The network is not limited, because a server is made of it.
//!
//! On Linux that is bubblewrap, which is what Flatpak is built on. It gives a
//! program a filesystem holding only what is named here, so a path nobody
//! thought of is a path that does not exist.

use std::path::{Path, PathBuf};

use tokio::process::Command;

use crate::error::{Error, Result};

/// What a program may reach beyond the system's own files.
#[derive(Debug, Clone, Default)]
pub struct Reach {
    read: Vec<PathBuf>,
    write: Vec<PathBuf>,
    outlives_geode: bool,
}

impl Reach {
    /// Let it read this file or folder.
    pub fn read(mut self, path: impl Into<PathBuf>) -> Self {
        self.read.push(path.into());
        self
    }

    /// Let it read and change this file or folder.
    pub fn write(mut self, path: impl Into<PathBuf>) -> Self {
        self.write.push(path.into());
        self
    }

    /// Let it go on when Geode is gone, and hear what the computer tells
    /// every program, as it would with no sandbox around it.
    ///
    /// For a server, which has a world to save. Logging out asks everything to
    /// stop at once, and Geode is the quicker of the two.
    pub fn outlives_geode(mut self) -> Self {
        self.outlives_geode = true;
        self
    }
}

/// Why this computer cannot sandbox anything and what to do about it, or
/// `None` when it can.
///
/// Found out by doing it rather than by looking for the program: a system can
/// have bubblewrap and forbid what it needs, which is how Ubuntu ships. Asked
/// again for as long as the answer is no, so fixing it needs no restart.
pub async fn unavailable() -> Option<&'static str> {
    system::unavailable().await
}

/// `program`, set up to run with only `reach`. The caller adds its arguments,
/// environment and working folder as it would to any other command, and has
/// asked [`unavailable`] first.
pub fn command(program: &Path, reach: &Reach) -> Command {
    system::command(program, reach)
}

/// `java`, set up to run somebody else's code with only `reach`, the Java
/// itself, and an environment that says no more than it needs.
///
/// Where this computer cannot sandbox it runs without one, and `None` is
/// somebody having asked for that.
pub async fn java(java: &Path, reach: Option<Reach>) -> Result<Command> {
    let Some(reach) = reach else {
        let mut command = Command::new(java);
        crate::childenv::keep_geodes_own_out(&mut command);
        return Ok(command);
    };
    let mut command = if unavailable().await.is_some() {
        Command::new(java)
    } else {
        // Where it really is. A path through a link, like the ones sdkman
        // keeps, leads nowhere inside.
        let java = &crate::java::resolved(java);
        if !java.is_file() {
            return Err(Error::msg(format!(
                "could not start Java at {}: there is no such file",
                java.display()
            )));
        }
        let home = java.parent().and_then(Path::parent).filter(|dir| is_java(dir));
        command(java, &reach.read(home.unwrap_or(java)))
    };
    crate::childenv::keep_only_what_java_needs(&mut command);
    Ok(command)
}

/// Whether `dir` is a Java and not only a folder with a `bin` in it. A script
/// called `java` in `~/bin` would otherwise open the whole home folder.
fn is_java(dir: &Path) -> bool {
    ["lib/jvm.cfg", "lib/rt.jar", "jre/lib/rt.jar"].iter().any(|file| dir.join(file).is_file())
}

#[cfg(target_os = "linux")]
mod system {
    use std::sync::OnceLock;

    use super::*;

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
            "Geode is running in a container, and those do not allow it. The container still \
             keeps its servers away from the rest of this computer, but not from each other."
        } else {
            "This system does not let programs make one. Allow unprivileged user namespaces for \
             bubblewrap (bwrap)."
        })
    }

    fn in_a_container() -> bool {
        ["/.dockerenv", "/run/.containerenv"].iter().any(|file| Path::new(file).exists())
    }

    pub fn command(program: &Path, reach: &Reach) -> Command {
        build(program, reach, WORKS.get().copied().unwrap_or_default())
    }

    fn build(program: &Path, reach: &Reach, flags: &[&str]) -> Command {
        let mut command = Command::new(if reach.outlives_geode { "/bin/sh" } else { "bwrap" });
        if reach.outlives_geode {
            // Bubblewrap dies with whatever started it, and this is not Geode.
            command.args(["-c", "bwrap \"$@\"; exit $?", "sh"]);
        }
        command.args(flags).args([
            "--unshare-user",
            "--unshare-ipc",
            "--unshare-pid",
            "--unshare-uts",
            "--unshare-cgroup-try",
            // Killing this is killing everything inside.
            "--die-with-parent",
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
            command.arg("--new-session");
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
        // SAFETY: nothing but system calls, which is all that is allowed
        // between the fork and the exec.
        unsafe { command.pre_exec(shut_behind) };
        if reach.outlives_geode {
            unsafe { command.pre_exec(wait_for_what_is_inside) };
        }
        command.arg("--").arg(program);
        command
    }

    /// Close the ways past bubblewrap that are not in the filesystem.
    fn shut_behind() -> std::io::Result<()> {
        // SAFETY: plain system calls on numbers and one array that outlives
        // them.
        unsafe {
            // A file some library in Geode left open would still be open
            // inside.
            libc::syscall(libc::SYS_close_range, 3, u32::MAX, libc::CLOSE_RANGE_CLOEXEC);
            // A unix socket with an abstract name is in no folder, so hiding
            // folders does not hide it. X11 listens on one, and whoever can
            // reach that can type into every window. Landlock can forbid them
            // from Linux 6.12 on; before that this fails and they stay open.
            // The three are files, network and scope, and the scope is
            // `LANDLOCK_SCOPE_ABSTRACT_UNIX_SOCKET`.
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

    /// Hold back what asks a program to stop, so the shell and bubblewrap are
    /// still there while what is inside is stopping. Java lets them through to
    /// itself again as it starts.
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
}

#[cfg(not(target_os = "linux"))]
mod system {
    use super::*;

    pub async fn unavailable() -> Option<&'static str> {
        Some("Geode cannot sandbox on this system yet.")
    }

    pub fn command(program: &Path, _: &Reach) -> Command {
        Command::new(program)
    }
}

#[cfg(all(test, target_os = "linux"))]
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
        child.kill().await.unwrap();
        let killed = std::time::Instant::now();
        while held() {
            assert!(killed.elapsed().as_secs() < 10, "what it started is still running");
            tokio::time::sleep(std::time::Duration::from_millis(5)).await;
        }

        // The signal reaches the two in between as well as what is inside,
        // which here takes no notice of it and has something left to do.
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
        let out = command(python, &Reach::default()).args(["-c", &ask]).output().await.unwrap();
        let said = String::from_utf8_lossy(&out.stderr);
        // Linux before 6.12 has no way to say so.
        let old = unsafe { libc::syscall(libc::SYS_landlock_create_ruleset, 0, 0, 1) } < 6;
        assert_eq!(said.contains("PermissionError"), !old, "{said}");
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
            let at = root.join("current");
            async move {
                let mut command = super::java(&at, reach).await.unwrap();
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
