import { useCallback, useEffect, useState } from "react";
import { Ban, Globe, Loader2, LogOut, RefreshCw, Shield, Trash2, Users } from "lucide-react";

import { errorMessage } from "../lib/api";
import { useStore } from "../lib/store";
import type { PlayerChange, PlayerConsole, PlayerListEntry, PlayerListId } from "../lib/types";
import type { serversOn } from "./api";
import { Ask, type Question } from "./Ask";
import { Trouble } from "./Trouble";
import type { RemotePlayers, RemoteServer } from "./types";
import styles from "./manage.module.css";

/**
 * The four lists, and what a running server has to have for each to be changed:
 * while it runs only its own commands change them.
 */
const LISTS: {
  id: PlayerListId;
  of: "whitelist" | "ops" | "bans" | "ipBans";
  title: string;
  icon: typeof Users;
  empty: string;
  placeholder: string;
  add: keyof PlayerConsole;
  remove: keyof PlayerConsole;
}[] = [
  {
    id: "whitelist",
    of: "whitelist",
    title: "Whitelist",
    icon: Users,
    empty: "Nobody is on the whitelist.",
    placeholder: "Minecraft name",
    add: "whitelistAdd",
    remove: "whitelistRemove",
  },
  {
    id: "ops",
    of: "ops",
    title: "Operators",
    icon: Shield,
    empty: "No operators.",
    placeholder: "Minecraft name",
    add: "op",
    remove: "deop",
  },
  {
    id: "bans",
    of: "bans",
    title: "Banned players",
    icon: Ban,
    empty: "Nobody is banned.",
    placeholder: "Minecraft name",
    add: "ban",
    remove: "pardon",
  },
  {
    id: "ip-bans",
    of: "ipBans",
    title: "Banned IP addresses",
    icon: Globe,
    empty: "No addresses are banned.",
    placeholder: "203.0.113.9",
    add: "banIp",
    remove: "pardonIp",
  },
];

const banning = (id: PlayerListId) => id === "bans" || id === "ip-bans";

/** An address has no name, and a row a plugin wrote can have only its UUID. */
const labelOf = (entry: PlayerListEntry) => entry.ip ?? (entry.name || entry.uuid);

export function PlayersTab({
  computerId,
  on,
  server,
}: {
  computerId: string;
  on: ReturnType<typeof serversOn>;
  server: RemoteServer;
}) {
  const reportError = useStore((s) => s.reportError);
  const toast = useStore((s) => s.toast);
  const [players, setPlayers] = useState<RemotePlayers | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  // One thing at a time, because a server's answer does not say which command
  // it answers.
  const [busy, setBusy] = useState(false);
  const [asking, setAsking] = useState<Question | null>(null);

  /** Asked for and never on a timer: it is a `list` typed into the console. */
  const load = useCallback(async () => {
    setBusy(true);
    try {
      setPlayers(await on.players(server.id));
      setProblem(null);
    } catch (e) {
      setProblem(errorMessage(e));
    } finally {
      setBusy(false);
    }
  }, [on, server.id]);

  useEffect(() => {
    void load();
  }, [load, server.running]);

  /**
   * Say what came of it. Through the console that is what the server said and
   * no more, because "That player does not exist" is as likely as "Added".
   */
  async function change(what: string, run: () => Promise<PlayerChange>, ask = false) {
    setBusy(true);
    try {
      const { via, said, lists } = await run();
      setPlayers((was) => was && { ...was, lists });
      toast(
        via === "console"
          ? { kind: "info", title: what, body: `The server said: ${said.join(" ")}` }
          : { kind: "success", title: what, body: "Written to its file, as it is stopped." },
      );
      if (ask) await load();
    } catch (e) {
      reportError(`Could not do this: ${what}`, e);
    } finally {
      setBusy(false);
    }
  }

  if (!players) {
    return problem ? (
      <Trouble computerId={computerId} why={problem} onRetry={() => void load()} />
    ) : (
      <div className="skeleton" style={{ height: 160 }} />
    );
  }

  const { lists, online } = players;
  const may = (command: keyof PlayerConsole) => !lists.running || lists.console[command];

  const kick = (name: string) =>
    setAsking({
      title: `Kick ${name}?`,
      body: `${name} is disconnected now and can join again straight away.`,
      verb: "Kick",
      danger: true,
      reason: true,
      go: (reason) => change(`Kick ${name}`, () => on.kick(server.id, name, reason), true),
    });

  const ban = (id: PlayerListId, target: string) =>
    setAsking({
      title: `Ban ${target}?`,
      body:
        id === "ip-bans"
          ? `Everybody who connects from ${target} is kept out until the ban is lifted.`
          : `${target} is disconnected and kept out until the ban is lifted.`,
      verb: "Ban",
      danger: true,
      reason: true,
      go: (reason) =>
        change(`Ban ${target}`, () => on.addPlayer(server.id, id, target, reason), true),
    });

  function add(id: PlayerListId, title: string, target: string) {
    if (banning(id)) ban(id, target);
    else
      void change(`Add ${target} to ${title.toLowerCase()}`, () =>
        on.addPlayer(server.id, id, target),
      );
  }

  function remove(id: PlayerListId, title: string, entry: PlayerListEntry) {
    const who = labelOf(entry);
    setAsking({
      title: banning(id) ? `Lift the ban on ${who}?` : `Take ${who} off ${title.toLowerCase()}?`,
      body: {
        whitelist: `While the whitelist is on, ${who} cannot join until they are put back.`,
        ops: `${who} can still play and loses every operator command.`,
        bans: `${who} can join again straight away.`,
        "ip-bans": `Everybody who connects from ${who} can join again straight away.`,
      }[id],
      verb: banning(id) ? "Lift the ban" : "Remove",
      danger: !banning(id),
      go: () =>
        change(banning(id) ? `Lift the ban on ${who}` : `Take ${who} off`, () =>
          on.removePlayer(server.id, id, entry.ip ?? (entry.name || entry.uuid)),
        ),
    });
  }

  return (
    <>
      {problem && <p className={styles.problem}>{problem}</p>}
      {lists.running && !lists.console.known && (
        <p className={styles.note}>
          Geode has not read this server's list of commands yet, so the lists
          cannot be changed until it has, or until the server is stopped.
        </p>
      )}

      {lists.running && (
        <section className={styles.card}>
          <header className={styles.cardHead}>
            <Users size={16} />
            <h2>
              Online now
              {online?.players && <span className={styles.count}>{online.players.length}</span>}
            </h2>
            <button
              className="btn btn-ghost btn-icon"
              onClick={() => void load()}
              disabled={busy}
              aria-label="Ask again"
            >
              {busy ? <Loader2 size={15} className="spin" /> : <RefreshCw size={15} />}
            </button>
          </header>
          {!online ? (
            <p className={styles.quiet}>This server cannot be asked who is on it.</p>
          ) : !online.players ? (
            // Not a list Geode can read, so as the server gave it.
            <pre className={styles.said}>{online.said.join("\n")}</pre>
          ) : online.players.length === 0 ? (
            <p className={styles.quiet}>Nobody is on the server.</p>
          ) : (
            <ul className={styles.rows}>
              {online.players.map((name) => (
                <li key={name} className={styles.row}>
                  <span className={styles.rowText}>
                    <span className={styles.rowName}>{name}</span>
                  </span>
                  {lists.console.kick && (
                    <button className="btn" disabled={busy} onClick={() => kick(name)}>
                      <LogOut size={14} />
                      Kick
                    </button>
                  )}
                  {lists.console.ban && (
                    <button
                      className="btn btn-danger"
                      disabled={busy}
                      onClick={() => ban("bans", name)}
                    >
                      <Ban size={14} />
                      Ban
                    </button>
                  )}
                </li>
              ))}
            </ul>
          )}
        </section>
      )}

      {LISTS.map(({ id, of, title, icon: Icon, empty, placeholder, ...needs }) => (
        <section key={id} className={styles.card}>
          <header className={styles.cardHead}>
            <Icon size={16} />
            <h2>
              {title}
              <span className={styles.count}>{lists[of].length}</span>
            </h2>
            {id === "whitelist" && (
              <label className={styles.switch}>
                <input
                  type="checkbox"
                  checked={lists.whitelistOn}
                  disabled={busy || !may("whitelistToggle")}
                  onChange={(e) => {
                    const to = e.target.checked;
                    void change(`Turn the whitelist ${to ? "on" : "off"}`, () =>
                      on.setWhitelist(server.id, to),
                    );
                  }}
                />
                {lists.whitelistOn ? "On" : "Off"}
              </label>
            )}
          </header>
          {lists[of].length === 0 ? (
            <p className={styles.quiet}>{empty}</p>
          ) : (
            <ul className={styles.rows}>
              {lists[of].map((entry) => (
                <li key={entry.uuid || labelOf(entry)} className={styles.row}>
                  <span className={styles.rowText}>
                    <span className={styles.rowName}>{labelOf(entry)}</span>
                    {(entry.level !== null || entry.reason) && (
                      <span className={styles.rowMeta}>
                        {entry.level !== null ? `Level ${entry.level}` : entry.reason}
                      </span>
                    )}
                  </span>
                  <button
                    className="btn btn-ghost btn-icon"
                    disabled={busy || !may(needs.remove)}
                    onClick={() => remove(id, title, entry)}
                    aria-label={`${banning(id) ? "Lift the ban on" : "Remove"} ${labelOf(entry)}`}
                  >
                    <Trash2 size={15} />
                  </button>
                </li>
              ))}
            </ul>
          )}
          <Adder
            placeholder={placeholder}
            verb={banning(id) ? "Ban" : "Add"}
            disabled={busy || !may(needs.add)}
            onAdd={(target) => add(id, title, target)}
          />
        </section>
      ))}

      {asking && <Ask question={asking} onClose={() => setAsking(null)} />}
    </>
  );
}

function Adder({
  placeholder,
  verb,
  disabled,
  onAdd,
}: {
  placeholder: string;
  verb: string;
  disabled: boolean;
  onAdd: (target: string) => void;
}) {
  const [target, setTarget] = useState("");
  return (
    <form
      className={styles.adder}
      onSubmit={(e) => {
        e.preventDefault();
        const typed = target.trim();
        if (!typed) return;
        onAdd(typed);
        setTarget("");
      }}
    >
      <input
        className="input"
        placeholder={placeholder}
        aria-label={placeholder}
        value={target}
        disabled={disabled}
        onChange={(e) => setTarget(e.target.value)}
        autoCapitalize="none"
        autoCorrect="off"
        autoComplete="off"
        spellCheck={false}
      />
      <button className="btn" disabled={disabled || !target.trim()}>
        {verb}
      </button>
    </form>
  );
}
