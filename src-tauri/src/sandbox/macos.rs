//! macOS: `sandbox-exec` and a list of rules, which is what the system's own
//! programs and most browsers are locked up with. Everything is forbidden that
//! is not named, and what is named is below.
//!
//! No path is ever written into the rules. They are handed over beside them as
//! parameters, so a folder with a quote in its name is a folder with a quote in
//! its name and cannot become a rule.
//!
//! What to allow a Java on macOS was learned from Modrinth's sandbox
//! (`packages/modrinth-sandbox` in modrinth/code, MIT or Apache-2.0).

use std::ffi::OsString;
use std::path::Path;

use tokio::process::Command;

use super::{joined, Reach};

const SANDBOX_EXEC: &str = "/usr/bin/sandbox-exec";

const RULES: &str = r#"(version 1)
(deny default)
(import "system.sb")

; Programs that come with the system, and the ones people add with Homebrew,
; whose Java has its libraries beside it. Not `var` there, where databases are.
(allow file-read* file-map-executable process-exec
  (subpath "/bin") (subpath "/sbin") (subpath "/usr/bin") (subpath "/usr/sbin")
  (subpath "/usr/lib") (subpath "/usr/libexec") (subpath "/usr/share")
  (subpath "/usr/local/Cellar") (subpath "/usr/local/opt") (subpath "/usr/local/lib")
  (subpath "/opt/homebrew/Cellar") (subpath "/opt/homebrew/opt") (subpath "/opt/homebrew/lib"))
(allow file-read*
  (literal "/private/etc/hosts") (literal "/private/etc/resolv.conf")
  (literal "/private/etc/services") (literal "/private/etc/protocols")
  (literal "/private/etc/passwd") (literal "/private/etc/group")
  (literal "/private/etc/localtime") (subpath "/private/etc/ssl")
  (literal "/private/var/run/resolv.conf") (subpath "/private/var/select")
  (subpath "/Library/Fonts"))
; What a program itself has open, which a Java reads to start another.
(allow file-read* (subpath "/dev/fd"))
(allow file-read-metadata (literal "/dev") (literal "/etc") (literal "/var") (literal "/tmp")
  (literal "/private") (literal "/private/etc") (literal "/private/var"))

; Geode reads and writes the same folders from outside, where a link to
; somebody's keys leads to their keys. One that is there was put there by a
; person, and nothing in here can make another.
(deny file-write-create (vnode-type SYMLINK))

; What it starts stays in here with it, and is all it may look at or stop.
(allow process-fork)
(deny process-info*)
(allow process-info* signal (target same-sandbox))
; The words other programs were started with, which for a game is who is
; playing and the proof of it.
(deny sysctl-read (sysctl-name-prefix "kern.proc"))

(system-network)
(allow network-outbound (remote ip) (literal "/private/var/run/mDNSResponder"))
(allow network-inbound network-bind (local ip))
(allow mach-lookup
  (global-name "com.apple.SystemConfiguration.configd")
  (global-name "com.apple.SystemConfiguration.DNSConfiguration")
  (global-name "com.apple.fonts")
  (global-name "com.apple.FontObjectsServer"))
"#;

pub async fn unavailable() -> Option<&'static str> {
    let mut trial = command(Path::new("/usr/bin/true"), &Reach::default());
    trial
        .stdin(std::process::Stdio::null())
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::null());
    match trial.status().await {
        Ok(status) if status.success() => None,
        _ => Some("This Mac does not let programs make one."),
    }
}

pub fn command(program: &Path, reach: &Reach) -> Command {
    let mut command = Command::new(SANDBOX_EXEC);
    let mut rules = RULES.to_string();
    let mut names = (0..).map(|nth| format!("P{nth}"));
    let mut allow = |what: &str, path: &Path| {
        // `/tmp`, `/var` and `/etc` are links, and a rule about a link is a
        // rule about nothing: what is asked about is where it leads.
        let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf());
        let name = names.next().unwrap_or_default();
        // The folders on the way there can be seen to exist, and nothing in
        // them. Java asks about each one to work out a path's real name.
        rules.push_str(&format!(
            "(allow {what} (subpath (param \"{name}\")))\n\
             (allow file-read-metadata (path-ancestors (param \"{name}\")))\n"
        ));
        let mut parameter = OsString::from(name + "=");
        parameter.push(path);
        command.arg("-D").arg(parameter);
    };
    const READ: &str = "file-read* file-map-executable process-exec";
    const WRITE: &str = "file-read* file-write* file-map-executable process-exec";
    for path in &reach.read {
        allow(READ, path);
    }
    for path in &reach.write {
        allow(WRITE, path);
    }
    // The folder for temporary files is shared by everything the person runs,
    // so this gets one of its own inside it. Java and the system's libraries
    // take no notice of `TMPDIR`; they ask the system, which reads the other.
    let name = reach.name();
    let temporary = std::env::temp_dir().join(&name);
    let _ = std::fs::create_dir_all(&temporary);
    allow(WRITE, &temporary);
    // The last rule about a path is the one that counts. A path is what these
    // are about, so the folders on the way may not get another one.
    for folder in &reach.write {
        let (around, fixed) = reach.fixed.within(folder);
        let folder = std::fs::canonicalize(folder).unwrap_or_default();
        let around = around.iter().map(|rel| ("file-write-unlink (literal", rel));
        for (what, rel) in around.chain(fixed.iter().map(|rel| ("file-write* (subpath", rel))) {
            let name = names.next().unwrap_or_default();
            rules.push_str(&format!("(deny {what} (param \"{name}\")))\n"));
            let mut parameter = OsString::from(name + "=");
            parameter.push(joined(&folder, rel));
            command.arg("-D").arg(parameter);
        }
    }

    // Set in there, where a caller that clears the environment does not. A Java
    // looking for a program gives up at the first folder it may not look in, so
    // the ones it may look in come first.
    const SET: &str = r#"export TMPDIR="$1" DIRHELPER_USER_DIR_SUFFIX="$2"
export PATH="/usr/bin:/bin:/usr/sbin:/sbin:$PATH"
shift 2; exec "$@""#;
    command.arg("-p").arg(rules).args(["/bin/sh", "-c", SET, "sh"]);
    command.arg(temporary).arg(name).arg(program);
    command
}
