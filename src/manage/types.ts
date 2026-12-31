/**
 * What crosses between the manager's screens and the core. The same names are
 * answered by the desktop app and by the phone app in `mobile/`, so the screens
 * in this folder run in both. A hand-written mirror of the Rust in
 * `src-tauri/src/manage/`: change one and change the other.
 */
import type { OnlinePlayers, PlayerLists, ServerLine } from "../lib/types";

/** A computer this device is paired with. */
export interface Computer {
  id: string;
  name: string;
  /** It has taken this device off its list. False again once it answers. */
  removed: boolean;
}

/** Somebody else's device, as the computer it is paired with lists it. */
export interface PairedDevice {
  id: string;
  name: string;
  kind: "phone" | "computer";
  /** RFC 3339. */
  addedAt: string;
  /** Null until it has been used after pairing. */
  lastSeen: string | null;
  connected: boolean;
}

/** This computer's own switch, and who may use it. Desktop only. */
export interface ManageStatus {
  enabled: boolean;
  port: number;
  hasPassword: boolean;
  listening: boolean;
  /** Why it is on and not listening, in words for a person. */
  problem: string | null;
  /** `host:port` at home, and from outside. Null while not known. */
  local: string | null;
  outside: string | null;
  /**
   * `open`: the router let it through. `manual`: it did not, so the port has to
   * be forwarded by hand. `checking`: not known yet.
   */
  router: "open" | "manual" | "checking";
  /** Whether a device can be added now. The fifth wrong try ends it. */
  pairing: boolean;
  devices: PairedDevice[];
}

/** An open pairing window. */
export interface Pairing {
  /** `geode://manage?…`, to paste on a laptop. */
  link: string;
  /** The same as an SVG document, for a phone's camera. */
  qr: string;
  /** RFC 3339. */
  expiresAt: string;
}

/** `GET /v1/servers`, as `daemon/api.rs` writes it: a server's whole record and two facts about it. */
export interface RemoteServer {
  id: string;
  name: string;
  kind: string;
  mcVersion: string;
  running: boolean;
  installed: boolean;
}

/** `GET /v1/servers/{id}/players`. `online` is null while it is stopped or cannot be asked. */
export interface RemotePlayers {
  lists: PlayerLists;
  online: OnlinePlayers | null;
}

/** `GET /v1/servers/{id}/console/recent`, oldest first. */
export interface RecentLines {
  lines: ServerLine[];
}

/** `GET /v1/host`. */
export interface HostInfo {
  name: string;
  /** Of the Geode it runs, for saying which of the two is older. */
  version: string;
}

/** One message off a server's console socket, passed on as it came. */
export interface ConsoleEvent {
  computerId: string;
  serverId: string;
  topic: string;
  payload: unknown;
}
