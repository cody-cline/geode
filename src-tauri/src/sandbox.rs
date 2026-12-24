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

/// What a program may reach beyond the system's own files.
#[derive(Debug, Clone, Default)]
pub struct Reach {
    read: Vec<PathBuf>,
    write: Vec<PathBuf>,
    offline: bool,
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

    /// Give it no network at all, not even to other programs on this computer.
    /// A connection or a port it is handed already open still works. Only on
    /// Linux.
    pub fn offline(mut self) -> Self {
        self.offline = true;
        self
    }
}

/// Why this computer cannot sandbox anything, or `None` when it can.
///
/// Found out by doing it once rather than by looking for the program: a system
/// can have bubblewrap and forbid what it needs, which is how Ubuntu ships.
pub async fn unavailable() -> Option<&'static str> {
    static ANSWER: tokio::sync::OnceCell<Option<&'static str>> = tokio::sync::OnceCell::const_new();
    *ANSWER.get_or_init(system::unavailable).await
}

/// `program`, set up to run with only `reach`. The caller adds its arguments,
/// environment and working folder as it would to any other command, and has
/// asked [`unavailable`] first.
pub fn command(program: &Path, reach: &Reach) -> Command {
    system::command(program, reach)
}

#[cfg(target_os = "linux")]
mod system {
    use super::*;

    /// The parts of `/etc` a program needs to find libraries, names, time
    /// zones, fonts and certificates. Not the whole of it, which on some
    /// machines holds things their owner forgot to close.
    const ETC: [&str; 17] = [
        "alternatives",
        "ca-certificates",
        "crypto-policies",
        "fonts",
        "group",
        "gai.conf",
        "host.conf",
        "hosts",
        "java",
        "ld.so.cache",
        "ld.so.conf",
        "ld.so.conf.d",
        "localtime",
        "nsswitch.conf",
        "passwd",
        "pki",
        "ssl",
    ];

    pub async fn unavailable() -> Option<&'static str> {
        let mut trial = command(Path::new("/usr/bin/env"), &Reach::default());
        trial
            .arg("true")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null());
        match trial.status().await {
            Ok(status) if status.success() => None,
            Ok(_) => Some("this system does not let programs make a sandbox"),
            Err(_) => Some("bubblewrap is not installed"),
        }
    }

    pub fn command(program: &Path, reach: &Reach) -> Command {
        let mut command = Command::new("bwrap");
        command.args([
            "--unshare-user",
            "--unshare-ipc",
            "--unshare-pid",
            "--unshare-uts",
            "--unshare-cgroup-try",
            // Killing this is killing everything inside.
            "--die-with-parent",
            // Or it could type into the terminal Geode was started from.
            "--new-session",
            "--cap-drop",
            "ALL",
            "--ro-bind",
            "/usr",
            "/usr",
        ]);
        for dir in ["/bin", "/sbin", "/lib", "/lib32", "/lib64"] {
            match std::fs::read_link(dir) {
                Ok(target) => command.arg("--symlink").arg(target).arg(dir),
                Err(_) => command.args(["--ro-bind-try", dir, dir]),
            };
        }
        for name in ETC {
            let path = format!("/etc/{name}");
            command.args(["--ro-bind-try", &path, &path]);
        }
        // Often a link into `/run`, which is not here, so what it leads to is
        // put in its place.
        if let Ok(names) = std::fs::canonicalize("/etc/resolv.conf") {
            command.arg("--ro-bind").arg(names).arg("/etc/resolv.conf");
        }
        command
            .args(["--ro-bind-try", "/nix/store", "/nix/store"])
            .args(["--proc", "/proc", "--dev", "/dev", "--tmpfs", "/tmp"]);
        // What may be changed comes second, so a folder that may be is not
        // covered by one around it that may only be read.
        for path in &reach.read {
            command.arg("--ro-bind").arg(path).arg(path);
        }
        for path in &reach.write {
            command.arg("--bind").arg(path).arg(path);
        }
        if reach.offline {
            command.arg("--unshare-net");
        }
        command.arg("--").arg(program);
        command
    }
}

#[cfg(not(target_os = "linux"))]
mod system {
    use super::*;

    pub async fn unavailable() -> Option<&'static str> {
        Some("Geode cannot sandbox on this system yet")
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

        let Some((ok, said)) = inside(&reach, &format!("cat {at}/own/file {at}/shared/file")).await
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
        ] {
            let (ok, said) = inside(&reach, &script).await.unwrap();
            assert!(!ok, "{why}: {said}");
        }

        let (ok, said) = inside(&reach, &format!("echo new > {at}/own/file")).await.unwrap();
        assert!(ok, "{said}");
        assert_eq!(std::fs::read_to_string(root.join("own/file")).unwrap(), "new\n");
    }

    #[tokio::test]
    async fn names_can_still_be_looked_up_inside() {
        if let Some((ok, said)) = inside(&Reach::default(), "grep -q nameserver /etc/resolv.conf").await {
            assert!(ok, "a server with no DNS cannot check who is joining: {said}");
        }
    }
}
