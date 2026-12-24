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
use std::path::{Path, PathBuf};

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
; The folders on the way. The library that shows a dialog for a mod asks for the
; real name of a program in /usr/bin, and falls over when it gets none.
(allow file-read-metadata (literal "/dev") (literal "/etc") (literal "/var") (literal "/tmp")
  (literal "/private") (literal "/private/etc") (literal "/private/var") (literal "/usr"))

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

/// The rest of what a game is made of. Not here, and so refused: the camera,
/// and opening anything, which would open it outside.
const PLAYS: &str = r#"
(system-graphics)
(allow hid-control)
(allow file-read* (subpath "/Library/Audio/Plug-Ins"))
(allow user-preference-read (preference-domain
  "kcfpreferencesanyapplication" "com.apple.HIToolbox" "com.apple.GameController"
  "com.apple.universalaccess" "com.apple.accessibility" "com.apple.speech.voice.prefs"
  "com.apple.voiceservices"))
; The window, the menu bar, the Dock and the clipboard.
(allow mach-lookup
  (local-name "com.apple.CFPasteboardClient")
  (local-name "com.apple.coredrag")
  (global-name "com.apple.CoreServices.coreservicesd")
  (global-name "com.apple.coreservices.appleevents")
  (global-name "com.apple.coreservices.launchservicesd")
  (global-name "com.apple.distributed_notifications@1v3")
  (global-name "com.apple.distributed_notifications@Uv3")
  (global-name "com.apple.dock.fullscreen")
  (global-name "com.apple.dock.server")
  (global-name "com.apple.pasteboard.1")
  (global-name "com.apple.window_proxies")
  (global-name "com.apple.windowmanager.server")
  (global-name "com.apple.windowserver.active"))
; The keyboard, and controllers.
(allow mach-lookup
  (global-name "com.apple.GameController.gamecontrolleragentd")
  (global-name "com.apple.GameController.gamecontrollerd")
  (global-name "com.apple.GameController.gamecontrollerd.app")
  (global-name "com.apple.GameController.gamecontrollerd.haptics")
  (global-name "com.apple.inputanalyticsd")
  (global-name "com.apple.inputmethodkit.getxpcendpoint")
  (global-name "com.apple.inputmethodkit.launchagent")
  (global-name "com.apple.inputmethodkit.launcher")
  (global-name "com.apple.inputmethodkit.setxpcendpoint")
  (global-name "com.apple.iohideventsystem")
  (global-name "com.apple.tsm.uiserver"))
(allow iokit-open-user-client
  (iokit-user-client-class "IOHIDLibUserClient" "IOHIDParamUserClient"))
; Sound, and the narrator.
(allow mach-lookup
  (xpc-service-name "com.apple.audio.AudioConverterService")
  (global-name "com.apple.accessibility.voices")
  (global-name "com.apple.audio.AudioComponentPrefs")
  (global-name "com.apple.audio.AudioComponentRegistrar")
  (global-name "com.apple.audio.AudioSession")
  (global-name "com.apple.audio.audiohald")
  (global-name "com.apple.audio.coreaudiod")
  (global-name "com.apple.audioanalyticsd"))
"#;

/// The microphone, which in here is silent without it, and the service that
/// knows whether the player allowed it. Voice chat mods ask that one first, and
/// tell the player that it is forbidden when nobody answers.
///
/// The same service is asked about everything else that macOS asks people. In
/// here it brings up the question about the microphone and no other, and nothing
/// that somebody has allowed can be changed.
const RECORDS: &str = r#"(allow device-microphone)
(allow mach-lookup (global-name "com.apple.tccd"))
"#;

/// See [`super::answer_for_itself`]. Both of these are Apple's own and in no
/// header, and browsers and debuggers have called them since 10.14. A macOS
/// without them leaves things as they were.
pub fn answer_for_itself() -> bool {
    use std::ffi::{c_char, c_int, c_void, CStr, CString};
    use std::os::unix::ffi::OsStringExt;

    /// So that this is tried once, should it ever do nothing.
    const TRIED: &str = "GEODE_ANSWERS_FOR_ITSELF";
    type WhoAnswersFor = unsafe extern "C" fn(libc::pid_t) -> libc::pid_t;
    type NotMine = unsafe extern "C" fn(*mut libc::posix_spawnattr_t, c_int) -> c_int;
    extern "C" {
        fn _NSGetEnviron() -> *const *const *mut c_char;
    }

    let tried = std::env::var_os(TRIED).is_some();
    std::env::remove_var(TRIED);
    let own = |name: &CStr| -> Option<*mut c_void> {
        // SAFETY: a name that ends where it should.
        let at = unsafe { libc::dlsym(libc::RTLD_DEFAULT, name.as_ptr()) };
        (!at.is_null()).then_some(at)
    };
    let Some(who) = own(c"responsibility_get_pid_responsible_for_pid") else { return false };
    let Some(not_mine) = own(c"responsibility_spawnattrs_setdisclaim") else { return false };
    // SAFETY: what they have been since there have been any.
    let who = unsafe { std::mem::transmute::<*mut c_void, WhoAnswersFor>(who) };
    // SAFETY: the same.
    let not_mine = unsafe { std::mem::transmute::<*mut c_void, NotMine>(not_mine) };
    let me = std::process::id() as libc::pid_t;
    // SAFETY: a number in, a number out.
    if unsafe { who(me) } == me {
        return true;
    }
    let args: Option<Vec<_>> =
        std::env::args_os().map(|arg| CString::new(arg.into_vec()).ok()).collect();
    let program = std::env::current_exe().ok();
    let program = program.and_then(|at| CString::new(at.into_os_string().into_vec()).ok());
    let (Some(args), Some(program), false) = (args, program, tried) else { return false };
    std::env::set_var(TRIED, "1");
    let mut args: Vec<_> = args.iter().map(|arg| arg.as_ptr().cast_mut()).collect();
    args.push(std::ptr::null_mut());
    // SAFETY: lists that end in a null, of strings that outlive the call. When
    // it does what it is for it does not come back, and this program goes on as
    // the one that was started.
    unsafe {
        let mut how = std::mem::zeroed();
        libc::posix_spawnattr_init(&mut how);
        libc::posix_spawnattr_setflags(&mut how, libc::POSIX_SPAWN_SETEXEC as libc::c_short);
        not_mine(&mut how, 1);
        let none = std::ptr::null();
        libc::posix_spawn(&mut 0, program.as_ptr(), none, &how, args.as_ptr(), *_NSGetEnviron());
    }
    std::env::remove_var(TRIED);
    false
}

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

/// The folder for temporary files that a program with this reach has.
pub fn temporary(reach: &Reach) -> PathBuf {
    let own = std::env::temp_dir().join(reach.name());
    let _ = std::fs::create_dir_all(&own);
    own
}

pub fn command(program: &Path, reach: &Reach) -> Command {
    let mut command = Command::new(SANDBOX_EXEC);
    let mut rules = RULES.to_string();
    if reach.plays {
        rules.push_str(PLAYS);
        // TEMPORARY
        rules.push_str(&std::env::var("GEODE_TRY_RULES").unwrap_or_default());
    }
    if reach.plays && reach.records {
        rules.push_str(RECORDS);
    }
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
    let temporary = temporary(reach);
    allow(WRITE, &temporary);
    // Only Geode can listen there, and does: see `launch/discord.rs`.
    if reach.plays {
        allow("network-outbound", &temporary);
    }
    // Beside that folder is the one for caches, which by that same name is where
    // a game's graphics are kept once they have been worked out.
    let cache = std::env::temp_dir().with_file_name("C").join(&name);
    if reach.plays && (cache.is_dir() || std::fs::create_dir(&cache).is_ok()) {
        allow(WRITE, &cache);
    }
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
    command.arg(temporary).arg(name);
    if !reach.told.is_empty() {
        command.arg("/usr/bin/env");
    }
    for (name, value) in &reach.told {
        let mut told = name.clone();
        told.push("=");
        told.push(value);
        command.arg(told);
    }
    command.arg(program);
    command
}
