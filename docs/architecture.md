# How Geode is put together

A map of the codebase for someone (or something) arriving cold. The rules a
change has to respect are in [CLAUDE.md](../CLAUDE.md); this is the layout.

Most modules carry a `//!` header explaining why they exist. Those headers are
the authority — when this document and a module disagree, the module is right.

## The shape of the thing

```
React in the OS webview          src/
    │  invoke("command_name", args)          168 `#[tauri::command]` fns
    │  listen("topic", handler)              events pushed the other way
    ▼
Rust core                        src-tauri/src/
    commands.rs                  the IPC surface: validate, delegate, return
    │
    ├── instances ─────► install/ launch/ meta/ java.rs auth/ instance/
    ├── servers ───────► server/ (+ agent/ for the command probe)
    ├── plans ─────────► plan/
    ├── shares ────────► share/ + deeplink.rs (geode:// links)
    ├── being managed ─► manage/ + daemon/ (from the owner's other devices)
    └── content ───────► providers/  (Modrinth · CurseForge · Spiget)
```

Every command is registered in a single `generate_handler!` in `lib.rs`, which
also owns app setup: it creates `Paths`, loads `Config`, manages `AppState`,
starts the server scheduler ticker, registers the deep-link handler, and puts
Geode in the system tray. Its `WindowEvent::CloseRequested` arm only hands the
close to `tray::on_close_requested`, which hides the window, exits quietly, or
warns first.

Stopping every running game and server is `tray::teardown`, called from
`RunEvent::Exit` and from nowhere else. That is not a tidying-up: `RunEvent::Exit`
is the only event on *every* exit path, and `WindowEvent::Destroyed` — where this
used to live — is not. `app.exit()` sends `Message::RequestExit`, which sets the
event loop's control flow to Exit without touching the window store, so nothing
is destroyed and `Destroyed` never fires; the tray's own "Exit Geode" goes that
way. A window close takes the other route — the window is removed, the store is
empty, and the loop exits — and both converge on `RunEvent::Exit`. Hang teardown
off `Destroyed` again and a tray exit leaves every JVM and every Minecraft server
alive, each one holding a port and writing a world, with nothing attached to read
its log or stop it.

## Foundations

Everything else is built on these, so read them before anything else.

| File | Responsibility |
|---|---|
| `paths.rs` | The on-disk layout, and the only place that knows it. `GEODE_HOME` overrides the root. Also `maven_relative_path` (Maven coordinate → shared library path, refused when it would leave the store), `is_one_name` (what every id is held to) and `is_safe_relative`, used when extracting archives Geode did not create and on every library path a manifest names. |
| `error.rs` | One `Error` enum (thiserror) and `Result<T>`. Variants carry user-facing sentences, including domain cases like "this Microsoft account does not own Minecraft: Java Edition" and `Cancelled`. |
| `net.rs` | The shared `reqwest` client, the `Download` builder (URL, hashes, size, label), and `Progress` — the handle that reports stages and increments, and carries the cancel flag (`check_cancelled`). `Progress::silent` reports nowhere, which is what tests use. |
| `sandbox/` | Running somebody else's program where it reaches only what a `Reach` names. On Linux that is bubblewrap, with Landlock and a seccomp filter for the two things it cannot do: shut out the unix sockets that are in no folder, and forbid making symbolic links. On Windows it is a container like the ones apps from the store run in, made without an administrator by Geode started a second time; on macOS it is `sandbox-exec`. The comment at the top of each file says what it can and cannot keep in. A `Reach` can also say that something in a folder a program may change is only to be read (`fixed`, `fixed_jars`), so what is running cannot change what it is made of. `java` is the way in for a server and for every tool that makes one (BuildTools on Linux only). It also cuts the environment down (`childenv.rs`), and on Windows has the probe tell Java what it may not look up in there. The network is not limited, so whatever listens on this computer's localhost can still be reached, except on Windows, where only a game is let at it (`way_out`), and a program that a server's plugin starts does not even reach that server by the usual address (`Nearby` in `agent/`). On Linux one thing is taken out of it for a running server: a TCP connection to another device at home, until `allow_home_network` is on or the address is in `home_allowed` (`sandbox/home.rs`). The list is read at each try, so a yes counts for a server that is running. UDP is not, because to Linux a packet to such a device looks like an answer to somebody playing there. |
| `firewall.rs` | Windows only. Windows asks nobody about a program in a container that wants to be reached from other computers, and lets nobody in. So this has the same program listen outside one for a moment, which it does ask about, and reads in the firewall's rules whether players may come in, for the line in the server's console and on the Share tab. It never changes a rule. A host has nobody to ask, so there it is only the line, and one in its log. About a game it only asks, once its Multiplayer screen is open, which is when Windows asks about one without a sandbox. Without a yes no world on the local network shows up in there, and nobody joins one that is open to LAN. |
| `events.rs` | The `Events` trait and `EventSink`. The library is meant to emit here rather than to a Tauri handle, "so the same events go to a WebSocket instead" when running headless — see the caveat below. Includes a `Recorder` sink for tests. |
| `desktop.rs` | The desktop app's `EventSink`: one adapter, and the only part of the crate allowed to know a window exists. Every event in the app goes through it, so it is also where each is passed on to the owner's other devices (`Console::pass_on`). Also `ask`, the system dialog a save waits for when it would set a launch command or take a sandbox away. |
| `deeplink.rs` | Getting a `geode://join` link into the app, whichever of three ways the OS delivers it. Holds the one `#[tauri::command]` that lives outside `commands.rs`, `take_pending_join`. |
| `tray.rs` | Geode in the system tray: the icon and its menu, what closing the window means, the two dialogs that stand between a close and a dead server, and `teardown` — the single place games, servers and the pack host are stopped, reached only from `RunEvent::Exit`. App shell, like `deeplink.rs`, and allowed to know a window exists for the same reason. |
| `state.rs` | `AppState`: `Paths`, the HTTP client, the running-game and running-server registries, and the caches (version manifests, Connector support, jar metadata, plan support tables, plan twins). |
| `config.rs` | `config.json` — global defaults, API keys, settings. |
| `remote.rs` | The `geoded` hosts this copy can reach: the list and token in `hosts.json` (owner-only — 0600 on Unix, which a test watches for; on Windows an access list naming this account, Local System and Administrators with inheritance off, which CI's Windows runner tests and nobody has checked by hand on an installed copy, see `auth/store/winacl.rs` — and `HostView` has no token field, so nothing crosses the IPC boundary), the fingerprint each host is held to, the address normaliser, and the thin client for the routes a transfer uses. Adding a host settles whose certificate it shows before the token goes anywhere, and `http://` is refused unless it is this same computer. Not to be confused with `share/host.rs`, which is the listener *players* reach. |
| `logs.rs` | Minecraft's own log files (`logs/latest.log`, gzipped archives) listed, read back and pruned. Deliberately ignorant of whether it is looking at a server or an instance: the caller supplies the directory. |
| `ownlog.rs` | Geode's own log, `logs/geode.log`, in both builds: failed jobs, errors handed to a person, panics, crashes in the window, refused links, and the few background failures nobody is waiting for. Written where an error is handed over rather than by each command, and every line has secrets taken out of it. Not `logs.rs`, which shows Minecraft's. |
| `diagnostics.rs` | Bundling "here is what went wrong" — context first, log second, because a crash in `rendering` means nothing until you know the pack is Fabric 1.21 with Sodium and Iris in it. |

## How work reports itself

Anything slow — an install, a launch, a backup, a plan resolution — is driven by
a `net::Progress` handle created with an id, and the frontend keys off that id.
Ids are namespaced by prefix — `install:`, `plan:`, `plan-build:`, `plan-server:`,
`server:`, `server-content:`, `server-backup:`, `pack:`, `pack-read:`,
`pack-server:`, `export:`, `import:`, `join:`, `link:`, `java:`, `launch:`,
`updates:`, `sync:`, the bare `pack-link` and the bare `git` — so grep for `Progress::new` rather than trusting
this list to stay complete.

- `Progress` emits `ProgressEvent { id, stage, detail, current, total, done,
  error }` on **`geode://progress`**, throttled to about 20 fps because "a
  3000-file asset download would otherwise flood the IPC bridge and stall the
  webview" (`net.rs`). `total == 0` means indeterminate.
- **Cancellation** rides the same id: `Progress::cancel_flag()` is registered in
  `AppState` (`register_cancel`), the `cancel_task` command flips it, and long
  loops call `check_cancelled()`, which returns `Error::Cancelled`.
- Fifteen topics are in use: `geode://progress`, `geode://log`, `geode://exit`,
  `geode://server-log`, `geode://server-started`, `geode://server-exit`,
  `geode://share-status`, `geode://share-listen`, `geode://share-pack-failed`,
  `geode://notice`, `geode://manage-status`, `geode://computer-console`,
  `geode://sync-status`, `geode://instances-changed`, and
  `geode://join-link`. The last is only a nudge — the
  link itself is parked in `AppState`, because a link that starts the app
  arrives before any webview
  exists to hear an event. Every one of them has a subscriber, in
  `src/lib/store.ts` but for two: `DevicesSettings.tsx` hears
  `geode://manage-status` and `src/manage/useServer.ts` hears
  `geode://computer-console`. A topic nothing listens for is a payload the
  webview drops.

The `EventSink` migration is finished, and the headless host is what finished
it: `launch/mod.rs` was the last holdout and now takes an `EventSink` like
everything else, so no code outside the app shell knows a window exists. New
code takes an `EventSink` too — that rule is what lets `geoded` run the same
library with no webview in its dependency tree at all.

## Instances: install and launch

- **`meta/`** resolves what to install. `piston.rs` is Mojang's version
  manifest; `fabric.rs` covers Fabric and Quilt meta APIs; `forge.rs` covers
  Forge and NeoForge, which publish no ready-made launch profile — Geode runs
  their installer's patch processors locally, the way the official installer
  does. The merged result is cached under `versions/<id>/`.
- **`install/`** turns "I want 1.21.4 with Fabric" into a directory tree the JVM
  can run: libraries, assets, natives. `install/content.rs` is the shared engine
  for installing mods, plugins and packs — used by instances *and* servers, and
  the place that refuses to replace a server-owned mod. `install/identity.rs` is
  the only place local bytes become a platform reference: it hashes each file in
  one pass, asks each platform what that file is, and `travel` decides from the
  answer whether a file goes in a pack as a reference or as bytes — including
  refusing to *write* a reference to a file whose author turned third-party
  downloads off, which is the one place that rule lives for a pack being
  exported. `install/blocked.rs` is the other half, for a file being installed:
  where the sha1 CurseForge published about its own file matches a file Modrinth
  holds, the author published those bytes themselves, so their own Modrinth
  release is what installs — recorded as Modrinth, announced to the user, and
  reached from all three places a blocked file is met (a pack import, a
  `.geodepack` reference, an ordinary install). No hash, no match, or a lookup
  that could not be made keeps the refusal, and the last of those says so
  rather than passing a bad minute off as the author's decision. CurseForge's murmur2 is the exception
  to the one pass: it seeds itself with the number of bytes it is about to hash,
  so it is a second read of the same file and is taken only when a key means
  there is somebody to send it to.
- **`java.rs`** finds a usable JVM and downloads a matching Temurin JRE when
  nothing on the system fits (1.16 and below need 8, 1.17 needs 16, 1.18–1.20.4
  need 17, 1.20.5+ need 21).
- **`launch/`** assembles the command line and runs the game. `launch/log.rs`
  parses Minecraft's log4j XML stream back into levelled, filterable entries.
  On Linux the game runs in a sandbox (`launch/sandbox.rs`, over the core in
  `sandbox/`). It can change its own `.minecraft`, except for the jars that are in
  `mods/` when it starts, and a home folder of its own,
  `instances/<id>/home`; it can read what every instance is started from; and
  it has the graphics card, the controllers, the sound and the screen. Six
  things are arranged differently from the obvious way, each because the
  obvious way was a way out:
  - *Sound* goes through `launch/sound.rs`, never straight to the sound server.
    That server can be told to load a plug-in, and it is not in the sandbox:
    PipeWire took any path for one as late as 1.4. PipeWire's own socket is
    not given at all. The same place refuses the microphone, and whatever else
    could be recorded, once `allow_microphone` is `false`; a mod that asks is
    told of in the log. Neither holds for a sound server on another computer,
    which the game reaches by itself.
  - *The screen* has another number inside than outside. X11 also listens at a
    name that is in no folder, which `sandbox/` forbids, and a program that is
    refused there never tries the file.
  - *The message bus* is not there, because it starts programs for whoever
    asks. So a stand-in `xdg-open` (`resources/game/`) hands what the game
    wants opened to Geode, and `gamemoderun` is asked for by bubblewrap on the
    game's behalf. Geode opens web pages, and for anything in the instance's
    `.minecraft` that folder itself: never a file, which would run as the
    player, and never the folder that was named, which a game could swap for a
    file in between. A screenshot is the exception, because people click on its
    name in the chat: Geode reads it and opens a picture that it made anew from
    the dots (`launch/screenshot.rs`), in `cache/opened/`, where no game
    reaches. One at a time, twenty in ten minutes, and what is asked for too
    soon is dropped.
  - *A window to pick a file in* would show what is in the sandbox. So when a
    mod asks LWJGL for one, through tinyfd or since 26.3 through SDL, the agent
    asks Geode (`Outside.picked` in `agent/`), and the system shows its own
    (`launch/files.rs`). The game gets a copy of what was picked, to read. What
    it saves it writes in its own home, and Geode copies that to where the
    player said, each time the game is done writing, and marks it on Windows
    and macOS the way a browser marks a download. A mod chooses the title, the
    name of a new file and which files are shown, but no folder outside its own
    to start in. One window at a time.
  - *A file dropped on the window* cannot be read in there. The system says
    which one it was to the game and not to Geode, and a game can name any file
    there is. So the agent passes the name on (`Outside.outside`), Geode shows it
    with every link followed and asks, and the game gets a copy after a yes. No is
    the answer to Enter and to Space, because the player was playing until then.
    A mod can name files, and they are in one question with others, so what is in
    the game's own folder is never in one, and a name is shown on one line.
    Never asked about are a folder, something hidden, what a system keeps for
    programs (`AppData`, `Library`), what is Geode's, and what the player said no
    to in this game before. Three things in such places are asked about, because
    people drag from there: a `.zip` right in a `resourcepacks`, `shaderpacks` or
    `datapacks` folder, the folder for temporary files, which archive programs
    hand over from, and on a Mac iCloud Drive and `CloudStorage`. Geode says no
    in the same words to all the rest, and to a name with nothing behind it, or
    a game could find out what there is. The game goes on meanwhile. Since 26.3
    Windows hands files to SDL in a way that does not lead into a container, and
    the agent has it use the older one (`Outside.takesFiles`). Tried with whole
    drags onto 1.21.1 and 26.4.1 on Linux and Windows. On a Mac only for 26.4.1:
    1.21.1 does not start on GitHub's, in the sandbox or out of it.
  - *Discord* does not hear from a game, because it also tells whoever asks who
    is signed in, and passes invitations on. A mod that shows what is being
    played talks to `launch/discord.rs`, and Geode shows it: two lines, a time,
    and the pictures that the mod's application has at Discord. Each is written
    anew. Link buttons, invitations to join and pictures from other sites are
    left out, and the mod hears of a made-up player. Nothing of it is logged.
  - *An instance's variables and wrapper command* apply inside only, because an
    imported pack can bring both. Which sockets and folders are given is
    decided from Geode's own environment.

  What it does not stop: the network, and the session the game was handed to
  sign in with. Other devices at home are not kept from a game as they are from
  a server, because joining one of them is what it does. On an X11 desktop any
  program can read what is typed into the others and type for them. Under
  Wayland the same holds only among programs that still use X11, and that is
  every Minecraft before 26.3, the first that prefers Wayland by itself, and
  that one too where the desktop has no `fifo-v1`. Nothing closes this without a
  cost: an X11 server of the game's own cuts copy and paste off both ways, a key
  that X11 does not trust comes without OpenGL, and SDL stays with X11 on a
  desktop without `fifo-v1` because Wayland is slower there. The before-launch
  and after-exit hooks run outside: they are the player's own commands, and no
  pack can set one. Nor can the window alone, since it shows text from
  strangers.
  `needs_a_yes`, on an instance's settings and on a server's, says what to ask
  before a hook is set or changed, a sandbox is turned off, or the devices at
  home are opened to what is in one, and the app asks it in a system dialog the
  window cannot answer (`desktop.rs`). Without a yes nothing in that save is
  written. `geoded` has no window and does not ask: whoever holds its token may
  change this. Not working in there: dragging a folder onto the window, a
  `-javaagent` or any other file named by a path outside the instance, unless
  there is a link to its folder in `.minecraft`, and OBS through its
  `obs-vkcapture` plug-in, whose socket has a name that is in no folder. OBS
  records the window all the same. What a mod starts ends with the game, here and
  on Windows, so the window that Crash Assistant shows after a crash does not
  come. Nor does a mod's window to pick a folder in, or a file by other means
  than those two, as Axiom had before 26.3 and WorldEdit has: it does not open,
  or shows what the game can see.

  On Windows and macOS (`launch/sandbox_elsewhere.rs`) the same is there. The
  game gets the same folders, and the jars in `mods/` only to read.
  Ten things are arranged differently:
  - *Skins* are downloaded into the middle of the assets, which every instance
    reads. So a game is told of an assets folder of its own, with links to the
    shared ones and a real `skins` in it.
  - *Opening a page or a folder*, and picking or dropping a file, goes to Geode
    through a file that the agent writes (`Outside` in `agent/`), under the same
    rules as on Linux.
  - *Discord* has the same stand-in as on Linux. On a Mac it listens in the
    game's folder for temporary files. On Windows mods stop at the first of
    Discord's names, which is Discord, so the agent has them look for a name of
    this game's own, which only its container may open (`Named` in `agent/`). A
    mod with a library of its own for this, as some before 1.13 have, looks past
    that and shows nothing there.
  - *A server on this computer* is out of reach on Windows, where a container
    and what is around it cannot connect to each other. The agent sends such a
    connection to a helper that can: `way_out` in `sandbox/windows.rs`. That is
    TCP through netty, as the game does it, and UDP the way Java does it, which
    is what voice chat mods talk (`sandbox/datagrams.rs`). UDP to a port from
    49152 up is left alone: that is the voice chat of a world open in the same
    game, so on one computer nobody hears the other player in one of those. What
    a mod has open in the game itself is connected to in there.
  - *The mouse* cannot be held by a program in a container on Windows, and a
    game is lent it: `lend_the_mouse` there.
  - *Controllers* are there on Windows only for a program that asks in a newer
    way than most do. SDL can, and is told to by two variables unless the player
    set them. GLFW cannot, so the agent answers for it (`Pads` in `agent/`), and
    only where GLFW has nothing itself. It has what Windows says of an Xbox
    controller to go by. So there are four at most, no wheels or flight sticks,
    a PlayStation controller shows as an Xbox one, its middle button is not
    there, and its directional pad does nothing while two ways are pressed. What
    Minecraft 1.12.2 and older had for controllers, LWJGL 2's own, finds none.
    An older Windows keeps them all from a container, as Server 2022 does and
    2025 and Windows 11 do not, and SDL has dropped the newer way since 3.5,
    which Controlify 4 brings. So as long as a game finds none, on whichever
    Windows, the agent asks Geode, which reads them outside and says which
    buttons are down and where the sticks and triggers are (`launch/pads.rs`,
    `Plugged`). SDL gets that as one of its own virtual joysticks, in whichever
    library a mod brought. Four at most, and what Windows itself does not take
    for a gamepad is left out. One that is plugged in again is now and then not
    seen on Server 2022 until it is plugged in once more: Windows misses it for
    one program and not for another, in the sandbox or out of it. Tried with a
    PlayStation controller; nobody has pressed a button on an Xbox one there, or
    tried Windows 10.
  - *The microphone* is given to a game on both unless `allow_microphone` is
    `false`. macOS asks the player as well, about Geode, because Geode is what
    started the game: `Info.plist` says what for and `Entitlements.plist` lets it
    ask at all. Without the rules in `sandbox/macos.rs` a game in there records
    silence, and one that asks macOS first is told that it may not. With them it
    can bring up macOS' question about the microphone, and no other. Windows
    gives a container the microphone whatever it is told, and has no switch for
    one program. So there it is only the agent that says no (`Unheard`), to the
    two ways a mod has of recording in Java. That is every voice chat mod looked
    at, and not one with a library of its own.
  - *The narrator* looks up on Windows, in a part of the registry that nothing in
    a container can read, where its sound goes, and says nothing without an
    answer. The agent gives it the loudspeaker (`withASpeaker`). That is
    Minecraft since 1.19.3; the narrator of an older one stays silent.
  - *A picture that a mod copies* goes through Geode on Windows, which lets a
    program in a container leave words on the clipboard and nothing else. The
    agent hands over its size and its dots (`Outside.copied`), and
    `launch/picture.rs` puts it there. That is Java's own way of copying. A mod
    with a library of its own, such as Screencopy, leaves an empty clipboard,
    and so does one that copies a file.
  - *Filling the screen* begins in Minecraft up to 1.12.2 with setting the screen
    to the size it already has. Windows refuses a container even that, and the
    game ended over it, so the agent has it go on (`nSwitchDisplayMode` in
    `Probe.java`).

  What a program may do on a Mac beyond its own windows, all that it starts may
  do as well, and no rule of the sandbox is between. A game whose Geode was
  started from a Terminal that may read the keyboard could read what is typed
  into other windows. So Geode has macOS ask about it by its own name whatever
  started it (`answer_for_itself` in `sandbox/macos.rs`), and asks for the
  microphone and nothing else. Somebody who lets Geode itself read the keyboard,
  in System Settings, lets the games read it too.

  Neither takes a wrapper command: the launch is refused rather than started
  without it. Dragging a file onto the window works on neither. Mods that read
  out what the computer is made of are told little of it on Windows, and say so
  in the log. On a Mac a mod cannot put a file in the trash or open one in an
  editor.
- **`instance/`** owns instance CRUD and what an instance holds: `content.rs`
  (tracked content records, `Origin` for whose mod it is, `Sharing` marks),
  `jar.rs` (reading a jar for its name and which `Side` it runs on),
  `modpack.rs` (`.mrpack` and CurseForge zip import/export), `pack_reader.rs`
  (the process of its own, in a sandbox, that opens a pack from somebody else:
  it says what is in it and passes the files back through a pipe, and
  `modpack.rs` and `share/pack.rs` decide what lands where), `export.rs` (what
  an export would carry and what each format would do with it, which is what
  the export dialog is shown before anything is written — and the `Selection`
  of file groups every writer takes), `logs.rs`,
  `multiplayer.rs` (the player's own `servers.dat`, added to without losing a
  byte of it — the same rule as `server/properties.rs`, in binary),
  `replan.rs` (asking the plan resolver which loader and Minecraft version an
  installed instance's mods could run on, which applies nothing), `retarget.rs`
  (actually moving it there: each mod's file found through `plan/build.rs`, a
  mod with none turned off rather than deleted, a jar nothing can be looked up
  for named rather than assumed, and a copy by default when there are worlds to
  lose), and `worlds.rs` (the `saves/` folder: listing, importing, copying,
  renaming, backing up and deleting a world) with `nbt.rs`, the byte-level NBT
  walk it and `multiplayer.rs` share. A world's folder name and its `LevelName`
  are two different things — the game derives the folder once and thereafter
  changes only the name — so a rename writes `LevelName` and leaves the folder
  alone, and the screen shows both. Every operation that reads or writes a
  world refuses while the instance is running or starting, and a launch is
  refused until it is done, because Minecraft holds the
  world open and writes `level.dat` only when it saves; a server can be asked
  to flush first, a client cannot be asked anything. And unlike a server's, a
  world backup is the *whole* world: none of it is re-downloadable, so
  `server/backup.rs`'s thinning rule deliberately does not apply.
- **`connector.rs`** is Sinytra Connector support — running Fabric mods on
  Forge/NeoForge. The canonical example of reading support from what upstream
  actually publishes, as *pairs*, rather than trusting the union of two arrays.
- **`auth/`** is the four-hop Microsoft chain (MSA device code → Xbox Live →
  XSTS → Minecraft token) and `store.rs` persisting accounts. It is the only
  way to sign in: Geode used to adopt a live session from another launcher on
  the machine, which existed solely because signing in needed an application id
  Mojang had not yet approved, and went when that approval arrived.
  Two things in here are about identity rather than sign-in. A sign-in that
  cannot be renewed can still be played *as itself* — `offline_session` keeps
  the account's own UUID, because Minecraft knows a player by UUID and a
  world's character lives at `playerdata/<uuid>.dat`, so adding an offline
  account instead hands you a name-derived UUID and a stranger in your own
  world. It is never reached by falling back; the player is asked. And
  `refresh_msa` keeps "Microsoft says this grant is gone" (`invalid_grant`,
  the one thing that marks the account) apart from "Geode could not reach
  Microsoft" (a 5xx, a timeout, no wifi — which changes nothing on disk),
  because collapsing the two signs people out over a blip.

## Content: `providers/`

"There is no third-party database that indexes both platforms with install-grade
metadata (download URLs, hashes, dependency graphs), so we federate at query
time": `modrinth.rs` and `curseforge.rs` are hit in parallel, normalised into
one model in `mod.rs`, and duplicates merge into a single card installable from
either. `spiget.rs` adds SpigotMC plugins, which have no official API. Why it
works this way, and what else was evaluated: [mod-databases.md](mod-databases.md).

## Plans: `plan/`

A plan is a list of mods with no Minecraft version and no loader attached —
"you collect what you want to play with first, and the launcher works out
afterwards which loader and game version can actually run all of it."

- `resolve.rs` produces that answer, from per-file support pairs.
- `prefer.rs` prefers Modrinth identities over CurseForge ones — a "twin" here
  means one project published on both platforms, not one mod built for two
  loaders. It matters because a mod copied out of a CurseForge pack would
  otherwise need the user's API key when the same file sits on Modrinth needing
  none. (Loader preference is `resolve.rs`'s `LOADER_ORDER`, not this.)
- `pack.rs` reads a published modpack into plan shape; `build.rs` turns a
  resolved plan into a real instance.

Plans live in `plans/<id>.json`, outside `instances/`, because nothing is
downloaded for one and the same plan can be built more than once.

## Servers: `server/`

The largest subsystem, and the one least described anywhere else. A server is
close enough to an instance to feel familiar and different enough to deserve its
own model: no account and no window, but a console, a port, an EULA, and content
that may be plugins, mods, or both at once.

`ServerKind` (`server/mod.rs`) has 14 variants — Vanilla, Paper, Folia, Purpur,
Spigot, Velocity, Waterfall, Fabric, Quilt, NeoForge, Forge, and the hybrids
Mohist, Arclight and Banner. The kind answers several questions that are easy to
confuse for one: which folders it reads (`takes_plugins`, `takes_mods`), and what
to ask a content provider for (`mod_loader`, `plugin_loaders`). A hybrid answers
yes to both folders, which is the whole reason it exists — and its `mod_loader`
is whatever it is actually built on, which is not guessable from the family it
belongs to.

| File | Responsibility |
|---|---|
| `meta.rs` | Where a server's jar comes from. Ten publishers — PaperMC, Purpur, FabricMC, QuiltMC, Forge, NeoForged, MohistMC, Arclight, SpigotMC, Mojang — each with its own shape, normalised to one. Spigot says plainly that it cannot be fetched, because it may not legally be redistributed as a jar. |
| `install.rs`, `installer.rs` | Fetching and running what a kind needs. `LaunchKind::ArgFile` exists because from 1.17 a Forge/NeoForge server has no jar at all — its installer leaves an argument file. |
| `run.rs` | Running a server and its console. The difference from launching the game: stdin stays open, and that pipe *is* the console — how `stop` is sent, and why stopping can be graceful. Holds `ServerRegistry`, and the one public way to start a server: `start` does everything a click on Start does, so the automatic restart is the same act rather than a thinner one. An exit nobody asked for is restarted when `settings.auto_restart` is on, which is why the registry records *who asked* — a `stop` typed into the console is indistinguishable from a crash by the time the process is gone. |
| `properties.rs` | `server.properties`, described in terms of what each setting means rather than its key. |
| `players.rs` | The whitelist, the operators and both ban lists — Minecraft's own `whitelist.json`, `ops.json`, `banned-players.json` and `banned-ips.json`. A running server owns those files, so a change goes through its console and the reply is reported as the server gave it; a stopped server's files are Geode's to write, which is also the only way to set an operator's level. What may be asked of the console comes off `probe.rs`'s tree, never off the server kind. |
| `backup.rs` | A zip of the run directory, kept beside the server, never swept into the next backup. Logs and crash reports are left out. |
| `schedule.rs` | Backups and commands on a timer. One ticker for every server, because "a thousand idle tasks would be a thousand ways to leak one". |
| `git.rs` | Finding Git, and getting it where it is missing — only Spigot needs it, since BuildTools compiles from source. |
| `probe.rs` | The Rust end of the command probe: verifies the agent jar opens as an archive, passes `-javaagent:`, reads the JSON tree back. Also decides which servers and games have Log4Shell and has the same agent close it. See [agent/README.md](../agent/README.md). |
| `from_pack.rs`, `from_plan.rs` | Making a server out of a published modpack or a Geode plan. `kinds_for(loader)` lists the software that can run a given loader's mods, plain loader first, hybrids after. |
| `logs.rs` | The server's view onto the shared log reader. |
| `share.rs` | A server's share state in `servers/<id>/share.json`, kept out of `server.json` on purpose: long jobs load that file and work for minutes, and although they keep what changed meanwhile, a change landing between their last read and their write is still lost, which would quietly undo a replaced password. Stopping renames it to `share.stopped.json`. |
| `held_back.rs` | What a running server put among its own mods, plugins or client files, kept from its players and from its own next start until the admin says yes. The jars that are there when it starts its sandbox keeps from changing (`run::made_of`). Written down before each start in `held-back.json`, beside `run/` where the server cannot write, and what is not on that list goes to `held-back/`, there too. The jars that server software unpacks or makes for itself are written down once it is ready. Everything that asks what players get goes through `withheld`, and every change Geode makes to those folders tells it so. |
| `refused.rs` | The last addresses at home a server was kept from, in `refused.json` beside `run/`. The game only says that it could not connect, so the server's page asks about a new one when it is opened, once, and its Settings list them. They stay behind when the server moves. |
| `transfer.rs` | Moving or copying a whole server to another machine. A tar stream built as it is sent, whose **last** entry is a per-file digest list — so a transfer cut short has nothing to vouch for it and can never be committed. The receiver hashes what it writes, compares both lists both ways, and only then renames `transfers/<id>/` into `servers/`. A move's delete is the mover's own second step, after that. Both sides refuse while the server runs; an id already taken is refused rather than merged or renamed. A copy arrives with no sharing at all, a move carries the password as `share.stopped.json`, and the receiver never accepts a `share.json`. |

## Sharing: `share/`

Two paths, one format. A **personal pack** is a file you hand over yourself —
Geode uploads nothing and hosts nothing. A **server** hands its own setup to the
people who play on it, straight from the admin's machine: "players already need
the server's address to join it, so there is nothing to hide by routing the pack
anywhere else." The admin copies a `geode://join` link and the player opens it.

The format, and what travels:

- `manifest.rs` — the `.geodepack` format. It *is* a `.mrpack` with one extra
  directory: `modrinth.index.json` plus `geode/manifest.json` and `geode/media/`.
  The index instructs; the manifest only annotates. Deleting `geode/` must leave
  a pack Prism installs correctly, and a test enforces that.
- `pack.rs` — export and import: `source_of` (which reference this half names,
  for the files `install/identity.rs`'s `travel` says the index cannot carry),
  `apply_pack` (resolve those references with the recipient's own key), `update`
  (bring a joined instance up to date from its server), `server_mods`.

The admin's side:

- `host.rs` — one TLS listener on one port for *every* server this machine
  shares. "A request names no server; the share code in its `Authorization`
  header is what picks one," so the port reveals nothing and a guessed server id
  gets nobody anywhere. Two routes: `GET /geode/v1/info` and `GET /geode/v1/pack`.
  It runs as a process of its own, in a sandbox, and knows no code, no key and
  no server.
- `answers.rs` — Geode's side of that process: starts it, answers what it asks,
  notices when it dies. `again` is how any such process is started. Everything is
  decided here, and the packs are built here
  into `share/outgoing/`, the one folder the process can read.
- `wire.rs` — what the two may say to each other: a line of JSON each, over the
  process's own input and output. Five questions, and anything else ends it.
- `offline.rs` — a filter on system calls the process puts on itself (Linux).
  See the trap below.
- `service.rs` — the lifecycle. Nothing listens while nothing is shared; the
  first share starts the listener and asks the router, the last unshare stops it
  and gives the port back. Changes are announced so the UI never polls.
- `portmap.rs` — opens the port via UPnP-IGD (`igd-next`). The mapping is
  **leased**, renewed on a timer, and a router that grants only permanent
  mappings gets none, "because nothing can promise the removal will run". It
  reports honestly: a granted mapping still fails under carrier-grade NAT.
- `identity.rs` — this machine's sharing identity: one self-signed certificate,
  **for life**. Regenerating it would invalidate every link ever handed out.
  `geoded` has a second one, made the same way in `host/`, for its own port.
- `server/share.rs` (in `server/`, not here) — a server's share state, in its own
  file beside `server.json`. Not *in* it, because long jobs load `server.json`,
  work for minutes and save the copy they loaded, so replacing a leaked password
  during a backup would be quietly undone and the leaked one would work again.

The player's side:

- `link.rs` — a `geode://join` link carries exactly three things: **where** (the
  admin's `host:port`, or an `https://` URL in front of it), **which** (the share
  code, which is also the secret that lets you in), and **who** (the SHA-256
  fingerprint of the certificate that machine serves).
- `trust.rs` — three ways to trust, by how the address arrived: **pinned** from a
  link (only that fingerprint), **first use** for a typed address (recorded then
  pinned — the weaker case, and why links are what admins copy), and **domain**
  for `https://`, which gets ordinary CA validation because a tunnel presents its
  own certificate. `remote.rs` holds a `geoded` host to the same checks.
- `join.rs` — resolve trust, ask what is shared, show the player, and on their
  say-so import through the same sequence as any other `.geodepack`, so a joined
  server gets origin tagging and reference resolution for free.
- `code.rs` — the code itself, Crockford Base32. It is now a server's password.

And a third path, for a pack that is not a file you hand over and not a server
you can reach: **an address the sharer chose**. They put the file wherever they
already put files, and Geode writes the link. `link.rs`'s `Opened` chooses
between the two kinds of link; `packlink.rs` is `geode://pack`, which carries
where the bytes are and the SHA-256 they must hash to and nothing else;
`fetch.rs` downloads them with no credentials at all, refuses a web page four
ways, and verifies that hash before the existing importer sees the archive.
`commands.rs`'s `build_pack_link` is the other half: it fingerprints the file
on disk, so the link promises the bytes that were exported rather than whatever
the address serves later, and `fetch::probe` fetches that address once from the
sharer's own machine, signed out, because pasting the page a file sits on
instead of a link that downloads it is the usual mistake and is invisible to
the person pasting. Geode hosts nothing and holds no account anywhere, so there
is no host it depends on and none it can be cut off from.

`deeplink.rs` gets the link into the app, which is fiddlier than it sounds: the
OS may start a fresh Geode with the link as its only argument, or hand it to the
running one through single-instance D-Bus, or — on macOS — deliver an Apple Event
with no second process at all. Whether the OS does any of that at all depends on
the bundle: the desktop entry claims the scheme on Linux (written from
`geode.desktop.hbs`, because the bundler's own template drops the `%u` that
carries the link), the NSIS installer writes `Software\Classes\geode` on
Windows, and the macOS `.app` carries `CFBundleURLTypes` in its `Info.plist`.
Only Linux can also claim it at runtime, which is what an AppImage and a dev
build lean on.

This is all done and tested end to end over real TLS; what has *not* been tried
is two different networks. The reasoning, the per-piece status, and the options
already evaluated and rejected: [sharing-and-hosting.md](sharing-and-hosting.md).

## Being managed: `manage/`

The app's own servers, run from a laptop or a phone the owner paired with this
computer. It is off until somebody turns it on, and then it is `geoded`'s
listener and `geoded`'s routes (`daemon/serve.rs`, `daemon/api.rs`) inside the
app's process, on a port of its own, 25591 unless changed, open to the internet.

What differs is who gets in, which is `daemon::Guard`: `geoded` has a token, the
app has a list of devices. Neither opens the other.

- `door.rs` is the list, and everything asked of it. A device is known by the
  fingerprint of a certificate it made itself and shows in the TLS handshake, and
  one that is on no list is hung up on there. Its signature is checked, because a
  certificate is no secret. TLS 1.3 only, and no session is ever resumed: a
  resumed one skips the certificate, so a removed device could come back on it.
  The list is asked again at every request, and whatever a device has open,
  a console included, waits on `Door::gone` and is cut as it comes off.
- **Pairing** is `POST /v1/pair`, the one route for a certificate that is not on
  the list, on a connection that gets one answer. It needs a window somebody at
  the computer opened less than ten minutes ago, the 128-bit code out of the link
  (`link.rs`) or its picture, and the owner's password, which is kept as a PBKDF2
  hash and asked for at no other time. Tries are checked one after the other, or
  a hundred at once would all be checked before the first was counted. The fifth
  miss closes the window.
- `service.rs` keeps what runs in step with what is written down: the listener,
  the port on the router (`share/portmap.rs`, the same as for packs), the
  addresses, and `geode://manage-status`. One loop, which also tries a taken port
  again. Its tests set `quiet` and never reach a router.
- `daemon::Shared` is why a device and the window cannot get in each other's way.
  A route works with the registry of running servers that the app's own commands
  use, so a start, a restore, a delete and a transfer refuse each other whichever
  side each came from. A server deleted from a device makes sharing look again,
  as the window's Delete button does.
- One thing a device cannot do is turn on what the window has to ask a person at
  the computer about (`ServerSettings::needs_a_yes`): a server without its
  sandbox, or with the home network or more addresses on it.

Known limits: a router with UPnP off never says what the public address is, and
then only an address typed for sharing is given to devices. A provider's or a
second router's NAT is reported as a port to forward by hand, which on a
provider's does not help. Nobody has used this between two networks.

### The device's end: `manage/client.rs`

What the window and the phone app (`mobile/`) ask another computer with. It is a
plain API with no Tauri in it, and the commands over it are one line each.

- **Who it talks to.** `share::trust::device_tls` holds a computer to the
  certificate its link named, and shows this device's own only after that one has
  proved itself. An address that belongs to somebody else by now is told nothing.
- **Where it is.** Every address is kept, and all are tried a moment apart, home
  first (`race`). Finding a computer asks it for its addresses again, so a new one
  outside is learnt while the device is at home. A computer whose *port* changed
  is the case this cannot follow, and has to be paired again.
- **What is asked twice.** A read, and anything that never left this device.
  Anything else that was cut off is reported as unknown, because the other
  computer may have done it.
- **A console** is found again by itself, and says so with one topic of its own,
  `geode://console-state`. Lines said in between are not sent again, so that is
  when the screen reads the recent ones.
- The window asks each computer for its servers on every change of screen and
  every fifteen seconds, since nothing announces a change on another machine.

### The same instances on both: `sync/`

For somebody who plays on a PC and goes on from a laptop. On when a switch is on at
both ends, under Settings, Devices. The computer that is managed is the *hub* and
the one that manages it the *device*; a computer is only ever one of them, and the
device does all the asking, at `/v1/sync/…` (`daemon/sync.rs`).

- `index.rs` reads an instance into a list of files and hashes, and
  `instance.json` without `id` and `overrides`. Not in it: `logs/`,
  `crash-reports/`, `world-backups/`, `home/`. Of `options.txt` only the keybinds
  and resource packs count, and a graphics mod's own settings only the first time.
- `plan.rs` compares both with what they had when they were last the same, and is
  nothing but that comparison, so its tests are lists of files. A world changed on
  both is reported and not merged. Of another file changed on both the newer stays
  and the older goes to `instances/<id>/replaced/` for thirty days. A change beats a
  delete. Mods that came from a server or a modpack go as one set, and of any other
  mod changed on both one version stays. Two instances nobody has compared are one
  only when both joined the same server or one is a copy of the other, and then the
  hub's mods are used.
- `apply.rs` puts files in place. They are kept by hash in `sync/arriving/` until all
  are there, so a broken connection goes on where it stopped; then a job is written
  down and done, and found again at the next start if it was cut off. The job goes
  only when the folders are on the disk too: a power cut can take a rename back, and
  the old world would then look like a change. The last gigabyte of a disk is never
  used.
- `hub.rs` has the list, which a device waits on (`/v1/sync/since/{rev}`, a long
  poll that is also how each knows the other is there), and the turns: who is
  playing, or played and has not handed in what changed.
- `device.rs` follows that list, writes down at once what the hub has that is not
  here, and brings one instance at a time to the same, the hub first. Somebody who
  presses Play goes before whatever else is being copied.
- `before_play` in `mod.rs` is what a launch asks. It refuses while the other
  computer plays, and while that one has something newer and cannot be reached
  unless the player said to go on (`anyway`).

Both need the same version of Geode, since an older one would drop a field it does
not know and that would look like a change. Known limits: a computer that was never
reachable while the other played cannot know about it, and says only when it last
heard; two on one hub follow the hub and not each other; a file Windows cannot name
is left alone on both when either is Windows. Tried between two copies on one PC,
never between two machines.

## Frontend: `src/`

React 19 + TypeScript + Vite, zustand for state, CSS modules for styling.

- **Routing** is a `Route` union in `lib/store.ts`, not a router library:
  `library`, `browse`, `plans` and `servers` carry nothing; `plan` carries an id;
  `server` and `instance` carry an id and an optional tab; `settings` an optional
  tab.
- **Views** in `views/`: `Library`, `Browse`, `Settings`, `Plans`, `PlanView`,
  `PlanPacks`, `Servers`, `ServerView`, `InstanceView`. Instance tabs are files
  in `views/instance/` (`ContentTab`, `WorldsTab`, `GraphTab`, `LogsTab`,
  `PackTab`, `SettingsTab`). A server's are not, mostly: `ServerView` renders console,
  automation and settings inline, which is why it is large, and only `ContentTab`
  and `Properties` live in `views/server/` — plus `ShareTab`, the admin's
  sharing screen, and `PlayersTab`, which shows who is online and manages the
  whitelist, the operators and both ban lists. `Browse` doubles as an embedded
  picker for an instance, a plan or a server, via optional props. Sharing also brings `components/JoinModal`
  (the player's side of a `geode://join` link) and `components/StatusNote`.
- **Right-click** is one listener in `components/ContextMenu`, for every screen.
  An instance or a server (`data-thing`) has a menu of its own; any other row
  offers its own buttons (`lib/rowMenu.ts`), and an empty spot offers the
  buttons marked `data-offer`. A text field keeps the webview's menu, which is
  the only one that can paste.
- **Store**: one zustand store in `lib/store.ts` — no context, no persist
  middleware, no per-view store. It holds routing and history, config,
  instances, servers, accounts, live progress and logs, toasts, and a back-handler
  stack (`useBackHandler` is the only sanctioned way to touch that). Data that is
  *not* in the store — plans, projects, content lists, backups, properties — is
  fetched per view with `useState` + `useEffect` and `api.*`.
- **Events in**: `init()` registers a `listen()` subscription per Rust topic —
  nine of them. Console output is capped at 3000 lines, because "a modded
  startup can emit tens of thousands of lines and unbounded retention is how a
  launcher ends up using a gigabyte".
- **IPC**: `lib/api.ts` wraps every `invoke` call in a typed function, one per
  command, and normalises optional arguments to explicit `null` before they cross.
  `lib/types.ts` mirrors the Rust serde types **by hand** — there is no codegen,
  so both sides move together or the frontend reads `undefined`. Note that
  several of those interfaces mirror the *view* structs rather than the stored
  ones: `Instance` is `InstanceView` (which flattens the stored instance and adds
  `running`, `modCount`, artwork paths), `Server` is `ServerView`, and `Config` is
  the output of `Config::redacted()`, which has no key field at all.
- **Styling**: CSS modules per component, with design tokens in
  `styles/global.css` (`--bg`, `--surface`, `--text`, `--accent`, radii,
  shadows, `--sidebar-w`, `--ease`). Use the tokens, not literal colours.
  `styles/global.css` also carries the shared primitives — `.btn` and its
  variants, `.input`, `.select`, `.badge`, `.prose`, `.skeleton` — so reuse
  those rather than restyling a button. The light theme is a token override on
  `:root[data-theme="light"]`; no component rule branches on theme, and
  `applyTheme` overwrites `--accent` at runtime because the accent is a user
  setting.
  `src/dev/Palette.tsx` renders every token and global class for judging a
  palette change; it is reached at `?palette` in the dev server, linked from
  nowhere, and not part of the app. It exists because `npm run dev` alone serves
  a UI with no backend to talk to.

- **Tests**: `npm test` is `node --test src/lib/*.test.mjs`, and today that is
  `share.test.mjs` — 39 tests over `lib/share.ts`, which holds the wording the
  sharing screens use, kept out of the components so it can be tested alone.

Five frontend traps, each a comment in place:

- **`lib/share.ts` may import types only, never a value.** The tests load it
  straight into Node, which has no bundler to resolve the app's extensionless
  imports.

- **`styles/global.css` must be imported before any component module**
  (`main.tsx`), or the bundler emits the global `.input`/`.btn` rules after them
  and they win on equal specificity — silently undoing per-component padding and
  colours.
- **`init()` guards itself with a module-scope `started` flag.** StrictMode
  mounts twice in development and the `listen` subscriptions are never torn
  down, which is how every console line once arrived twice.
- **Two stylesheets are cross-imported on purpose** — `Servers.tsx` uses
  `Library.module.css`, and `views/server/ContentTab.tsx` uses the instance
  one — so the two lists cannot drift. Do not "fix" this by copying the rules.
- **Provider descriptions are untrusted HTML.** Everything goes through
  `renderProviderBody` in `lib/richtext.ts`, which parses detached, drops
  `script`/`style`/`iframe`, and strips `on*` handlers and `javascript:` URLs.
  Never bypass it.

## The pieces outside the app

- **`agent/`** — the Java command probe. `build.sh` targets Java 8 bytecode
  (a server may be running any JVM Geode provisioned), shades ASM via `shade.py`,
  and writes the committed `src-tauri/resources/geode-probe.jar`. Rust embeds
  that with `include_bytes!` — "it has to be there the first time a server
  starts, offline included" — writes it to `<root>/tools/geode-probe.jar`, and
  reads the tree back from `servers/<id>/probe/commands.json`, a folder of its
  own because the server's sandbox has to let it write there. The user can
  switch it off (`ServerSettings.readCommands`): it is the one place Geode runs
  its own code inside somebody's server, so it says so plainly. Off,
  `commands.json` is deleted at the next start, so while the server runs the
  console suggests nothing and the Players tab offers nothing.
- **`container/`** — Dockerfile and compose for headless hosting. Builds
  `geoded` with `--no-default-features`, which is what keeps a webview
  toolchain out of the image: Tauri is behind the `desktop` feature, so the
  headless crate is the library plus `src/bin/geoded.rs` and `src/daemon/`.
  It serves TLS with a certificate it makes for itself and keeps in `host/`,
  and prints the fingerprint when it starts, which is what the app asks about
  when a host is added. `GEODE_PLAIN_HTTP=1` is for somebody whose own proxy
  does the encrypting.
  The token is read by `daemon::Settings` and every route is behind it;
  `GEODE_TOKEN_FILE` names a file holding it and is what the compose file now
  uses, because a server runs as the same user as the host and
  `/proc/<geoded-pid>/environ` outlives `childenv.rs` (a path there is less
  than the secret, though the same user can still open it) — `GEODE_TOKEN` itself is
  still read, and setting both is refused. Docker does not let a program inside
  make a sandbox until it is told to, which the `security_opt` lines in the compose
  file do: no seccomp filter, no AppArmor profile and nothing of `/proc` covered,
  all three or it does not work. Every other right is dropped in return, and
  `container.yml` asks the image whether it has its sandbox before it is published.
  Without those lines the container is the only wall: nothing stands between one
  server in it and the next, the token, or the other devices at home. In its
  sandbox the host locks itself up (`daemon/lock.rs`), which
  hides everything but `GEODE_HOME`, so a link in there to another disk leads
  nowhere: mount the disk there instead. Give a host a `GEODE_HOME` of its own
  too. The default is the app's, with the accounts in it, and a host started there
  says so. A container
  stop stops the servers rather than killing them. A whole server moves or
  copies between the app and a host over two routes of their own
  (`daemon/api.rs`, with `server/transfer.rs` and the app-side `remote.rs`):
  the app drives both directions, because a host cannot reach a desktop
  machine behind NAT; an upload is bounded by one staging directory at a time
  under a 64 GiB ceiling, counted as it lands; and the host never deletes a
  server because somebody downloaded it.

## A server on a host: `hosts.rs`

To whoever owns it a server is the same wherever it runs, so there is one list of
them, one page, and a label that says which computer each is on. Three things
make that so:

- **`server/control.rs` is all of what is done to a server.** Each command about
  one in `commands.rs` only calls the function of that name there, with the
  window's `AppState` and sink. `geoded` has an `AppState` too, so it does the
  same by name: `POST /v1/do/{name}`, in `daemon/whole.rs`, for the holder of its
  token and for nobody else. A command about servers goes in that file and in its
  `calls!` list; `where.test.mjs` fails when a server's page asks for one that is
  not there.
- **The id says where.** `survival@<host>` is `survival` on that host. `hosts.rs`
  gives what comes from a host that name, `src/lib/where.ts` reads it, and
  `api.ts` sends a command to where its server is. No screen has to know.
- **A host tells the window what happens** over one socket, `GET /v1/events`,
  which `hosts.rs` keeps open to each and passes on as events of this app's own,
  the few in `HEARD` and no others. `geode://host-state` says when one is lost and
  when it is back.

What the window has to ask a person about, it asks here for a server there
(`do_on_host`). Files and pictures are sent as bytes, and a picture is kept in
`cache/hosts/` for the window to load. A host shares its own servers with
players, with its own port and certificate; in a container it has to be told its
address at home, in `GEODE_LOCAL_ADDRESS`.

A `rendezvous/` Cloudflare Worker used to sit here, resolving share codes to a
ticket. It was retired once servers could serve their own packs directly — a
share now involves no third party. Treat any surviving mention of it as stale.

## Traps that have already cost somebody a day

Each of these is a comment in the code as well. They are collected here because
they are not guessable, and because the failure is usually silent or late.

- **The client jar needs a second name.** Forge and NeoForge pass
  `-DignoreList=client-extra,${version_name}.jar`, and that match is on the
  *filename* — a jar at `1.21.1.jar` while `version_name` is
  `neoforge-21.1.248` is not excluded, and "the game dies with a
  duplicate-module error before it ever draws a frame" (`install/mod.rs`).
- **Find what an installer left; never reconstruct its path** from a version
  string. "Guessing wrong means a server that installs cleanly and then will
  not start" (`server/installer.rs`).
- **Disk is the source of truth for content.** `instance.json` records only
  provenance, so a hand-dropped jar still appears and a file deleted outside the
  launcher leaves no phantom (`instance/content.rs`).
- **`server.properties` is edited line by line.** It is the server's file, full
  of Mojang's comments and order; a map round-trip returns it sorted and
  stripped (`server/properties.rs`). The frontend's `lib/serverProperties.ts` is
  presentation metadata only and must never invent a key: vanilla rewrites the
  file on shutdown and drops what it does not recognise, so an invented key
  vanishes silently.
- **Never write a download URL into `geode/manifest.json`.** The index is what
  other software reads; duplicating the fact lets the two disagree
  (`share/manifest.rs`).
- **`servers.dat` is uncompressed NBT, and `level.dat` beside it is gzip.** Not
  the same answer for the two files. A row in it also holds keys Geode will
  never know — a real list on this machine carries No Chat Reports' own — so
  rows are kept as the bytes they arrived as and never rebuilt from a known-key
  list, and a file that does not parse whole is never written to
  (`instance/multiplayer.rs`). Related: the pack port is not the game address,
  and must never reach a player's list.
- **Downloads write a `.part` sibling and rename on success,** so an interrupted
  run leaves no truncated jar that looks complete next launch (`net.rs`).
- **`latest.log` is never deleted or pruned** — the server has it open
  (`logs.rs`).
- **Extract nothing without `paths::is_safe_relative`.** It is the zip-slip
  guard for archives Geode did not create: mrpacks, natives, JREs.
- **Trimming must announce itself.** A reader who cannot tell a log was cut will
  reason about a stack trace that was never there (`diagnostics.rs`).

And six more in the sharing code, which is reachable from the whole internet by
design and so has a sharper edge than the rest:

- **A fingerprint alone never authenticates a machine.** "A certificate is
  public — anyone who connects is shown it — so a verifier that only compares
  fingerprints would accept anybody holding a copy. Checking the signature is
  what proves the server also holds the key." Every trust mode still verifies the
  handshake signature (`share/trust.rs`).
- **Refuse cheaply, and identically.** A wrong or missing code is a 401 after a
  short fixed delay, "the same body and the same delay whichever was wrong", and
  nothing is built or read from disk until a code has matched (`share/host.rs`).
- **A port that is handed over is a way out.** The pack host has no network of
  its own, but the port it is given and every connection it accepts belong to the
  real one, and Linux lets a program take such a socket apart and connect it to
  something else: the router, or whatever listens only on this computer. So it
  gives up `connect` and its like before it meets anybody (`share/offline.rs`,
  whose test does it both ways). On Windows and macOS it opens the port itself.
- **Re-parse anything that came back from the webview.** `join_server` runs the
  link through the same strict parser as a link off the internet, because that is
  what it is (`commands.rs`). Likewise `deeplink.rs`: a link is hostile until
  `Link::parse` accepts it.
- **`await` a `PortMapper`'s `stop` before starting another on the same port.** A
  dropped mapper removes its mapping in the background, and that removal "can
  land after the new mapper's add and quietly close the port again"
  (`share/portmap.rs`). Relatedly, stopping a share takes the listener down
  first and the router mapping second, so a download of a just-unshared server
  cannot run on while a slow router is answering (`share/service.rs`).
- **A pack's revision is computed before the pack is written,** from the very
  files it is about to be written from. Computed after, a file that changed
  mid-build would be described by a revision nobody ever sees as stale
  (`share/pack.rs`, where `update`'s eight steps carry their own ordering
  contract).

## Tauri specifics worth knowing

- `tauri.conf.json` sets a CSP and an asset-protocol scope so the webview can
  load images from Geode's data directory. The scope is set in `lib.rs` at
  startup, since the config cannot know about `GEODE_HOME`, and it is only the
  pictures: `instances/*/media/*` and `servers/*/media/*`.
- `capabilities/default.json` grants the window its plugin permissions (picking
  a file, opener, a little window control). Not the dialog plugin's messages,
  which would let it copy the question `desktop.rs` asks. Tauri v2 denies plugin
  commands unless granted; the app's own `#[tauri::command]` handlers need no
  entry.
- `setup` runs before any Tokio runtime exists, so it uses
  `tauri::async_runtime` rather than `tokio::spawn`.
