import {
  memo,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import type { KeyboardEvent } from "react";
import { convertFileSrc } from "@tauri-apps/api/core";
import { openUrl } from "@tauri-apps/plugin-opener";
import clsx from "clsx";
import type { CSSProperties } from "react";
import {
  Link2 as LinkIcon,
  Settings2,
  ArrowLeft,
  ChevronRight,
  Clock,
  ExternalLink,
  FolderOpen,
  Loader2,
  Package,
  Play,
  Plus,
  Square,
  Trash2,
  Upload,
} from "lucide-react";

import DeleteServerModal from "../components/DeleteServerModal";
import HomeNetwork from "../components/HomeNetwork";
import ImageField from "../components/ImageField";
import Log4ShellSetting from "../components/Log4ShellSetting";
import SandboxSetting from "../components/SandboxSetting";
import LogFilesPanel from "../components/LogFilesPanel";
import type { LogSource } from "../components/LogFilesPanel";
import InstanceIcon from "../components/InstanceIcon";
import Modal from "../components/Modal";
import RefusedModal from "../components/RefusedModal";
import TransferServerModal from "../components/TransferServerModal";
import Browse from "./Browse";
import GraphTab from "./instance/GraphTab";
import ServerContentTab from "./server/ContentTab";
import type { ServerFolder } from "./server/ContentTab";
import PlayersTab from "./server/PlayersTab";
import Properties from "./server/Properties";
import ShareTab from "./server/ShareTab";
import ShareMenu from "../components/ShareMenu";
import type { ShareItem } from "../components/ShareMenu";
import StatusNote from "../components/StatusNote";
import Where from "../components/Where";
import { openFolder, sayMoved } from "../lib/actions";
import { api, errorMessage } from "../lib/api";
import {
  parseLine,
  pieces,
  suggest,
  complete as completeWith,
} from "../lib/serverConsole";
import { fileSize, hashHue, relativeTime } from "../lib/format";
import { RESTORING_SAYS, serverRestoring } from "../lib/held";
import { hasLog4Shell } from "../lib/mcversion";
import { rovingKey } from "../lib/rovingFocus";
import { lineKey, useStore } from "../lib/store";
import type {
  BackupInfo,
  CommandNode,
  ContentKind,
  Refused,
  Schedule,
  Server,
  ServerLine,
  ServerSettings,
} from "../lib/types";

import styles from "./ServerView.module.css";

const TABS = [
  { id: "console", label: "Console" },
  { id: "logs", label: "Logs" },
  // Who may play. Its own tab rather than a corner of Properties: the whitelist
  // was one boolean in that table with no way to manage who was on it.
  { id: "players", label: "Players" },
  { id: "content", label: "Content" },
  // The same dependency field an instance draws. A server's mods folder is a
  // mods folder, and it keeps the same provenance records.
  { id: "graph", label: "Dependencies" },
  // Named for what the pane is mostly made of: retention, "Back up now", the
  // list, Restore, Delete. None of that happens without being asked, so
  // "Automation" sent an admin who needed a restore to the one word up here
  // that does not describe it. The schedules keep their place on this tab
  // under their own heading — a backup on a timer is still a backup, and a
  // command on a timer is the same idea one step over.
  { id: "backups", label: "Backups" },
  // Its own tab, not a Settings section: whether players can reach the server
  // is live state an admin comes back to check, and at the foot of a long
  // settings page nobody would find it.
  { id: "share", label: "Share" },
  { id: "settings", label: "Settings" },
] as const;

type TabId = (typeof TABS)[number]["id"];

/**
 * The tab each server was last left on.
 *
 * `App` builds a fresh `ServerView` per server id, so every bit of tab state
 * goes when you open another one — which is what keeps one server's open
 * dialogs and drafts out of the next server's screen. The tab itself is the
 * one piece worth carrying across: somebody part-way down a Players list who
 * checks a second server and comes back did not ask to be put on the console,
 * and `Route`'s `tab` cannot answer for them, because the sidebar row and the
 * servers list both navigate without one.
 *
 * Keyed by id, for the session only. Where you had a screen open is not worth
 * a line in anybody's config file.
 */
const lastTab = new Map<string, TabId>();

/** The longest start every candidate shares — what Tab completes to. */
function commonPrefix(items: string[]): string {
  if (items.length === 0) return "";
  let prefix = items[0];
  for (const item of items) {
    while (!item.startsWith(prefix)) prefix = prefix.slice(0, -1);
  }
  return prefix;
}

/**
 * One line, with its parts told apart.
 *
 * The timestamp, the thread and the level are structure rather than content,
 * so they recede; what the server actually said keeps the foreground, with the
 * few things inside it worth picking out — quoted strings, addresses, numbers,
 * the word Exception — lifted from it.
 *
 * A line with no prefix has no level of its own to print, and
 * that is exactly the stderr case — a JVM crash arrives with no prefix at all.
 * So the stream is named instead, and named as Geode's own word rather than
 * dressed as the bracketed prefix a server writes, because the server did not
 * say it. Only there: a prefixed line already spells its level out, and saying
 * it twice on every line is what makes a console unreadable. The red stays as
 * the second channel rather than the only one.
 */
const ConsoleLine = memo(function ConsoleLine({ entry }: { entry: ServerLine }) {
  const parsed = parseLine(entry);
  return (
    <div className={clsx(styles.line, styles[parsed.level])}>
      {/* Paper names no thread and writes its level in here: `[12:00:00 INFO]`. */}
      {parsed.time && (
        <span className={styles.time}>
          [{parsed.time}
          {!parsed.thread && ` ${parsed.level.toUpperCase()}`}]{" "}
        </span>
      )}
      {parsed.thread ? (
        <span className={styles.thread}>
          [{parsed.thread}/{parsed.level.toUpperCase()}]{" "}
        </span>
      ) : (
        !parsed.time &&
        entry.stream === "err" && <span className={styles.stream}>stderr · </span>
      )}
      {pieces(parsed.message).map((piece, i) =>
        piece.kind ? (
          <span key={i} className={styles[piece.kind]}>
            {piece.text}
          </span>
        ) : (
          <span key={i}>{piece.text}</span>
        ),
      )}
    </div>
  );
});

export default function ServerView({ id }: { id: string }) {
  const servers = useStore((s) => s.servers);
  const navigate = useStore((s) => s.navigate);
  const toast = useStore((s) => s.toast);
  const reportError = useStore((s) => s.reportError);
  const refreshServers = useStore((s) => s.refreshServers);
  const clearServerLog = useStore((s) => s.clearServerLog);

  const [active, setActive] = useState<TabId>(() => lastTab.get(id) ?? "console");
  // Only for the tab that shows them, or a server that is starting would have
  // every other tab drawn again with each thing it says.
  const lines = useStore((s) => (active === "console" ? s.serverLogs[id] : undefined));
  // Written here rather than at the four places that set the tab, so a fifth
  // one cannot forget to.
  useEffect(() => {
    lastTab.set(id, active);
  }, [id, active]);
  const [busy, setBusy] = useState(false);
  const restoring = useStore((s) => serverRestoring(s.progress, id));
  const [askEula, setAskEula] = useState(false);
  const [command, setCommand] = useState("");
  const [history, setHistory] = useState<string[]>([]);
  const [historyAt, setHistoryAt] = useState<number | null>(null);
  /**
   * The server's own command tree, written by the probe that rides along on its
   * JVM. Vanilla, mods and plugins alike, with their subcommands — there is no
   * guessing left to do, so there is no guessing here.
   */
  const [commands, setCommands] = useState<CommandNode[]>([]);

  // Which folder is being added to, and what is already in it — so browsing
  // can mark the rows that are.
  const [adding, setAdding] = useState<ServerFolder | null>(null);
  const [present, setPresent] = useState<Set<string>>(new Set());

  const logSource: LogSource = useMemo(
    () => ({
      list: () => api.listServerLogs(id),
      read: (name) => api.readServerLog(id, name),
      remove: (name) => api.deleteServerLog(id, name),
      report: (name) => api.serverReport(id, name),
    }),
    [id],
  );

  useEffect(() => {
    if (!adding) return;
    let cancelled = false;
    api
      .listServerContent(id, adding)
      .then((items) => {
        if (cancelled) return;
        setPresent(
          new Set(
            items
              .filter((i) => i.provider && i.projectId)
              .map((i) => `${i.provider}:${i.projectId}`),
          ),
        );
      })
      .catch((e) => {
        if (cancelled) return;
        // An empty set is the only thing `Browse` can be handed — `installed`
        // is a `Set`, so there is no value in it for "I could not look" — and
        // an empty one marks every row in the add panel as not installed. So
        // the failure is said out loud instead; it used to be swallowed
        // whole, with nothing anywhere to explain why a plugin the server
        // already has is offering itself again. Installing it twice is not
        // the harm: `install_into` removes the records for a project under
        // either provider id before it writes the new file, so what this
        // costs is a wasted download and an admin misinformed about what
        // their own server holds.
        setPresent(new Set());
        reportError("Could not read what this folder already holds", e);
      });
    return () => {
      cancelled = true;
    };
  }, [adding, id, reportError]);

  const server = servers.find((s) => s.id === id);

  // Once for each time this page is opened, and not while somebody is on it.
  const [refused, setRefused] = useState<Refused[]>([]);
  const asks = useStore((s) => s.config?.askAboutRefused);
  const keeps =
    server?.keepsFromHome &&
    server.settings.homeAllowed !== undefined &&
    !server.settings.allowHomeNetwork &&
    !server.settings.allowUnsandboxed;
  const asked = useRef(false);
  useEffect(() => {
    if (!asks || !keeps || asked.current) return;
    asked.current = true;
    api
      .listServerRefused(id)
      .then((all) => setRefused(all.filter((one) => !one.seen)))
      .catch(() => {});
  }, [id, asks, keeps]);

  useEffect(() => {
    if (servers.length > 0 && !server) navigate({ view: "servers" });
  }, [servers, server, navigate]);

  // Follow the tail unless the reader has scrolled away from it.
  const scroller = useRef<HTMLDivElement>(null);
  const stuck = useRef(true);
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el && stuck.current) el.scrollTop = el.scrollHeight;
  }, [lines]);

  const shown = useMemo(() => lines ?? [], [lines]);

  // Re-read when the server starts, because the probe writes the tree during
  // startup: a mod added since last time appears without anyone asking.
  useEffect(() => {
    let cancelled = false;
    const load = () =>
      api
        .serverCommands(id)
        .then((tree) => !cancelled && setCommands(tree))
        .catch(() => {});
    void load();
    // Once more shortly after starting, for the gap between the console
    // accepting input and the probe having finished its first pass.
    const again = server?.running ? setTimeout(load, 4000) : undefined;
    return () => {
      cancelled = true;
      if (again) clearTimeout(again);
    };
  }, [id, server?.running]);

  const matches = useMemo(() => suggest(command, commands), [command, commands]);

  if (!server) {
    return (
      <div className={styles.loading}>
        <Loader2 size={20} className="spin" />
      </div>
    );
  }

  // Adding takes over the view, the way it does for an instance: this is the
  // browse experience and it needs the room.
  if (adding) {
    return (
      <Browse
        onDone={() => setAdding(null)}
        server={{
          name: server.name,
          installed: present,
          // Client mods are mods to search for; only where they go differs.
          kind: adding === "clientmod" ? "mod" : adding,
          mcVersion: server.mcVersion,
          // Only mods are loader-specific. A Bukkit plugin runs on Paper,
          // Spigot and Purpur alike, so narrowing plugins to one of those
          // would hide most of them.
          loader:
            adding === "mod" || adding === "clientmod"
              ? (server.modLoader ?? null)
              : null,
          onInstall: (project) => {
            void api
              .installServerContent(id, project.provider, project.id, adding)
              .then((report) => {
                setPresent((was) =>
                  new Set(was).add(`${project.provider}:${project.id}`),
                );
                // The server keeps a mod Modrinth lists as client-only for its
                // players rather than loading it, and says where it went.
                if (adding === "mod" && report.kind === "clientmod") {
                  toast({
                    kind: "info",
                    title: `${project.name} went to Client mods`,
                    body: "It only runs in players' games, so this server keeps it for players and never loads it.",
                  });
                }
                if (report.skipped.length > 0) {
                  toast({
                    kind: "error",
                    title: `${project.name} needs more than itself`,
                    body: report.skipped.join("; "),
                  });
                }
              })
              .catch((e) => reportError(`Could not install ${project.name}`, e));
          },
        }}
      />
    );
  }

  async function start(server: Server) {
    // Mojang's EULA is the user's to accept, and asking before the first start
    // means the answer is not a failed boot followed by a second one.
    // Asked of the server rather than of a list of kind names written here:
    // which software needs Mojang's licence accepted is a fact about that
    // software, and `ServerKind::needs_eula` is the one place that holds it.
    if (!server.eulaAccepted && server.needsEula) {
      setAskEula(true);
      return;
    }
    setBusy(true);
    try {
      const started = await api.startServer(server.id);
      await refreshServers();
      sayMoved(started.moved);
    } catch (e) {
      reportError(`Could not start ${server.name}`, e);
    } finally {
      setBusy(false);
    }
  }

  async function acceptAndStart(server: Server) {
    setBusy(true);
    try {
      await api.acceptServerEula(server.id);
      const started = await api.startServer(server.id);
      await refreshServers();
      setAskEula(false);
      sayMoved(started.moved);
    } catch (e) {
      reportError(`Could not start ${server.name}`, e);
    } finally {
      setBusy(false);
    }
  }

  async function stop(server: Server) {
    setBusy(true);
    try {
      await api.stopServer(server.id);
      toast({
        kind: "info",
        title: `Stopping ${server.name}`,
        body: "Waiting for it to save and shut down.",
      });
    } catch (e) {
      reportError(`Could not stop ${server.name}`, e);
    } finally {
      setBusy(false);
    }
  }

  async function send() {
    const text = command.trim();
    if (!text || !server?.running) return;
    setCommand("");
    setHistory((past) => [...past.filter((c) => c !== text), text].slice(-100));
    setHistoryAt(null);
    try {
      await api.sendServerCommand(id, text);
    } catch (e) {
      reportError("Could not send that command", e);
    }
  }

  /** Complete to as much as every candidate agrees on, the way a shell does. */
  function complete() {
    if (matches.length === 0) return;
    const names = matches.map((m) => m.name);
    const shared = commonPrefix(names);
    const last = command.split(/\s+/).pop() ?? "";
    // A shell completes as far as every candidate agrees and then stops; only
    // when that adds nothing does it commit to the first.
    setCommand(completeWith(command, shared.length > last.length ? shared : names[0]));
  }

  /** Up and down walk previous commands, as a terminal does. */
  function onKey(e: KeyboardEvent<HTMLInputElement>) {
    if (e.key === "Tab") {
      // Never let Tab leave the console: there is nowhere useful to go.
      e.preventDefault();
      complete();
      return;
    }
    if (e.key === "Enter") {
      void send();
      return;
    }
    if (e.key !== "ArrowUp" && e.key !== "ArrowDown") return;
    if (history.length === 0) return;
    e.preventDefault();

    const next =
      e.key === "ArrowUp"
        ? historyAt === null
          ? history.length - 1
          : Math.max(0, historyAt - 1)
        : historyAt === null
          ? null
          : historyAt + 1 >= history.length
            ? null
            : historyAt + 1;

    setHistoryAt(next);
    setCommand(next === null ? "" : history[next]);
  }

  /**
   * A server's pack is not a file somebody uploads — it is served by the
   * server itself, over its own address, while it is running. So there is no
   * "make a link" here the way there is on an instance: the link already
   * exists, and this copies it.
   *
   * It is read fresh rather than remembered, because the link is built from
   * the address, the port and the certificate, and a remembered one goes stale
   * the moment any of those move.
   */
  async function copyJoinLink() {
    try {
      const share = await api.getServerShare(id);
      if (!share?.link) {
        setActive("share");
        toast({
          kind: "info",
          title: "This server is not shared yet",
          body: "Turn sharing on here and Geode will make a link for it.",
        });
        return;
      }
      await navigator.clipboard.writeText(share.link);
      await api.shareLinkCopied(id).catch(() => {});
      toast({ kind: "success", title: "Join link copied" });
    } catch (e) {
      reportError("Could not copy the join link", e);
    }
  }

  const shareItems: ShareItem[] = [
    {
      kind: "item",
      label: "Copy the join link",
      icon: <LinkIcon size={14} />,
      onSelect: () => void copyJoinLink(),
    },
    { kind: "rule" },
    {
      kind: "item",
      label: "Sharing settings\u2026",
      icon: <Settings2 size={14} />,
      onSelect: () => setActive("share"),
    },
  ];

  // A server has no pack artwork, so it gets the same generated wash an
  // instance without a banner gets — the layout is then identical either way.
  const hue = hashHue(server.id);

  const shownTabs = TABS.filter(
    // A server that keeps neither mods nor plugins — a proxy, or plain
    // vanilla — has nothing to draw a dependency field from. A proxy has
    // no world and no Minecraft version of its own, so no pack to share.
    (tab) =>
      (tab.id !== "graph" || server.takesMods || server.takesPlugins) &&
      // A proxy hosts no world, so it has no whitelist, operators or
      // bans of its own — the servers behind it do.
      (tab.id !== "players" || server.hasWorld) &&
      (tab.id !== "share" || server.hasWorld),
  );
  // The arrows step through the tabs this server actually has, not the eight
  // written above: a tab nobody can click is not one the keyboard may land on.
  const tabIds = shownTabs.map((tab) => tab.id);

  return (
    <>
      <div className={styles.hero} data-thing={`server:${id}`}>
        {/* An uploaded banner wins, then the modpack's own artwork if this
            server was built from one, then the generated wash. */}
        {server.bannerPath ? (
          <img className={styles.heroImg} src={convertFileSrc(server.bannerPath)} alt="" />
        ) : server.pack?.bannerUrl ?? server.pack?.iconUrl ? (
          <img
            className={styles.heroImg}
            src={(server.pack?.bannerUrl ?? server.pack?.iconUrl) as string}
            alt=""
          />
        ) : (
          <span
            className={clsx(styles.heroImg, styles.heroWash)}
            style={
              {
                "--hero-hue-from": hue,
                "--hero-hue-to": (hue + 55) % 360,
              } as CSSProperties
            }
          />
        )}
        <span className={styles.heroScrim} />

        <button
          className={styles.back}
          onClick={() => navigate({ view: "servers" })}
          aria-label="Back to servers"
        >
          <ArrowLeft size={17} />
        </button>

        <header className={styles.header}>
        {/* Servers have no icon of their own, and InstanceIcon only needs a
            name to generate one — so the treatment is shared rather than
            reimplemented. */}
        <InstanceIcon
          instance={{
            id: server.id,
            name: server.name,
            iconPath: server.iconPath,
          }}
          size={64}
          radius={16}
        />

        <div className={styles.headText}>
          <h1 className={styles.name}>{server.name}</h1>
          <div className={styles.meta}>
            <Where server={server} />
            <span className="badge badge-accent">{server.kindName}</span>
            <span>Minecraft {server.mcVersion}</span>
            {server.build && <span className="badge">build {server.build}</span>}
            {server.pack &&
              (server.pack.pageUrl ? (
                <button
                  className={clsx("badge", styles.packLink)}
                  onClick={() => void openUrl(server.pack!.pageUrl!)}
                  title={`Open ${server.pack.name}`}
                >
                  <Package size={10} />
                  {server.pack.name} {server.pack.version}
                  <ExternalLink size={9} />
                </button>
              ) : (
                <span className="badge">
                  <Package size={10} />
                  {server.pack.name} {server.pack.version}
                </span>
              ))}
            {server.running && <span className={styles.live}>running</span>}
            {(server.sandboxMissing || server.settings.allowUnsandboxed) && (
              <button
                className={clsx("badge badge-warn", styles.packLink)}
                onClick={() => setActive("settings")}
                title="See why in Settings"
              >
                not sandboxed
              </button>
            )}
          </div>
          {server.pack?.summary && (
            <p className={styles.packSummary}>{server.pack.summary}</p>
          )}
          <div className={styles.stats}>
            <span>
              <Clock size={11} />
              {server.lastStarted
                ? `Last started ${relativeTime(server.lastStarted)}`
                : "Never started"}
            </span>
            <span>{server.settings.memoryMb} MB</span>
            {server.javaMajor && <span>Java {server.javaMajor}</span>}
          </div>
        </div>

        <div className={styles.actions}>
          {!server.host && (
            <button className="btn" onClick={() => void openFolder("server", id)}>
              <FolderOpen size={15} />
              Folder
            </button>
          )}
          {server.hasWorld && <ShareMenu items={shareItems} />}
          {server.running ? (
            <button
              className="btn btn-danger"
              onClick={() => void stop(server)}
              disabled={busy}
            >
              {busy ? (
                <Loader2 size={14} className="spin" />
              ) : (
                <Square size={13} fill="currentColor" />
              )}
              Stop
            </button>
          ) : (
            <button
              className="btn btn-primary"
              onClick={() => void start(server)}
              disabled={busy || restoring || !server.installed}
              title={
                restoring
                  ? RESTORING_SAYS
                  : server.installed
                    ? undefined
                    : "This server has no software installed yet"
              }
            >
              {busy ? (
                <Loader2 size={14} className="spin" />
              ) : (
                <Play size={14} fill="currentColor" />
              )}
              Start
            </button>
          )}
        </div>
        </header>
      </div>

      <nav className={styles.tabs}>
        {/* The tabs on their own, so the element carrying `role="tablist"`
            holds tabs and nothing else — Clear, on the end of this row, is a
            button about the console rather than a ninth section. One tab stop
            for the strip, arrows between the tabs from there and the tab they
            land on shown, which is the contract `rovingKey` and the radio
            groups share. */}
        <div
          className={styles.tabStrip}
          role="tablist"
          aria-label="Server sections"
          onKeyDown={(e) => {
            const next = rovingKey(e, tabIds);
            if (next) setActive(next);
          }}
        >
          {shownTabs.map((tab) => (
            <button
              key={tab.id}
              id={`server-tab-${tab.id}`}
              className={clsx(styles.tab, active === tab.id && styles.tabActive)}
              onClick={() => setActive(tab.id)}
              role="tab"
              aria-selected={active === tab.id}
              aria-controls="server-tabpanel"
              tabIndex={active === tab.id ? 0 : -1}
              data-roving={tab.id}
            >
              {tab.label}
            </button>
          ))}
        </div>
        <div style={{ flex: 1 }} />
        {active === "console" && shown.length > 0 && (
          <button className="btn btn-sm" onClick={() => clearServerLog(id)}>
            <Trash2 size={14} />
            Clear
          </button>
        )}
      </nav>

      {/* One panel that swaps, since the tabs are local state rather than
          routes — so every tab points at this element and it says which tab
          it is currently showing. Focusable in its own right: the console is
          a scrolling region, and a panel reached by Tab is how the keyboard
          gets into it. */}
      <div
        className={styles.body}
        id="server-tabpanel"
        role="tabpanel"
        aria-labelledby={`server-tab-${active}`}
        tabIndex={0}
      >
      {active === "console" ? (
        <div className={styles.console}>
          <div
            className={styles.scroll}
            data-lines
            ref={scroller}
            onScroll={(e) => {
              const el = e.currentTarget;
              stuck.current =
                el.scrollHeight - el.scrollTop - el.clientHeight < 40;
            }}
          >
            {shown.length === 0 ? (
              <p className={styles.quiet}>
                {server.running
                  ? "Waiting for output…"
                  : "Nothing yet. Start the server and its console appears here."}
              </p>
            ) : (
              shown.map((entry) => <ConsoleLine key={lineKey(entry)} entry={entry} />)
            )}
          </div>

          {/* Sits above the prompt rather than over the output, so it never
              covers the thing you are reading while you type. */}
          {matches.length > 0 && server.running && (
            <div className={styles.suggestions}>
              {matches.map((match) => (
                <button
                  key={match.name}
                  className={styles.suggestion}
                  onClick={() => setCommand(completeWith(command, match.name))}
                >
                  {match.name}
                  {/* What the server wants next, named but not offered — an
                      argument is a description, not a word to pick. */}
                  {match.args.length > 0 && (
                    <span className={styles.suggestArgs}>
                      {match.args.map((a) => `<${a}>`).join(" ")}
                    </span>
                  )}
                </button>
              ))}
              <span className={styles.suggestHint}>Tab to complete</span>
            </div>
          )}

          <div className={styles.prompt}>
            <ChevronRight size={15} className={styles.caret} />
            <input
              className={styles.input}
              value={command}
              placeholder={
                server.running
                  ? "Type a command and press Enter"
                  : "Server is not running"
              }
              disabled={!server.running}
              onChange={(e) => setCommand(e.target.value)}
              onKeyDown={onKey}
              spellCheck={false}
            />
          </div>
        </div>
      ) : active === "logs" ? (
        <LogFilesPanel source={logSource} />
      ) : active === "players" ? (
        <PlayersTab server={server} />
      ) : active === "content" ? (
        <ServerContentTab server={server} onBrowse={setAdding} />
      ) : active === "graph" ? (
        // Whichever folders this server actually keeps content in. A Paper
        // server has no mods, and a hybrid has both — so it gets the switch.
        <GraphTab
          id={server.id}
          source="server"
          folders={[
            ...(server.takesMods ? (["mod"] as ContentKind[]) : []),
            ...(server.takesPlugins ? (["plugin"] as ContentKind[]) : []),
          ]}
        />
      ) : active === "backups" ? (
        <BackupsPane server={server} starting={busy} />
      ) : active === "share" ? (
        <ShareTab server={server} />
      ) : (
        <SettingsTab server={server} />
      )}
      </div>

      {refused.length > 0 && (
        <RefusedModal server={server} refused={refused} onClose={() => setRefused([])} />
      )}

      {askEula && (
        <Modal
          title="Accept the Minecraft EULA"
          subtitle="Mojang requires this before this server will start."
          onClose={() => setAskEula(false)}
          width={480}
          footer={
            <>
              <button className="btn" onClick={() => setAskEula(false)}>
                Cancel
              </button>
              <button
                className="btn btn-primary"
                // Refuses Enter. Every other dialog here finishes on it, and
                // this is the one whose primary is a licence being agreed to
                // — "accepting Mojang's EULA is the user's act, not ours",
                // and a key pressed on a dialog that has just opened is not
                // an act anybody has made.
                data-enter="never"
                onClick={() => void acceptAndStart(server)}
                disabled={busy}
              >
                {busy && <Loader2 size={14} className="spin" />}
                Accept and start
              </button>
            </>
          }
        >
          <p className={styles.eula}>
            Running a Minecraft server means agreeing to Mojang&apos;s End User
            Licence Agreement. Accepting here writes <code>eula=true</code> into
            this server&apos;s <code>eula.txt</code>, which is exactly what you
            would do by hand.
          </p>
          <p className={styles.eula}>
            This is your agreement to make, so Geode asks rather than assuming —
            and asks now, before the first start, instead of letting it fail and
            making you start it twice.
          </p>
          <button
            className={styles.eulaLink}
            onClick={() => void openUrl("https://aka.ms/MinecraftEULA")}
          >
            Read the EULA
            <ExternalLink size={12} />
          </button>
        </Modal>
      )}
    </>
  );
}

/**
 * A server's backups: taking them, putting them back, and not keeping them
 * forever.
 */
function BackupsPane({
  server,
  starting,
}: {
  server: Server;
  /** A start pressed on this screen that has no process to show for it yet. */
  starting: boolean;
}) {
  // Off the job rather than `busy` below, which a look at another tab forgets.
  const restoring = useStore((s) => serverRestoring(s.progress, server.id));
  const reportError = useStore((s) => s.reportError);
  const toast = useStore((s) => s.toast);
  const refreshServers = useStore((s) => s.refreshServers);

  const [items, setItems] = useState<BackupInfo[] | null>(null);
  /**
   * Why the backups could not be listed, when they could not.
   *
   * A backup is the only copy of a world, a config and a player list that
   * exists nowhere else — the whole reason `server/backup.rs` leaves the
   * server's own software out — so "No backups yet" over a failed directory
   * read tells an admin the one thing Geode cannot fetch again is not there.
   * Read before a restore or a version change, that is the opposite of the
   * truth, and the toast is gone by then.
   */
  const [failed, setFailed] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /**
   * The one backup being asked about, and which question is being asked of it.
   * One piece of state rather than two: only one of these dialogs can be open
   * at a time, and a second flag beside the first is how both end up open over
   * each other. The same shape `WorldsTab` asks its questions in.
   */
  const [confirming, setConfirming] = useState<{
    kind: "restore" | "delete";
    info: BackupInfo;
  } | null>(null);
  const [keep, setKeep] = useState(server.settings.keepBackups);

  const load = useCallback(async () => {
    try {
      setItems(await api.listServerBackups(server.id));
      setFailed(null);
    } catch (e) {
      reportError("Could not list backups", e);
      // Still [] rather than null, so the skeletons stop; the branch for this
      // is checked before the one for a folder that really is empty.
      setItems([]);
      setFailed(errorMessage(e));
    }
  }, [server.id, reportError]);

  useEffect(() => {
    void load();
  }, [load]);

  async function take() {
    setBusy(true);
    try {
      const info = await api.createServerBackup(server.id);
      await load();
      toast({
        kind: "success",
        title: "Backup taken",
        body: `${info.name} · ${fileSize(info.size)}`,
      });
    } catch (e) {
      reportError("Could not back up the server", e);
    } finally {
      setBusy(false);
    }
  }

  async function restore(info: BackupInfo) {
    setBusy(true);
    setConfirming(null);
    try {
      await api.restoreServerBackup(server.id, info.name);
      toast({ kind: "success", title: `Restored ${info.name}` });
    } catch (e) {
      reportError("Could not restore that backup", e);
    } finally {
      setBusy(false);
    }
  }

  async function remove(info: BackupInfo) {
    setBusy(true);
    setConfirming(null);
    try {
      await api.deleteServerBackup(server.id, info.name);
      await load();
      toast({ kind: "success", title: `Deleted ${info.name}` });
    } catch (e) {
      reportError("Could not delete that backup", e);
    } finally {
      setBusy(false);
    }
  }

  async function saveRetention(value: number | null) {
    setKeep(value);
    try {
      await api.updateServer(server.id, {
        settings: { ...server.settings, keepBackups: value },
      });
      await refreshServers();
    } catch (e) {
      reportError("Could not save the retention setting", e);
    }
  }

  return (
    <div className={styles.settings}>
      {/* The tab is named Backups and so is this half of it, because the other
          half has a heading of its own and a pane whose first heading is "On a
          timer" reads as though everything above it were on one too. */}
      <h2 className={styles.sectionTitle}>Backups</h2>
      <div className={styles.contentHead}>
        <label className={styles.retention}>
          Keep
          <input
            className={clsx("input", styles.keepInput)}
            type="number"
            min={1}
            max={999}
            value={keep ?? ""}
            placeholder="all"
            onChange={(e) =>
              void saveRetention(
                e.target.value ? Number(e.target.value) : null,
              )
            }
          />
          {keep === null ? "backups — every one is kept" : "newest backups"}
        </label>
        <div style={{ flex: 1 }} />
        <button
          className="btn btn-sm btn-primary"
          onClick={take}
          disabled={busy || restoring}
        >
          {busy || restoring ? <Loader2 size={13} className="spin" /> : <Plus size={13} />}
          Back up now
        </button>
      </div>

      {items === null ? (
        <div className={styles.rows}>
          {Array.from({ length: 3 }, (_, i) => (
            <div key={i} className="skeleton" style={{ height: 44 }} />
          ))}
        </div>
      ) : failed ? (
        /* Before the empty state, because the two say opposite things about
           the same folder and only one of them is Geode's to say. A backup is
           what the rest of this pane exists for, and the paragraph below is a
           description of what an admin is being told they do not have. */
        <div className={styles.rows}>
          <StatusNote
            line={{
              tone: "warn",
              title: "Could not list this server's backups",
              detail:
                "Which is not the same as there being none. Nothing has been deleted — the folder was not read, so what is in it is unknown.",
            }}
          />
          <p className={styles.pending}>{failed}</p>
          <button
            className="btn btn-sm"
            style={{ alignSelf: "flex-start" }}
            onClick={() => void load()}
          >
            Try again
          </button>
        </div>
      ) : items.length === 0 ? (
        <p className={styles.pending}>
          No backups yet. A backup holds what exists nowhere else — the world,
          the configs, the plugin data, who is whitelisted, opped and banned.
          The server&apos;s own software is left out and fetched again when it
          is needed, so a backup is small enough to keep a lot of.
        </p>
      ) : (
        <div className={styles.rows}>
          {items.map((info) => (
            <div key={info.name} className={styles.row} data-menu>
              <span className={styles.rowText}>
                <span className={styles.rowName}>{info.name}</span>
                <span className={styles.rowMeta}>
                  <span>{relativeTime(info.createdAt)}</span>
                  <span>{fileSize(info.size)}</span>
                </span>
              </span>

              <button
                className="btn btn-sm"
                onClick={() => setConfirming({ kind: "restore", info })}
                disabled={busy || restoring || starting || server.running}
                title={
                  server.running
                    ? "Stop the server before restoring"
                    : starting
                      ? "Wait for the server to finish starting, then stop it"
                      : "Put these files back"
                }
              >
                Restore
              </button>
              <button
                className={styles.rowRemove}
                onClick={() => setConfirming({ kind: "delete", info })}
                title={`Delete ${info.name}`}
                aria-label={`Delete ${info.name}`}
              >
                <Trash2 size={14} />
              </button>
            </div>
          ))}
        </div>
      )}

      <SchedulesSection server={server} />

      {confirming?.kind === "restore" && (
        <Modal
          title="Restore this backup?"
          subtitle={confirming.info.name}
          onClose={() => setConfirming(null)}
          width={460}
          footer={
            <>
              <button className="btn" onClick={() => setConfirming(null)}>
                Cancel
              </button>
              <button
                className="btn btn-danger"
                onClick={() => void restore(confirming.info)}
                disabled={busy}
              >
                Restore
              </button>
            </>
          }
        >
          <p className={styles.eula}>
            Every file in the backup is written over what is there now. Files
            added since — a plugin you installed today, say — are left alone
            rather than deleted, so this puts back rather than rewinds.
          </p>
        </Modal>
      )}

      {/* Asked, because this is the irreversible one of the two. Restoring
          leaves the backup where it is; deleting takes away a world nobody
          can fetch again. */}
      {confirming?.kind === "delete" && (
        <Modal
          title={`Delete ${confirming.info.name}?`}
          subtitle={`${fileSize(confirming.info.size)} · taken ${relativeTime(
            confirming.info.createdAt,
          )}`}
          onClose={() => setConfirming(null)}
          width={460}
          footer={
            <>
              <button className="btn" onClick={() => setConfirming(null)}>
                Cancel
              </button>
              <button
                className="btn btn-danger"
                onClick={() => void remove(confirming.info)}
                disabled={busy}
              >
                {busy && <Loader2 size={14} className="spin" />}
                Delete
              </button>
            </>
          }
        >
          <p className={styles.eula}>
            The zip goes from this server&apos;s <code>backups</code> folder
            and there is no undo. What it holds — the world as it stood when
            the backup was taken, with the configs, the plugin data and the
            player lists beside it — is kept nowhere else, and a world is not
            something Geode can ask for again.
          </p>
          <p className={styles.eula}>
            The server as it is now, and every other backup of it, are left
            alone.
          </p>
        </Modal>
      )}
    </div>
  );
}

/** "every 360 minutes" is a number; "every 6 hours" is an interval. */
function everyLabel(minutes: number): string {
  if (minutes <= 0) return "never";
  if (minutes < 60) return `every ${minutes} minutes`;
  if (minutes % 1440 === 0) {
    const days = minutes / 1440;
    return days === 1 ? "every day" : `every ${days} days`;
  }
  if (minutes % 60 === 0) {
    const hours = minutes / 60;
    return hours === 1 ? "every hour" : `every ${hours} hours`;
  }
  return `every ${minutes} minutes`;
}

/**
 * Backups and commands the server runs on its own.
 *
 * Edited as a list and saved as a list: there are only ever a handful, and a
 * save per keystroke while typing a command would be absurd.
 */
function SchedulesSection({ server }: { server: Server }) {
  const reportError = useStore((s) => s.reportError);
  const refreshServers = useStore((s) => s.refreshServers);

  const [draft, setDraft] = useState<Schedule[]>(server.schedules ?? []);
  const [saving, setSaving] = useState(false);
  const dirty = JSON.stringify(draft) !== JSON.stringify(server.schedules ?? []);

  function add(everyMinutes: number) {
    setDraft((was) => [
      ...was,
      {
        id: crypto.randomUUID(),
        action: { kind: "backup" },
        everyMinutes,
        enabled: true,
        lastRun: null,
      },
    ]);
  }

  function update(id: string, patch: Partial<Schedule>) {
    setDraft((was) =>
      was.map((s) => (s.id === id ? { ...s, ...patch } : s)),
    );
  }

  async function save() {
    setSaving(true);
    try {
      await api.updateServer(server.id, { schedules: draft });
      await refreshServers();
    } catch (e) {
      reportError("Could not save schedules", e);
    } finally {
      setSaving(false);
    }
  }

  return (
    <section className={styles.section}>
      <div className={styles.contentHead}>
        <h2 className={styles.sectionTitle}>On a timer</h2>
        <div style={{ flex: 1 }} />
        {dirty && (
          <button
            className="btn btn-sm btn-primary"
            onClick={save}
            disabled={saving}
          >
            {saving && <Loader2 size={12} className="spin" />}
            Save
          </button>
        )}
        <button className="btn btn-sm" onClick={() => add(360)}>
          <Plus size={13} />
          Add
        </button>
      </div>

      {draft.length === 0 ? (
        <>
          <p className={styles.pending}>
            Nothing scheduled. A backup every day is recommended: without one, a
            world that breaks is gone. A server can also run a command on a timer
            — a restart warning, a broadcast, whatever you would type at the
            console.
          </p>
          <button className="btn btn-sm" onClick={() => add(1440)}>
            Back up every day
          </button>
        </>
      ) : (
        <div className={styles.rows}>
          {draft.map((schedule) => (
            <div key={schedule.id} className={styles.row} data-menu>
              <label className={styles.rowToggle}>
                <input
                  type="checkbox"
                  checked={schedule.enabled}
                  onChange={(e) =>
                    update(schedule.id, { enabled: e.target.checked })
                  }
                  aria-label="Enabled"
                />
              </label>

              <select
                className={clsx("select", styles.scheduleKind)}
                value={schedule.action.kind}
                onChange={(e) =>
                  update(schedule.id, {
                    action:
                      e.target.value === "backup"
                        ? { kind: "backup" }
                        : { kind: "command", value: "" },
                  })
                }
              >
                <option value="backup">Back up</option>
                <option value="command">Run command</option>
              </select>

              {schedule.action.kind === "command" && (
                <input
                  className={clsx("input", styles.scheduleCommand)}
                  value={schedule.action.value}
                  placeholder="say Restarting in 5 minutes"
                  spellCheck={false}
                  onChange={(e) =>
                    update(schedule.id, {
                      action: { kind: "command", value: e.target.value },
                    })
                  }
                />
              )}

              <span className={styles.scheduleEvery}>
                <input
                  className={clsx("input", styles.keepInput)}
                  type="number"
                  min={1}
                  value={schedule.everyMinutes}
                  onChange={(e) =>
                    update(schedule.id, {
                      everyMinutes: Number(e.target.value) || 0,
                    })
                  }
                />
                <span className={styles.rowMeta}>
                  {everyLabel(schedule.everyMinutes)}
                </span>
              </span>

              <button
                className={styles.rowRemove}
                onClick={() =>
                  setDraft((was) => was.filter((s) => s.id !== schedule.id))
                }
                title="Remove this schedule"
                aria-label="Remove this schedule"
              >
                <Trash2 size={14} />
              </button>
            </div>
          ))}
        </div>
      )}

      <p className={styles.pending}>
        A scheduled backup flushes the world first when the server is running. A
        scheduled command is skipped while it is stopped — there is no console
        to type at.
      </p>
    </section>
  );
}

function SettingsTab({ server }: { server: Server }) {
  /**
   * What this machine has, for the memory box on the Settings tab.
   *
   * Asked once per visit and quietly: a server whose heap is bigger than the
   * machine starts and dies, which is a failure with no message attached to
   * it. Null while unknown, and null is what a refusal leaves — the box then
   * behaves exactly as it did before, with its floor and no ceiling.
   */
  const [systemMemory, setSystemMemory] = useState<number | null>(null);
  useEffect(() => {
    // Of this computer, which is no limit for a server on another.
    if (server.host) return;
    let cancelled = false;
    api
      .systemMemoryMb()
      .then((mb) => !cancelled && setSystemMemory(mb))
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, []);
  const refreshServers = useStore((s) => s.refreshServers);
  const reportError = useStore((s) => s.reportError);
  const [name, setName] = useState(server.name);
  // It can be renamed from a right-click with this form open, and the old name
  // left standing in it would read as a change and be saved back.
  useEffect(() => setName(server.name), [server.name]);
  const [draft, setDraft] = useState<ServerSettings>(server.settings);
  // These save themselves, here and from the popup, and would be put back by
  // the next save of this form.
  useEffect(
    () => setDraft((was) => ({ ...was, homeAllowed: server.settings.homeAllowed })),
    [server.settings.homeAllowed],
  );
  const [saving, setSaving] = useState(false);
  const [confirmDelete, setConfirmDelete] = useState(false);
  const [transferring, setTransferring] = useState(false);

  // Images and properties save themselves, so the bar is only ever about the
  // name and the Java and Running settings above it. Trimmed, because that is
  // what gets saved, and a space at the end would keep the bar up for good.
  const dirty =
    name.trim() !== server.name ||
    JSON.stringify(draft) !== JSON.stringify(server.settings);

  function discard() {
    setName(server.name);
    setDraft(server.settings);
  }

  async function save() {
    setSaving(true);
    try {
      await api.updateServer(server.id, { name, settings: draft });
      await refreshServers();
    } catch (e) {
      reportError("Could not save settings", e);
    } finally {
      setSaving(false);
    }
  }

  return (
    <div className={styles.settings}>
      <section className={styles.section}>
        <h2 className={styles.sectionTitle}>Identity</h2>
        <div className={styles.grid} style={{ marginBottom: 14 }}>
          <div>
            <label className="label" htmlFor="server-rename">
              Name
            </label>
            <input
              id="server-rename"
              className="input"
              value={name}
              onChange={(e) => setName(e.target.value)}
            />
          </div>
        </div>
        <ImageField
          label="Icon"
          hint="Shown in the sidebar and on the servers list. Leave it empty for the generated initials tile."
          path={server.iconPath}
          onChoose={async (source) => {
            await api.setServerImage(server.id, "icon", source);
            await refreshServers();
          }}
          onClear={async () => {
            await api.setServerImage(server.id, "icon", null);
            await refreshServers();
          }}
        />
        <div style={{ marginTop: 14 }}>
          <ImageField
            label="Banner"
            hint="The artwork across the top of this server's page."
            path={server.bannerPath}
            wide
            onChoose={async (source) => {
              await api.setServerImage(server.id, "banner", source);
              await refreshServers();
            }}
            onClear={async () => {
              await api.setServerImage(server.id, "banner", null);
              await refreshServers();
            }}
          />
        </div>
      </section>

      <section className={styles.section}>
        <h2 className={styles.sectionTitle}>Java</h2>
        <div className={styles.grid}>
          <div>
            <label className="label" htmlFor="mem">
              Memory (MB)
            </label>
            {/* The ceiling its two siblings in Settings have. Without it this
                box took a heap larger than the machine's RAM, which is a
                server that starts and dies — and it was the one memory field
                in the app with no limit and no sense of the machine, which
                reads as the others knowing something this one does not. */}
            <input
              id="mem"
              className="input"
              type="number"
              min={512}
              max={systemMemory ?? undefined}
              step={512}
              value={draft.memoryMb}
              onChange={(e) =>
                setDraft({ ...draft, memoryMb: Number(e.target.value) || 512 })
              }
            />
            {systemMemory !== null && (
              <p className="hint">
                This machine has {Math.round(systemMemory / 1024)} GB. Leave
                some for Minecraft&apos;s own needs and for everything else
                running.
              </p>
            )}
          </div>
          <div>
            <label className="label" htmlFor="javapath">
              Java path
            </label>
            <input
              id="javapath"
              className="input"
              value={draft.javaPath ?? ""}
              placeholder={
                server.javaMajor
                  ? `Automatic (Java ${server.javaMajor})`
                  : "Automatic"
              }
              onChange={(e) =>
                setDraft({ ...draft, javaPath: e.target.value || null })
              }
            />
          </div>
        </div>
        <div style={{ marginTop: 12 }}>
          <label className="label" htmlFor="javaargs">
            Extra Java arguments
          </label>
          <input
            id="javaargs"
            className="input"
            value={draft.javaArgs ?? ""}
            placeholder="-XX:+UseG1GC"
            onChange={(e) =>
              setDraft({ ...draft, javaArgs: e.target.value || null })
            }
          />
        </div>
        {/* The one place Geode runs its own code inside the server process, so
            it says so plainly and can be switched off. */}
        <label className={styles.settingToggle}>
          <input
            type="checkbox"
            checked={draft.readCommands}
            onChange={(e) =>
              setDraft({ ...draft, readCommands: e.target.checked })
            }
          />
          <span>
            <strong>Read this server&apos;s commands</strong>
            <span className={styles.settingWhy}>
              Adds a small Geode component to the server&apos;s startup so the
              console can complete commands that mods and plugins added. Turn it
              off and the console falls back to no suggestions, and the Players
              tab can only change anything while the server is stopped. Takes
              effect next start.
            </span>
          </span>
        </label>
        {(!server.hasWorld || hasLog4Shell(server.mcVersion)) && (
          <Log4ShellSetting
            what="server"
            allowed={draft.allowLog4shell}
            onChange={(allowLog4shell) => setDraft({ ...draft, allowLog4shell })}
          />
        )}
        <SandboxSetting
          what="server"
          missing={server.sandboxMissing}
          allowed={draft.allowUnsandboxed}
          onChange={(allowUnsandboxed) => setDraft({ ...draft, allowUnsandboxed })}
          limitsNetwork={server.keepsFromHome}
        />
      </section>

      {server.keepsFromHome && !draft.allowUnsandboxed && (
        <section className={styles.section}>
          <h2 className={styles.sectionTitle}>Home network</h2>
          <label className={styles.settingToggle} style={{ marginTop: 0 }}>
            <input
              type="checkbox"
              checked={draft.allowHomeNetwork}
              onChange={(e) =>
                setDraft({ ...draft, allowHomeNetwork: e.target.checked })
              }
            />
            <span>
              <strong>Let it connect to every device on your network</strong>
              <span className={styles.settingWhy}>
                Off, somebody who breaks into this server cannot connect from it
                to your router or your other computers. Players can join either
                way. Takes effect next start.
              </span>
            </span>
          </label>
          {!draft.allowHomeNetwork && server.settings.homeAllowed && (
            <HomeNetwork server={server} />
          )}
        </section>
      )}

      <section className={styles.section}>
        <h2 className={styles.sectionTitle}>Running</h2>
        {/* Only an exit nobody asked for: Stop, Kill and a `stop` typed into
            the console all leave it stopped. */}
        <label className={styles.settingToggle}>
          <input
            type="checkbox"
            checked={draft.autoRestart}
            onChange={(e) =>
              setDraft({ ...draft, autoRestart: e.target.checked })
            }
          />
          <span>
            <strong>Restart it when it exits on its own</strong>
            <span className={styles.settingWhy}>
              A crash, or a server stopped by something other than you, brings
              it straight back. Pressing Stop, pressing Kill and typing{" "}
              <code>stop</code> in the console all leave it stopped. A server
              that keeps exiting without staying up is given up on after five
              tries, and the console says so.
            </span>
          </span>
        </label>
        {/* Shown whether or not this copy knows of a host, because the setting
            travels with the server when it is moved to one — so it is set here
            before there is a host to set it for. Which is why this says what a
            host is instead of naming the program that is one: Settings →
            Server hosts is where somebody meets that name, and a player with
            one server on their own PC never goes there. */}
        <label className={styles.settingToggle}>
          <input
            type="checkbox"
            checked={draft.startWithHost}
            onChange={(e) =>
              setDraft({ ...draft, startWithHost: e.target.checked })
            }
          />
          <span>
            <strong>Start it when a host starts</strong>
            <span className={styles.settingWhy}>
              If this server is moved to a host — another machine running Geode
              with no window — it comes back on its own after a reboot, a
              container restart or a crash of the machine itself. Nothing is
              assumed — a host does not restore whatever happened to be
              running, because a server you stopped a minute before the power
              went out should stay stopped. This window ignores the setting:
              exiting Geode stops its servers on purpose, and closing the
              window leaves them running when it leaves Geode in the tray.
            </span>
          </span>
        </label>
      </section>

      <section className={styles.section}>
        <h2 className={styles.sectionTitle}>server.properties</h2>
        <Properties server={server} />
      </section>

      {/* Deleting lives here rather than on the card in the list, the way an
          instance's does — a list is for picking something, not for destroying
          it by a slip of the mouse. */}
      <section className={styles.section}>
        <h2 className={styles.sectionTitle}>Manage</h2>
        {/* Sending it somewhere else before the part about destroying it: they
            are both "this server leaves this machine", and one of them is
            recoverable. */}
        <p className={styles.pending}>
          A server can be moved or copied to a host. Everything goes: its
          world, its settings, its content, its artwork and its backups. A move
          deletes this copy only once the other side has checked every file it
          received.
        </p>
        <button
          className="btn"
          style={{ marginTop: 12 }}
          onClick={() => setTransferring(true)}
          disabled={server.running}
          title={server.running ? "Stop it before transferring it" : undefined}
        >
          <Upload size={14} />
          {server.host ? "Move or copy to this computer" : "Move or copy to a host"}
        </button>

        <p className={styles.pending} style={{ marginTop: 20 }}>
          Deleting a server removes its folder — its world, its configuration
          and its backups — and cannot be undone.
        </p>
        <button
          className="btn btn-danger"
          style={{ marginTop: 12 }}
          onClick={() => setConfirmDelete(true)}
          disabled={server.running}
          title={server.running ? "Stop it before deleting" : undefined}
        >
          <Trash2 size={14} />
          Delete this server
        </button>
      </section>

      {transferring && (
        <TransferServerModal
          direction={server.host ? "pull" : "push"}
          server={server}
          onClose={() => setTransferring(false)}
        />
      )}

      {dirty && (
        <div className={"save-bar"}>
          <span className="save-hint">You have unsaved changes.</span>
          <button className="btn" onClick={discard}>
            Discard
          </button>
          <button className="btn btn-primary" onClick={save} disabled={saving}>
            {saving && <Loader2 size={14} className="spin" />}
            Save changes
          </button>
        </div>
      )}

      {confirmDelete && (
        <DeleteServerModal server={server} onClose={() => setConfirmDelete(false)} />
      )}
    </div>
  );
}
