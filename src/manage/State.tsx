import clsx from "clsx";

import type { Question } from "./Ask";
import type { RemoteServer } from "./types";
import styles from "./manage.module.css";

/** Running or not, in a word and not only in a colour. */
export function State({
  server,
  going,
}: {
  server: RemoteServer;
  /** What it was asked to become and is not yet. */
  going?: boolean;
}) {
  const word =
    going !== undefined
      ? going
        ? "Starting"
        : "Stopping"
      : server.running
        ? "Running"
        : server.installed
          ? "Stopped"
          : "Not installed";
  return (
    <span className={clsx(styles.state, server.running && styles.stateOn)}>{word}</span>
  );
}

/** Asked because a thumb lands beside what it was meant for. */
export function stopQuestion(name: string, go: () => Promise<void>): Question {
  return {
    title: `Stop ${name}?`,
    body: "The world is saved first. Everybody who is playing on it is disconnected.",
    verb: "Stop",
    danger: true,
    go,
  };
}
