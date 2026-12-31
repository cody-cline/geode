import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";

import { errorMessage } from "../lib/api";
import { useStore } from "../lib/store";
import type { ProgressEvent, ServerLine } from "../lib/types";
import { computers, serversOn } from "./api";
import { joined } from "./lines";
import type { ConsoleEvent, RemoteServer } from "./types";

/** Lines of a console kept on screen. */
const KEPT = 1000;

/** A line, and what React is to know it by when the ones above it are gone. */
export interface Row {
  key: number;
  entry: ServerLine;
}

let nextKey = 0;
const rowsOf = (lines: ServerLine[]): Row[] =>
  lines.map((entry) => ({ key: ++nextKey, entry }));

/**
 * One server on another computer, kept up to date by its console's socket.
 *
 * That socket is open for as long as the server is on screen and not only for
 * its console, because it also says when the server starts and stops and how
 * far a backup is.
 */
export function useServer(computerId: string, serverId: string) {
  const on = useMemo(() => serversOn(computerId), [computerId]);
  const toast = useStore((s) => s.toast);

  const [server, setServer] = useState<RemoteServer | null>(null);
  /** Why there is no server to show. */
  const [problem, setProblem] = useState<string | null>(null);
  /** Why nothing is heard from it at the moment, when nothing is. */
  const [away, setAway] = useState<string | null>(null);
  const [rows, setRows] = useState<Row[] | null>(null);
  const [jobs, setJobs] = useState<Record<string, ProgressEvent>>({});
  /** Goes up when the backups on disk may have changed. */
  const [backupsChanged, setBackupsChanged] = useState(0);
  /** Set while somebody reads further up, so the lines there stay put. */
  const reading = useRef(false);

  const load = useCallback(async () => {
    try {
      setServer(await on.get(serverId));
      setProblem(null);
    } catch (e) {
      setProblem(errorMessage(e));
    }
  }, [on, serverId]);

  useEffect(() => {
    let over = false;
    // What the socket said while the older lines were being asked for, and null
    // when they are not.
    let live: ServerLine[] | null = null;
    let waiting: ServerLine[] = [];
    let timer: ReturnType<typeof setTimeout> | undefined;

    const isRunning = (running: boolean) =>
      setServer((was) => was && { ...was, running });

    // A server that is starting says hundreds of lines in a second.
    const flush = () => {
      timer = undefined;
      const more = rowsOf(waiting);
      waiting = [];
      setRows((was) => {
        const all = [...(was ?? []), ...more];
        return all.slice(reading.current ? -4 * KEPT : -KEPT);
      });
    };
    const say = (entry: ServerLine) => {
      if (live) {
        live.push(entry);
        return;
      }
      waiting.push(entry);
      timer ??= setTimeout(flush, 80);
    };

    async function connected() {
      setAway(null);
      setJobs({});
      setBackupsChanged((n) => n + 1);
      live = [];
      waiting = [];
      void load();
      const recent = await on.recentLines(serverId).then(
        (found) => found.lines,
        () => [],
      );
      if (over || !live) return;
      setRows(rowsOf(joined(recent, live).slice(-KEPT)));
      live = null;
    }

    function hear({ topic, payload }: ConsoleEvent) {
      switch (topic) {
        case "geode://console-state": {
          const state = payload as { open: boolean; problem: string | null };
          if (state.open) void connected();
          else setAway(state.problem ?? "The connection was lost.");
          return;
        }
        case "geode://server-log":
          say(payload as ServerLine);
          return;
        case "geode://console-gap": {
          const { missed } = payload as { missed: number };
          say({
            serverId,
            line: `[Geode] ${missed} lines came too fast to be shown here.`,
            stream: "out",
          });
          return;
        }
        case "geode://server-started":
          isRunning(true);
          return;
        case "geode://server-exit":
          isRunning(false);
          return;
        case "geode://progress": {
          const job = payload as ProgressEvent;
          setJobs((was) => {
            const now = { ...was };
            if (job.done) delete now[job.id];
            else now[job.id] = job;
            return now;
          });
          // Its software is there now, or is not going to be.
          if (job.done && job.id === `server:${serverId}`) {
            void load();
            if (job.error) {
              toast({ kind: "error", title: "Could not install the server", body: job.error });
            }
          }
          // The other job whose answer comes this way only: asking for a
          // backup is answered before there is one.
          if (job.done && job.id === `server-backup:${serverId}`) {
            setBackupsChanged((n) => n + 1);
            toast(
              job.error
                ? { kind: "error", title: "Could not back up the server", body: job.error }
                : { kind: "success", title: "Backup made" },
            );
          }
        }
      }
    }

    void load();
    const listening = listen<ConsoleEvent>("geode://computer-console", ({ payload }) => {
      if (over) return;
      if (payload.computerId === computerId && payload.serverId === serverId) hear(payload);
    });
    // Not before anybody listens, or the first thing it says is lost.
    void listening.then(() => {
      if (over) return;
      computers
        .openConsole(computerId, serverId)
        .catch((e) => !over && setAway(errorMessage(e)));
    });
    return () => {
      over = true;
      clearTimeout(timer);
      void listening.then((stop) => {
        stop();
        void computers.closeConsole(computerId, serverId);
      });
    };
  }, [on, computerId, serverId, load, toast]);

  return { on, server, problem, away, rows, jobs, backupsChanged, reading, load };
}
