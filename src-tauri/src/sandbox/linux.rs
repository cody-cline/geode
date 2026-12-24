use std::path::Path;

use tokio::process::Command;

use super::Reach;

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
    command.arg("--").arg(program);
    command
}

#[cfg(test)]
mod tests {
    use super::super::{command, unavailable};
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
