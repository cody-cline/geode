import { mockIPC } from "@tauri-apps/api/mocks";
import { emit } from "@tauri-apps/api/event";

import type { ConsoleEvent, RemoteServer } from "../../src/manage/types";
import type { PlayerListEntry, PlayerListId, PlayerLists, ServerLine } from "../../src/lib/types";

/**
 * Made-up computers for looking at the screens in a browser: one with servers
 * that start and stop, one that cannot be reached and one that took this phone
 * off its list. `?pretend=empty` has none.
 */
export function pretend() {
  const wait = (ms: number) => new Promise((done) => setTimeout(done, ms));
  const computers = new URLSearchParams(location.search).get("pretend") === "empty" ? [] : [
    { id: "pc", name: "Workshop PC", removed: false, host: false },
    { id: "attic", name: "Attic", removed: false, host: false },
    { id: "old", name: "Old laptop", removed: true, host: false },
  ];
  const server = (id: string, name: string, kind: string, mcVersion: string, running = false): RemoteServer => ({
    id, name, kind, mcVersion, running, installed: id !== "new", eulaAccepted: true,
    settings: { memoryMb: 4096, autoRestart: false, startWithHost: false },
  });
  const servers = [
    server("survival", "Survival", "paper", "1.21.11", true),
    server("create", "Create: Above and Beyond with friends from work", "neoforge", "1.21.1"),
    server("new", "New one", "fabric", "26.3"),
  ];
  const start = Date.now();
  const at = (n: number) => new Date(start - 600_000 + n * 1000).toTimeString().slice(0, 8);
  const said: string[] = [
    `[${at(0)} INFO]: Starting minecraft server version 1.21.11`,
    `[${at(1)} INFO]: Loading properties`,
    `[${at(1)} WARN]: **** SERVER IS RUNNING IN OFFLINE/INSECURE MODE!`,
    `[${at(2)} INFO]: Preparing level "world"`,
    `[${at(5)} INFO]: Done (5.123s)! For help, type "help"`,
    `[${at(9)} ERROR]: Could not load 'plugins/Dynmap-3.7.jar' in folder 'plugins'`,
    "java.lang.UnsupportedClassVersionError: org/dynmap/bukkit/DynmapPlugin has been compiled by a more recent version of the Java Runtime",
    "\tat java.base/java.lang.ClassLoader.defineClass1(Native Method) ~[?:?]",
    ...Array.from({ length: 60 }, (_, n) => `[${at(20 + n * 7)} INFO]: ${["Alex_42", "stone_mason"][n % 2]} ${["joined the game", "left the game", "has made the advancement [Stone Age]"][n % 3]}`),
  ];
  const entry = (name: string, more: Partial<PlayerListEntry> = {}): PlayerListEntry => ({
    name, uuid: `${name}-uuid`, ip: null, level: null, reason: null, created: null, ...more,
  });
  const has = {
    known: true, whoIsOnline: true, whitelistAdd: true, whitelistRemove: true, whitelistToggle: true,
    op: true, deop: true, ban: true, pardon: true, banIp: true, pardonIp: true, kick: true,
  };
  const lists: Omit<PlayerLists, "running"> = {
    whitelist: [entry("Alex_42"), entry("stone_mason")],
    ops: [entry("Alex_42", { level: 4 })],
    bans: [entry("griefer99", { reason: "Blew up the town hall" })],
    ipBans: [],
    whitelistOn: true, onlineMode: true, console: has,
  };
  let online = ["Alex_42", "stone_mason"];
  const day = 86_400;
  const now = Math.floor(start / 1000);
  let backups = [
    { name: "a.zip", size: 412_000_000, createdAt: now - 3600 },
    { name: "b.zip", size: 409_500_000, createdAt: now - day },
    { name: "c.zip", size: 380_100_000, createdAt: now - 9 * day },
  ];
  const properties = [
    ["difficulty", "normal"], ["gamemode", "survival"], ["level-seed", ""], ["hardcore", "false"], ["pvp", "true"],
    ["max-players", "20"], ["motd", "Come in and build something"], ["white-list", "true"], ["server-port", "25565"],
    ["view-distance", "10"], ["online-mode", "true"], ["rcon.password", ""], ["some-new-setting", "3"],
  ].map(([key, value]) => ({ key, value }));

  const tell = (serverId: string, topic: string, payload: unknown) =>
    void emit("geode://computer-console", { computerId: "pc", serverId, topic, payload } satisfies ConsoleEvent);
  const line = (serverId: string, text: string) => {
    if (serverId === "survival") said.push(text);
    tell(serverId, "geode://server-log", { serverId, line: text, stream: "out" } satisfies ServerLine);
  };
  const stamp = () => new Date().toTimeString().slice(0, 8);
  let chatter: ReturnType<typeof setInterval> | undefined;

  async function ask({ id, method, path, body }: { id: string; method: string; path: string; body: any }) {
    await wait(250);
    if (id === "attic") throw "Attic does not answer. It may be off, or not connected to the internet.";
    if (id === "old") throw "Old laptop no longer knows this device.";
    const [, , , sid, ...rest] = path.split("/");
    if (!sid) return servers;
    const it = servers.find((s) => s.id === sid);
    if (!it) throw `no server called \`${sid}\``;
    const what = `${method} ${rest.join("/")}`;
    const changed = (words: string) => ({
      via: it.running ? "console" : "file", said: it.running ? [words] : [], lists: { ...lists, running: it.running },
    });
    if (what === "GET ") return it;
    if (what === "POST start") {
      if (it.id === "create") throw "Accept Minecraft's EULA for this server in Geode on that computer first.";
      await wait(1500);
      it.running = true;
      tell(sid, "geode://server-started", { serverId: sid, pid: 1, restarts: 0 });
      line(sid, `[${stamp()} INFO]: Starting minecraft server version 1.21.11`);
      return {};
    }
    if (what === "POST stop") {
      setTimeout(() => {
        line(sid, `[${stamp()} INFO]: Saving worlds`);
        it.running = false;
        tell(sid, "geode://server-exit", { serverId: sid, code: 0, success: true, askedFor: true });
      }, 2500);
      return { stopping: true };
    }
    if (what === "POST command") {
      line(sid, `[${stamp()} INFO]: Unknown command: ${body.command}`);
      return { sent: true };
    }
    if (what === "GET console/recent")
      return { lines: sid === "survival" ? said.map((text) => ({ serverId: sid, line: text, stream: "out" })) : [] };
    if (what === "GET players")
      return { lists: { ...lists, running: it.running }, online: it.running ? { players: online, said: [] } : null };
    if (what === "POST players/kick") {
      online = online.filter((name) => name !== body.name);
      return changed(`Kicked ${body.name}`);
    }
    if (what === "PUT players/whitelist-on") {
      lists.whitelistOn = body.on;
      return changed(`Whitelist is now turned ${body.on ? "on" : "off"}`);
    }
    if (rest[0] === "players") {
      const of = ({ whitelist: "whitelist", ops: "ops", bans: "bans", "ip-bans": "ipBans" } as const)[rest[1] as PlayerListId];
      if (rest[2]) lists[of] = lists[of].filter((e) => (e.ip ?? e.name) !== body.target);
      else lists[of] = [...lists[of], of === "ipBans" ? entry("", { uuid: "", ip: body.target }) : entry(body.target)];
      return changed(`${rest[2] ? "Removed" : "Added"} ${body.target}`);
    }
    if (what === "GET backups") return backups;
    if (what === "POST backups") {
      void (async () => {
        const job = { id: `server-backup:${sid}`, stage: "Backing up", total: 10, done: false, error: null };
        for (let n = 0; n < 10; n++) {
          tell(sid, "geode://progress", { ...job, detail: "world/region", current: n });
          await wait(300);
        }
        backups = [{ name: "new.zip", size: 413_000_000, createdAt: Math.floor(Date.now() / 1000) }, ...backups];
        tell(sid, "geode://progress", { ...job, detail: "", current: 10, done: true });
      })();
      return { started: true };
    }
    if (rest[0] === "backups") {
      if (method === "DELETE") backups = backups.filter((b) => b.name !== rest[1]);
      else await wait(1500);
      return null;
    }
    if (what === "GET properties") return properties;
    if (what === "PUT properties") {
      for (const { key, value } of body) properties.find((p) => p.key === key)!.value = value;
      return null;
    }
    throw `nothing pretends to answer ${what}`;
  }

  mockIPC(
    async (command, args: any) => {
      switch (command) {
        case "list_computers":
          return computers.map((c) => ({ ...c }));
        case "add_computer":
          await wait(900);
          if (args.password !== "password") throw "That password or link is not right. Open a new one on the computer and try again.";
          computers.push({ id: "pc", name: "Workshop PC", removed: false, host: false });
          return computers.at(-1);
        case "forget_computer":
          computers.splice(computers.findIndex((c) => c.id === args.id), 1);
          return;
        case "ask_computer":
          return ask(args);
        case "open_computer_console": {
          const { serverId } = args;
          tell(serverId, "geode://console-state", { open: true, problem: null });
          clearInterval(chatter);
          let n = 0;
          chatter = setInterval(() => {
            if (servers.find((s) => s.id === serverId)?.running) {
              line(serverId, `[${stamp()} INFO]: <Alex_42> still here ${++n}`);
            }
          }, 2000);
          return;
        }
        case "close_computer_console":
          clearInterval(chatter);
          return;
        case "read_picture":
          return null;
        default:
          return null;
      }
    },
    { shouldMockEvents: true },
  );
  // A lost connection, from the browser's own console.
  Object.assign(window, {
    lose: (serverId = "survival") =>
      tell(serverId, "geode://console-state", { open: false, problem: "Workshop PC does not answer. Trying again." }),
    find: () => tell("survival", "geode://console-state", { open: true, problem: null }),
  });
}
