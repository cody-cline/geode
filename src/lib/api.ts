import { invoke as command } from "@tauri-apps/api/core";
import { placeOf, placeOfJob } from "./where";
import type {
  Account,
  AddedHost,
  AppInfo,
  BackupInfo,
  BuildReport,
  CommandNode,
  Config,
  ConfigPolicy,
  ConnectorSupport,
  ContentItem,
  ContentKind,
  CrashReport,
  DeviceCodeStart,
  ExportPlan,
  ExportReport,
  GameVersion,
  GitStatus,
  Forbidden,
  FolderInstance,
  Group,
  GroupTally,
  HeldBack,
  Refused,
  InstallReport,
  Instance,
  InstanceOverrides,
  JavaInstall,
  JoinInput,
  JoinLink,
  JoinOutcome,
  JoinPreview,
  LastServerSync,
  LinkReport,
  ListedClientOnly,
  MissingMod,
  LogFile,
  OnlinePlayers,
  PackArrival,
  PackFormat,
  PackImport,
  PackInfo,
  PackLinkBuilt,
  PackLinkView,
  PackPreview,
  PackUpdate,
  PackUpdatePlan,
  Plan,
  PlanMod,
  PlanResolution,
  PlayerChange,
  PlayerListId,
  PlayerLists,
  Project,
  ProjectKind,
  ProjectVersion,
  Provider,
  RemoteHost,
  RemoteServer,
  RetargetReport,
  Schedule,
  SearchQuery,
  SearchResults,
  Server,
  ServerBuildReport,
  ServerKindInfo,
  ServerLine,
  ServerProperty,
  ServerSettings,
  ServerShareView,
  SettingsPick,
  SettingsPicker,
  SettingsReview,
  ShareSettings,
  ShareStatus,
  SyncStatus,
  TransferArrived,
  TransferMeasure,
  TransferMode,
  UpdateCandidate,
  UpdateStatus,
  WantedSetting,
  World,
  WorldBackup,
} from "./types";

type Args = Record<string, unknown>;

/** Do one of the server commands on a host, or here when there is none. */
function on<T>(host: string | null, name: string, args: Args = {}): Promise<T> {
  return host === null
    ? command<T>(name, args)
    : command<T>("do_on_host", { host, command: name, args });
}

/** Every command there is. One about a server is done where that server is. */
function invoke<T>(name: string, args?: Args): Promise<T> {
  if (typeof args?.id !== "string") return command<T>(name, args);
  const { host, id } = placeOf(args.id);
  return on<T>(host, name, { ...args, id });
}

/** Backend errors arrive as plain strings; normalise them for the toast layer. */
export function errorMessage(e: unknown): string {
  if (typeof e === "string") return e;
  if (e instanceof Error) return e.message;
  return String(e);
}

export const api = {
  // Config
  getConfig: () => invoke<Config>("get_config"),
  setConfig: (patch: Partial<Record<string, unknown>>) =>
    invoke<Config>("set_config", { patch }),
  appInfo: () => invoke<AppInfo>("app_info"),
  /** Put a crash in the window in Geode's own log. Never rejects: a rejection nobody caught is one of the things this reports. */
  logWindowFailure: (message: string) =>
    invoke<void>("log_window_failure", { message }).catch(() => {}),

  // Updating Geode itself. `checkForUpdate` reaches the network and says
  // nothing more than what is waiting; `installUpdate` is the only call that
  // replaces anything, and it refuses while a game or a server is running.
  checkForUpdate: () => invoke<UpdateStatus>("check_for_update"),
  installUpdate: () => invoke<void>("install_update"),

  systemMemoryMb: () => invoke<number>("system_memory_mb"),

  // Versions
  listGameVersions: (includeSnapshots: boolean) =>
    invoke<GameVersion[]>("list_game_versions", { includeSnapshots }),
  listLoaderVersions: (loader: string, gameVersion: string) =>
    invoke<string[]>("list_loader_versions", { loader, gameVersion }),

  // Instances
  listInstances: () => invoke<Instance[]>("list_instances"),
  getInstance: (id: string) => invoke<Instance>("get_instance", { id }),
  createInstance: (
    name: string,
    gameVersion: string,
    loader: string,
    loaderVersion: string,
  ) =>
    invoke<Instance>("create_instance", {
      name,
      gameVersion,
      loader,
      loaderVersion,
    }),
  updateInstance: (
    id: string,
    patch: {
      name?: string;
      group?: string | null;
      notes?: string;
      gameVersion?: string;
      loader?: string;
      loaderVersion?: string;
      overrides?: InstanceOverrides;
    },
  ) => invoke<Instance>("update_instance", { id, patch }),
  deleteInstance: (id: string) => invoke<void>("delete_instance", { id }),
  duplicateInstance: (id: string, name: string) =>
    invoke<Instance>("duplicate_instance", { id, name }),
  /**
   * Move an instance to a different Minecraft version or loader, re-pointing
   * its mods at files built for it.
   *
   * `toCopy` says which instance it lands on: `true` a copy, `false` this one,
   * and `null` leaves it to Geode, which copies whenever there is something a
   * one-way change would cost — worlds in it, or a server that decides its
   * version. The report says which happened and why.
   */
  retargetInstance: (
    id: string,
    loader: string,
    gameVersion: string,
    toCopy: boolean | null,
  ) =>
    invoke<RetargetReport>("retarget_instance", {
      id,
      loader,
      gameVersion,
      toCopy,
    }),
  instanceFolder: (id: string) => invoke<string>("instance_folder", { id }),
  /**
   * Set or clear an instance's icon or banner. `source` is a path on disk; the
   * backend copies it into the instance's own media folder. `null` clears it.
   */
  setInstanceImage: (
    id: string,
    slot: "icon" | "banner",
    source: string | null,
  ) => invoke<Instance>("set_instance_image", { id, slot, source }),
  setServerImage: (
    id: string,
    slot: "icon" | "banner",
    source: string | null,
  ) => {
    const at = placeOf(id);
    if (at.host === null) return invoke<Server>("set_server_image", { id, slot, source });
    return source === null
      ? invoke<Server>("clear_server_image", { id, slot })
      : command<Server>("set_picture_on_host", { host: at.host, id: at.id, slot, source });
  },

  // Content
  listContent: (id: string, kind: ContentKind) =>
    invoke<ContentItem[]>("list_content", { id, kind }),
  setContentEnabled: (
    id: string,
    kind: ContentKind,
    file: string,
    enabled: boolean,
  ) => invoke<string>("set_content_enabled", { id, kind, file, enabled }),
  /** Turn a joined instance's server-side mods on or off; resolves to how many changed. */
  setServerSideMods: (id: string, on: boolean) =>
    invoke<number>("set_server_side_mods", { id, on }),
  /** Let this server's settings changes reach a joined instance, or stop them. Nothing on disk changes either way. */
  setServerSettingsAllowed: (id: string, on: boolean) =>
    invoke<void>("set_server_settings_allowed", { id, on }),
  /** What the last update from this instance's server changed in its settings files; null until one has. */
  lastServerSync: (id: string) =>
    invoke<LastServerSync | null>("last_server_sync", { id }),
  /** Put one setting back to what this instance had; resolves to what is left of the report. */
  changeSettingBack: (id: string, path: string, key: string[]) =>
    invoke<LastServerSync>("change_setting_back", { id, path, key }),
  removeContent: (id: string, kind: ContentKind, file: string) =>
    invoke<void>("remove_content", { id, kind, file }),
  addLocalContent: (id: string, kind: ContentKind, files: string[]) =>
    invoke<number>("add_local_content", { id, kind, files }),
  installContent: (
    id: string,
    provider: Provider,
    projectId: string,
    versionId?: string,
    viaConnector?: boolean,
    ignoreGameVersion?: boolean,
  ) =>
    invoke<InstallReport>("install_content", {
      id,
      provider,
      projectId,
      versionId: versionId ?? null,
      viaConnector: viaConnector ?? null,
      ignoreGameVersion: ignoreGameVersion ?? null,
    }),
  /**
   * Look for one mod's files without asking which Minecraft version they are
   * for, or stop doing that. Nothing on disk changes — the next question Geode
   * puts to the provider does.
   */
  setContentIgnoreGameVersion: (
    id: string,
    kind: ContentKind,
    file: string,
    ignore: boolean,
  ) =>
    invoke<void>("set_content_ignore_game_version", {
      id,
      kind,
      file,
      ignore,
    }),
  connectorSupport: (gameVersion: string, loader: string) =>
    invoke<ConnectorSupport>("connector_support", { gameVersion, loader }),
  installModpack: (
    provider: Provider,
    projectId: string,
    versionId?: string,
    name?: string,
  ) =>
    invoke<Instance>("install_modpack", {
      provider,
      projectId,
      versionId: versionId ?? null,
      name: name ?? null,
    }),
  /** Whether the platform has a newer version of the pack this instance was built from. */
  checkPackUpdate: (id: string) =>
    invoke<PackUpdate | null>("check_pack_update", { id }),
  /**
   * What updating to that version would do, before any of it is done. Downloads
   * the pack to read it and leaves it cached, so applying does not fetch it
   * twice. Progress id `packplan:<instance id>`.
   */
  planPackUpdate: (id: string, versionId: string) =>
    invoke<PackUpdatePlan>("plan_pack_update", { id, versionId }),
  /**
   * Brings the instance up to that version in place. What did not land comes
   * back beside the instance rather than instead of it, so a part-finished
   * update still launches. Progress id `packupdate:<instance id>`.
   */
  applyPackUpdate: (id: string, versionId: string) =>
    invoke<PackImport>("apply_pack_update", { id, versionId }),
  linkUntrackedContent: (id: string) =>
    invoke<LinkReport>("link_untracked_content", { id }),
  checkContentUpdates: (id: string) =>
    invoke<UpdateCandidate[]>("check_content_updates", { id }),
  applyContentUpdate: (
    id: string,
    provider: Provider,
    projectId: string,
    versionId: string,
  ) =>
    invoke<InstallReport>("apply_content_update", {
      id,
      provider,
      projectId,
      versionId,
    }),

  // Browse
  searchProjects: (query: SearchQuery) =>
    invoke<SearchResults>("search_projects", { query }),
  getProject: (provider: Provider, id: string) =>
    invoke<Project>("get_project", { provider, id }),
  getProjectDescription: (provider: Provider, id: string) =>
    invoke<string>("get_project_description", { provider, id }),
  getProjectVersions: (
    provider: Provider,
    id: string,
    gameVersion?: string | null,
    loader?: string | null,
  ) =>
    invoke<ProjectVersion[]>("get_project_versions", {
      provider,
      id,
      gameVersion: gameVersion ?? null,
      loader: loader ?? null,
    }),
  getCategories: (kind: ProjectKind) =>
    invoke<string[]>("get_categories", { kind }),

  // Plans
  listPlans: () => invoke<Plan[]>("list_plans"),
  getPlan: (id: string) => invoke<Plan>("get_plan", { id }),
  createPlan: (name: string) => invoke<Plan>("create_plan", { name }),
  savePlan: (plan: Plan) => invoke<Plan>("save_plan", { plan }),
  deletePlan: (id: string) => invoke<void>("delete_plan", { id }),
  resolvePlan: (id: string) => invoke<PlanResolution>("resolve_plan", { id }),
  /**
   * The same question asked of an installed instance: which loaders and
   * Minecraft versions could run the mods it already has. Read-only — it
   * answers and applies nothing.
   */
  resolveInstance: (id: string) =>
    invoke<PlanResolution>("resolve_instance", { id }),
  buildPlan: (
    id: string,
    loader: string,
    gameVersion: string,
    name?: string,
  ) =>
    invoke<BuildReport>("build_plan", {
      id,
      loader,
      gameVersion,
      name: name ?? null,
    }),
  /**
   * Build a plan as a server instead of an instance. Refused, with the reason,
   * for targets that cannot be one — the rule lives in the backend so it
   * cannot drift.
   */
  createServerFromPlan: (
    id: string,
    loader: string,
    gameVersion: string,
    host: string | null,
    name?: string,
  ) =>
    on<ServerBuildReport>(host, "create_server_from_plan", {
      id,
      loader,
      gameVersion,
      name: name ?? null,
    }),
  /**
   * Which server software could run this modpack. Answered from the published
   * version's loader rather than by downloading it, so the choice can be
   * offered before committing to the download.
   */
  serverKindsForPack: (
    provider: Provider,
    projectId: string,
    versionId?: string,
  ) =>
    invoke<ServerKindInfo[]>("server_kinds_for_pack", {
      provider,
      projectId,
      versionId: versionId ?? null,
    }),
  /** Install a modpack as a server rather than as an instance. */
  createServerFromModpack: (
    provider: Provider,
    projectId: string,
    kind: string,
    versionId: string | undefined,
    host: string | null,
    name?: string,
  ) =>
    on<ServerBuildReport>(host, "create_server_from_modpack", {
      provider,
      projectId,
      versionId: versionId ?? null,
      kind,
      name: name ?? null,
    }),
  packContents: (
    provider: Provider,
    projectId: string,
    versionId?: string,
  ) =>
    invoke<PlanMod[]>("pack_contents", {
      provider,
      projectId,
      versionId: versionId ?? null,
    }),

  // Servers
  serverKinds: () => invoke<ServerKindInfo[]>("server_kinds"),
  /**
   * Every command this server has, as the server itself reported them.
   *
   * Covers vanilla, mods and plugins alike. Empty until the server has run
   * once, since nothing outside a running server knows a mod's commands.
   */
  serverCommands: (id: string) => invoke<CommandNode[]>("server_commands", { id }),
  // Worlds. Every one of these but the two listings refuses while the game is
  // running, because Minecraft holds its world open and only writes level.dat
  // when it saves. The refusal is the backend's and says so in words, so
  // nothing here has to repeat the reason.
  listWorlds: (id: string) => invoke<World[]>("list_worlds", { id }),
  /**
   * Change the name the game shows for a world — `LevelName` inside its
   * `level.dat`. The folder it lives in is deliberately left alone, which is
   * what Minecraft itself does when a world is renamed in-game.
   */
  renameWorld: (id: string, folder: string, name: string) =>
    invoke<World>("rename_world", { id, folder, name }),
  copyWorld: (id: string, folder: string, name: string) =>
    invoke<World>("copy_world", { id, folder, name }),
  /** Take a world from a zip or a folder. Refused if it holds no `level.dat`. */
  importWorld: (id: string, path: string) =>
    invoke<World>("import_world", { id, path }),
  /**
   * Delete a world, after backing it up. The backup is not optional and the
   * one returned is the copy that was kept — tell the player where it is.
   */
  deleteWorld: (id: string, folder: string) =>
    invoke<WorldBackup>("delete_world", { id, folder }),
  listWorldBackups: (id: string) =>
    invoke<WorldBackup[]>("list_world_backups", { id }),
  backUpWorld: (id: string, folder: string) =>
    invoke<WorldBackup>("back_up_world", { id, folder }),
  restoreWorld: (id: string, folder: string, name: string) =>
    invoke<World>("restore_world", { id, folder, name }),
  deleteWorldBackup: (id: string, folder: string, name: string) =>
    invoke<void>("delete_world_backup", { id, folder, name }),

  // Log files. An instance's and a server's are the same files in different
  // folders, so the two sets of bindings are deliberately identical in shape.
  listInstanceLogs: (id: string) => invoke<LogFile[]>("list_instance_logs", { id }),
  readInstanceLog: (id: string, name: string) =>
    invoke<string>("read_instance_log", { id, name }),
  deleteInstanceLog: (id: string, name: string) =>
    invoke<void>("delete_instance_log", { id, name }),
  /**
   * The newest crash report, read for which mod broke — `null` when the game
   * has never crashed here. Each suspect says what the evidence was and
   * quotes the line it came from; an empty list means the report names no mod.
   */
  instanceCrash: (id: string) => invoke<CrashReport | null>("instance_crash", { id }),
  /**
   * A pasteable report: what is installed, the crash report if there is one,
   * and the log — with a prompt on top asking for the cause rather than a
   * guess. `live` is the console's own text, used only when no log file has
   * anything in it.
   */
  instanceReport: (id: string, logName?: string, live?: string) =>
    invoke<string>("instance_report", {
      id,
      logName: logName ?? null,
      live: live ?? null,
    }),
  serverReport: (id: string, logName?: string, live?: string) =>
    invoke<string>("server_report", {
      id,
      logName: logName ?? null,
      live: live ?? null,
    }),
  /** Whether compiling Spigot is possible here, and what would make it so. */
  gitStatus: () => invoke<GitStatus>("git_status"),
  /** Only ever after the user has read `plan` and said yes. */
  installGit: () => invoke<GitStatus>("install_git"),
  serverVersions: (kind: string) =>
    invoke<string[]>("server_versions", { kind }),
  /** The ones on this computer. */
  listServers: () => invoke<Server[]>("list_servers"),
  listServersOnHost: (host: string) => invoke<Server[]>("list_servers_on_host", { host }),
  /** The last lines a server on a host said, oldest first. */
  recentServerLines: (id: string) => invoke<ServerLine[]>("recent_server_lines", { id }),
  getServer: (id: string) => invoke<Server>("get_server", { id }),
  createServer: (host: string | null, name: string, kind: string, version: string) =>
    on<Server>(host, "create_server", { name, kind, version }),
  deleteServer: (id: string) => invoke<void>("delete_server", { id }),
  updateServer: (
    id: string,
    patch: {
      name?: string;
      notes?: string;
      settings?: ServerSettings;
      schedules?: Schedule[];
    },
  ) => invoke<Server>("update_server", { id, patch }),
  acceptServerEula: (id: string) =>
    invoke<Server>("accept_server_eula", { id }),
  /** `moved` names the mods moved to Client mods before the server launched. */
  startServer: (id: string) =>
    invoke<{ pid: number; moved: string[] }>("start_server", { id }),
  stopServer: (id: string) => invoke<boolean>("stop_server", { id }),
  killServer: (id: string) => invoke<boolean>("kill_server", { id }),
  sendServerCommand: (id: string, command: string) =>
    invoke<boolean>("send_server_command", { id, command }),
  runningServers: () => invoke<string[]>("running_servers"),
  serverFolder: (id: string) => invoke<string>("server_folder", { id }),
  listServerContent: (id: string, kind: ContentKind) =>
    invoke<ContentItem[]>("list_server_content", { id, kind }),
  installServerContent: (
    id: string,
    provider: Provider,
    projectId: string,
    kind: ContentKind,
    versionId?: string,
  ) =>
    invoke<InstallReport>("install_server_content", {
      id,
      provider,
      projectId,
      versionId: versionId ?? null,
      kind,
    }),
  removeServerContent: (id: string, kind: ContentKind, file: string) =>
    invoke<void>("remove_server_content", { id, kind, file }),
  setServerContentEnabled: (
    id: string,
    kind: ContentKind,
    file: string,
    enabled: boolean,
  ) =>
    invoke<string>("set_server_content_enabled", { id, kind, file, enabled }),
  /** Move a mod between a server's Mods and Client mods. Refused while it runs. */
  moveServerMod: (id: string, file: string, toClient: boolean) =>
    invoke<void>("move_server_mod", { id, file, toClient }),
  /**
   * Say which side one of a server's mods belongs on, overruling its jar and
   * its listing, or pass `null` to hand the question back to them. Mods only:
   * a client mod is one because of the folder it is in.
   */
  setServerModSide: (
    id: string,
    file: string,
    side: "client" | "server" | "both" | null,
  ) => invoke<void>("set_server_mod_side", { id, file, side }),
  /**
   * The mods in a server's Mods folder that only the platform's listing calls
   * client-side. An offer: nothing has moved, and nothing moves until asked.
   */
  listServerClientOnlyMods: (id: string) =>
    invoke<ListedClientOnly[]>("list_server_client_only_mods", { id }),
  /** What a server's mods need and it does not have. */
  listServerMissingMods: (id: string) =>
    invoke<MissingMod[]>("list_server_missing_mods", { id }),
  addServerMissingMods: (id: string) =>
    invoke<InstallReport>("add_server_missing_mods", { id }),
  /**
   * Keep one of a server's mods off the packs it writes, or stop keeping it.
   * The server still loads it; players simply never receive it.
   */
  setServerModKept: (
    id: string,
    kind: ContentKind,
    file: string,
    keep: boolean,
  ) => invoke<void>("set_server_mod_kept", { id, kind, file, keep }),
  /**
   * Install Cardboard, so a Fabric server can load Bukkit plugins. Refused,
   * with the reason, where it would do nothing.
   */
  addCardboard: (id: string) => invoke<Server>("add_cardboard", { id }),
  addLocalServerContent: (id: string, kind: ContentKind, files: string[]) =>
    placeOf(id).host === null
      ? invoke<number>("add_local_server_content", { id, kind, files })
      : command<number>("add_files_on_host", { ...placeOf(id), kind, files }),
  /** What this server was kept from connecting to on the home network lately. */
  listServerRefused: (id: string) => invoke<Refused[]>("list_server_refused", { id }),
  serverRefusedSeen: (id: string) => invoke<void>("server_refused_seen", { id }),
  /**
   * What this server put among its own mods and plugins, which it does not load
   * and players do not get.
   */
  listServerHeldBack: (id: string) =>
    invoke<HeldBack[]>("list_server_held_back", { id }),
  /**
   * Let some of those through. Rust asks first, in a dialog of the system's
   * own that names each one, and refuses without a yes.
   */
  allowServerHeldBack: (id: string, files: HeldBack[]) =>
    invoke<void>("allow_server_held_back", { id, files }),
  deleteServerHeldBack: (id: string, files: HeldBack[]) =>
    invoke<void>("delete_server_held_back", { id, files }),
  checkServerContentUpdates: (id: string) =>
    invoke<UpdateCandidate[]>("check_server_content_updates", { id }),
  linkUntrackedServerContent: (id: string) =>
    invoke<LinkReport>("link_untracked_server_content", { id }),
  applyServerContentUpdate: (
    id: string,
    provider: Provider,
    projectId: string,
    versionId: string,
    kind: ContentKind,
  ) =>
    invoke<InstallReport>("apply_server_content_update", {
      id,
      provider,
      projectId,
      versionId,
      kind,
    }),

  listServerLogs: (id: string) =>
    invoke<LogFile[]>("list_server_logs", { id }),
  readServerLog: (id: string, name: string) =>
    invoke<string>("read_server_log", { id, name }),
  deleteServerLog: (id: string, name: string) =>
    invoke<void>("delete_server_log", { id, name }),

  listServerBackups: (id: string) =>
    invoke<BackupInfo[]>("list_server_backups", { id }),
  createServerBackup: (id: string) =>
    invoke<BackupInfo>("create_server_backup", { id }),
  deleteServerBackup: (id: string, name: string) =>
    invoke<void>("delete_server_backup", { id, name }),
  restoreServerBackup: (id: string, name: string) =>
    invoke<void>("restore_server_backup", { id, name }),

  readServerProperties: (id: string) =>
    invoke<ServerProperty[]>("read_server_properties", { id }),
  /** Only the settings passed are changed; the rest of the file is left alone. */
  writeServerProperties: (id: string, properties: ServerProperty[]) =>
    invoke<void>("write_server_properties", { id, properties }),
  /**
   * Other servers already configured on this game port, by name.
   *
   * Two servers on one port is allowed — they may never run together — but
   * only one of them can be up at a time, and nothing says so until the
   * second fails to start. Empty when the port is this server's alone.
   *
   * `port` is the one being typed. Leave it out to ask about the port this
   * server already has, which is the only way to ask about a server that has
   * never started: it has no `server.properties` yet, and what it will write
   * there on its first boot is the backend's to know.
   */
  gamePortClashes: (id: string, port?: number) =>
    invoke<string[]>("game_port_clashes", { id, port }),

  /**
   * The whitelist, the operators and both ban lists, read from the files
   * Minecraft itself writes, plus what this server's console can be asked.
   */
  serverPlayerLists: (id: string) =>
    invoke<PlayerLists>("server_player_lists", { id }),
  /** Who is on the server now, asked of the server itself. */
  serverOnlinePlayers: (id: string) =>
    invoke<OnlinePlayers>("server_online_players", { id }),
  /**
   * Put somebody on one of those lists. `level` is an operator's permission
   * level and is only accepted while the server is stopped, because `/op` has
   * no level argument.
   */
  addToServerList: (
    id: string,
    list: PlayerListId,
    target: string,
    reason?: string,
    level?: number,
  ) =>
    invoke<PlayerChange>("add_to_server_list", {
      id,
      list,
      target,
      reason: reason ?? null,
      level: level ?? null,
    }),
  /**
   * Take somebody off one of those lists. `uuid` is the key the row carries,
   * and while the server is stopped it is what the row is found by: the file is
   * keyed by UUID, and one name can name more than one row.
   */
  removeFromServerList: (
    id: string,
    list: PlayerListId,
    target: string,
    uuid?: string,
  ) =>
    invoke<PlayerChange>("remove_from_server_list", {
      id,
      list,
      target,
      uuid: uuid ?? null,
    }),
  /** Puts them off now; nothing is written, so they can come straight back. */
  kickServerPlayer: (id: string, name: string, reason?: string) =>
    invoke<PlayerChange>("kick_server_player", {
      id,
      name,
      reason: reason ?? null,
    }),
  setServerWhitelist: (id: string, on: boolean) =>
    invoke<PlayerChange>("set_server_whitelist", { id, on }),

  // Accounts
  listAccounts: () => invoke<Account[]>("list_accounts"),
  beginMicrosoftLogin: () => invoke<DeviceCodeStart>("begin_microsoft_login"),
  completeMicrosoftLogin: (start: DeviceCodeStart) =>
    invoke<Account>("complete_microsoft_login", { start }),
  addOfflineAccount: (username: string) =>
    invoke<Account>("add_offline_account", { username }),
  removeAccount: (id: string) => invoke<Account[]>("remove_account", { id }),
  setActiveAccount: (id: string) =>
    invoke<Account[]>("set_active_account", { id }),
  /**
   * The name this instance's account would play under offline, or null when
   * there is nothing to offer. Asked after a launch of it failed, so playing
   * offline stays a choice the player makes rather than something Geode does
   * for them.
   *
   * Only ever an answer about the failure just seen: the launch leaves this
   * behind when it is the sign-in it could not renew, and nothing is left for
   * a failure that is about anything else.
   */
  takeOfflinePlayOffer: (id: string) =>
    invoke<string | null>("take_offline_play_offer", { id }),

  // Java
  detectJava: () => invoke<JavaInstall[]>("detect_java"),
  installJava: (major: number) =>
    invoke<JavaInstall>("install_java", { major }),

  // Launch
  /**
   * `notices` are for after the game is on its way: what an update from the
   * server changed, or why it could not be checked for.
   *
   * `offline` plays as the account's own name and UUID with no sign-in behind
   * it. Only ever true because the player said so on the dialog
   * `takeOfflinePlayOffer` raises.
   *
   * `anyway` plays the copy that is here although another computer has a newer
   * one, and is refused without it. True for the same reason only.
   */
  launchInstance: (id: string, accountId?: string, offline = false, anyway = false) =>
    invoke<{ pid: number; instanceId: string; notices: string[] }>("launch_instance", {
      id,
      accountId: accountId ?? null,
      offline,
      anyway,
    }),
  prepareInstance: (id: string) => invoke<void>("prepare_instance", { id }),
  stopInstance: (id: string) => invoke<boolean>("stop_instance", { id }),
  runningInstances: () => invoke<string[]>("running_instances"),
  cancelTask: (job: string) => {
    const { host, id } = placeOfJob(job);
    return on<boolean>(host, "cancel_task", { id });
  },

  // Modpacks
  previewModpack: (path: string) =>
    invoke<PackPreview>("preview_modpack", { path }),
  /**
   * The instances inside a folder that is not itself one, so a person who
   * picked Prism's `instances/` directory is offered its ten rather than
   * refused. Empty when the folder is an instance or holds none; both leave
   * `previewModpack` to answer for the folder as it stands.
   */
  instancesInFolder: (path: string) =>
    invoke<FolderInstance[]>("instances_in_folder", { path }),
  /** Makes the instance and reports what it could not fetch beside it. Progress id `import:<instance id>`. */
  importModpack: (path: string, name?: string) =>
    invoke<PackImport>("import_modpack", { path, name: name ?? null }),
  /**
   * What the instance holds, grouped. One walk of the game directory, so the
   * export dialog asks once when it opens rather than per format.
   */
  exportGroups: (id: string) => invoke<GroupTally[]>("export_groups", { id }),
  /**
   * What exporting in this format would do, before it is done: the same
   * identify and planning passes the export itself makes, so the counts shown
   * are the counts reported. `groups` is part of the question — a group left
   * out travels in no channel, so neither the journeys nor the counts are the
   * same plan as the one beside it. Costs a hash of every content file and a
   * request per platform, so hold on to the answer per format and selection.
   * Progress id `plan:<instance id>`.
   */
  exportPlan: (id: string, format: PackFormat, groups: Group[]) =>
    invoke<ExportPlan>("export_plan", { id, format, groups }),
  /**
   * All four return what the export did with the instance's content, so the UI
   * can say it. `groups` is what the sharer chose to carry — every group left
   * out stays at home.
   */
  exportModpack: (id: string, dest: string, groups: Group[]) =>
    invoke<ExportReport>("export_modpack", { id, dest, groups }),
  exportGeodepack: (id: string, dest: string, groups: Group[]) =>
    invoke<ExportReport>("export_geodepack", { id, dest, groups }),
  /**
   * `author` is required by the CurseForge format and an instance has nowhere
   * to keep it, so the export flow asks. Null leaves it to the backend, which
   * uses the signed-in account's name.
   */
  exportCurseforgePack: (
    id: string,
    dest: string,
    author: string | null,
    groups: Group[],
  ) => invoke<ExportReport>("export_curseforge_pack", { id, dest, author, groups }),
  /**
   * A zip Prism opens as an instance of its own. Every jar travels inside it —
   * the format has no way to say "download this" — so `referenced` counts the
   * mods the recipient's Prism will know the name and update path of, not what
   * the zip left out.
   */
  exportPrismInstance: (id: string, dest: string, groups: Group[]) =>
    invoke<ExportReport>("export_prism_instance", { id, dest, groups }),

  // Moving or copying a whole server between this machine and a `geoded`
  // host. Both directions are cancelled with
  // cancelTask(`server-transfer:${serverId}`).
  remoteHosts: () => invoke<RemoteHost[]>("remote_hosts"),
  /**
   * Remembers the host and its token; an address already listed is replaced. The
   * address may have the host's fingerprint after it. The token is not sent.
   */
  addRemoteHost: (name: string, address: string, token: string) =>
    invoke<AddedHost>("add_remote_host", { name, address, token }),
  /** Forgets how to reach a host. Nothing on it is touched. */
  forgetRemoteHost: (id: string) => invoke<RemoteHost[]>("forget_remote_host", { id }),
  remoteHostServers: (host: string) =>
    invoke<RemoteServer[]>("remote_host_servers", { host }),
  /** How big a transfer would be. `host` is null for a server on this machine. */
  transferSize: (host: string | null, id: string, mode: TransferMode) =>
    invoke<TransferMeasure>("transfer_size", { host, id, mode }),
  /** A move deletes this machine's copy, and only after the host verified every file. */
  sendServerToHost: (host: string, id: string, mode: TransferMode) =>
    invoke<TransferArrived>("send_server_to_host", { host, id, mode }),
  /** A move deletes the host's copy, and only after this machine verified every file. */
  bringServerFromHost: (host: string, id: string, mode: TransferMode) =>
    invoke<TransferArrived>("bring_server_from_host", { host, id, mode }),

  /** The strict parse, in Rust, before anything is fetched. */
  /** Fingerprint an exported pack and build a geode:// link for the address it was put at. */
  buildPackLink: (file: string, url: string) =>
    invoke<PackLinkBuilt>("build_pack_link", { file, url }),
  previewPackLink: (link: string) => invoke<PackLinkView>("preview_pack_link", { link }),
  /** Download the pack a link names, verify its hash, and read what is in it. Progress id `pack-link` — fixed, because there is one dialog at a time and the webview has to be able to cancel an id it never saw. */
  fetchPackLink: (link: string) => invoke<PackArrival>("fetch_pack_link", { link }),
  importPackStage: (stage: string, name?: string) =>
    invoke<PackImport>("import_pack_stage", { stage, name: name ?? null }),

  // Sharing a server with players. Status changes also arrive as the
  // `geode://share-status` event with a ShareStatus payload.
  getShareStatus: (host: string | null = null) => on<ShareStatus>(host, "get_share_status"),
  /** How a host is set up to share. This computer's own is in its config. */
  getShareSettings: (host: string) => on<ShareSettings>(host, "get_share_settings"),
  /**
   * Ask the router again now, and resolve to what it said.
   *
   * The mapping is renewed and the address re-read on a timer, so a change
   * out there — a modem bridged, UPnP switched on — otherwise takes up to
   * half an hour to show. This hurries that along without disturbing a
   * mapping that works or the listener. Several calls at once collapse into
   * one ask; the status also arrives as the usual `geode://share-status`
   * event, so a page that is not waiting on this still catches up.
   */
  recheckRouter: (host: string | null) => on<ShareStatus>(host, "recheck_router"),
  setShareSettings: (host: string | null, settings: ShareSettings) =>
    on<ShareStatus>(host, "set_share_settings", { settings }),
  getServerShare: (id: string) =>
    invoke<ServerShareView | null>("get_server_share", { id }),
  shareServer: (id: string) => invoke<ServerShareView>("share_server", { id }),
  unshareServer: (id: string) => invoke<void>("unshare_server", { id }),
  /** `policy` is null for "leave the choice where it is", which is what the on/off switch sends. */
  setServerShareConfig: (
    id: string,
    include: boolean,
    policy: ConfigPolicy | null,
  ) =>
    invoke<ServerShareView>("set_server_share_config", { id, include, policy }),
  /** Every settings file this server has, what each one would do, and every path that will never travel. */
  getServerSettingsPicker: (id: string) =>
    invoke<SettingsPicker>("get_server_settings_picker", { id }),
  /** Which of this server's settings files travel, and what each one does: the whole list, replacing what was there. An empty list sends the config folder whole. */
  setServerSettingsPicks: (id: string, picks: SettingsPick[]) =>
    invoke<ServerShareView>("set_server_settings_picks", { id, picks }),
  /** Which settings have moved in this server's own config files since it last published them. */
  reviewServerSettings: (id: string) =>
    invoke<SettingsReview>("review_server_settings", { id }),
  /** Send the settings the admin confirmed. Players get them the next time they press Play, and there is no undo. */
  pushServerSettings: (id: string, settings: WantedSetting[]) =>
    invoke<ServerShareView>("push_server_settings", { id, settings }),
  /** Call this when the admin takes the link, so Geode can tell them later if the address it points at has changed. */
  shareLinkCopied: (id: string) =>
    invoke<ServerShareView>("share_link_copied", { id }),
  /** How this server appears in players' multiplayer lists. An empty name means the server's own. */
  setServerListing: (id: string, name: string, address: string) =>
    invoke<ServerShareView>("set_server_listing", { id, name, address }),
  /** The memory a player's game gets when they have not chosen for themselves; null leaves it to them. */
  setServerPlayerMemory: (id: string, memoryMb: number | null) =>
    invoke<ServerShareView>("set_server_player_memory", { id, memoryMb }),
  /** The mods this server does not allow: the whole list, replacing what was there. Client-side only — a rule, not a wall. */
  setServerForbidden: (id: string, forbidden: Forbidden[]) =>
    invoke<ServerShareView>("set_server_forbidden", { id, forbidden }),
  rotateServerShareCode: (id: string) =>
    invoke<ServerShareView>("rotate_server_share_code", { id }),

  // Joining a shared server. A geode:// link opened while Geode runs arrives
  // as the `geode://join-link` event (payload: the link string); one that
  // started Geode is waiting in takePendingJoin.
  previewJoin: (input: JoinInput) => invoke<JoinPreview>("preview_join", { input }),
  /** `info` is what the player approved; the import is refused if the downloaded pack describes something else. */
  joinServer: (link: JoinLink, info: PackInfo, serverSideMods: boolean, name?: string) =>
    invoke<JoinOutcome>("join_server", { link, info, serverSideMods, name: name ?? null }),
  /** Save a link with a replaced password onto the instance already joined from that server. */
  relinkJoinedInstance: (id: string, link: JoinLink) =>
    invoke<Instance>("relink_joined_instance", { id, link }),
  takePendingJoin: () => invoke<string | null>("take_pending_join"),

  // The same instances on two computers. Every change to it also arrives as
  // `geode://sync-status`.
  syncStatus: () => invoke<SyncStatus>("sync_status"),
  /** The switch for a device paired with this computer. */
  syncAllow: (device: string, on: boolean) =>
    invoke<SyncStatus>("sync_allow", { device, on }),
  /** The switch for a computer this one is paired with. */
  syncWith: (computer: string, on: boolean) =>
    invoke<SyncStatus>("sync_with", { computer, on }),

  /** What to suggest this computer is called in another one's list. */
  deviceName: () => invoke<string>("device_name"),
};
