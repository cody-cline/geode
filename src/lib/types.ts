export type Loader = "vanilla" | "fabric" | "quilt" | "neoforge" | "forge";

export const LOADERS: { id: Loader; label: string }[] = [
  { id: "vanilla", label: "Vanilla" },
  { id: "fabric", label: "Fabric" },
  { id: "quilt", label: "Quilt" },
  { id: "neoforge", label: "NeoForge" },
  { id: "forge", label: "Forge" },
];

/** `spiget` is SpigotMC, read through the Spiget index. Plugins only. */
export type Provider = "modrinth" | "curseforge" | "spiget";
/**
 * `world` is CurseForge's own class of project and nothing searches for one —
 * it arrives only when a CurseForge pack turns out to carry a world, which
 * goes to `saves/` rather than being installed as content.
 */
export type ProjectKind =
  | "mod"
  | "modpack"
  | "resourcepack"
  | "shader"
  | "datapack"
  | "plugin"
  | "world";
/**
 * `plugin` only ever applies to a server — instances have no plugins folder.
 * Neither does `clientmod`: a server's Client mods, which it never loads and
 * its players get as ordinary mods.
 */
export type ContentKind =
  | "mod"
  | "resourcepack"
  | "shaderpack"
  | "datapack"
  | "plugin"
  | "clientmod";

export interface GameVersion {
  id: string;
  kind: string;
  releaseTime: string;
}

export interface InstanceOverrides {
  memoryMb?: number | null;
  javaArgs?: string | null;
  javaPath?: string | null;
  width?: number | null;
  height?: number | null;
  fullscreen?: boolean | null;
  preLaunchCommand?: string | null;
  postExitCommand?: string | null;
  quickPlayServer?: string | null;
  /**
   * Environment variables for the game's own process, added to the ones Geode
   * itself was started with rather than replacing them.
   */
  env?: Record<string, string>;
  /** Start a Minecraft that has Log4Shell without closing it. */
  allowLog4shell?: boolean | null;
  /** Start the game with no sandbox around it. */
  allowUnsandboxed?: boolean | null;
  /** Whether the game may use the microphone in its sandbox. Only `false` is no. */
  allowMicrophone?: boolean | null;
  /** A command to run the game through — `gamemoderun`, `mangohud`. */
  wrapperCommand?: string | null;
}

export interface PackSource {
  name: string;
  version: string;
  provider?: string | null;
  projectId?: string | null;
  slug?: string | null;
  iconUrl?: string | null;
  bannerUrl?: string | null;
  summary?: string | null;
  pageUrl?: string | null;
  versionId?: string | null;
}

/**
 * One content file an instance's pack brought, as it brought it.
 *
 * The only thing that tells a pack's mod from one the player added beside it:
 * both are theirs to delete and both get their own update check, so there is
 * nothing on a record to read it off. Absent means nobody recorded it, which
 * makes a pack update add and replace but remove nothing.
 */
export interface PackFile {
  kind: ContentKind;
  fileName: string;
  /** The pack itself shipped it turned off, so it is not the player's choice. */
  off?: boolean;
  provider?: string;
  projectId?: string;
}

export interface LinkReport {
  identified: number;
  unknown: number;
}

export interface Instance {
  id: string;
  name: string;
  mcVersion: string;
  loader: Loader;
  loaderVersion: string;
  /** File name of an uploaded image, inside the instance's media folder. */
  icon?: string | null;
  banner?: string | null;
  /**
   * Absolute paths to those images, resolved by the backend — `null` when none
   * is set or the file has gone. Pass through `convertFileSrc` to display.
   */
  iconPath: string | null;
  bannerPath: string | null;
  /** Why this computer cannot sandbox a game, or null when it can. */
  sandboxMissing: string | null;
  group?: string | null;
  notes: string;
  createdAt: number;
  lastPlayed?: number | null;
  playSeconds: number;
  overrides: InstanceOverrides;
  pack?: PackSource | null;
  /** The content files that pack brought. Absent on an instance from before this was recorded. */
  packFiles?: PackFile[] | null;
  /** The server this was joined from, when it was. */
  joined?: JoinLink | null;
  /** A joined instance keeps its server's server-side mods turned off. */
  serverSideModsOff?: boolean;
  /**
   * The player has stopped the server's settings reaching this instance — with
   * no exceptions, so a file the admin replaces every time stops being
   * replaced too. Nothing on disk changes when it is flipped, and how far the
   * instance has caught up does not move while it is set, so turning it back
   * off applies the whole backlog at once.
   */
  serverSettingsOff?: boolean;
  /** The server revision this joined instance last installed completely. */
  joinedRevision?: string | null;
  /** The joined server's id on the admin's machine, kept apart from its password. */
  joinedServerId?: string | null;
  /**
   * How far this instance has caught up with the server's settings pushes. A
   * synced file is written whole while this is below the push its behaviour
   * was chosen at, and is the player's from then on.
   */
  settingsAt?: number | null;
  /**
   * Synced settings files the server sent that could not be written, by path.
   * Offered again on the next Play whatever behaviour was chosen for them, and
   * what makes an update due at all while one is outstanding.
   */
  settingsOwed?: string[];
  /**
   * The game address this instance's row in servers.dat was last written at,
   * which is how a rename or a move edits that row rather than adding another.
   */
  joinedListingAddress?: string | null;
  /** Whether that row is the player's own, claimed rather than written, so its name is left alone. */
  joinedListingClaimed?: boolean;
  /** What its server says the pack needs, held to half of this computer's memory. A default: the player's own choice wins. */
  joinedMemoryMb?: number | null;
  /** Added by the backend view layer. */
  running: boolean;
  /**
   * How many mods the instance holds: the jars in its `mods/` folder, the ones
   * turned off included, whether or not Geode knows where any of them came
   * from. Resource packs and shaders are not in it.
   */
  modCount: number;
}

export interface ContentItem {
  fileName: string;
  kind: ContentKind;
  name: string;
  version: string;
  enabled: boolean;
  size: number;
  provider?: Provider;
  projectId?: string;
  versionId?: string;
  iconUrl?: string;
  slug?: string;
  dependency: boolean;
  fromDisk: boolean;
  /**
   * Who put this here. A server's own mods can be turned off but not deleted —
   * sharing runs one way, so removing one would only leave the next sync to
   * bring it back. Absent means it is yours.
   */
  origin?: "user" | "server";
  /** File names of installed mods this one needs. */
  requires: string[];
  /** File names of installed mods that need this one. */
  requiredBy: string[];
  /** Arrived as a dependency, and nothing installed still needs it. */
  unused: boolean;
  /** The jar stated its own dependencies, rather than us inferring them. */
  declaresDeps: boolean;
  /** Mod ids this file answers to. Stable where display names are not. */
  modIds: string[];
  /**
   * Which side a mod or client mod belongs on, and who said so. Absent for
   * everything else, which has no sides.
   */
  sided?: Sided;
  /**
   * The admin is keeping this file on the server: no pack it writes carries
   * it, by any route. Only ever true for a server's own mods.
   */
  keepOnServer?: boolean;
  /**
   * This mod's files are looked for without asking which Minecraft version
   * they are for: the box on the row, as the record has it.
   *
   * Only ever set on a mod installed from Modrinth or CurseForge that is the
   * player's own — there is no provider query to relax for a jar added by
   * hand, and a server's mod runs the version the server chose.
   */
  ignoreGameVersion?: boolean;
}

/**
 * Where a mod belongs, and on whose word: the folder first, then the jar, then
 * the listing. A file from a server's pack carries the server's own answer.
 *
 * `saidBy: "nobody"` is the honest answer for a mod every source is silent
 * about — most of NeoForge, and all of CurseForge. The side is `both`, because
 * that is what a loader does with it, and it must not be shown as though
 * something had declared it. `admin` is the admin's own answer, which outranks
 * everything but the folder.
 */
export interface Sided {
  side: "client" | "server" | "both";
  saidBy: "folder" | "admin" | "jar" | "listing" | "server" | "nobody";
}

/** A mod some of a server's mods cannot run without, which it does not have. */
export interface MissingMod {
  /** The mod id, which is all a jar says about it. */
  id: string;
  /** The files that ask for it. */
  wantedBy: string[];
}

/**
 * One of a server's mods that only the platform's listing calls client-side.
 *
 * An offer, never something already done: a listing is an author's tick-box,
 * and a mod moved out of a server on its word alone would simply be missing
 * there. Starting the server moves the ones whose own jars declare it.
 */
export interface ListedClientOnly {
  /** The file as it sits in the mods folder, `.disabled` and all. */
  file: string;
  name: string;
}

/**
 * A file that turned up among a server's mods and plugins, or changed there,
 * while the server ran and that Geode did not put there. The server does not
 * load it and no player gets it until the admin says so.
 */
/** An address at home a server was kept from connecting to. */
export interface Refused {
  to: string;
  /** The last time, in seconds since 1970. */
  at: number;
  /** Whether the admin has been asked about it, which is done once. */
  seen: boolean;
}

export interface HeldBack {
  /** From the server's run directory: `mods/x.jar`. */
  path: string;
  sha256: string;
}

/** How many of those can be asked about at once. Rust refuses more. */
export const HELD_BACK_AT_ONCE = 15;

export interface ProviderRef {
  provider: Provider;
  id: string;
  pageUrl: string;
}

// ---------------------------------------------------------------------------
// Servers
// ---------------------------------------------------------------------------

/** Provenance for one installed plugin or mod. */
export interface ContentRecord {
  fileName: string;
  kind: ContentKind;
  provider: string;
  projectId: string;
  versionId: string;
  name: string;
  versionNumber: string;
  slug?: string | null;
  iconUrl?: string | null;
  dependency: boolean;
  requires?: string[] | null;
  /**
   * What the platform calls this file, when that is not what it is called on
   * disk — a jar added by hand keeps whatever the copy was called. Absent for
   * a file Geode installed itself, which lands under the platform's own name,
   * and for every record written before this was kept.
   */
  providerFileName?: string | null;
}

export interface ServerSettings {
  memoryMb: number;
  javaPath: string | null;
  javaArgs: string | null;
  autoRestart: boolean;
  /** How many rotated logs to keep. `null` keeps everything. */
  keepLogs: number | null;
  /** How many backups to keep. `null` keeps every one ever taken. */
  keepBackups: number | null;
  /**
   * Whether the command probe rides along on this server's JVM.
   *
   * On by default. Off means the console has no idea what commands a mod or
   * plugin registered, which is the price of Geode putting nothing of its own
   * inside the server process.
   */
  readCommands: boolean;
  /** Start a Minecraft that has Log4Shell without closing it. Off by default. */
  allowLog4shell: boolean;
  /** Start it with no sandbox around it. Off by default. */
  allowUnsandboxed: boolean;
  /** Let it connect to other devices on the same network. Off by default. */
  allowHomeNetwork: boolean;
  /**
   * The only ones it may connect to while that is off, as `address:port`. A
   * change counts right away. Absent from a host with an older Geode.
   */
  homeAllowed?: string[];
  /**
   * Whether a headless host starts this server when it starts.
   *
   * Off by default, and asked for rather than inferred. The app ignores it:
   * opening Geode is not the same event as a machine booting.
   */
  startWithHost: boolean;
}

/**
 * What a schedule does when it fires. Adjacently tagged, matching the backend:
 * `{ kind: "backup" }` or `{ kind: "command", value: "say hello" }`.
 */
export type ScheduleAction =
  | { kind: "backup" }
  | { kind: "command"; value: string };

export interface Schedule {
  id: string;
  action: ScheduleAction;
  /** Zero means never, so a half-filled form stays harmless. */
  everyMinutes: number;
  enabled: boolean;
  lastRun: number | null;
}

/** One of a server's logs — the live one, or a rotated archive. */
export interface LogFile {
  name: string;
  size: number;
  modified: number;
  /** The log being written right now, which is never pruned or deleted. */
  current: boolean;
}

/**
 * Where a suspect in a crash report came from, worst first.
 *
 * `frame` is weak on purpose: half the stack of a modded crash belongs to
 * mods that did nothing wrong. `named` is the report saying this mod failed.
 * `suspected` is the loader's own `Suspected Mods` conclusion.
 */
export type CrashEvidence = "frame" | "named" | "suspected";

/** One mod a crash report points at, and what pointed at it. */
export interface CrashSuspect {
  modId?: string;
  name?: string;
  jar?: string;
  evidence: CrashEvidence;
  /** The line the conclusion was drawn from. */
  quote: string;
  /** The installed file to turn off; absent when this instance has no record of it. */
  file?: string;
  enabled: boolean;
}

/** The newest crash report, read for which mod broke. */
export interface CrashReport {
  name: string;
  modified: number;
  description: string;
  exception?: string;
  /** Strongest evidence first. Empty means the report names no mod. */
  suspects: CrashSuspect[];
}

/** One backup of a server's files. Its name is also its timestamp. */
export interface BackupInfo {
  name: string;
  size: number;
  createdAt: number;
}

/**
 * One singleplayer world in an instance's `saves/` folder.
 *
 * `folder` and `name` are two different things and are allowed to disagree:
 * Minecraft derives the folder from the name once, at creation, and suffixes
 * it when it is taken, so a world called "New World" can live in
 * `New World (1)`. `name` is `LevelName`, which is what the game shows;
 * `folder` is this world's identity for every operation, because two worlds
 * can share a name and only one can have a folder.
 */
export interface World {
  folder: string;
  name: string;
  /** Milliseconds since the epoch — the game's own unit, not seconds. */
  lastPlayed?: number;
  /** 0 survival, 1 creative, 2 adventure, 3 spectator. */
  gameMode?: number;
  hardcore: boolean;
  /** The Minecraft version this world was last opened with. */
  version?: string;
  size: number;
  /**
   * Why this folder is not a world Geode can read. Set for a folder with no
   * `level.dat`, or one whose `level.dat` does not parse — it is still listed,
   * because it is sitting in the player's `saves/`.
   */
  trouble?: string;
}

/** A zipped copy of one world, kept outside `.minecraft` beside the instance. */
export interface WorldBackup {
  /** The world this is a copy of, by folder name. */
  world: string;
  name: string;
  size: number;
  createdAt: number;
}

export interface Server {
  /** `name@host` for one on a host: see `where.ts`. */
  id: string;
  name: string;
  /** The host it is on. Left out for one on this computer. */
  host?: string;
  /** File name of an uploaded image, inside the server's media folder. */
  icon?: string | null;
  banner?: string | null;
  /** Absolute paths to those images, resolved by the backend. */
  iconPath: string | null;
  bannerPath: string | null;
  /**
   * The modpack this server was built from, if it was. The same record an
   * instance keeps, so a server made from a pack can show its artwork and link
   * back to its page.
   */
  pack?: PackSource | null;
  /** `paper`, `fabric`, `mohist`, … */
  kind: string;
  mcVersion: string;
  build: string;
  jar: string;
  javaMajor: number | null;
  createdAt: number;
  lastStarted: number | null;
  eulaAccepted: boolean;
  settings: ServerSettings;
  content: ContentRecord[];
  /** Backups and commands this server runs on a timer. */
  schedules: Schedule[];
  notes: string;
  /** Added by the backend view layer. */
  running: boolean;
  /**
   * How many files sit in this server's four content folders — plugins, mods,
   * client mods and datapacks. Counted off the folders, not off `content`:
   * those are provenance records for what Geode installed, so they miss a jar
   * dropped in by hand and keep one deleted behind Geode's back. Use this for
   * any count shown to a reader; `content` answers a different question.
   */
  contentCount: number;
  /**
   * Why this computer cannot sandbox a server and what to do about it, in
   * whole sentences, or null when it can.
   */
  sandboxMissing: string | null;
  /**
   * Whether Geode can keep a server in its sandbox from the other devices on
   * this network, which is what `allowHomeNetwork` turns off.
   */
  keepsFromHome: boolean;
  /**
   * Capabilities of this server rather than of its kind — a Fabric server with
   * Cardboard installed takes Bukkit plugins, which `ServerKindInfo` cannot say.
   */
  takesPlugins: boolean;
  takesMods: boolean;
  canAddCardboard: boolean;
  /**
   * Whether the software is in place and the server can start. Not the same as
   * having a jar: a modern Forge server has none and launches from an argument
   * file instead.
   */
  installed: boolean;
  /** The software's proper name — "NeoForge" rather than the id's "neoforge". */
  kindName: string;
  /**
   * Whether it hosts a world. A proxy does not, so it has nowhere to put
   * datapacks.
   */
  hasWorld: boolean;
  /**
   * Whether Mojang's EULA has to be accepted before this server will start.
   * The same boolean as `hasWorld` today and deliberately not the same field:
   * one is about where a world lives, the other about whose licence applies.
   */
  needsEula: boolean;
  /**
   * The loader its mods are built for — `forge` for a Mohist server, not
   * `mohist`. `null` when it takes no mods at all.
   */
  modLoader?: string | null;
  /**
   * The address this server's links were last taken at, while it is shared;
   * null otherwise. Compared with `ShareStatus.address` to badge a server whose
   * links have gone stale, without opening its Share tab.
   */
  lastLinkAddress: string | null;
}

/**
 * Whether Git is on this machine, and what Geode would do about it.
 *
 * Only Spigot needs it: it is compiled from source rather than downloaded.
 */
export interface GitStatus {
  present: boolean;
  version?: string | null;
  /** True when this is Geode's own copy rather than the machine's. */
  portable: boolean;
  /** One sentence describing what confirming would do. */
  plan: string;
  /** The exact command Geode would run, shown before it runs. */
  command?: string | null;
  /** Whether Geode can finish the job itself once confirmed. */
  automatic: boolean;
  /** What to do by hand, always offered as a way out. */
  manual: string;
}

/**
 * One command a server has, and what may follow it.
 *
 * Read from the server itself rather than guessed at, so a mod's commands and
 * their subcommands appear exactly as vanilla's do.
 */
export interface CommandNode {
  name: string;
  /** Fixed words that may come next. */
  children: CommandNode[];
  /** Argument names that may come next — shown, never completed. */
  args: string[];
}

/** One choice in the "what kind of server" picker. */
export interface ServerKindInfo {
  id: string;
  name: string;
  /**
   * What separates this kind from the others in its group. Written in Rust
   * (`ServerKind::blurb`) rather than here: this list is fetched at runtime,
   * so a table keyed by kind id on this side would be checked by nothing and a
   * kind added to the backend would render with no description.
   */
  blurb: string;
  takesPlugins: boolean;
  takesMods: boolean;
  isProxy: boolean;
}

/** One line of a server's own `server.properties`. */
export interface ServerProperty {
  key: string;
  value: string;
}

export interface ServerLine {
  serverId: string;
  line: string;
  /** `err` is the JVM talking, not the game. */
  stream: "out" | "err";
}

export interface ServerExit {
  serverId: string;
  code: number | null;
  success: boolean;
  /**
   * Whether somebody asked for this exit — Stop, Kill, `stop` typed into the
   * console, or Geode closing. An exit code cannot stand in for it: Paper
   * exits 0 after `Failed to bind to port`.
   */
  askedFor: boolean;
  ranSeconds: number;
  /**
   * Seconds until Geode starts it again, or `null` when it is not going to —
   * somebody asked for this exit, automatic restarts are off, or Geode has
   * given up on it.
   */
  restartInSeconds: number | null;
  /**
   * Which restart this exit causes, or how many were tried before Geode gave
   * up. Zero when automatic restarting is not in play.
   */
  restarts: number;
  /** Set when automatic restarts are on and Geode has stopped trying. */
  gaveUp: boolean;
}

/** A server that is running again, whoever or whatever started it. */
export interface ServerStarted {
  serverId: string;
  pid: number;
  /** Which restart this was, or zero when a person pressed Start. */
  restarts: number;
}

/** One of the four lists Minecraft keeps beside a world. */
export type PlayerListId = "whitelist" | "ops" | "bans" | "ip-bans";

/** One entry on one of those lists. */
export interface PlayerListEntry {
  /**
   * The name **as the server last recorded it**. A Minecraft name can change
   * hands, so this is not necessarily what that account answers to today —
   * which is why the UUID is shown beside it.
   */
  name: string;
  /** What the file is actually keyed by. Empty only for an IP ban. */
  uuid: string;
  ip: string | null;
  /** An operator's permission level, 1 to 4. */
  level: number | null;
  reason: string | null;
  created: string | null;
}

/**
 * What this server's own command tree says it can be asked to do.
 *
 * Read off the Brigadier tree the probe wrote, never off the server kind: a
 * proxy has no whitelist, and a mod or plugin can add or replace commands.
 * `known` false means no tree has been read, and then nothing is offered.
 */
export interface PlayerConsole {
  known: boolean;
  whoIsOnline: boolean;
  whitelistAdd: boolean;
  whitelistRemove: boolean;
  whitelistToggle: boolean;
  op: boolean;
  deop: boolean;
  ban: boolean;
  pardon: boolean;
  banIp: boolean;
  pardonIp: boolean;
  kick: boolean;
}

export interface PlayerLists {
  whitelist: PlayerListEntry[];
  ops: PlayerListEntry[];
  bans: PlayerListEntry[];
  ipBans: PlayerListEntry[];
  /** `white-list` in server.properties. */
  whitelistOn: boolean;
  /**
   * Whether players are authenticated with Mojang, which decides how a name
   * becomes a UUID: Mojang's answer, or the one Minecraft derives itself.
   */
  onlineMode: boolean;
  running: boolean;
  console: PlayerConsole;
}

/**
 * Which way a change went. A running server owns these files, so a change goes
 * through its console; a stopped one does not, so the file is edited directly.
 */
export interface PlayerChange {
  via: "console" | "file";
  /** What the server said, as it said it. Empty when the change went to a file. */
  said: string[];
  lists: PlayerLists;
}

/** Who is on the server now, as its own `/list` reported. */
export interface OnlinePlayers {
  /** `null` when the reply could not be read — then `said` is all there is. */
  players: string[] | null;
  said: string[];
}

// ---------------------------------------------------------------------------
// Plans
// ---------------------------------------------------------------------------

/** One mod in a plan. Carries no version unless somebody picked one. */
export interface PlanMod {
  provider: Provider;
  projectId: string;
  name: string;
  slug?: string | null;
  iconUrl?: string | null;
  /** The one version to use. Absent, a build takes the newest that fits. */
  version?: PlanVersion | null;
}

/** A version picked for a mod on a plan. */
export interface PlanVersion {
  id: string;
  number: string;
}

export interface Plan {
  id: string;
  name: string;
  notes: string;
  createdAt: number;
  updatedAt: number;
  mods: PlanMod[];
}

/**
 * How well one mod fits a candidate target.
 *
 * `native` is a file built for exactly this pair. The middle three are
 * compromises, in roughly ascending order of risk. `missing` is a hard
 * conflict: nothing this mod publishes runs here.
 */
export type Fit =
  | "native"
  | "nearVersion"
  | "connector"
  | "connectorNear"
  | "missing";

export interface ModFit {
  provider: Provider;
  projectId: string;
  name: string;
  fit: Fit;
  /** The game version whose build would be used, when not the target's own. */
  viaVersion?: string;
  /** Where this mod can run instead, when it cannot run here. */
  elsewhere?: string[];
  /**
   * Nothing runs here, but this mod's own box is ticked, so applying carries
   * its newest build over rather than turning it off. Not a `Fit`: it is one
   * person's judgement about one mod, not evidence about a target.
   */
  carried?: boolean;
}

/** One candidate answer: a loader, a game version, and what it costs. */
export interface PlanTarget {
  loader: string;
  gameVersion: string;
  fits: ModFit[];
  /** Mods with nothing published here at all. The ranking's first key. */
  missing: number;
  /** Of those, the ones a ticked box carries over anyway. */
  carried: number;
  /**
   * Of those, the ones that really will not be here afterwards — the number
   * somebody is being asked to accept. Read it rather than working out
   * `missing - carried`: a second copy of a count is what drifts.
   */
  blocked: number;
  connector: number;
  near: number;
  native: number;
  cost: number;
}

export interface UnresolvedMod {
  /**
   * Empty for a jar no platform knows — one dropped into an instance's mods
   * folder by hand. Those have no identity to report, only a name and the
   * reason nothing could be asked about them.
   */
  provider: Provider | "";
  projectId: string;
  name: string;
  reason: string;
}

export interface PlanResolution {
  /** Candidate targets, best first. */
  targets: PlanTarget[];
  unresolved: UnresolvedMod[];
  warnings: string[];
}

export interface BuildReport {
  instanceId: string;
  instanceName: string;
  installed: string[];
  skipped: string[];
}

/** One mod now pointing at a file built for an instance's new target. */
export interface RepointedMod {
  name: string;
  /** The file on disk, which is also what its record says. */
  fileName: string;
  versionNumber: string;
  /** A Fabric build, running on (Neo)Forge through Sinytra Connector. */
  throughConnector: boolean;
  /**
   * The Minecraft version this build is for, when it is not the instance's new
   * one — the neighbouring patch the preview named. Absent is the ordinary
   * case: a build for the target itself.
   */
  viaVersion?: string;
  /**
   * Carried over on a build for a version this instance is not, because this
   * mod's own box is ticked — nothing was published for the new target, and
   * nothing the preview rated as a usable compromise either.
   *
   * Said apart from `viaVersion`, never folded into it. That one is the
   * neighbouring patch the resolver deliberately rates as usable; this is a
   * person's judgement overruling the only evidence there is, and it may not
   * load at all.
   */
  ignoredGameVersion?: boolean;
  /** Dependencies of this mod that did not land, with the reason. */
  skipped?: string[];
}

/**
 * One mod the new target has no file for. Turned off, never deleted — a
 * version bump that could not find a build is no reason to throw away a mod.
 */
export interface StrandedMod {
  name: string;
  fileName: string;
  reason: string;
  /** The jar is off, so the game will not try to load it. */
  off: boolean;
}

/**
 * One file in `mods/` nothing could be looked up for: a jar added by hand, or
 * one a server's pack owns. Left exactly as it is, and named rather than
 * counted as fine.
 */
export interface UncheckedFile {
  fileName: string;
  reason: string;
}

/** What re-targeting an instance did. */
export interface RetargetReport {
  /** The instance it landed on: the one asked about, or the copy. */
  instanceId: string;
  instanceName: string;
  mcVersion: string;
  loader: string;
  loaderVersion: string;
  /** It landed on a copy, and the instance asked about is exactly as it was. */
  appliedToCopy: boolean;
  /** Why a copy was Geode's own choice, when it was. */
  copiedBecause?: string;
  repointed: RepointedMod[];
  stranded: StrandedMod[];
  unchecked: UncheckedFile[];
  /** Sinytra Connector and its companions, when the new target needs them. */
  connector?: string[];
}

/**
 * The same, for a plan built as a server. Client-only mods are installed into
 * the server's Client mods, so `skipped` is only what failed.
 */
export interface ServerBuildReport {
  serverId: string;
  serverName: string;
  installed: string[];
  skipped: string[];
}

export interface Project {
  provider: Provider;
  id: string;
  slug: string;
  name: string;
  summary: string;
  iconUrl?: string | null;
  downloads: number;
  follows: number;
  author: string;
  kind: ProjectKind;
  categories: string[];
  loaders: string[];
  gameVersions: string[];
  updated?: string | null;
  pageUrl: string;
  bannerUrl?: string | null;
  distributionAllowed: boolean;
  /**
   * `required`, `optional` or `unsupported`. Only Modrinth publishes these, so
   * elsewhere they are null and nothing should be concluded from that.
   */
  clientSide?: string | null;
  serverSide?: string | null;
  /**
   * Set client-side, not by the API: install the Fabric build and run it
   * through Sinytra Connector. Always true for a hit only the Fabric search
   * found; on a [`fabricAlso`] project it is the choice the row is showing.
   */
  viaConnector?: boolean;
  /**
   * Both searches turned this up, so it has a build for the target's own
   * loader *and* a Fabric one. The row lets you pick between them.
   */
  fabricAlso?: boolean;
  alsoOn: ProviderRef[];
}

export interface VersionFile {
  url: string;
  filename: string;
  sha1?: string | null;
  sha512?: string | null;
  size?: number | null;
  primary: boolean;
}

export interface ProjectVersion {
  provider: Provider;
  id: string;
  projectId: string;
  name: string;
  versionNumber: string;
  gameVersions: string[];
  loaders: string[];
  releaseType: string;
  published?: string | null;
  downloads: number;
  files: VersionFile[];
  dependencies: { projectId?: string; versionId?: string; kind: string }[];
  blockedReason?: string | null;
}

export interface SearchResults {
  hits: Project[];
  warnings: string[];
}

export type SortBy = "relevance" | "downloads" | "follows" | "newest" | "updated";

export interface SearchQuery {
  query: string;
  kind: ProjectKind;
  gameVersion?: string | null;
  loader?: string | null;
  categories: string[];
  sort: SortBy;
  offset: number;
  limit: number;
  providers?: Provider[] | null;
}

export interface Account {
  id: string;
  username: string;
  kind: "microsoft" | "offline";
  active: boolean;
  needsReauth: boolean;
}

export interface DeviceCodeStart {
  deviceCode: string;
  userCode: string;
  verificationUri: string;
  expiresIn: number;
  interval: number;
  message: string;
}

export interface Config {
  memoryMb: number;
  javaArgs: string;
  javaPath: string | null;
  clientId: string | null;
  /** True when sign-in has an id to use, saved here or compiled in. */
  hasClientId: boolean;
  /** True when that id came from GEODE_CLIENT_ID at build time. */
  clientIdFromBuild: boolean;
  theme: string;
  accent: string;
  hideOnLaunch: boolean;
  /** Closing the window leaves Geode in the tray instead of exiting it. */
  closeToTray: boolean;
  /**
   * Whether the one-time "Geode will keep running in the tray" question has
   * been answered. Rust writes it; nothing in the UI reads or sets it, and it
   * is mirrored here only because this interface is the mirror.
   */
  trayExplained: boolean;
  concurrentDownloads: number;
  /** Ask, when a server's page is opened, about what it was kept from at home. */
  askAboutRefused: boolean;
  showSnapshots: boolean;
  /** The one Geode version "Skip this one" was pressed for, if any. */
  skippedUpdate: string | null;
  hasCurseforgeKey: boolean;
  /** True when the key came from GEODE_CURSEFORGE_KEY at build time. */
  curseforgeKeyFromBuild: boolean;
  /** How players reach this machine for shared servers' packs. */
  share: ShareSettings;
}

// ---------------------------------------------------------------------------
// Sharing a server with players
// ---------------------------------------------------------------------------

export interface ShareSettings {
  /** The one port every shared server's pack is served on. */
  port: number;
  /** `auto` opens the port on the router over UPnP; `manual` leaves it alone. */
  mapping: "auto" | "manual";
  /** Used in links instead of the detected address: a domain, a tunnel's host:port, or an https:// URL. */
  publicAddress: string | null;
}

export type PortMappingStatus =
  | { state: "off" }
  | { state: "searching" }
  | {
      state: "mapped";
      externalIp: string;
      port: number;
      /** `public` should work; the others mean players cannot reach this machine despite the mapping. */
      reachability: "public" | "cgnat" | "doubleNat" | "noIpv4";
    }
  | {
      state: "failed";
      /** `permanentOnly`: the router only grants forwards that never expire, which Geode will not create because a crash would leave the port open for good. */
      reason: "noGateway" | "refused" | "portInUse" | "permanentOnly" | "other";
      detail?: string;
    };

/** A listener that could not start, being tried again on its own. */
export interface ShareRetry {
  /** Attempts that have failed so far, the first one included. */
  attempts: number;
  /** Roughly how long until the next attempt. */
  nextInSeconds: number;
  /** True once it has been failing for about a minute, which is when the admin is told. */
  needsYou: boolean;
}

export interface ShareStatus {
  /** Which router setup the admin chose. Not the same as `mapping.state`: a mapper that never started because nothing listens is `off` in either mode. */
  mode: "auto" | "manual";
  /** With manual router setup, the public address the router reported when asked (nothing is changed on the router), or null if it could not be learned. */
  detected: { ip: string; reachability: "public" | "cgnat" | "doubleNat" | "noIpv4" } | null;
  /** With manual router setup, true while the router is still being asked for the first time, so a null `detected` means nothing yet. */
  asking: boolean;
  /** True while the pack server is listening, which is while any server is shared. */
  listening: boolean;
  port: number;
  /** Why it could not start listening, e.g. the port is already taken. */
  listenError: string | null;
  /** While it is listening: why the part of Geode that players talk to is not in a sandbox, or null when it is in one. */
  unsandboxed: string | null;
  /** While it is listening: how Windows' firewall keeps players out and what to do about it, or null when it lets them in. */
  firewall: string | null;
  /** While something is shared and nothing listens: how trying again is going. Null when nothing is being tried. */
  retry: ShareRetry | null;
  mapping: PortMappingStatus;
  /** The address links use: the public address if one is set, else the router's external IP, else null. */
  address: string | null;
  /** This computer's own address on its network, with the pack port, for players on that network — and for the admin, whose router may refuse to send a connection to `address` back in to itself. Null while nothing listens, or when no local address could be found. */
  localAddress: string | null;
  /** The certificate fingerprint players' Geode pins, as hex. */
  fingerprint: string;
}

/**
 * The pack server going down and coming back, sent once each rather than once
 * an attempt: the Share tab's own line follows `geode://share-status`.
 */
export interface ShareListenNotice {
  /** True on the recovery; false when retrying has gone on long enough to need the admin. */
  listening: boolean;
  port: number;
  /** Attempts that had failed when this was sent. */
  attempts: number;
  /** Why it could not bind; null on the recovery. */
  error: string | null;
}

/**
 * A server whose pack would not build for a player. The player is told only to
 * ask their admin, so this is the only way the admin hears of it.
 */
export interface SharePackFailed {
  serverId: string;
  serverName: string;
  error: string;
}

/**
 * How a server appears in its players' multiplayer list: the name they see,
 * and the address the *game* connects to.
 *
 * That address is not the one packs come down. Packs use Geode's own port;
 * Minecraft connects to the server's server-port, and the two can differ in
 * host as well as port.
 */
export interface Listing {
  name: string;
  /** `play.example.com`, or `play.example.com:25566`. Minecraft's own port is left off. */
  address: string;
}

/** What to offer the admin before they have set a listing. */
export interface ListingSuggestion {
  /** The server's own name. */
  name: string;
  /**
   * A game address worked out from the share address's host and the server's
   * own server-port — `null` when it cannot be worked out, which is when the
   * admin has to be asked rather than given a guess.
   */
  address: string | null;
}

/**
 * A mod a server does not allow its players to run.
 *
 * Named by identity, never by file name, and that is what keeps it safe: a
 * provider and project the player can look up, or the id a jar declares for
 * itself. Resolution runs against the player's own records and their own jars,
 * so an entry holding a path matches nothing.
 *
 * Either identity will do and both may be given; the empty string means "not
 * said". A reason is always required — it is shown to whoever has the mod.
 */
export interface Forbidden {
  /** `modrinth` or `curseforge`, going with `projectId`. Empty when only a mod id was given. */
  provider: string;
  /** The project's id on that site. Empty with an empty provider. */
  projectId: string;
  /** The id a jar declares for itself — `xaerominimap`, not a file name. */
  modId: string;
  /** Why, in the admin's own words, shown to the player whose mod is turned off. */
  reason: string;
}

export interface ServerShareView {
  /** The server's password, `GEODE-XXXXX-XXXXX`, for reading out or typing. */
  code: string;
  /** The `geode://join` link, or null while no address is known to put in it. */
  link: string | null;
  /** The second link, carrying this computer's own address, for players on the same network. Beside `link`, never instead of it. */
  localLink: string | null;
  includeConfig: boolean;
  /**
   * What happens to a player's own changes to the files in the config folder —
   * `null` while the folder is not sent at all. A share that has chosen
   * nothing reads as `"enforce"`, because replacing every file on every update
   * is what sending a config folder has always done.
   */
  configPolicy: ConfigPolicy | null;
  /** False while sharing is stopped; the password is kept. */
  shared: boolean;
  /** Why this server cannot be shared, when it cannot (a proxy, an unsupported loader). */
  unsupported: string | null;
  /** The address this server's links were last taken at, or null if none has been. Compared with `ShareStatus.address` to say that links already sent lead nowhere. */
  lastLinkAddress: string | null;
  /** Set by the admin; `null` means no row is written into anybody's list. */
  listing: Listing | null;
  /** What a player's game gets when they have not chosen for themselves; `null` leaves it to them. */
  playerMemoryMb: number | null;
  suggested: ListingSuggestion;
  /** The address packs come down, shown beside the game address so the two are not confused. */
  packAddress: string | null;
  /** Mods this server does not allow its players to run. Empty unless the admin has said. */
  forbidden: Forbidden[];
}

/**
 * What happens to a player's own changes to a settings file the server sends.
 *
 * - `ship-once` — sent when the player has no copy, and never touched again.
 * - `merge` — sent whole the first time, and afterwards only the settings the
 *   admin changes, spliced into whatever the player has made of the file.
 * - `enforce` — the server's copy replaces the player's on every update.
 */
export type ConfigPolicy = "ship-once" | "merge" | "enforce";

/** One settings file a server has, and what sending it would do. */
export interface SettingsChoice {
  /** Where it is, from the server's run folder. */
  path: string;
  /**
   * Where it lands in a player's instance. The same path, except for a file
   * under `client-files/` — a folder no loader reads, and the only way
   * Minecraft's own `options.txt` can travel, since no server has one. There
   * it is `options.txt`, at the top of the game directory.
   */
  lands: string;
  size: number;
  /** Whether this server's pack carries it today. */
  sent: boolean;
  /**
   * What happens to a player's own changes to it — as it would actually be
   * applied, not as it is stored. A file kept in sync whose format Geode
   * cannot read one setting at a time reads as `"ship-once"`, because that is
   * what it will do.
   */
  policy: ConfigPolicy;
  /** Whether keeping this file in sync is something it can honour. */
  canSync: boolean;
}

/**
 * A path no pack of this server's will carry: one the admin picked, or a file
 * sitting where no pick can reach.
 */
export interface RefusedSetting {
  path: string;
  /** What to tell the admin about it, in a sentence. */
  why: string;
}

/** What the admin picks from: every settings file this server has. */
export interface SettingsPicker {
  files: SettingsChoice[];
  refused: RefusedSetting[];
  /**
   * Whether the whole config folder travels, a file a mod writes for the first
   * time next week included. True until the admin picks anything.
   */
  wholeConfig: boolean;
}

/** One settings file the admin chose to send, and what it should do. */
export interface SettingsPick {
  path: string;
  policy: ConfigPolicy;
}

/**
 * One setting that has moved in a server's own config file since it last
 * published, as the Review screen lists it.
 *
 * `now` is null for a setting the admin took out — the one change here that
 * cannot be undone by changing a value back, so the row is offered switched
 * off. `was` is null for one that is new since, which no player has been sent.
 */
export interface MovedSetting {
  /** The file, relative to the server's run folder and to a player's instance. */
  path: string;
  /** The setting, segment by segment. One segment for a file of one setting per line. */
  key: string[];
  was: string | null;
  now: string | null;
}

/** One setting the admin confirmed, as a push sends it back. */
export interface WantedSetting {
  path: string;
  key: string[];
  value: string | null;
  was: string | null;
}

/** A settings file Geode cannot read one setting at a time. */
export interface UnreadableSetting {
  path: string;
  /** What to tell the admin about it, in a sentence. */
  why: string;
}

/** One setting a server already owns, with the push it went out at. */
export interface PushedSetting {
  path: string;
  key: string[];
  value: string | null;
  was: string | null;
  at: number;
}

/** What has moved in this server's settings files since it last published. */
export interface SettingsReview {
  moved: MovedSetting[];
  unreadable: UnreadableSetting[];
  /** Newest push first. What lets a setting changed and changed back be pushed again. */
  pushed: PushedSetting[];
}

/** One setting the server changed that this instance's own copy did not hold. */
export interface YourSetting {
  path: string;
  key: string[];
  /** What this instance held. Null when it had no such setting and this one was added. */
  had: string | null;
  /** What the server set it to. Null when the server took it out. */
  now: string | null;
}

/** What the last update from a server changed in this instance's settings files. */
export interface LastServerSync {
  /** The server's push this was. */
  at: number;
  /** When it ran, in seconds since the epoch. */
  when: number;
  /** Settings this instance had changed itself, which the update moved. */
  yours: YourSetting[];
  /** How many other settings moved — ones that still held the server's own value. */
  rest: number;
  /** Files a change could not be written to, each naming why. */
  skipped: string[];
}

/** What a server says it is sharing, shown before a player imports. */
export interface PackInfo {
  name: string;
  mcVersion: string;
  loader: string;
  loaderVersion: string;
  mods: number;
  /** Of `mods`, how many only the server needs. */
  serverMods: number;
  serverKind: string;
  /**
   * Settings files the server sends from its own config folder, which land in
   * the instance on import and replace whatever is there again on every
   * update. 0 from a server that sends none, and `null` from a Geode too old
   * to say — which is not the same answer, and must not read as it.
   */
  configFiles: number | null;
  /**
   * Whether those files are the player's to keep once they have them. False
   * from a server that replaces them on every update, and from an older Geode.
   */
  configKept: boolean;
  /**
   * Whether the admin can push an individual setting into them afterwards.
   * Only ever true with `configKept`: the files are the player's, and what the
   * admin changes later reaches them setting by setting rather than by
   * replacing the file. False from an older Geode.
   */
  configPushed: boolean;
  /** Changes exactly when what a player receives changes; empty from an older Geode. */
  revision: string;
  /** The server's id on the admin's machine; empty from an older Geode. */
  serverId: string;
  /**
   * How the server should appear in the player's multiplayer list. Shown
   * before they import, and re-read on every Play so a rename or a move keeps
   * the row in step. `null` from an older Geode, or an admin who set none.
   */
  listing: Listing | null;
}

/** A parsed join link. Opaque to the UI: take it from a preview and pass it back to `joinServer`. */
export interface JoinLink {
  address: { kind: "direct"; host: string; port: number } | { kind: "https"; url: string };
  code: string;
  pin?: string;
}

export type JoinInput = { link: string } | { address: string; code: string };

export interface ExistingInstance {
  id: string;
  name: string;
  passwordChanged: boolean;
  certificateChanged: boolean;
}

export interface JoinPreview {
  info: PackInfo;
  address: string;
  /** `pinned`: matched the link. `domain`: checked by its certificate authority. `firstUse`: typed by hand, trusted now and pinned from here on. */
  verified: "pinned" | "domain" | "firstUse";
  link: JoinLink;
  /** An instance already joined from this server: offer to open it rather than make a second. `passwordChanged` means it was recognised by the server rather than by its password, so opening it saves the new one; `certificateChanged` means this link is for a different certificate than the instance holds. */
  existing: ExistingInstance | null;
}

/** A join that got as far as creating the instance. Anything that went wrong after that is a problem to show, not a failure to retry — retrying would make a second instance. */
export interface JoinOutcome {
  instance: Instance;
  problems: string[];
}

export interface ConnectorSupport {
  supported: boolean;
  /** Game versions Connector covers for this loader, for explaining a no. */
  versionsForLoader: string[];
  /** Slugs installed alongside a Fabric mod. */
  stack: string[];
}

export interface JavaInstall {
  path: string;
  major: number;
  version: string;
  vendor: string;
  managed: boolean;
}

export interface ProgressEvent {
  id: string;
  stage: string;
  detail: string;
  current: number;
  total: number;
  done: boolean;
  error: string | null;
}

/**
 * Something the core has to say that is neither progress nor a failure.
 *
 * Today there is one: a CurseForge author's copy of a file is not
 * distributable, so Geode installed that author's own Modrinth release of the
 * identical file instead. It arrives on its own topic because a pack import, a
 * shared pack's reference and an ordinary install all say it, and their own
 * results come back in three different shapes.
 */
export interface Notice {
  title: string;
  body: string;
}

export interface LogEntry {
  instanceId: string;
  level: string;
  message: string;
  logger?: string;
  thread?: string;
}

export interface ExitEvent {
  instanceId: string;
  code: number | null;
  success: boolean;
  playedSeconds: number;
}

/**
 * Two paired computers with the same instances on both. The one that is managed
 * is the `hub`, the one paired to it the `device`, and a computer is only ever
 * one of the two.
 */
export type SyncRole = "off" | "hub" | "device";

export interface SyncPeer {
  /** On the hub the paired device's id, on the device the computer's. */
  id: string;
  name: string;
  /** This end's switch. */
  on: boolean;
  /** Both ends are on and talking now. */
  connected: boolean;
  /** RFC 3339, the last time both were the same. */
  lastSynced: string | null;
  /** A sentence: why nothing is synced although it is on here. */
  problem: string | null;
}

/**
 * - `same`: both have the same files and are connected.
 * - `copying`: files are on their way, or about to be.
 * - `waiting`: something here has not reached the other, which cannot be reached.
 * - `away`: nothing new here, and the other cannot be reached.
 * - `playing`: it is being played on the other now.
 * - `behind`: the other has changes that are not here, and cannot be reached.
 * - `failed`: the last try did not work. It goes on trying.
 */
export type SyncState =
  | "same"
  | "copying"
  | "waiting"
  | "away"
  | "playing"
  | "behind"
  | "failed";

export interface InstanceSync {
  state: SyncState;
  /** The other computer's name. */
  with: string;
  /**
   * RFC 3339. `waiting`: when both were last the same. `away`: when the other
   * was last heard from. `behind`: when its changes were heard of.
   */
  since: string | null;
  /** Why it `failed`. */
  problem: string | null;
}

export interface SyncStatus {
  role: SyncRole;
  peers: SyncPeer[];
  /** By instance id. One that is not in here is only on this computer. */
  instances: Record<string, InstanceSync>;
}

export interface UpdateCandidate {
  fileName: string;
  name: string;
  provider: Provider;
  projectId: string;
  currentVersion: string;
  newVersionId: string;
  newVersionNumber: string;
  kind: ContentKind;
}

/** A newer version of the pack an instance was built from. */
export interface PackUpdate {
  /** What the instance records itself as being on, so the offer reads as a move. */
  currentVersion: string;
  versionId: string;
  versionNumber: string;
  /** `release`, `beta` or `alpha`, as the platform labels it. */
  releaseType: string;
  published: string | null;
}

/**
 * What updating to a pack version would do, before any of it is done. Every
 * list is names a person would recognise, not paths.
 */
export interface PackUpdatePlan {
  name: string;
  fromVersion: string;
  toVersion: string;
  toVersionId: string;
  mcVersion: string;
  loader: Loader;
  loaderVersion: string;
  fromMcVersion: string;
  fromLoader: Loader;
  /**
   * Why Geode will not do this one in place — a pack version that moved to
   * another Minecraft version or another loader. The whole sentence to show,
   * and the reason not to offer the button.
   */
  refused: string | null;
  arriving: string[];
  departing: string[];
  keeping: string[];
  /**
   * The player's own content this version takes over: a file at a path the
   * pack now writes, which is replaced, and their own copy of a mod the pack
   * now ships, which is turned off. Neither is deleted, and neither is kept.
   */
  takenOver: string[];
  stayingOff: string[];
  /** Nothing records what this instance's pack brought, so nothing is deleted. */
  nothingRecorded: boolean;
}

export interface InstallReport {
  installed: string[];
  skipped: string[];
  /** The folder it went into, which on a server may be Client mods rather than the one asked for. */
  kind: ContentKind;
  /** Whether the Minecraft-version override carried this install, as against having been offered. */
  ignoredGameVersion: boolean;
}

export interface PackPreview {
  name: string;
  version: string;
  summary: string | null;
  mcVersion: string;
  loader: Loader;
  loaderVersion: string;
  fileCount: number;
  /** Which of the three things Geode can read this is. */
  format: "mrpack" | "curseforge" | "prism";
  needsCurseforgeKey: boolean;
}

/**
 * One importable instance inside a folder that is not itself an instance —
 * Prism's own `instances/` directory, most often. `path` is what an import is
 * then asked for, so the picker hands it straight back.
 */
export interface FolderInstance {
  path: string;
  name: string;
  mcVersion: string;
  loader: Loader;
}

// ---------------------------------------------------------------------------
// Exporting: what the instance holds, and what a format would do with it
// ---------------------------------------------------------------------------

/** The formats an instance exports as. Mirrors `instance::export::PackFormat`. */
export type PackFormat = "geodepack" | "mrpack" | "curseforge" | "prism";

/**
 * One of the things an instance holds, as the export dialog lists them.
 * Mirrors `instance::export::Group`.
 */
export type Group =
  | "mods"
  | "config"
  | "resourcePacks"
  | "shaderPacks"
  | "dataPacks"
  | "saves"
  /** Screenshots, logs and crash reports: one thing to decide about, not three. */
  | "logs"
  /** Everything else at the instance's root — `options.txt` and whatever the player put there. */
  | "other";

/** Every group, in the order the dialog shows them. Mirrors `instance::export::ALL`. */
export const GROUPS: Group[] = [
  "mods",
  "config",
  "resourcePacks",
  "shaderPacks",
  "dataPacks",
  "saves",
  "logs",
  "other",
];

/** How much of one group there is to carry. */
export interface GroupTally {
  group: Group;
  files: number;
  bytes: number;
}

/** Whether a format can carry one group as a reference at all, read off the backend's `Carry`. */
export interface GroupCarry {
  group: Group;
  canReference: boolean;
}

/** Which of the three things a pack does with a file. */
export type Travels = "linked" | "named" | "copied";

/** Why a file's bytes travel. */
export type Why = "unknown" | "elsewhere" | "turnedOff" | "blocked" | "duplicate";

/** What a pack would do with one of the instance's content files. */
export interface FileJourney {
  kind: "mod" | "resourcepack" | "shaderpack" | "datapack";
  /** The enabled name, which is how the mods list keys a file. */
  fileName: string;
  disabled: boolean;
  size: number;
  travels: Travels;
  /** Which platform the pack names it on, when it names one. */
  provider: string | null;
  /** Why its bytes travel, when they do. */
  why: Why | null;
}

/** Everything the export dialog needs about one format, from the pass the export itself will make. */
export interface ExportPlan {
  carries: GroupCarry[];
  /**
   * Whether a reference spares the pack the bytes at all. False for a Prism
   * instance zip, where every file travels either way and a reference buys the
   * recipient a name and an update path instead of a smaller download.
   */
  sparesBytes: boolean;
  content: FileJourney[];
  /** The counts the export will report, counted from this very pass. */
  report: ExportReport;
}

/** What an export did with the content it found, so a toast can say it rather than promise something. */
export interface ExportReport {
  /** Files the recipient fetches themselves, from the index or by id. */
  referenced: number;
  /** Files whose bytes travelled because nothing could name them. */
  embeddedUnknown: number;
  /** Files whose bytes travelled although a platform names them, because this format cannot carry a reference to it. */
  embeddedElsewhere: number;
  /** Files whose bytes travelled only because this format cannot say a mod is turned off. */
  embeddedTurnedOff: number;
  /** Files whose bytes travelled because the only platform naming them has third-party downloads turned off by the author. */
  embeddedBlocked: number;
  /** Files whose bytes travelled because the pack already names the same file by the same ids: a second copy of a mod it did link. */
  embeddedDuplicate: number;
  /** Files that could not go into the pack at all, by the nearest readable form of their name. */
  unnameable: string[];
  /** What could not be asked, already in words for the user. */
  trouble: string[];
  /** Who the pack says wrote it, for a format that requires an author; null for one that does not ask. */
  author: string | null;
}

// ---------------------------------------------------------------------------
// Moving and copying a server between machines
// ---------------------------------------------------------------------------

/** What a transfer does to the server it came from. */
export type TransferMode = "copy" | "move";

/** A `geoded` host this machine knows how to reach. Never its token. */
export interface RemoteHost {
  id: string;
  name: string;
  /** Normalised when it was added: a scheme, a host and a port, nothing else. */
  address: string;
}

/**
 * What came of adding a host. `unproven` saved nothing: nobody vouches for the
 * certificate it showed, so the person compares its fingerprint, and adds the
 * host again with that after the address.
 */
export type AddedHost =
  | { kind: "saved"; hosts: RemoteHost[] }
  | { kind: "unproven"; fingerprint: string };

/** A server on one of those hosts. */
export interface RemoteServer {
  id: string;
  name: string;
  kindName: string;
  mcVersion: string;
  running: boolean;
  installed: boolean;
}

/** How big a transfer would be, before anybody commits to it. */
export interface TransferMeasure {
  files: number;
  bytes: number;
  /** What of the above is `backups/`, which is usually most of it. */
  backupFiles: number;
  backupBytes: number;
}

/** A server that arrived and was proved whole, file by file. */
export interface TransferArrived {
  id: string;
  files: number;
  bytes: number;
}

// ---------------------------------------------------------------------------
// Pack links
// ---------------------------------------------------------------------------

/** Whether a link really serves the pack, as Geode found out by fetching it. */
export type PublicCheck = "served" | "webPage" | "redirected" | "unknown";

/** A pack link as the strict parser in Rust read it. The webview never parses one itself. */
export interface PackLinkView {
  /** The host the link's address names, as the parser read it. It may pass the download on to another. */
  host: string;
  hash: string;
}

/** A `geode://pack` link Geode built for a file the sharer put somewhere themselves. */
export interface PackLinkBuilt {
  /** The `geode://pack?url=…&h=…` link to hand over. */
  link: string;
  /** What the URL answered when Geode fetched it from here. */
  check: PublicCheck;
}

/** An import that got as far as creating the instance. The same rule as a join: what it could not fetch is a list beside the instance, not a failure to retry — retrying would make a second instance. */
export interface PackImport {
  instance: Instance;
  problems: string[];
}

/** A pack downloaded from a link and waiting to be imported. */
export interface PackArrival {
  stage: string;
  preview: PackPreview;
}

export interface AppInfo {
  version: string;
  dataDir: string;
  /** Geode's own log. */
  logFile: string;
  platform: string;
  hasClientId: boolean;
}

/** What Settings says about updating Geode, from one check against the releases page. */
export interface UpdateStatus {
  /** The version running right now. */
  current: string;
  /**
   * Whether this build can install an update, which is whether it was compiled
   * with the public key that verifies one. False still means a check ran — off
   * the public releases API rather than the signed manifest — so `available`
   * is as meaningful either way; what it means is that Geode will not fetch or
   * replace anything, and the releases page is offered instead of Install.
   */
  configured: boolean;
  /** The newer version waiting. Null covers "nothing newer" and every reason Geode declined to offer one. */
  available: string | null;
  /** Its release notes, as the manifest or the release gave them. */
  notes: string | null;
  /** The version being skipped, while that skip still means anything. One setting for both modes. */
  skipped: string | null;
  /** Why Install cannot be pressed this minute — a game or a server is running. Always null when `configured` is false, because nothing is going to restart. */
  blocked: string | null;
}
