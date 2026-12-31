import { useEffect, useMemo, useState } from "react";
import clsx from "clsx";
import { ArrowLeft, Download, Loader2, Play, Square, WifiOff } from "lucide-react";

import { titleCase } from "../lib/format";
import { rovingKey } from "../lib/rovingFocus";
import { useStore } from "../lib/store";
import Properties, { type PropertiesAt } from "../views/server/Properties";
import { Ask, type Question } from "./Ask";
import { BackupsTab } from "./BackupsTab";
import { ConsoleTab } from "./ConsoleTab";
import { HostPane } from "./HostPane";
import { PlayersTab } from "./PlayersTab";
import { State, stopQuestion } from "./State";
import { Trouble } from "./Trouble";
import { useServer } from "./useServer";
import styles from "./manage.module.css";

const TABS = [
  { id: "console", label: "Console" },
  { id: "players", label: "Players" },
  { id: "backups", label: "Backups" },
  { id: "settings", label: "Settings" },
] as const;

type Tab = (typeof TABS)[number]["id"];

/** How long a server gets to save before there is a button to end it. */
const PATIENCE = 30_000;

/** One server on another computer: what its own page there does most. */
export function ManagedServer({
  computerId,
  serverId,
  onBack,
}: {
  computerId: string;
  serverId: string;
  onBack: () => void;
}) {
  const reportError = useStore((s) => s.reportError);
  /** Where it is, when that is a host. */
  const host = useStore((s) => s.computers.find((c) => c.id === computerId && c.host));
  const { on, server, problem, away, rows, jobs, backupsChanged, reading, load } =
    useServer(computerId, serverId);
  const [tab, setTab] = useState<Tab>("console");
  /** What it was asked to become and is not yet. */
  const [going, setGoing] = useState<boolean>();
  const [slow, setSlow] = useState(false);
  const [asking, setAsking] = useState<Question | null>(null);

  const running = server?.running ?? false;
  useEffect(() => {
    setGoing((was) => (was === running ? undefined : was));
  }, [running]);

  useEffect(() => {
    setSlow(false);
    if (going !== false) return;
    const timer = setTimeout(() => setSlow(true), PATIENCE);
    return () => clearTimeout(timer);
  }, [going]);

  const at = useMemo<PropertiesAt>(
    () => ({
      read: () => on.properties(serverId),
      write: (changes) => on.writeProperties(serverId, changes),
      command: (command) => on.command(serverId, command),
    }),
    [on, serverId],
  );

  const back = (
    <button className="btn btn-ghost btn-icon" onClick={onBack} aria-label="Back">
      <ArrowLeft size={18} />
    </button>
  );

  if (!server) {
    return (
      <div className={styles.page}>
        <header className={styles.top}>{back}</header>
        {problem ? (
          <Trouble computerId={computerId} why={problem} onRetry={() => void load()} />
        ) : (
          <div className="skeleton" style={{ height: 200 }} />
        )}
      </div>
    );
  }

  async function become(wanted: boolean) {
    setGoing(wanted);
    try {
      await (wanted ? on.start(serverId) : on.stop(serverId));
      // The socket says it as well, unless there is none at the moment.
      if (wanted) await load();
    } catch (e) {
      setGoing(undefined);
      reportError(`Could not ${wanted ? "start" : "stop"} the server`, e);
    }
  }

  /** Asked here, because nobody can be asked where the server is. */
  const start = () => {
    if (!server.needsEula || server.eulaAccepted) return void become(true);
    setAsking({
      title: "Accept Minecraft's EULA?",
      body: "Running a Minecraft server means agreeing to Mojang's End User Licence Agreement, which is at aka.ms/MinecraftEULA. This is asked once for each server.",
      verb: "Accept and start",
      agreeing: true,
      go: async () => {
        try {
          await on.acceptEula(serverId);
        } catch (e) {
          return reportError("Could not accept the EULA", e);
        }
        void load();
        void become(true);
      },
    });
  };

  async function install() {
    try {
      await on.install(serverId);
    } catch (e) {
      reportError("Could not install the server", e);
    }
  }

  const kill = () =>
    setAsking({
      title: `End ${server.name} now?`,
      body: "Use this when it does not stop by itself. What it has not saved is lost.",
      verb: "End it now",
      danger: true,
      go: async () => {
        try {
          await on.kill(serverId);
        } catch (e) {
          reportError("Could not end the server", e);
        }
      },
    });

  const job = Object.values(jobs)[0];
  const restoring = Boolean(jobs[`server-restore:${serverId}`]);

  return (
    <div className={styles.server}>
      <header className={styles.serverHead}>
        {back}
        <div className={styles.rowText}>
          <h1>{server.name}</h1>
          {/* In place of the rest, so nothing moves under a thumb. */}
          {job ? (
            <span className={styles.job} role="status">
              {[job.stage, job.detail].filter(Boolean).join(" · ")}
            </span>
          ) : (
            <span className={styles.rowMeta}>
              <State server={server} going={going} />
              <span>
                {titleCase(server.kind)} {server.mcVersion}
              </span>
            </span>
          )}
        </div>
        {going === false && slow ? (
          <button className="btn btn-danger" onClick={kill}>
            End it now
          </button>
        ) : server.running ? (
          <button
            className="btn btn-danger"
            disabled={going !== undefined}
            onClick={() => setAsking(stopQuestion(server.name, () => become(false)))}
          >
            {going === undefined ? (
              <Square size={13} fill="currentColor" />
            ) : (
              <Loader2 size={14} className="spin" />
            )}
            Stop
          </button>
        ) : !server.installed ? (
          <button
            className="btn btn-primary"
            disabled={job !== undefined}
            onClick={() => void install()}
          >
            {job ? <Loader2 size={14} className="spin" /> : <Download size={14} />}
            {job ? "Installing" : "Install"}
          </button>
        ) : (
          <button
            className="btn btn-primary"
            disabled={going !== undefined || restoring}
            onClick={start}
          >
            {going === undefined ? (
              <Play size={14} fill="currentColor" />
            ) : (
              <Loader2 size={14} className="spin" />
            )}
            Start
          </button>
        )}
        {job && (
          <span
            className={styles.bar}
            style={{ width: job.total ? `${(100 * job.current) / job.total}%` : "100%" }}
          />
        )}
      </header>

      {away && (
        <p className={styles.away} role="status">
          <WifiOff size={14} />
          <span>{away}</span>
        </p>
      )}

      <nav
        className={styles.tabs}
        role="tablist"
        aria-label="Server sections"
        onKeyDown={(e) => {
          const next = rovingKey(e, TABS.map((t) => t.id));
          if (next) setTab(next);
        }}
      >
        {TABS.map(({ id, label }) => (
          <button
            key={id}
            role="tab"
            aria-selected={tab === id}
            tabIndex={tab === id ? 0 : -1}
            data-roving={id}
            className={clsx(styles.tab, tab === id && styles.tabOn)}
            onClick={() => setTab(id)}
          >
            {label}
          </button>
        ))}
      </nav>

      {tab === "console" ? (
        <ConsoleTab
          rows={rows}
          running={server.running}
          reading={reading}
          send={(command) => on.command(serverId, command)}
        />
      ) : (
        <div className={styles.pane} key={tab}>
          {tab === "players" ? (
            <PlayersTab computerId={computerId} on={on} server={server} />
          ) : tab === "backups" ? (
            <BackupsTab
              computerId={computerId}
              on={on}
              server={server}
              making={Boolean(jobs[`server-backup:${serverId}`])}
              restoring={restoring}
              changed={backupsChanged}
            />
          ) : host ? (
            <HostPane
              on={on}
              hostName={host.name}
              server={server}
              onChanged={load}
              onDeleted={onBack}
            >
              <Properties server={server} at={at} />
            </HostPane>
          ) : (
            <Properties server={server} at={at} />
          )}
        </div>
      )}

      {asking && <Ask question={asking} onClose={() => setAsking(null)} />}
    </div>
  );
}
