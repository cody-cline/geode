import { invoke } from "@tauri-apps/api/core";
import type {
  BackupInfo,
  PlayerChange,
  PlayerListId,
  ServerProperty,
} from "../lib/types";
import type {
  Computer,
  HostedSettings,
  HostInfo,
  ManageStatus,
  Pairing,
  RecentLines,
  RemotePlayers,
  RemoteServer,
} from "./types";

/**
 * This computer being managed: the switch, the password and the list of
 * devices. Only the desktop app answers these. Every one that changes something
 * also sends `geode://manage-status` with the new status, as does a device
 * pairing, coming or going.
 */
export const managed = {
  status: () => invoke<ManageStatus>("manage_status"),
  /** Refused without a password the first time. A field left out stays as it is. */
  set: (change: { enabled?: boolean; password?: string; port?: number }) =>
    invoke<ManageStatus>("set_manage", { change }),
  /** Opens the window, or a new one with a new code if there is one. */
  pair: () => invoke<Pairing>("start_pairing"),
  stopPairing: () => invoke<void>("stop_pairing"),
  removeDevice: (id: string) => invoke<ManageStatus>("remove_paired_device", { id }),
};

/** The computers and hosts this device manages. The phone app answers these too. */
export const computers = {
  list: () => invoke<Computer[]>("list_computers"),
  /** `name` is what the other computer will call this device. */
  add: (link: string, password: string, name: string) =>
    invoke<Computer>("add_computer", { link, password, name }),
  forget: (id: string) => invoke<void>("forget_computer", { id }),
  /** Its console, as `geode://computer-console` events until it is closed. */
  openConsole: (id: string, serverId: string) =>
    invoke<void>("open_computer_console", { id, serverId }),
  closeConsole: (id: string, serverId: string) =>
    invoke<void>("close_computer_console", { id, serverId }),
};

type Method = "GET" | "POST" | "PUT" | "PATCH" | "DELETE";

/** One of `daemon/api.rs`'s routes, on that computer. */
function ask<T>(id: string, method: Method, path: string, body?: unknown): Promise<T> {
  return invoke<T>("ask_computer", { id, method, path, body: body ?? null });
}

/** What the screens here do to a server on another computer. */
export function serversOn(id: string) {
  const at = (server: string, rest = "") => `/v1/servers/${server}${rest}`;
  return {
    host: () => ask<HostInfo>(id, "GET", "/v1/host"),
    list: () => ask<RemoteServer[]>(id, "GET", "/v1/servers"),
    get: (server: string) => ask<RemoteServer>(id, "GET", at(server)),
    /** Answered before its software is there, which its console tells of. */
    create: (name: string, kind: string, mcVersion: string) =>
      ask<RemoteServer>(id, "POST", "/v1/servers", { name, kind, mcVersion }),
    install: (server: string) => ask<void>(id, "POST", at(server, "/install")),
    acceptEula: (server: string) => ask<RemoteServer>(id, "POST", at(server, "/eula")),
    /** Only what is named changes. */
    change: (server: string, settings: Partial<HostedSettings>) =>
      ask<RemoteServer>(id, "PATCH", at(server), { settings }),
    remove: (server: string) => ask<void>(id, "DELETE", at(server)),
    start: (server: string) => ask<void>(id, "POST", at(server, "/start")),
    stop: (server: string) => ask<void>(id, "POST", at(server, "/stop")),
    kill: (server: string) => ask<void>(id, "POST", at(server, "/kill")),
    command: (server: string, command: string) =>
      ask<void>(id, "POST", at(server, "/command"), { command }),
    recentLines: (server: string) => ask<RecentLines>(id, "GET", at(server, "/console/recent")),
    players: (server: string) => ask<RemotePlayers>(id, "GET", at(server, "/players")),
    addPlayer: (server: string, list: PlayerListId, target: string, reason?: string) =>
      ask<PlayerChange>(id, "POST", at(server, `/players/${list}`), { target, reason }),
    /** A POST, because the target can be an address with characters a path cannot hold. */
    removePlayer: (server: string, list: PlayerListId, target: string) =>
      ask<PlayerChange>(id, "POST", at(server, `/players/${list}/remove`), { target }),
    kick: (server: string, name: string, reason?: string) =>
      ask<PlayerChange>(id, "POST", at(server, "/players/kick"), { name, reason }),
    setWhitelist: (server: string, on: boolean) =>
      ask<PlayerChange>(id, "PUT", at(server, "/players/whitelist-on"), { on }),
    backups: (server: string) => ask<BackupInfo[]>(id, "GET", at(server, "/backups")),
    backUp: (server: string) => ask<void>(id, "POST", at(server, "/backups")),
    deleteBackup: (server: string, name: string) =>
      ask<void>(id, "DELETE", at(server, `/backups/${encodeURIComponent(name)}`)),
    restore: (server: string, name: string) =>
      ask<void>(id, "POST", at(server, `/backups/${encodeURIComponent(name)}/restore`)),
    properties: (server: string) =>
      ask<ServerProperty[]>(id, "GET", at(server, "/properties")),
    writeProperties: (server: string, properties: ServerProperty[]) =>
      ask<void>(id, "PUT", at(server, "/properties"), properties),
  };
}
