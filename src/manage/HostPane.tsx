import { useState, type ReactNode } from "react";
import { Loader2, Trash2 } from "lucide-react";

import { useStore } from "../lib/store";
import type { serversOn } from "./api";
import { Ask, type Question } from "./Ask";
import type { HostedSettings, RemoteServer } from "./types";
import styles from "./manage.module.css";

/**
 * What a server's own page has on a computer with Geode's window, for one on a
 * host, which has none: nobody can go there to change these.
 */
export function HostPane({
  on,
  hostName,
  server,
  onChanged,
  onDeleted,
  children,
}: {
  on: ReturnType<typeof serversOn>;
  hostName: string;
  server: RemoteServer;
  onChanged: () => Promise<void>;
  onDeleted: () => void;
  /** The rest of its settings, which go before the button that ends them. */
  children: ReactNode;
}) {
  const reportError = useStore((s) => s.reportError);
  const [memory, setMemory] = useState(String(server.settings.memoryMb));
  const [busy, setBusy] = useState(false);
  const [asking, setAsking] = useState<Question | null>(null);

  const wanted = /^\d+$/.test(memory) ? Number(memory) : 0;

  async function change(settings: Partial<HostedSettings>) {
    setBusy(true);
    try {
      await on.change(server.id, settings);
      await onChanged();
    } catch (e) {
      reportError("Could not change that setting", e);
    } finally {
      setBusy(false);
    }
  }

  const remove = () =>
    setAsking({
      title: `Delete ${server.name}?`,
      body: `Its world, its settings, its content and every backup of it on ${hostName} are deleted. There is no getting them back.`,
      verb: "Delete",
      danger: true,
      go: async () => {
        try {
          await on.remove(server.id);
          onDeleted();
        } catch (e) {
          reportError(`Could not delete ${server.name}`, e);
        }
      },
    });

  return (
    <>
      <section className={styles.hostPane}>
        <h2>On {hostName}</h2>
        <form
          className={styles.memory}
          onSubmit={(e) => {
            e.preventDefault();
            void change({ memoryMb: wanted });
          }}
        >
          <label className="label" htmlFor="host-memory">
            Memory (MB)
          </label>
          <input
            id="host-memory"
            className="input"
            type="number"
            min={512}
            step={512}
            value={memory}
            onChange={(e) => setMemory(e.target.value)}
          />
          <button
            className="btn"
            disabled={busy || wanted < 512 || wanted === server.settings.memoryMb}
          >
            {busy && <Loader2 size={14} className="spin" />}
            Save
          </button>
        </form>
        <p className={styles.note}>
          Used from its next start. {hostName} can hold a server to less.
        </p>
        <label className={styles.hostSwitch}>
          <input
            type="checkbox"
            checked={server.settings.startWithHost}
            disabled={busy}
            onChange={(e) => void change({ startWithHost: e.target.checked })}
          />
          Start it when {hostName} starts, such as after a power cut
        </label>
        <label className={styles.hostSwitch}>
          <input
            type="checkbox"
            checked={server.settings.autoRestart}
            disabled={busy}
            onChange={(e) => void change({ autoRestart: e.target.checked })}
          />
          Start it again when it crashes
        </label>
      </section>
      {children}
      <button
        className="btn btn-danger"
        style={{ alignSelf: "flex-start" }}
        disabled={busy || server.running}
        title={server.running ? "Stop the server before deleting it" : undefined}
        onClick={remove}
      >
        <Trash2 size={14} />
        Delete server
      </button>
      {asking && <Ask question={asking} onClose={() => setAsking(null)} />}
    </>
  );
}
