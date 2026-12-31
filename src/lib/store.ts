import { create } from "zustand";
import { listen } from "@tauri-apps/api/event";

import { api, errorMessage } from "./api";
import { linkKind, nextJoin, nextPack, sentence } from "./share";
import type { JoinRequest, PackRequest } from "./share";
import { computers as otherComputers, serversOn } from "../manage/api";
import { joined } from "../manage/lines";
import type { Computer, RemoteServer } from "../manage/types";
import type {
  Account,
  Config,
  ExitEvent,
  Instance,
  InstanceSync,
  LogEntry,
  Notice,
  ProgressEvent,
  RemoteHost,
  Server,
  ServerExit,
  ServerLine,
  ServerStarted,
  ShareListenNotice,
  SharePackFailed,
  ShareSettings,
  ShareStatus,
  SyncStatus,
  UpdateStatus,
} from "./types";

export type Route =
  | { view: "library" }
  | { view: "browse" }
  | { view: "plans" }
  | { view: "plan"; id: string }
  | { view: "servers" }
  | { view: "server"; id: string; tab?: string }
  // A server on another computer, whose id is only its own there.
  | { view: "remoteServer"; computer: string; id: string }
  // `host`: whose sharing, when that is what the tab is about.
  | { view: "settings"; tab?: string; host?: string }
  // `sub` names a half of the tab, for the one tab that has halves: Logs is
  // a console and a list of files, and the crash report lives above the
  // files. A toast that says "a mod crashed it" has to be able to land on
  // the card that says which mod.
  | { view: "instance"; id: string; tab?: string; sub?: string };

export interface Toast {
  id: number;
  kind: "info" | "success" | "error";
  title: string;
  body?: string;
  /**
   * One thing the toast can offer to do about what it is reporting — an undo,
   * and nothing else today. Pressing it dismisses the toast, so whatever it
   * runs has to be the whole of the way back.
   */
  action?: { label: string; run: () => void };
}

/**
 * How many toasts the corner holds at once, oldest out first.
 *
 * A ceiling only failures need. They stay until they are dismissed, so a
 * session's worth that nobody closed would wall off the corner of the window
 * for the rest of it. Five is what still fits above the bottom of a short
 * window, and the four a broken start raises at once — settings, instances,
 * servers and accounts, none of them readable — all fit.
 */
/**
 * Whether a job's one line is the core saying it stopped because somebody
 * asked it to.
 *
 * Read off the line rather than off who pressed the button, because the X in
 * this dock is not the only Cancel in the app — `PackLinkModal` cancels the
 * `pack-link` download, and a stop asked for there is just as much a stop. A
 * dock that only knew its own button left that one sitting as a failure for
 * the rest of the session.
 *
 * Nothing in the event says so, so this reads the two shapes the core writes:
 * `Error::Cancelled` prints exactly `cancelled`, and `.ctx("…")` puts what it
 * was doing in front of it as `{what}: {e}` — the one format in `error.rs`.
 * A cancellation the core wrote a sentence about instead is deliberately not
 * one of them: that sentence was written to be read.
 */
export function wasCancelled(error: string): boolean {
  return error === "cancelled" || error.endsWith(": cancelled");
}

const MAX_TOASTS = 5;

/**
 * The corner, with the newest kept and the oldest *dismissible* one dropped.
 *
 * Not simply the oldest. A failure now waits to be dismissed rather than
 * leaving on a timer, and taking the oldest regardless of kind meant five
 * routine "copied", "saved", "stopped" notices pushed the failure underneath
 * them off the screen — which is the one thing the waiting was for. A handful
 * of successes after a server would not start, and the reason it would not
 * start was gone.
 *
 * When every one of them is a failure the oldest still goes, because
 * something has to: a corner that could only grow would wall off the window.
 */
function makeRoom(list: Toast[]): Toast[] {
  if (list.length <= MAX_TOASTS) return list;
  const goes = list.findIndex((t) => t.kind !== "error");
  return list.filter((_, i) => i !== (goes === -1 ? 0 : goes));
}

/** What the offline-play dialog needs to ask its question. */
export interface OfflinePlayRequest {
  seq: number;
  instanceId: string;
  instanceName: string;
  /** The account's real name, which is also the name it would play under. */
  username: string;
  /** Why the sign-in did not work, in Geode's own words. */
  reason: string;
  /** Whether that launch was of the older copy, which is not asked twice. */
  anyway: boolean;
}

/** What the dialog about another computer's newer changes needs. */
export interface OlderCopyRequest {
  seq: number;
  instance: Instance;
  /** Whether the launch it stands in front of was to play offline. */
  offline: boolean;
  sync: InstanceSync;
}

/** Keep the console bounded — a modded startup can emit tens of thousands of
 *  lines and unbounded retention is how a launcher ends up using a gigabyte. */
const MAX_LOG_LINES = 3000;

/**
 * Hand on what arrives a line at a time ten times a second.
 *
 * A modded server prints thousands of lines as it starts, and as many again in
 * the stack traces of a crash. Each used to be a change of the store by itself,
 * so each drew the whole screen again, and the window stood still until the
 * server had finished talking.
 */
function batched<T>(take: (lines: T[]) => void): (line: T) => void {
  let waiting: T[] = [];
  return (line) => {
    if (waiting.push(line) > 1) return;
    setTimeout(() => {
      const lines = waiting;
      waiting = [];
      take(lines);
    }, 100);
  };
}

/** A batch added to the lines of whatever each one is about. */
function withLines<T>(
  logs: Record<string, T[]>,
  lines: T[],
  about: (line: T) => string,
): Record<string, T[]> {
  const next = { ...logs };
  for (const id of new Set(lines.map(about))) {
    const more = lines.filter((line) => about(line) === id);
    next[id] = [...(next[id] ?? []), ...more].slice(-MAX_LOG_LINES);
  }
  return next;
}

/**
 * A key for a console line that is the line's own. Its place in the list is
 * not: once the list is full every line moves up by one with each that arrives,
 * and all of them would be drawn again.
 */
const lineKeys = new WeakMap<object, number>();
let lastLineKey = 0;
export function lineKey(line: object): number {
  const key = lineKeys.get(line) ?? ++lastLineKey;
  lineKeys.set(line, key);
  return key;
}

/** Two routes that would render the same screen. */
function sameRoute(a: Route, b: Route): boolean {
  if (a.view !== b.view) return false;
  if (a.view === "instance" && b.view === "instance") {
    return a.id === b.id && a.tab === b.tab;
  }
  if (a.view === "plan" && b.view === "plan") return a.id === b.id;
  if (a.view === "server" && b.view === "server") {
    return a.id === b.id && a.tab === b.tab;
  }
  if (a.view === "remoteServer" && b.view === "remoteServer") {
    return a.id === b.id && a.computer === b.computer;
  }
  if (a.view === "settings" && b.view === "settings") return a.tab === b.tab;
  return true;
}

/** A computer whose servers this one manages, as it last answered. */
export interface OtherComputer extends Computer {
  /** Null until it has answered once. */
  servers: RemoteServer[] | null;
  /** Why it did not answer the last time, in words for a person. */
  problem: string | null;
}

/** A host whose servers are used from here, as it last answered. */
export interface KnownHost extends RemoteHost {
  servers: Server[];
  /** Why it is not answering, in words for a person. */
  problem: string | null;
  share: { status: ShareStatus; settings: ShareSettings } | null;
}

/** The round of asking under way, which whoever asks again meanwhile shares. */
let askingComputers: Promise<void> | null = null;

/** A session's worth of screens, not a lifetime's. */
const MAX_HISTORY = 50;

interface State {
  route: Route;
  /** Where back goes, oldest first. */
  history: Route[];
  navigate: (route: Route) => void;
  goBack: () => void;
  /**
   * Things that want back for themselves, outermost first. Registered through
   * `useBackHandler` rather than touched directly. `overlay` marks the ones
   * drawn above the whole window rather than in place of a screen — see that
   * hook for why the difference is worth carrying.
   */
  backHandlers: { id: number; run: () => void; overlay: boolean }[];
  pushBackHandler: (
    id: number,
    run: () => void,
    kind: "overlay" | "inline",
  ) => void;
  popBackHandler: (id: number) => void;

  config: Config | null;
  /**
   * Why the settings could not be read, when they could not.
   *
   * `config` staying null is not only a Settings problem. Six screens read it
   * through `?.` and fall back, so a failed read does not look like a failure
   * anywhere — it looks like answers: CurseForge disappears from Browse, the
   * accounts dialog says Microsoft sign-in is unavailable *in this build*, an
   * import is refused for a key this copy may well have, and the instance
   * Settings tab quotes a global memory figure nobody set. Each of those is a
   * statement about which Geode you are running, made from a read that failed.
   */
  configError: string | null;
  loadConfig: () => Promise<void>;
  patchConfig: (patch: Record<string, unknown>) => Promise<void>;

  instances: Instance[];
  instancesLoaded: boolean;
  /**
   * Why the list could not be read, when it could not.
   *
   * `instances` staying `[]` after a failed read is what makes a screen say
   * "No instances yet", which is a different claim from "I could not look" and
   * the wrong one. Loaded-and-empty and loaded-and-unknown are two states, and
   * one flag cannot hold both.
   */
  instancesError: string | null;
  refreshInstances: () => Promise<void>;

  /** Wherever they run: the ones here, then each host's. */
  servers: Server[];
  serversLoaded: boolean;
  serversError: string | null;
  refreshServers: () => Promise<void>;
  hosts: KnownHost[];
  /** Read the list of hosts again, and ask each of them for its servers. */
  refreshHosts: () => Promise<void>;

  /** Empty until this computer has been paired with another. */
  computers: OtherComputer[];
  /** Ask each of them for its servers. Rejects only when the list of them cannot be read. */
  refreshComputers: () => Promise<void>;
  /** The dialog that adds one, with the link it was opened with, if any. */
  addComputer: { seq: number; link: string | null } | null;
  openAddComputer: (link?: string | null) => void;
  closeAddComputer: () => void;
  /** Console output per server, newest last. */
  serverLogs: Record<string, ServerLine[]>;
  clearServerLog: (serverId: string) => void;

  accounts: Account[];
  /**
   * Why the account list could not be read, when it could not.
   *
   * `accounts` staying `[]` after a failed read is indistinguishable from being
   * signed out, and every reader treats it as that: Settings says "No accounts
   * yet", two screens offer "Sign in to play", and `launchInstance` refuses to
   * start the game until one is added. Every one of those sends somebody
   * through Microsoft for an account that is already in `accounts.json` —
   * reading that file is what failed. Loaded-and-empty and loaded-and-unknown
   * are two states, the way `instances` and `servers` above already have two.
   */
  accountsError: string | null;
  refreshAccounts: () => Promise<void>;
  activeAccount: () => Account | undefined;

  progress: Record<string, ProgressEvent>;
  /**
   * Jobs that finished badly, kept until somebody takes them away.
   *
   * Beside `progress` rather than inside it, because `progress` means "this
   * is happening now" to five screens — a library card, a server card, the
   * sidebar, the instance header and a project row all read it to draw a live
   * bar — and leaving a dead job in there would leave them drawing one.
   * `progress` keeps its short timer; this is the dock's own memory.
   *
   * Why keep it at all: these are multi-minute downloads people start and
   * walk away from. Six seconds was the wrong length for the one line saying
   * why one stopped — you come back to an empty dock and nothing anywhere
   * ever said what happened.
   */
  failedJobs: Record<string, ProgressEvent>;
  dismissJob: (id: string) => void;
  logs: Record<string, LogEntry[]>;
  clearLogs: (instanceId: string) => void;

  toasts: Toast[];
  toast: (t: Omit<Toast, "id">) => void;
  dismissToast: (id: number) => void;
  reportError: (title: string, e: unknown) => void;

  /**
   * The pack server and the router, shared by every shared server — so kept
   * here, where the one event that updates it has one subscriber.
   */
  shareStatus: ShareStatus | null;
  loadShareStatus: () => Promise<void>;
  setShareStatus: (status: ShareStatus) => void;

  /** The join dialog, which the app root renders. At most one, ever. */
  join: JoinRequest | null;
  openJoin: (link?: string | null) => void;
  closeJoin: () => void;

  /** The pack dialog, the same way. A link opens one or the other, never both. */
  pack: PackRequest | null;
  closePack: () => void;
  /** Dispatch a `geode://` link to whichever dialog it belongs to. */
  openLink: (raw: string) => void;

  /**
   * The offer to play offline, raised by a launch that could not sign in.
   *
   * Here rather than in a view because Play is on four screens, and a dialog
   * because this is a choice: nothing plays offline unless the player says so.
   */
  offlinePlay: OfflinePlayRequest | null;
  offerOfflinePlay: (offer: Omit<OfflinePlayRequest, "seq">) => void;
  closeOfflinePlay: () => void;

  /** The instances that are on two computers, and how far each of them is. */
  sync: SyncStatus;
  setSync: (sync: SyncStatus) => void;
  /** The question before an older copy is played, raised by `launchInstance`. */
  olderCopy: OlderCopyRequest | null;
  askOlderCopy: (ask: Omit<OlderCopyRequest, "seq">) => void;
  closeOlderCopy: () => void;

  /** The newer Geode found at start, until somebody has answered about it. */
  update: UpdateStatus | null;
  closeUpdate: () => void;

  init: () => Promise<void>;
}

let toastSeq = 0;
let joinSeq = 0;
let packSeq = 0;
let addComputerSeq = 0;
let offlinePlaySeq = 0;
let olderCopySeq = 0;

/**
 * Whether the one-time setup has run.
 *
 * Module scope rather than store state on purpose: it has to survive the store
 * being read before it is written, and it is not something any view should see.
 */
let started = false;

export const useStore = create<State>((set, get) => ({
  route: { view: "library" },
  history: [],
  navigate: (route) =>
    set((s) =>
      sameRoute(s.route, route)
        ? {}
        : { route, history: [...s.history, s.route].slice(-MAX_HISTORY) },
    ),

  backHandlers: [],
  pushBackHandler: (id, run, kind) =>
    set((s) => ({
      backHandlers: [...s.backHandlers, { id, run, overlay: kind === "overlay" }],
    })),
  popBackHandler: (id) =>
    set((s) => ({ backHandlers: s.backHandlers.filter((h) => h.id !== id) })),

  goBack: () => {
    // Whatever is open on top goes first. It removes its own handler as it
    // closes, so there is nothing to pop here.
    const open = get().backHandlers;
    const innermost = open[open.length - 1];
    if (innermost) {
      innermost.run();
      return;
    }
    set((s) => {
      if (s.history.length === 0) return {};
      const history = [...s.history];
      const route = history.pop()!;
      return { route, history };
    });
  },

  config: null,
  configError: null,
  loadConfig: async () => {
    try {
      const config = await api.getConfig();
      set({ config, configError: null });
      applyTheme(config);
    } catch (e) {
      // Caught here rather than only at the call site, so the one place that
      // knows the read failed is the one place that holds the settings.
      set({ configError: errorMessage(e) });
      throw e;
    }
  },
  patchConfig: async (patch) => {
    const config = await api.setConfig(patch);
    set({ config });
    applyTheme(config);
  },

  instances: [],
  instancesLoaded: false,
  instancesError: null,
  refreshInstances: async () => {
    try {
      set({
        instances: await api.listInstances(),
        instancesLoaded: true,
        instancesError: null,
      });
    } catch (e) {
      get().reportError("Could not load instances", e);
      set({ instancesLoaded: true, instancesError: errorMessage(e) });
    }
  },

  servers: [],
  serversLoaded: false,
  serversError: null,
  refreshServers: async () => {
    const here = async () => {
      try {
        const own = await api.listServers();
        set((s) => ({
          servers: everywhere(own, s.hosts),
          serversLoaded: true,
          serversError: null,
        }));
      } catch (e) {
        get().reportError("Could not load servers", e);
        set({ serversLoaded: true, serversError: errorMessage(e) });
      }
    };
    // One that is not answering says so by itself when it does again.
    const answering = get().hosts.filter((host) => host.problem === null);
    await Promise.all([here(), ...answering.map((host) => askHost(host.id, set))]);
  },
  hosts: [],
  refreshHosts: async () => {
    const listed = await api.remoteHosts();
    set((s) => {
      const hosts = listed.map((host) => ({
        servers: [],
        problem: null,
        share: null,
        ...s.hosts.find((known) => known.id === host.id),
        ...host,
      }));
      return { hosts, servers: everywhere(ownOf(s), hosts) };
    });
    await Promise.all(listed.map((host) => hearHost(host.id, set)));
  },

  computers: [],
  refreshComputers: () => {
    askingComputers ??= askComputers(set).finally(() => {
      askingComputers = null;
    });
    return askingComputers;
  },
  addComputer: null,
  openAddComputer: (link = null) => {
    // The same link again is the parked copy and the event both bringing it.
    const current = get().addComputer;
    if (current && (link === null || link === current.link)) return;
    set({ addComputer: { seq: ++addComputerSeq, link }, join: null, pack: null });
  },
  closeAddComputer: () => set({ addComputer: null }),
  serverLogs: {},
  clearServerLog: (serverId) =>
    set((s) => ({ serverLogs: { ...s.serverLogs, [serverId]: [] } })),

  accounts: [],
  accountsError: null,
  refreshAccounts: async () => {
    try {
      set({ accounts: await api.listAccounts(), accountsError: null });
    } catch (e) {
      get().reportError("Could not load accounts", e);
      set({ accountsError: errorMessage(e) });
    }
  },
  activeAccount: () => get().accounts.find((a) => a.active),

  progress: {},
  failedJobs: {},
  dismissJob: (id) =>
    set((s) => {
      const next = { ...s.failedJobs };
      delete next[id];
      return { failedJobs: next };
    }),
  logs: {},
  clearLogs: (instanceId) =>
    set((s) => ({ logs: { ...s.logs, [instanceId]: [] } })),

  toasts: [],
  toast: (t) => {
    const id = ++toastSeq;
    set((s) => ({ toasts: makeRoom([...s.toasts, { ...t, id }]) }));
    // A failure waits to be dismissed instead of leaving on a timer. Several
    // of these report something that happened while nobody was watching — a
    // server that did not start, sharing that could not take its port, a pack
    // that would not build for a player who was waiting for it — and this
    // corner is the only place any of them is ever said. Nine seconds was long
    // enough to miss, and missing it meant nothing anywhere recorded that it
    // happened. Everything else has whatever it is about standing in for it —
    // the screen that changed, the thing that finished — so it still goes on
    // its own.
    if (t.kind === "error") return;
    // A toast carrying an action is the only route back from the thing it is
    // reporting, so it is given longer than any other kind: 12 seconds, which
    // is long enough to read a line, decide, and move a pointer to it. The
    // ordinary 4.5 is barely enough for the reading. An undo that has already
    // left is worse than no undo at all, because it was offered.
    const ttl = t.action ? 12000 : 4500;
    setTimeout(() => get().dismissToast(id), ttl);
  },
  dismissToast: (id) =>
    set((s) => ({ toasts: s.toasts.filter((t) => t.id !== id) })),
  reportError: (title, e) =>
    get().toast({ kind: "error", title, body: errorMessage(e) }),

  shareStatus: null,
  loadShareStatus: async () => {
    set({ shareStatus: await api.getShareStatus() });
  },
  setShareStatus: (shareStatus) => set({ shareStatus }),

  join: null,
  openJoin: (link = null) => {
    const current = get().join;
    const join = nextJoin(current, link, joinSeq + 1);
    if (join === current) return;
    joinSeq = join.seq;
    set({ join });
  },
  closeJoin: () => set({ join: null }),

  pack: null,
  closePack: () => set({ pack: null }),
  // The one place a link chooses its dialog. `linkKind` reads only the host;
  // the real parsing is strict and happens in Rust, on the way in and again
  // on anything that comes back out of the window.
  openLink: (raw) => {
    if (linkKind(raw) === "manage") {
      get().openAddComputer(raw);
      return;
    }
    if (linkKind(raw) !== "pack") {
      set({ addComputer: null });
      get().openJoin(raw);
      return;
    }
    const current = get().pack;
    const pack = nextPack(current, raw, packSeq + 1);
    if (pack === current) return;
    packSeq = pack.seq;
    // A pack link replaces a join dialog rather than stacking over it: the
    // user clicked one link, so one thing should be asking them about it.
    set({ pack, join: null, addComputer: null });
  },

  offlinePlay: null,
  offerOfflinePlay: (offer) =>
    set({ offlinePlay: { ...offer, seq: ++offlinePlaySeq } }),
  closeOfflinePlay: () => set({ offlinePlay: null }),

  sync: { role: "off", peers: [], instances: {} },
  setSync: (sync) => set({ sync }),
  olderCopy: null,
  askOlderCopy: (ask) => set({ olderCopy: { ...ask, seq: ++olderCopySeq } }),
  closeOlderCopy: () => set({ olderCopy: null }),

  update: null,
  closeUpdate: () => set({ update: null }),

  init: async () => {
    // React's StrictMode mounts, unmounts and mounts again in development, so
    // this runs twice. Every `listen` below is registered for the lifetime of
    // the process and never torn down, so without this guard each event has two
    // subscribers — which is why every console line appeared twice.
    if (started) return;
    started = true;

    // Heard before it is read, because it changes most as Geode starts and the
    // other computer is found.
    await listen<SyncStatus>("geode://sync-status", ({ payload }) => get().setSync(payload));
    await listen<null>("geode://instances-changed", () => void get().refreshInstances());

    await Promise.all([
      api
        .syncStatus()
        .then(get().setSync)
        .catch((e) => get().reportError("Could not read what your computers share", e)),
      get().loadConfig().catch((e) => get().reportError("Could not load settings", e)),
      get().refreshInstances(),
      get().refreshServers(),
      get().refreshAccounts(),
      // The server lists badge a share whose address has moved, so they need
      // the address now without waiting for a Share tab to be opened: the
      // backend announces it when it changes, and a change that happened while
      // the app was shut is announced to nobody. Quiet on failure — the Share
      // tab asks again and has somewhere to say so.
      get().loadShareStatus().catch(() => {}),
    ]);

    // Not waited for: one that is off takes seconds to give up on.
    get()
      .refreshComputers()
      .catch((e) => get().reportError("Could not read your list of computers", e));

    // Once, at start, and quietly. A check that cannot reach GitHub says
    // nothing — nobody asked for it, and a launcher that complains about its
    // own update server on every cold start is a launcher people learn to
    // ignore. A version that is waiting is asked about, in `UpdateModal`, and
    // one that was skipped is not: the check leaves it out.
    api
      .checkForUpdate()
      .then((status) => {
        if (status.available) set({ update: status });
      })
      .catch(() => {});

    await listen<ProgressEvent>("geode://progress", ({ payload }) => {
      set((s) => {
        const next: Partial<State> = {
          progress: { ...s.progress, [payload.id]: payload },
        };
        // A job's id is built from what it is about, so a second attempt at
        // the same thing arrives under the id of the one that just failed.
        // Starting clears what was held about the last try, or the dock shows
        // the old failure beside the new attempt at fixing it.
        if (!payload.done && s.failedJobs[payload.id]) {
          const held = { ...s.failedJobs };
          delete held[payload.id];
          next.failedJobs = held;
        }
        // Held the moment it fails, not when the timer below lets go, so
        // nothing has to race it. A cancellation is not held: somebody asked
        // for that one and does not need to dismiss it as well.
        if (payload.done && payload.error && !wasCancelled(payload.error)) {
          next.failedJobs = { ...(next.failedJobs ?? s.failedJobs), [payload.id]: payload };
        }
        return next;
      });
      if (payload.done) {
        // Leave a finished bar on screen briefly so the completion registers.
        setTimeout(() => {
          set((s) => {
            const next = { ...s.progress };
            if (next[payload.id]?.done) delete next[payload.id];
            return { progress: next };
          });
        }, payload.error ? 6000 : 1200);
      }
    });

    // A job's own result says whether it worked; this is for what the user has
    // to be told along the way, and it is told once per thing that happened.
    // The sentence is written in the core because three install shapes owe the
    // same one, so there is nothing to phrase here.
    await listen<Notice>("geode://notice", ({ payload }) => {
      get().toast({
        kind: "info",
        title: payload.title,
        body: payload.body,
      });
    });

    const addLog = batched<LogEntry>((lines) =>
      set((s) => ({ logs: withLines(s.logs, lines, (l) => l.instanceId) })),
    );
    await listen<LogEntry>("geode://log", ({ payload }) => addLog(payload));

    // A server's console is plain text on two streams, unlike the game's
    // structured log, so it is kept as lines and rendered as a terminal.
    const addServerLine = batched<ServerLine>((lines) =>
      set((s) => ({ serverLogs: withLines(s.serverLogs, lines, (l) => l.serverId) })),
    );
    await listen<ServerLine>("geode://server-log", ({ payload }) => addServerLine(payload));

    await listen<ServerExit>("geode://server-exit", ({ payload }) => {
      get().refreshServers();
      const name =
        get().servers.find((s) => s.id === payload.serverId)?.name ??
        payload.serverId;
      // An exit Geode is about to answer is a different thing to be told from
      // one it is leaving alone, and giving up is a third.
      if (payload.gaveUp) {
        get().toast({
          kind: "error",
          title: `${name} will not stay up`,
          body: `Geode started it again ${payload.restarts} times and it exited every time, so it has stopped restarting it. The console says how each try ended.`,
        });
        return;
      }
      if (payload.restartInSeconds !== null) {
        get().toast({
          kind: "info",
          title: `${name} exited — starting it again`,
          body: `Ran for ${formatDuration(payload.ranSeconds)}. Restart ${payload.restarts}, in ${payload.restartInSeconds}s.`,
        });
        return;
      }
      // Whether anybody asked, not whether the code was zero. A server that
      // could not bind its port exits 0 within seconds, and reading that as
      // success told the admin their server had "stopped" when it had never
      // started.
      if (payload.askedFor) {
        get().toast({
          kind: "info",
          title: `${name} stopped`,
          body: `Ran for ${formatDuration(payload.ranSeconds)}.`,
        });
        return;
      }
      get().toast({
        kind: "error",
        title:
          payload.ranSeconds < 30
            ? `${name} did not start`
            : `${name} exited on its own`,
        body:
          payload.code === null
            ? "The process ended without saying why. The console has its last words."
            : `Exit code ${payload.code} after ${formatDuration(payload.ranSeconds)}. The console says why.`,
      });
    });

    // Whoever started it. A server Geode started again on its own would
    // otherwise still look stopped on every screen, with its Start button and
    // its players list talking about a process that is long gone.
    await listen<ServerStarted>("geode://server-started", ({ payload }) => {
      get().refreshServers();
      if (payload.restarts === 0) return;
      const name =
        get().servers.find((s) => s.id === payload.serverId)?.name ??
        payload.serverId;
      get().toast({
        kind: "success",
        title: `${name} is running again`,
        body:
          payload.restarts === 1
            ? "It exited without being asked to, so Geode started it again."
            : `It exited without being asked to again — this is restart ${payload.restarts}.`,
      });
    });

    await listen<ShareStatus & { host?: string }>("geode://share-status", ({ payload }) => {
      const { host, ...status } = payload;
      if (host === undefined) return set({ shareStatus: status });
      const share = get().hosts.find((known) => known.id === host)?.share;
      if (share) learn(host, set, { share: { ...share, status } });
    });

    await listen<{ host: string; open: boolean; problem: string | null }>(
      "geode://host-state",
      ({ payload }) => {
        if (payload.open) void hearHost(payload.host, set);
        else learn(payload.host, set, { problem: payload.problem });
      },
    );
    // After listening, and not waited for: one that is off takes a while.
    get()
      .refreshHosts()
      .catch((e) => get().reportError("Could not read your list of hosts", e));

    // Sent once when retrying has stopped being the answer, and once when it
    // turns out to have been: the Share tab carries the running state, and
    // this is what reaches an admin who is not looking at it.
    await listen<ShareListenNotice>("geode://share-listen", ({ payload }) => {
      get().toast(
        payload.listening
          ? {
              kind: "success",
              title: `Sharing is listening again on port ${payload.port}`,
              body: "Players can download packs from this computer again. The links you sent still work.",
            }
          : {
              kind: "error",
              title: `Sharing cannot listen on port ${payload.port}`,
              body: `${sentence(payload.error ?? "The port could not be opened")} Geode keeps trying, but this needs you — a server's Share tab says what to do. Do not change the port unless you can send everyone a new link.`,
            },
      );
    });

    // Only the admin can put a pack that will not build right, and the player
    // who asked for it was told nothing but to ask them.
    await listen<SharePackFailed>("geode://share-pack-failed", ({ payload }) => {
      get().toast({
        kind: "error",
        title: `${payload.serverName} could not build its pack`,
        body: `${sentence(payload.error)} A player was told to ask you to check Geode.`,
      });
    });

    // A link opened while Geode runs arrives as an event; one that started
    // Geode came before any window could hear it and is parked instead. Listen
    // first and take second, so a link landing between the two is caught by
    // one or the other — and if by both, `openJoin` sees the same link twice
    // and opens one dialog.
    await listen<string>("geode://join-link", ({ payload }) => {
      get().openLink(payload);
      // Clear any parked copy too, so a reload of the window does not find
      // this link waiting and offer the same join again.
      api.takePendingJoin().catch(() => {});
    });
    try {
      const pending = await api.takePendingJoin();
      if (pending) get().openLink(pending);
    } catch (e) {
      get().reportError("Could not read the link Geode was opened with", e);
    }

    await listen<ExitEvent>("geode://exit", ({ payload }) => {
      get().refreshInstances();
      const name =
        get().instances.find((i) => i.id === payload.instanceId)?.name ??
        payload.instanceId;
      if (payload.success) {
        get().toast({
          kind: "info",
          title: `${name} closed`,
          body: `Played for ${formatDuration(payload.playedSeconds)}.`,
        });
      } else {
        get().toast({
          kind: "error",
          title: `${name} crashed`,
          // Carries the way there rather than naming it. "Check the Logs tab"
          // was a correct instruction and left the reader to find the tab,
          // then the half of it with the crash report in — which is the files
          // half, not the console the tab opens on. The press lands on the
          // card that names the mod.
          body:
            payload.code === null
              ? "The game was stopped."
              : `Exit code ${payload.code}.`,
          action:
            payload.code === null
              ? undefined
              : {
                  label: "Show me why",
                  run: () =>
                    get().navigate({
                      view: "instance",
                      id: payload.instanceId,
                      tab: "logs",
                      sub: "files",
                    }),
                },
        });
      }
    });
  },
}));

const ownOf = (s: State) => s.servers.filter((server) => !server.host);

const everywhere = (own: Server[], hosts: KnownHost[]) => [
  ...own,
  ...hosts.flatMap((host) => host.servers),
];

type Set = (change: (s: State) => Partial<State>) => void;

/** Write down what is new about a host, and so about the servers on it. */
function learn(id: string, set: Set, news: Partial<KnownHost>) {
  set((s) => {
    const hosts = s.hosts.map((host) => (host.id === id ? { ...host, ...news } : host));
    return { hosts, servers: everywhere(ownOf(s), hosts) };
  });
}

async function askHost(id: string, set: Set): Promise<Server[]> {
  try {
    const servers = await api.listServersOnHost(id);
    learn(id, set, { servers, problem: null });
    return servers;
  } catch (e) {
    learn(id, set, { problem: errorMessage(e) });
    return [];
  }
}

/**
 * Everything about a host, for when it is first reached or is again. The lines
 * its servers said meanwhile were heard by nobody here, so each console begins
 * again with the last of them.
 */
async function hearHost(id: string, set: Set) {
  const servers = await askHost(id, set);
  await Promise.all([
    Promise.all([api.getShareStatus(id), api.getShareSettings(id)]).then(
      ([status, settings]) => learn(id, set, { share: { status, settings } }),
      () => {},
    ),
    ...servers
      .filter((server) => server.running)
      .map(async (server) => {
        set((s) => ({ serverLogs: { ...s.serverLogs, [server.id]: [] } }));
        const said = await api.recentServerLines(server.id).catch(() => []);
        const recent = said.map((line) => ({ ...line, serverId: server.id }));
        set((s) => ({
          serverLogs: {
            ...s.serverLogs,
            [server.id]: joined(recent, s.serverLogs[server.id] ?? []),
          },
        }));
      }),
  ]);
}

async function askComputers(set: (change: (s: State) => Partial<State>) => void) {
  const listed = (known: Computer[]) =>
    set((s) => ({
      computers: known.map((computer) => ({
        servers: null,
        problem: null,
        ...s.computers.find((c) => c.id === computer.id),
        ...computer,
      })),
    }));
  const known = await otherComputers.list();
  listed(known);
  if (known.length === 0) return;
  await Promise.all(
    known.map(async ({ id }) => {
      const answer = await serversOn(id)
        .list()
        .then(
          (servers) => ({ servers, problem: null }),
          (e) => ({ problem: errorMessage(e) }),
        );
      set((s) => ({
        computers: s.computers.map((c) => (c.id === id ? { ...c, ...answer } : c)),
      }));
    }),
  );
  // Asking is how a new name is learnt, and that this one was removed there.
  listed(await otherComputers.list());
}

/** How sharing stands on the computer a server is on. Null until that is known. */
export const shareStatusOf = (s: State, server: Server): ShareStatus | null =>
  server.host
    ? (s.hosts.find((host) => host.id === server.host)?.share?.status ?? null)
    : s.shareStatus;

export function applyTheme(config: Config) {
  const root = document.documentElement;
  const light = config.theme === "light";
  root.dataset.theme = light ? "light" : "dark";
  root.style.setProperty("--accent", config.accent);
  // Pick readable ink for buttons filled with the accent colour.
  root.style.setProperty("--accent-ink", contrastInk(config.accent));
  // And the mirror-image question: the accent used *as* text, on this theme's
  // paper rather than on itself.
  root.style.setProperty("--accent-text", accentText(config.accent, light));
  // Quiet text that lands on a tint of the accent rather than on a surface.
  root.style.setProperty("--text-on-tint", textOnTint(config.accent, light));
}

/** Every background this theme writes `--accent-text` on, lightest-vs-darkest. */
const SURFACES = {
  dark: ["#0b0f14", "#11171f", "#161d27", "#1c2531"],
  light: ["#f5f7fa", "#ffffff", "#f0f3f7", "#e6ebf1"],
};

function channels(hex: string): [number, number, number] | null {
  const m = /^#?([\da-f]{6})$/i.exec(hex.trim());
  if (!m) return null;
  const int = parseInt(m[1], 16);
  return [(int >> 16) & 255, (int >> 8) & 255, int & 255];
}

function relativeLuminance([r, g, b]: [number, number, number]): number {
  const [lr, lg, lb] = [r, g, b].map((c) => {
    const s = c / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  return 0.2126 * lr + 0.7152 * lg + 0.0722 * lb;
}

function ratio(a: [number, number, number], b: [number, number, number]): number {
  const [hi, lo] = [relativeLuminance(a), relativeLuminance(b)].sort((x, y) => y - x);
  return (hi + 0.05) / (lo + 0.05);
}

/**
 * The accent as a colour to be *read in*, which is not the same question as
 * the accent as a colour to paint with.
 *
 * `--accent` is a fill: a button, a bar, a tint behind a badge, and it is
 * whatever the user picked. Used as text it has to hold its own against the
 * page instead, and the default green that reads at 10:1 on this app's near
 * black reads at 1.7:1 on its white — a word nobody can make out. So the
 * accent is walked toward the paper's opposite until the worst background it
 * lands on clears 4.5:1, and the result is published as its own property.
 *
 * Its own tint counts as a background: a badge paints that tint from
 * `--accent` and then writes this on top, so the two are measured together.
 *
 * Twenty steps, then give up and answer with the theme's body colour. Giving
 * up has to mean *legible*, never *nearly the accent*: an accent this cannot
 * satisfy is one no amount of nudging will save, and ordinary text is the one
 * answer that is always readable. `contrastInk` gives up the same way and
 * says why.
 */
function accentText(hex: string, light: boolean): string {
  const accent = channels(hex);
  if (!accent) return light ? "#131a22" : "#e6edf3";
  const paper = channels(light ? "#ffffff" : "#11171f")!;
  const against = [
    ...SURFACES[light ? "light" : "dark"].map((s) => channels(s)!),
    tint(accent, paper, 0.14),
  ];
  return walk(accent, light, against);
}

/**
 * Quiet text sitting on a tint of the accent instead of on a surface — the
 * sidebar's shortcut hint on whichever row is current, and nothing else today.
 *
 * Derived rather than written down for the reason the tint itself is: its
 * background is a percentage of a colour the user chose, and the picker takes
 * any colour at all. A fixed grey can be made to work for the eight swatches
 * and still fail on a white accent, where 18% over this theme's surface lifts
 * the row far enough that the only greys that clear it are lighter than
 * `--text-dim` — which would print the quiet tier louder than the ordinary
 * one. So it starts from `--text-faint` and moves only as far as it must.
 */
function textOnTint(hex: string, light: boolean): string {
  const accent = channels(hex);
  const faint = channels(light ? "#5e6974" : "#8795a5")!;
  if (!accent) return `#${faint.map((c) => c.toString(16).padStart(2, "0")).join("")}`;
  const paper = channels(light ? "#ffffff" : "#11171f")!;
  // Both the resting tint and the hover one, so pointing at the row does not
  // undo it.
  const against = [tint(accent, paper, 0.13), tint(accent, paper, 0.18)];
  return walk(faint, light, against);
}

/** `pct` of `fg` painted over `bg`, which is what `color-mix` leaves behind. */
function tint(
  fg: [number, number, number],
  bg: [number, number, number],
  pct: number,
): [number, number, number] {
  return fg.map((c, i) => Math.round(c * pct + bg[i] * (1 - pct))) as [
    number,
    number,
    number,
  ];
}

/**
 * Move a colour toward this theme's far end until it clears 4.5:1 on every
 * background it has to sit on.
 *
 * Twenty steps, then give up and answer with the theme's body colour. Giving
 * up has to mean *legible*, never *nearly the colour asked for*: a colour this
 * cannot satisfy is one no amount of nudging will save, and ordinary text is
 * the one answer that is always readable. `contrastInk` gives up the same way
 * and says why.
 */
function walk(
  from: [number, number, number],
  light: boolean,
  against: [number, number, number][],
): string {
  for (let step = 0; step <= 20; step++) {
    const t = step / 20;
    const moved = from.map((c) =>
      Math.round(light ? c * (1 - t) : c + (255 - c) * t),
    ) as [number, number, number];
    if (against.every((s) => ratio(moved, s) >= 4.5)) {
      return `#${moved.map((c) => c.toString(16).padStart(2, "0")).join("")}`;
    }
  }
  return light ? "#131a22" : "#e6edf3";
}

/** Relative luminance test, so a pale accent gets dark text and vice versa. */
function contrastInk(hex: string): string {
  const m = /^#?([\da-f]{6})$/i.exec(hex.trim());
  // White, not the near-black this used to return. An unparseable accent is
  // something that got past `config.rs` into `--accent`, and nothing here
  // knows what colour the browser made of it — but every accent this app has
  // ever shipped is dark enough to read white on, and dark ink on an unknown
  // colour is the one guess that can disappear entirely.
  if (!m) return "#ffffff";
  const int = parseInt(m[1], 16);
  const [r, g, b] = [(int >> 16) & 255, (int >> 8) & 255, int & 255].map((c) => {
    const s = c / 255;
    return s <= 0.03928 ? s / 12.92 : ((s + 0.055) / 1.055) ** 2.4;
  });
  const luminance = 0.2126 * r + 0.7152 * g + 0.0722 * b;
  return luminance > 0.45 ? "#0b0f14" : "#ffffff";
}

export function formatDuration(seconds: number): string {
  if (seconds < 60) return `${Math.round(seconds)}s`;
  const minutes = Math.floor(seconds / 60);
  if (minutes < 60) return `${minutes}m`;
  const hours = Math.floor(minutes / 60);
  const rem = minutes % 60;
  return rem ? `${hours}h ${rem}m` : `${hours}h`;
}
