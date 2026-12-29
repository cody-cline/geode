import { useCallback, useEffect, useRef, useState } from "react";
import clsx from "clsx";
import { ChevronRight, Loader2, Monitor, Play, Plus, Square, Unlink } from "lucide-react";

import InstanceIcon from "../components/InstanceIcon";
import { errorMessage } from "../lib/api";
import { titleCase } from "../lib/format";
import { useStore } from "../lib/store";
import { computers, serversOn } from "./api";
import { Ask, type Question } from "./Ask";
import { State, stopQuestion } from "./State";
import { Trouble } from "./Trouble";
import type { Computer, RemoteServer } from "./types";
import styles from "./manage.module.css";

/** How often a list on screen is read again, and while a server is on its way. */
const EVERY = 10_000;
const SOON = 1_500;

/** The computers this device looks after, each with its servers. */
export function Computers({
  onOpen,
  onAdd,
}: {
  onOpen: (computerId: string, serverId: string) => void;
  onAdd: () => void;
}) {
  const reportError = useStore((s) => s.reportError);
  const [list, setList] = useState<Computer[] | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [asking, setAsking] = useState<Question | null>(null);

  const load = useCallback(async () => {
    try {
      setList(await computers.list());
      setProblem(null);
    } catch (e) {
      setProblem(errorMessage(e));
    }
  }, []);

  useEffect(() => {
    void load();
  }, [load]);

  const forget = (computer: Computer) =>
    setAsking({
      title: `Forget ${computer.name}?`,
      body: `It goes from this list. Nothing on ${computer.name} changes, and you can pair with it again.`,
      verb: "Forget",
      danger: true,
      go: async () => {
        try {
          await computers.forget(computer.id);
          await load();
        } catch (e) {
          reportError(`Could not forget ${computer.name}`, e);
        }
      },
    });

  return (
    <div className={styles.page}>
      <header className={styles.top}>
        <h1>Computers</h1>
        {list !== null && list.length > 0 && (
          <button className="btn" onClick={onAdd}>
            <Plus size={15} />
            Add
          </button>
        )}
      </header>

      {problem ? (
        <div className={styles.trouble}>
          <p className="selectable">{problem}</p>
          <button className="btn" onClick={() => void load()}>
            Try again
          </button>
        </div>
      ) : list === null ? (
        <div className="skeleton" style={{ height: 140 }} />
      ) : list.length === 0 ? (
        <div className={styles.empty}>
          <Monitor size={40} />
          <h2>No computers yet</h2>
          <p>
            Look after the Minecraft servers on another computer from here. On
            that computer, open Devices in Geode's Settings and press Pair a
            device.
          </p>
          <button className="btn btn-primary" onClick={onAdd}>
            <Plus size={15} />
            Add a computer
          </button>
        </div>
      ) : (
        list.map((computer) => (
          <ComputerCard
            key={computer.id}
            computer={computer}
            onOpen={(server) => onOpen(computer.id, server)}
            onForget={() => forget(computer)}
            onAsk={setAsking}
          />
        ))
      )}

      {asking && <Ask question={asking} onClose={() => setAsking(null)} />}
    </div>
  );
}

function ComputerCard({
  computer,
  onOpen,
  onForget,
  onAsk,
}: {
  computer: Computer;
  onOpen: (serverId: string) => void;
  onForget: () => void;
  onAsk: (question: Question) => void;
}) {
  const reportError = useStore((s) => s.reportError);
  const [servers, setServers] = useState<RemoteServer[] | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  /** What each server was asked to become, until it is. */
  const [wanted, setWanted] = useState<Record<string, boolean>>({});
  const timer = useRef<ReturnType<typeof setTimeout>>(undefined);
  const soon = Object.keys(wanted).length > 0;

  const load = useCallback(async () => {
    try {
      const found = await serversOn(computer.id).list();
      setServers(found);
      setProblem(null);
      setWanted((was) => {
        const left = Object.entries(was).filter(([id, running]) =>
          found.some((s) => s.id === id && s.running !== running),
        );
        return left.length === Object.keys(was).length ? was : Object.fromEntries(left);
      });
    } catch (e) {
      setProblem(errorMessage(e));
    }
  }, [computer.id]);

  // One after the other and only while somebody can see it, so a computer that
  // takes a long time to answer is not asked twice at once.
  useEffect(() => {
    let over = false;
    async function round() {
      clearTimeout(timer.current);
      if (!document.hidden) await load();
      if (over) return;
      clearTimeout(timer.current);
      timer.current = setTimeout(() => void round(), soon ? SOON : EVERY);
    }
    void round();
    const seen = () => !document.hidden && void round();
    document.addEventListener("visibilitychange", seen);
    return () => {
      over = true;
      clearTimeout(timer.current);
      document.removeEventListener("visibilitychange", seen);
    };
  }, [load, soon]);

  async function want(server: RemoteServer, running: boolean) {
    setWanted((was) => ({ ...was, [server.id]: running }));
    try {
      const on = serversOn(computer.id);
      await (running ? on.start(server.id) : on.stop(server.id));
      await load();
    } catch (e) {
      reportError(`Could not ${running ? "start" : "stop"} ${server.name}`, e);
      setWanted(({ [server.id]: _, ...rest }) => rest);
    }
  }

  return (
    <section className={styles.card}>
      <header className={styles.cardHead}>
        <Monitor size={16} />
        <h2>{computer.name}</h2>
        <button
          className="btn btn-ghost btn-icon"
          onClick={onForget}
          title="Forget this computer"
          aria-label={`Forget ${computer.name}`}
        >
          <Unlink size={15} />
        </button>
      </header>

      {problem ? (
        <Trouble computerId={computer.id} why={problem} onRetry={() => void load()} />
      ) : servers === null ? (
        <div className={clsx("skeleton", styles.cardWait)} />
      ) : servers.length === 0 ? (
        <p className={styles.quiet}>There are no servers on this computer.</p>
      ) : (
        <ul className={styles.rows}>
          {servers.map((server) => {
            const going = wanted[server.id];
            return (
              <li key={server.id} className={styles.row}>
                <button className={styles.open} onClick={() => onOpen(server.id)}>
                  <InstanceIcon instance={{ id: server.id, name: server.name }} size={40} />
                  <span className={styles.rowText}>
                    <span className={styles.rowName}>{server.name}</span>
                    <span className={styles.rowMeta}>
                      <State server={server} going={going} />
                      <span>
                        {titleCase(server.kind)} {server.mcVersion}
                      </span>
                    </span>
                  </span>
                  <ChevronRight size={16} className={styles.chevron} />
                </button>
                <button
                  className={clsx("btn btn-icon", server.running && "btn-danger")}
                  disabled={going !== undefined || (!server.running && !server.installed)}
                  onClick={() =>
                    server.running
                      ? onAsk(stopQuestion(server.name, () => want(server, false)))
                      : void want(server, true)
                  }
                  aria-label={`${server.running ? "Stop" : "Start"} ${server.name}`}
                >
                  {going !== undefined ? (
                    <Loader2 size={16} className="spin" />
                  ) : server.running ? (
                    <Square size={14} fill="currentColor" />
                  ) : (
                    <Play size={15} fill="currentColor" />
                  )}
                </button>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}
