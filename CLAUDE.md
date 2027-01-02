# Geode

A native Minecraft launcher and server manager. Tauri v2: a Rust core
(`src-tauri/`) does the downloading, patching, process and network work; a React
frontend (`src/`) renders it. The Rust library is `geode_lib`; the binary is
`geode`.

Read this first, then [docs/architecture.md](docs/architecture.md) for the
module-by-module map.

## The app manages four things

Knowing which of these a change belongs to is most of navigating this codebase.

| Thing | Rust | What it is |
|---|---|---|
| **Instances** | `instance/`, `install/`, `launch/`, `meta/`, `auth/`, `java.rs` | A playable client: a Minecraft version, a loader, mods, worlds. Installed, then launched as a JVM. |
| **Servers** | `server/` (19 files) | A server Geode installs, runs, and talks to over stdin, here or on a `geoded` host (`hosts.rs`). 14 kinds (`ServerKind`), backups, scheduled tasks, `server.properties`, the whitelist, ops and bans, a command probe. |
| **Plans** | `plan/` | A *versionless* list of mods. You collect mods first; the resolver works out afterwards which loader and Minecraft version can run all of them. A mod can be held to one version by hand, and then only that file counts. |
| **Shares** | `share/` (16 files), `deeplink.rs` | Three shapes: a `.geodepack` file you hand over, a server serving its pack to its own players over TLS (`geode://join`), and a pack the sharer uploaded wherever they already put files, whose `geode://pack?url=…&h=…` carries the address and the SHA-256 and nothing else (`share/packlink.rs`). Both kinds of link are handed out behind a web address, whose page (the repository `geode-join`) opens them and is never sent what is in them. Geode hosts nothing and holds no account anywhere. Carries provider content **by reference**, not by copying bytes. |

Content for both instances and servers comes from `providers/` — Modrinth,
CurseForge and SpigotMC (via Spiget), federated at query time into one list.

## Commands

```bash
npm install
npm run tauri dev          # the app (vite on :1420 + the Rust core)
npm run typecheck          # tsc --noEmit
npm test                   # node --test src/lib/*.test.mjs
npm run tauri build        # release bundle (appimage, deb, rpm)
```

```bash
cd src-tauri
cargo test --lib           # unit tests — offline, fast, the ones that gate a change
cargo clippy --all-targets # expected to be clean; treat a warning as a failure
```

`npm test` runs `node --test src/lib/*.test.mjs` — today that is twenty-one
files, `src/lib/share.test.mjs`, `src/lib/sync.test.mjs`, `src/lib/manage.test.mjs`, `src/lib/blocked.test.mjs`,
`src/lib/pack-update.test.mjs`, `src/lib/update.test.mjs`,
`src/lib/types.test.mjs`, `src/lib/retarget.test.mjs`,
`src/lib/ignore-version.test.mjs`, `src/lib/shortcuts.test.mjs`,
`src/lib/contrast.test.mjs`, `src/lib/mcversion.test.mjs`,
`src/lib/serverConsole.test.mjs`, `src/lib/boundary.test.mjs`,
`src/lib/glossary.test.mjs`, `src/lib/richtext.test.mjs`,
`src/lib/plan.test.mjs`, `src/lib/held.test.mjs`,
`src/lib/row-menu.test.mjs`, `src/lib/homeNetwork.test.mjs` and
`src/lib/where.test.mjs`. Fourteen of those are
worth knowing apart. `types.test.mjs` is the only check anywhere that
`types.ts` really mirrors the Rust struct it claims to — it reads the text of
`types.ts` and `Settings.tsx` and asserts that the `close_to_tray` field
arrived in both, because a field left out of the hand-written mirror reads as
`undefined`, which is falsy, so a toggle renders off while Rust has the
setting on and `tsc` sees nothing wrong. `retarget.test.mjs` pins what spans
two files: that a re-target applied in place puts the Settings tab's own copy
of the loader back in step, or the save bar writes the old loader over the one
every jar was just rebuilt for, and that the dialog's world warning claims
only what the dialog actually knows. `ignore-version.test.mjs` holds the
words the Minecraft-version override is allowed to say: that whether a
carried mod runs is not knowable here, which mod to turn off first when
the game will not start, and that a mod the re-target preview will carry
over is never listed there as one it will leave behind.
`shortcuts.test.mjs` holds the rule that makes a keyboard shortcut worth
adding — that every binding in `shortcuts.ts` is printed beside the thing it
reaches, since nothing else in this app advertises one and a binding nobody
can come across is dead weight. Where that is depends on the kind: a route is
reachable from anywhere and the sidebar names all five, while an action
belongs to the screens that can carry it out and is printed on each of them —
`newThing` is bound and printed on three, and the test fails if any one of
them stops. It also pins the two rules the handler itself keeps, off
`useActionShortcut.ts` rather than off a screen, so they are checked for every
screen that binds through it: the listener is captured, so it runs before
`Modal`'s Escape and can still see the dialog; and it stands aside for an
overlay rather than for any back handler, because browsing inside an instance
claims back too and gating on the whole stack made the keys dead there. `contrast.test.mjs` measures every colour
this app writes text in against every surface it writes it on, in both
themes, because the light one shipped for months unmeasured — it inherited
colours picked to read on `#0b0f14` and put them on white, where the accent
came out at 1.7:1. Nothing caught it because nothing looked. It also sweeps
the one surface that is *not* a token: the field behind an instance or server
header is a gradient built at runtime from `hashHue` of the id, so the test
parses both stops and the scrim out of the CSS, walks every 15 degrees of hue
and every twentieth of the gradient, and composites the scrim over it — the
failure it caught sat between the stops rather than on either one, and a
token-to-token check could not see this surface at all. Two smaller tests
beside it tie each header to those tokens by refusing an `hsl()` put back
into the view's inline style, because the sweep would otherwise go on
measuring the stylesheet while the screen showed something else.
`mcversion.test.mjs` is one of the few that can *run* frontend logic rather
than read it, and the reason `src/lib/mcversion.ts` exists at all: the file
holds no JSX, so Node will import it. The
sum it guards is that `26.3` is newer than `1.21.11` and `1.21.10` newer than
`1.21.9` — both of which a string compare gets backwards, and getting it
backwards tells somebody their world is safe to open when it is not.
`serverConsole.test.mjs` is another runnable one, for the same reason, and
it pins one claim about somebody else's software: a server writes its own
level into its own prefix, and this screen prints that prefix back, so the
stream a line arrived on does not get to overrule the label inside it. It did
once — every line reaching stderr was relabelled, which turned
`[Server thread/INFO]` into `[Server thread/ERROR]` on screen, a word the
server never wrote in the server's own voice. The stream decides only when
there is no label to read, which is the JVM-crash case. `boundary.test.mjs`
holds the two error boundaries, and holds them because nothing else can see
them: React unmounts the whole tree when a render throws uncaught, and a Tauri
window has no address bar to reload from, so for months any thrown render left
a rectangle of `--bg` whose only exit was killing the process. The test pins
both placements and the difference between them — the one inside `<main>` is
keyed by route, which *is* the recovery, since going anywhere else remounts it
and the sidebar is still there to go with; the outer one catches a throw in the
frame, where there is nothing left to navigate with. It also pins that the
panel has no "Try again": every other failure panel in this app has one because
a read can be re-run, and a render that threw would throw the same way.
`glossary.test.mjs` holds the arrangement that `src/lib/glossary.ts` exists
for. The sentence saying what an instance is used to live only in the
Library's empty state, so it vanished the moment somebody made one; the same
was true of a server. Those definitions are now one string each, rendered
both as the screen's own lede and as a row in Settings → Words Geode uses —
and the test fails if any `.tsx` types one of them out instead of reading it,
or if one of those three screens stops reading its own word. Two copies of a
definition is the thing the glossary was made to remove, so a glossary that
became the second copy would be worse than none. `richtext.test.mjs` is a
hybrid, which is what makes it worth describing: `sanitize`
is the one thing between a mod description — markup from anyone who can publish
on a provider — and three `dangerouslySetInnerHTML` sites in a webview that has
`invoke` behind it, and it cannot be called under `npm test` at all, because
there is no DOM and no HTML parser in `node_modules`. So the policy it applies
lives in four exported pieces that the test *runs* against the real payloads,
under all three base URLs this app really has, while the loop that applies them
is *read* the way `boundary.test.mjs` reads `App.tsx` — and that half is the
load-bearing one, because inlining the policy back into the loop leaves every
payload test green. One link cannot be proved from Node either way: that a
`&#9;` in source markup reaches the loop as a real tab, which is the whole
bypass. It is confirmed in a browser and recorded with its codepoints in the
test's header, so the test starts from the decoded value. The file also holds
the CSP that is the actual backstop, because `tauri.conf.json` is parsed with
`deny_unknown_fields` and cannot carry a comment saying so. `plan.test.mjs`
runs the rule that keeps the target somebody picked when a plan is ranked
again. `held.test.mjs` runs the one that turns Play and Start off while Geode
is copying or restoring the files behind them, and reads the job ids and the
buttons to check they ask it. `row-menu.test.mjs` runs what a right-click on a
row offers, which is that row's own buttons, and fails when a list draws rows
with neither `data-row` nor `data-menu` on them. `where.test.mjs` reads what a server's
page asks for and fails when a host could not do it. The rest check
their invariants by reading the `.tsx` or `.css` that holds them, because
there is no DOM or React renderer under `npm test`. Everything else on the frontend is
gated by `tsc` alone, which is strict (`noUnusedLocals`,
`verbatimModuleSyntax`); there is no ESLint or Prettier config. `npm run dev`
on its own serves a UI with no backend to talk to, which is why the palette
page at `?palette` exists.

Integration tests live in `src-tauri/tests/`. Seven of the files run offline in
a normal `cargo test` — `sandbox.rs` (a program inside the sandbox that tries to
get out, and with `--ignored` real servers in it), `pack_host.rs`,
`pack_reader.rs` and `host_lock.rs` (the process players talk to, the one that
opens packs and a locked `geoded`, each started for real and asked through
`/proc` what it can reach), `backup_roundtrip.rs` (six tests that write and
restore a real zip, and an ignored seventh that does it with a file over 4 GiB),
`header_wire_format.rs` (one that proves a bcrypt CurseForge key reaches the
socket unmangled) and `curseforge_fingerprints.rs` (24 that pin what a
fingerprint lookup puts on the wire).
All six serve themselves from a
`TcpListener` on localhost or a scratch directory; none reaches a real API. The
sixteen `live_*` files hold 109 tests, all but one `#[ignore]`d (`live_launch.rs`
has an offline one, for how it judges a log) because
they hit real upstream APIs or stand a real server up, and they exist because the parts
most likely to break are the ones nobody here controls.

Four of them are newer than the rest and cover what no offline test can reach,
so they are the ones to run before trusting a change to any of it:
`live_server_lifecycle.rs` drives a real Paper server — the console, the
Brigadier probe, the player files, backups, scheduled tasks — and holds the
backup-and-reinstall round trip that the thinning rule below depends on;
`live_share_join.rs` is the player's side against a real host, including a
second real identity for the wrong-certificate case; `live_pack_sync.rs` walks
an admin's changes through to a player's update with real Modrinth mods; and
`live_pack_hostile.rs` builds packs meant to hurt the recipient. Several tests
in the last two are named `..._today`, which is deliberate: they pin what
happens now rather than claiming it is right, so hardening one of those
behaviours changes a test that already records what it saw.

```bash
cargo test --test live_metadata -- --ignored --nocapture
# live_curseforge needs the key the build reads. Source it in a way the shell
# cannot eat: the key is bcrypt, so `$` inside it must not be expanded. The
# quotes `.env` keeps it in are not part of it.
export GEODE_CURSEFORGE_KEY="$(sed -n 's/^GEODE_CURSEFORGE_KEY=//p' .env | tr -d "\"'")"
cargo test --test live_curseforge -- --ignored
GEODE_HOME=/tmp/geode-e2e GEODE_TEST_VERSION=1.21.1 GEODE_TEST_LOADER=fabric \
  cargo test --test live_launch -- --ignored --nocapture   # downloads a lot; needs Xvfb, and starts its own
```

## Rules this codebase holds itself to

Each of these was learned by something breaking. Breaking one is a regression
even when the code compiles.

**Never hardcode which versions or loaders something supports.** Derive it at
runtime from what the upstream actually publishes, and derive it as *pairs* —
a project's `loaders` and `game_versions` arrays are independent unions, so
their product offers combinations no file exists for. See `connector.rs`, which
reads Sinytra Connector's real files for exactly this reason. The same trap in
reverse: a server kind's mod loader is a fact about that software, not a guess
(Banner is Fabric-based, not NeoForge — `ServerKind::mod_loader`).

**`commands.rs` stays thin: validate, delegate, return.** 194 of the 195
`#[tauri::command]` functions live there (the odd one out is
`deeplink::take_pending_join`), and logic belongs in the module that owns it so
the headless path can reach it too. A new command must be added in **two**
places — its file and the `generate_handler!` list in `lib.rs`. Nothing enforces
that they agree, and a command missing from the list simply fails at runtime.
What is done to a server goes in `server/control.rs`, and in the `calls!` list
there: a host does the same by name, and a server is the same to its owner
wherever it runs. Only its label says where.

**Error text is user-facing copy.** `Error` serialises to its `Display` string
for the frontend, so write variants a person can read, not a debug dump. Use
`.ctx("what I was doing")` (the `Context` trait in `error.rs`) so a failure deep
in the download pipeline still says which file or step it came from. Two
registers, and the screens mix them badly when a third appears: a refusal that
states a fact is a lowercase fragment with no full stop ("no backup called
`{name}`"), and one that tells somebody what to do first is a capitalised
sentence, punctuated, with its reason as a second sentence ("Stop the game
before backing up a world. Minecraft keeps…"). A provider's own structured
error field may be read out when the body really parsed as that shape — a raw
response body never is. `describe_oauth_error` is both halves: it passes
Microsoft's documented `error_description` through, first line only and capped,
because "AADSTS700082: the refresh token has expired" is the whole answer, and
it says nothing of a body that is not that shape, after 300 characters of a
503's HTML used to become the toast.

**Nothing in the library prints to stderr directly.** `ownlog::say` puts a line
on stderr and in Geode's own log with the secrets taken out of it, and clippy's
`print_stderr` is on to hold that. A command does not log its own failure
either: an error is written down where it is handed to a person, once. A crash in the window is the exception:
`log_window_failure` hands it to `ownlog::from_window`.

**Secrets never cross the IPC boundary.** `Config::redacted()` replaces the
CurseForge key with booleans before the frontend sees it (there is a test named
`redacted_never_leaks_the_key`), and `AccountView` never includes tokens. Keep
it that way when adding fields. `ManageStatus` says that there is a password and
which devices there are, and never a fingerprint. The link a device is paired
with does cross, because showing it is what that screen is for: it is good for
one device and ten minutes, and not without the password.

**Somebody else's code starts in the sandbox, and is given a path only when a
real start needs it.** A server, an installer, BuildTools and a Forge processor
all go through `sandbox::java`; a test in `childenv.rs` reads the three files
that start them. Each has its own folder, its Java and the network, which is
not limited, except that on Linux a running server opens no connection to
another device at home but the addresses its admin allowed (`sandbox/home.rs`).
What it was kept from is written down, and its page asks about it. When something does not work in
there, find the one path it lacks, and never open the folder around it:
`servers/<id>/` holds `share.json`, which is why the probe has a `probe/` of its
own to write in. Nothing inside can make
a symbolic link, and Geode leans on that, because it goes through `run/` from
outside. A link in there was made by a person, so it is followed. `sandbox/` has
a file for each system, and `tests/sandbox.rs` tries to get out of all three; a
change to one is not done until that has run there. On Windows the sandbox is
Geode started a second time, so both programs answer `sandbox::helper()` before
anything else, and a Java in there is told by the probe what it may not ask the
drive (`contained_arg` in `server/probe.rs`): without that no server starts. A
proxy has no sandbox on Windows (`ServerKind::sandbox_missing`), and BuildTools
has one on Linux only (`server/install.rs`). Windows' firewall asks nobody about
a program in a container and lets nobody in, so `firewall.rs` has it ask, for a
server when it starts and for a game when its Multiplayer screen opens, and
never touches a rule itself. A game has a sandbox on all three. A computer
that cannot sandbox still starts the server, and says so on its page and in its
console. The off switch, `allow_unsandboxed`, is never set by a pack or a
transfer, and neither are `allow_home_network` and `home_allowed` on a server and
`allow_microphone` on an instance. A game has the microphone until somebody says
no, because voice chat should just work.

**What runs cannot change what it is made of.** A break-in should be over when
the server stops, so a server's jars, mods and plugins are only there to be read
while it runs (`made_of` in `server/run.rs`), and what it adds is neither loaded
again nor sent to players until the admin says yes (`server/held_back.rs`).
Anything Geode itself puts in `mods/`, `client-mods/`, `plugins/` or
`client-files/` has to go through `held_back::put` or `downloaded`, or the next
start moves it out of the way as if the server had made it.

**A pack somebody else made is opened by another process.** `geode read-pack`,
which `instance/pack_reader.rs` starts, has the one file to read, nowhere to
write and no network. So nothing outside that file calls `open_pack` or
`ZipArchive::new` on a pack: ask `pack_reader::contents` what is in it, and
`pack_reader::files` for the bytes. Write whatever uses the answer as if the
maker of the pack had written it, because that is what it is: a path is checked
before it is joined, a size is counted as it arrives, and a setting is taken by
name. A test that opens a pack from outside the crate calls
`share::answers::start_as` first. Mod jars are still read in Geode itself
(`instance/jar.rs`), and so is a Prism instance that is a folder.

**New code outside `desktop.rs` must not know a window exists.** Emit through
the `EventSink` trait in `events.rs`, never a Tauri `AppHandle` directly — that
is the one thing standing between this code and running headless in a container.
The migration is done, and the compiler now keeps it that way: Tauri is behind
the **`desktop` feature**, so a build with `--no-default-features` has no
`tauri` crate at all and code that reaches for one does not compile. Eight
files answer `grep -rln tauri src-tauri/src --include='*.rs'`, and the
distinction between them still matters: `lib.rs`, `commands.rs`, `desktop.rs`,
`deeplink.rs` and `tray.rs` are the app shell, every one of them
`#[cfg(feature = "desktop")]` — `tray.rs` is the newest and, like
`deeplink.rs`, is allowed to know a window exists, because what closing one
means is the whole subject of the file, so it is the sanctioned place to touch
a window rather than an exception somebody got away with; `rt.rs` is in both
builds and names Tauri in a single `cfg`'d line, because spawning a background
task from a plain function goes through it — which is what `share/portmap.rs`
and `share/service.rs` used `tauri::async_runtime` for; `update.rs` imports
none of it, naming `tauri.conf.json` in a test and saying in prose which of its
neighbours holds the updater plugin, which is the shape to copy; and
`daemon/mod.rs` matches that grep only because one test's failure message names
the `npm run tauri dev` command, which is to say the headless build mentions
the crate nowhere that compiles — the decisions on this side of the seam, the
app shell on the other.

**Check both builds.** `cargo test --lib` and `cargo clippy --all-targets`
compile the desktop app, and a change can be clean there and still break the
host — `geoded` is the target that finds a missing Cargo feature, since the
desktop build gets several for free from Tauri. Run
`cargo clippy --all-targets --no-default-features` as well. CI runs that one
step on Linux only, and
`daemon::tests::ci_compiles_the_headless_build_and_not_only_the_app` reads
`build.yml` to keep it there — a rule nothing enforces is a rule a tired
afternoon skips.

**Paths come from `paths.rs`,** which is the only place that knows the layout.
`GEODE_HOME` overrides the root, which is what lets a test run against a scratch
directory. Every accessor that takes an id gives a path nothing can be at when
the id is not one plain name (`is_one_name`), so a caller cannot forget to
check; say why in words with `instance::one_name` where a person can meet the
refusal. Extracting an archive Geode did not create goes through
`is_safe_relative`.

**An old Minecraft never starts with Log4Shell open.** Everything before 1.18.1
runs a stranger's code when a chat line tells it to, in the game as well as on a
server, and Geode's own Java agent closes that as the JVM starts
(`has_log4shell` and `agent_arg` in `server/probe.rs`, `Shield` in the agent).
It fails shut, unlike the command probe it shares a jar with: a start that
cannot be protected is refused. The switch for it is folded away behind a
warning, is per server and per instance, and is never read out of a pack.
`tests/live_log4shell.rs` puts the attack through real old servers, with the
protection off and then on.

**A download is checked against a hash whenever its publisher has one.** A maven
repository keeps one beside the file (`Download::hash_beside`) and GitHub's API
names one. A file with no hash from somewhere encrypted is refused over a
connection that is not (`unprotected` in `net.rs`). Three have none to check and
rest on TLS alone: BuildTools, Fabric's server jar, and Purpur, which offers
only MD5.

**`src/lib/types.ts` is a hand-written mirror of the Rust serde structs.** There
is no codegen. Change a `#[derive(Serialize)]` struct or an enum's
`rename_all`, and you must change the TypeScript by hand or the frontend
silently reads `undefined`.

**Minecraft's own player files are the server's while it runs.**
`whitelist.json`, `ops.json`, `banned-players.json` and `banned-ips.json` are
held in memory by a running server and written out whenever it changes one, so
an edit made behind its back is lost at its next save. `server/players.rs`
therefore goes one of two ways and says on screen which: through the console
while the server runs, straight to the file while it is stopped. Three things
fall out of that and are load-bearing. A console command that produces no reply
is reported as silence, never as success — a screen that shows a ban as done
when the server never acknowledged it has lied to somebody about who can get in.
What may be asked of a console is read off the Brigadier tree in `probe.rs`,
never off the server kind: a proxy has no whitelist, a plugin can replace
`/ban`, and a server with no tree yet is offered nothing rather than assumed to
be vanilla. And these files are keyed by UUID, so nothing is written under a
name that has not been resolved — from Mojang for an online-mode server, from
`auth::offline_uuid` for one with authentication off, reported rather than
guessed when neither can answer.

**Unit tests stay offline.** Anything needing the network is an `#[ignore]`d
test in `src-tauri/tests/`.

**A backup holds only what exists nowhere else.** The world, the configs, the
plugin data, the player lists — not the server's own software. The jar,
`libraries/` and `versions/` are 156 MB of a 165 MB Paper server and all of it
is something Geode can ask for again, so `server/backup.rs` leaves them out
and `server/run.rs` installs them again when a start finds them gone. That
pair has to stay a pair: thinning the backup without the reinstall is a backup
that restores to a server which will not boot. The same rule governs a pack —
a mod that a provider can name travels as a reference, never as bytes.

The inverse is just as load-bearing, and `instance/worlds.rs` is where it
bites: a **world** backup carries the whole world. There is no upstream to
re-fetch a region file from and nothing that could promise to put a missing one
back, so there is no equivalent of that reinstall and therefore no thinning.
Deleting a world takes a backup first, which is why `world-backups/` sits
outside `.minecraft` — a copy has to outlive the world it is a copy of. And a
*client's* world cannot be flushed the way a server's can be asked to
`save-all flush`: there is nothing to type at, so every operation on a world is
refused outright while the game is running.

**A transfer deletes nothing until the other side is proved complete.** Moving
a server (`server/transfer.rs`) is a copy that is verified *by content* — a
per-file digest list written as the bundle's last entry, checked against what
landed — and only then takes the source away. Both sides refuse while the
server runs, every failure leaves the destination absent rather than plausible,
and an id already taken is refused rather than merged or renamed. A copy
arrives with no sharing at all; a move carries the server's password, stopped.
If you change any of that, the comments saying why are the first thing to
read.

**Bytes are a last resort when sharing.** A mod that exists on a provider
travels as a reference (project, version, hashes) fetched with the recipient's
own credentials. Files are embedded only when there is no link to give. This is
a licensing position as much as a size optimisation — see
[docs/sharing-and-hosting.md](docs/sharing-and-hosting.md).

**`share/host.rs` faces the open internet.** It is the one listener strangers
reach, so treat its ceilings, its uniform 401, and its rule that nothing is read
from disk until a code has matched as load-bearing. It is a process of its own,
which `share/answers.rs` starts: `geode answer-players`, in a sandbox that holds
the built packs and nothing else, and on Linux with no network but the port it
is handed.
Write `answers.rs` as if a stranger were running the other side, because one day
one may be. It decides everything (which code opens what, how many packs are
built, how much disk they take), the codes and the certificate's key stay there,
and the five questions in `share/wire.rs` are all that is ever answered. A new
question must not name a file, a server or a program. A share code is compared in
constant time, a certificate fingerprint never authenticates on its own without
the handshake signature, and anything arriving back from the webview is re-parsed
by the same strict parser as a link off the internet. The sharing traps in
[docs/architecture.md](docs/architecture.md) are worth reading before you touch
any of it.

**So does the port the owner's other devices use, and there a key is the only
way in.** `manage/` answers with `geoded`'s routes in the app's own process, so
what it lets in can do nearly all the window can. A device shows a certificate
of its own in the handshake, and `door.rs` looks for its fingerprint on the
list: in the handshake, at every request, and for as long as a connection or a
console is open. All three are load-bearing, and so are checking the signature
and never resuming a session. Nothing is read from somebody unknown but
`POST /v1/pair`, and that only while somebody at the computer has the window
open; every miss there is the same 401 after the same wait, and the fifth closes
it. A route added to `daemon/api.rs` is a route on this port too. What
`needs_a_yes` asks a person at the computer about, no device can turn on, and a
route that could do such a thing has to refuse it as `patch` there does.
`geoded` has a token and no list, and neither opens the other.

**An instance on two computers is never half of each.** `sync/` keeps instances the
same between a PC and a laptop that are paired, both ways, when it is on at both
ends. What makes that safe is order, so keep it: the hub writes down who is about to
play before that game may start, and forgets it only when everything that changed
has been handed in (`hub.rs`); the device writes down that the hub has something
newer as it hears of it (`device.rs`); and files are all checked before a list of
what to do with them is written, which is finished at the next start if it was cut
off (`apply.rs`). A world is one thing: changed on both, both are kept. A folder
that is not there is never a delete. An instance's `overrides` stay where they are,
because they hold the commands Geode runs and the switch for the sandbox, and the
switch at the hub is no route's to turn on. `sync/tests.rs` turns two computers off
in the middle of things, over real TLS: a change here that has no such test has not
been tried.

**The keys ship, and the fork notice is what makes that legitimate.**
`DEFAULT_CURSEFORGE_KEY` in `config.rs` and `DEFAULT_CLIENT_ID` in
`auth/mod.rs` are both committed, the way Prism Launcher and PolyMC commit
theirs. Mojang approved the application id on 30 October 2026, first
submission; that approval is keyed to the id rather than to the name, which is
why a fork needs its own *approved*, not merely registered. There is no box to paste a key into anywhere in the app — that
was removed on purpose, because a person who wants to play Minecraft should
never read the word "key" — so withholding one would not protect it, it would
only mean the feature did not work in any build that is still this software.

Three things hold that together, and all three are load-bearing:

- **The comment above each key is a fork notice**, not decoration. Both were
  issued for Geode; CurseForge's terms require a derivative work to use its
  own, and Mojang approves an application id for one application. An id that
  is not on the allow list walks the whole OAuth chain correctly and is
  refused at `login_with_xbox` with a 403, so "registered" is not "approved". Rewrite the
  notice away and what is left is a licence violation with no warning attached.
- **`""` must keep compiling.** It is how a fork builds before its own key
  arrives, and `effective_curseforge_key` / `effective_client_id` layer a
  user-saved value over the built-in one without writing either into
  `config.json` — see the comments there for why seeding `Default` is the bug
  that hid the client id for a week.
- **Revocation lands on the wrong people.** A misused key is revoked from
  everyone using the real Geode, not from whoever misused it. That asymmetry is
  the reason the notice exists and the reason it is worded as a requirement.

This licenses no *other* shared key. A Google client was ruled out for exactly
these reasons and the feature was removed rather than shipped — see
[docs/sharing-and-hosting.md](docs/sharing-and-hosting.md).

**The queue lives in a shared doc, and keeping it true is part of the work —
not a thing to do afterwards.** What to build next is tracked at
<https://claude.ai/code/artifact/2cb49bb1-98b1-44b8-8646-bd91f006d25f>, one row
per *open* item: a status chip, a short title, a sentence or two of why, a
size. It is read by the owner as a statement of fact about this repository, so
a row that disagrees with the code is worse than no row.

It is read on a phone, so it stays small — three columns, a couple of
sentences a row, and no history. The shipped record is the git log, which
cannot go stale, so an item that is done leaves the doc rather than sitting
in it marked Done. Nothing is lost by that: the doc keeps every revision, and
an `atRev` read brings back anything removed.

Edit it through the Claude Docs connector — `read` to see the current state,
`update` to change it. It is not a file in this repository and cannot be
grepped; if you have not read it this session, you do not know what it says.

What that means in practice:

- **Move the row in the same sitting the work moves**, to In progress when you
  pick an item up and out of the doc when it is merged. Not at the end of a
  long session, where it is the thing that gets dropped.
- **A change that invalidates a row's prose invalidates the row.** Half of
  what goes stale here is a row still describing how something used to work —
  Drive sharing survived in this doc for two days after it was deleted from
  the code.
- **An item the owner asks for that has no row gets one**, in the same shape
  as the rest: what is wrong, what it costs, and a size.
- **Finishing something does not only mean removing its row.** Read the rows
  near it. The ones that described the old behaviour are now wrong, and so are
  the notes under *Left on purpose* that the work has since explained.

**The theme is the blue-slate palette** in `src/styles/global.css`
(`--bg: #0b0f14`). It was rethemed once and reverted; do not change it
unprompted. Use the existing CSS variables rather than literal colours.

## Where things are on disk

Everything Geode owns lives under `GEODE_HOME`, else `~/.local/share/geode`.
Deleting it resets the app completely. Libraries, assets and Java runtimes are
shared across instances, so a second 1.21 instance costs megabytes, not
hundreds.

```
config.json  accounts.json  hosts.json
instances/<id>/         instance.json, media/, world-backups/, home/, .minecraft/
servers/<id>/           server.json, share.json, refused.json, held-back.json, held-back/, media/, run/, backups/, probe/
plans/<id>.json         versionless mod lists
versions/<id>/          merged (mc + loader) manifest and jar
transfers/<id>/         a server arriving from another machine, not yet whole
share/  host/           two certificates: for sharing packs, and for geoded
manage/                 a third, and manage.json: the devices that manage this computer
computers/              this one as such a device: its key, and the computers it manages
sync/                   instances that are the same on another computer: hub.json or device.json, base/, seen/, arriving/
libraries/  assets/  natives/<id>/  java/  cache/icons/  logs/
tools/                  geode-probe.jar, and a portable git for BuildTools
```

`logs/` holds Geode's own log, `geode.log` and the one before it,
`geode.old.log`; Minecraft's logs live with each instance and server.

`hosts.json` holds the `geoded` hosts this copy can reach and the token for
each, written owner-only like `accounts.json` — 0600 on Unix, which a test
watches for; on Windows an access list naming this account, Local System and
Administrators with inheritance off, which CI's Windows runner tests and nobody
has checked by hand on an installed copy (`auth/store/winacl.rs`); `remote.rs` is the only thing that opens it, and no
token ever crosses the IPC boundary. Beside each token is the fingerprint of
the one certificate that host may show, unless a public authority vouches for
it (a proxy's, which gets renewed). Both are settled when the host is added,
and the token goes out only after the certificate has been checked. `http://`
is refused for any address but this same computer.
`manage/manage.json` is written the same way. It holds whether this computer can
be managed from other devices, the port, the password as a salted hash, and the
fingerprint of each device let in. The certificate beside it is the one those
devices hold this computer to, so losing it means pairing each of them again.
`computers/` is the other end, on the device: its own key, and for each computer
the one certificate it may show and every address it has been reached at
(`manage/client.rs`). Neither file crosses the IPC boundary, only a name and
whether this device was removed there.
`sync/` is for two computers with the same instances (`sync/`). `hub.json`, on the
one that is managed, says who is playing what, and `device.json`, on the other,
which instance is which on both and what the hub has that is not here. Both are on
the disk before anything goes by them, because what they are for is a computer
that went off. `base/` is what both last had of each instance, `arriving/` what is
on its way and not in place, and `seen/` hashes that only save reading again.
`transfers/<id>/` is deliberately *not* under `servers/`: `server::list` reads
every directory there, so a half-arrived server in it would show in the app as
a real one the moment its `server.json` landed. A folder in `transfers/` is a
transfer whose process died — nothing reads it, and the next attempt at that
server clears it.

A server's `run/` holds the world, `server.properties`, `eula.txt` and
Minecraft's own `whitelist.json`, `ops.json`, `banned-players.json` and
`banned-ips.json`; its `media/` and `backups/` sit *beside* it so a backup is
the server's own data and never sweeps up bookkeeping or a previous backup. `run/client-mods/` is
deliberately a folder no loader reads: a client mod there cannot slow the server
down or crash it on boot, and is still part of the pack players get.
`run/client-files/` is the same idea for a file that is not a mod, and it is the
only way Minecraft's own `options.txt` and keybinds can travel at all — they are
the player's files and exist nowhere on a server's disk. Both go into the pack
under `client-overrides/`, so a launcher installing it on a server leaves them
out, and `pack_rel` in `instance/modpack.rs` is the one place that maps a
server's path to a player's. `share.json` is its own file for a reason worth
knowing — see `server/share.rs`.

Those two folders and `config/` are the **only** places a server's pack takes a
file from, and the admin picks the files inside them one by one —
`share::pack::settings_sent` is the one function that decides what travels, and
the join preview's count, the revision, the admin's picker and the zip all read
it, so they cannot drift. The allowlist is enforced where the pack is built and
not only where the picking is done, because a bug in a picker must not be able
to ship `ops.json`.

## The other top-level directories

- **`agent/`** — a Java agent that reads a server's real Brigadier command tree
  from inside the JVM, so the console can complete mod and plugin commands.
  Built by `./agent/build.sh` into `src-tauri/resources/geode-probe.jar`, which
  is **committed** — rebuild and commit the jar together. Needs a JDK, `curl`
  and `python3`. The Rust side is `server/probe.rs`. See
  [agent/README.md](agent/README.md); it is dense with hard-won constraints
  (ASM must stay shaded, `-javaagent:` must precede `@argfile`).
- **`mobile/`** — the phone app, for looking after servers from away. A Tauri app
  of its own, Android only so far, over `geode_lib` without the `desktop` feature,
  and it starts nothing itself. Its screens are the desktop's, in `src/manage/`, so
  what is only so on a phone belongs in `mobile/src/`: how tall a button is, the
  camera, Android's back button. `npm run dev` in there and `?pretend` shows them
  in a browser with made-up computers behind them. `npm install` is run one folder
  up, and `npm run tauri android build -- --debug --apk` in `mobile/` makes the
  app. `mobile/src-tauri/gen/android` is committed and edited by hand; the filter
  for `geode://manage` in its manifest is the exception, which the build writes
  from `tauri.conf.json`. It asks for the internet and the camera and nothing more,
  and is in no backup, because its data is the key a computer knows it by. Its
  version is the desktop's: `manage.test.mjs` holds all three.
- **`container/`** — a Dockerfile and compose file for headless hosting. GitHub
  builds the image for each release (`container.yml`) and keeps it at
  `ghcr.io/cody-cline/geoded`. It runs the `geoded` binary (`src-tauri/src/bin/geoded.rs`, with
  `src-tauri/src/daemon/`), which reads `GEODE_TOKEN`, `GEODE_LISTEN`,
  `GEODE_MAX_HEAP_MB` and `GEODE_HOME` from the environment, serves REST plus a
  console WebSocket over TLS, and stops its servers properly on SIGTERM. A server that
  exits without being asked to is started again here exactly as in the app
  (`server/run.rs`), which is why that shutdown marks the registry closing
  before it asks anything to stop: a restart that raced a `docker stop` would
  bring a server back with nothing left to watch it. Coming *up*, the host
  starts the servers whose `start_with_host` is on and no others — the switch
  is asked for rather than inferred, because restoring whatever happened to be
  running would also restore one stopped deliberately a minute before the
  machine went down. The app ignores that setting entirely: opening Geode is
  not a machine booting, and *exiting* it stops its servers on purpose —
  closing its window only leaves Geode in the system tray, where they keep
  running (`tray.rs`), and the same rule as the shutdown above holds in the
  other direction: nothing starts after the registry is marked closing, which
  is why `server/run.rs` asks again immediately before it spawns a JVM.
  The certificate is one the host makes for itself in `host/`, and it prints the
  fingerprint when it starts. It is never the one in `share/`: that one answers
  strangers. `GEODE_PLAIN_HTTP=1` turns TLS off for somebody whose own proxy
  does the encrypting, and the host says so when it starts.
  The host starts itself again in a sandbox
  (`daemon/lock.rs`) holding `GEODE_HOME`, the system and the Javas, and each
  server gets one of its own inside that. The process outside only waits, and
  passes on being asked to stop by closing a pipe. Whatever it hands over is
  found without trusting anything in `GEODE_HOME`, where whoever broke in the
  last time could have left a link. A host that cannot do this runs as it is,
  and says so in its log and at `/v1/host`.
  Moving or copying a whole
  server between the app and a host is `server/transfer.rs` with two routes in
  `daemon/api.rs`; its rules — verify by digest, delete nothing until the other
  side is proved complete, and what happens to the server's sharing — are at
  the top of that file.

There was also a `rendezvous/` Cloudflare Worker for resolving share codes. It
is **gone** — retired in favour of sharing directly between the server and its
players, so a share needs no third party at all. If you find a reference to it
anywhere, it is stale.

## Platform reality

Linux is where Geode is developed and the only platform it has been used on at
any length. **Windows has now been run once.** On 26 November 2026 the `nsis`
installer was run by hand on one laptop, an instance was created, and Minecraft
launched and played: Geode fetched its own Temurin 25 JRE, 466 MB of assets and
88 MB of libraries in under twenty seconds, the game window came up on an AMD
GPU, and the instance log held no WARN or ERROR. The installer wrote
`Software\Classes\geode`, an Apps & Features entry and both shortcuts, and
`%APPDATA%\geode` held the instance afterwards.

On 24 December the same laptop ran a portable `geoded`: a Paper 1.21.1 server
in its container, seen there from outside, answered a ping, took a command,
saved its world and stopped. Paper warns there that it cannot look up the
processor and the page file, which is the sandbox and harms nothing. The app's
own window with a sandboxed server behind it has not been tried.

On 25 December it ran Minecraft in the game's sandbox for 28 minutes, with
nobody at it, no administrator and a test program in place of the app: 26.4.1,
1.21.1 with Fabric and voice chat, and 1.12.2 with Forge. The mouse, sound,
screenshots, links in chat, two players hearing each other, a file for a mod and
a server joined from another computer all worked, as many frames a second as
without it. No controller was there and nobody has played for long in it. A
check of the sandbox itself hung: Windows 11 never answers a connection that is
begun before the other side listens, and the Windows Servers GitHub has do.
Since that was fixed, the check has passed on the laptop three times out of three.
Ask GitHub's `windows-11-arm` runner about anything that could differ like that.

That is one launch, one server and one test, on one machine, and it is the
whole of what anybody has done on Windows — keep saying so. macOS has still never been run at
all. Both code paths compile and the whole check suite passes on all three — it
first did on 30 October, nine days after CI was added — but a suite passing is
not somebody having used it, and that is the claim to make rather than implying
otherwise. `main.rs` works around WebKitGTK's DMABUF renderer aborting on
NVIDIA under Wayland by setting `WEBKIT_DISABLE_DMABUF_RENDERER=1` for itself.

One trap that first Windows run exposed, worth knowing before anybody repeats
it: a Claude Code session running inside the Claude desktop app on Windows has
its `AppData` and `HKCU` writes redirected into Claude's own MSIX package
sandbox, even though the shell reports no package identity. An install started
from such a shell never reaches the real profile, and every path, registry and
ACL reading taken from it describes the sandbox. The installer has to be run
from Explorer to be tested at all.

All three are now **built** by `.github/workflows/build.yml`, and that is a
different claim. A release is asked for, never triggered: pushing a tag builds
nothing, and the bundles — the Linux three, a Windows `nsis` installer and a
universal macOS dmg — come from a `workflow_dispatch` run with `release` ticked
and the version typed into `tag`, which is also what makes the git tag. Every
push and pull request runs the whole check suite on all three runners. A green
Windows job means the code compiled, the offline tests passed and an installer
came out; it does not mean the installer was run or the app used. The one
Windows install and launch there has been happened by hand, off a downloaded
release asset, and nothing in CI does it. Nobody has seen the `Info.plist` the
macOS bundler wrote. Keep the two apart in anything you write — "built by CI"
is not "tested on Windows", and one launch is not a platform. What each platform does and does not prove, and which secrets
signing needs, is [docs/releasing.md](docs/releasing.md).

Each platform claims `geode://` from a different thing. Linux claims it twice —
the packaged desktop entry, and a handler entry `deeplink::start` writes on
every launch, because an AppImage or a dev build has no installer to do it.
Windows and macOS claim it once each and only from a bundle:
`Software\Classes\geode` written by the NSIS installer, `CFBundleURLTypes` in
the `.app`'s `Info.plist`. That is why `tauri.windows.conf.json` and
`tauri.macos.conf.json` exist beside `tauri.conf.json` — the bundler drops
targets that do not belong to the platform it runs on, so without them a build
there produces nothing to register. The MSI writes no such registry key, and
macOS cannot register a scheme at runtime at all, so neither is a free
substitute.

## The deeper docs

- [docs/architecture.md](docs/architecture.md) — module map, IPC, event flow.
- [docs/mod-databases.md](docs/mod-databases.md) — why content is federated at
  query time instead of indexed.
- [docs/sharing-and-hosting.md](docs/sharing-and-hosting.md) — the
  `.geodepack` format, what is done, and what remains. Also the record of
  options already evaluated and rejected; read it before reopening one.
- [docs/releasing.md](docs/releasing.md) — what CI builds on each platform,
  what a green run does and does not prove, and the signing secrets the owner
  has to create.
- [agent/README.md](agent/README.md) — the command probe.
