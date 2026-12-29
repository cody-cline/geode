import { useCallback, useEffect, useState } from "react";
import { ArchiveRestore, Loader2, Plus, Trash2 } from "lucide-react";

import { errorMessage } from "../lib/api";
import { fileSize, relativeTime } from "../lib/format";
import { useStore } from "../lib/store";
import type { BackupInfo } from "../lib/types";
import type { serversOn } from "./api";
import { Ask, type Question } from "./Ask";
import { Trouble } from "./Trouble";
import type { RemoteServer } from "./types";
import styles from "./manage.module.css";

export function BackupsTab({
  computerId,
  on,
  server,
  making,
  restoring,
  changed,
}: {
  computerId: string;
  on: ReturnType<typeof serversOn>;
  server: RemoteServer;
  /** Whether that computer is making one, or putting one back. */
  making: boolean;
  restoring: boolean;
  /** Another number each time the list may be another one. */
  changed: number;
}) {
  const reportError = useStore((s) => s.reportError);
  const toast = useStore((s) => s.toast);
  const [items, setItems] = useState<BackupInfo[] | null>(null);
  const [problem, setProblem] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [asking, setAsking] = useState<Question | null>(null);

  const load = useCallback(async () => {
    try {
      setItems(await on.backups(server.id));
      setProblem(null);
    } catch (e) {
      setProblem(errorMessage(e));
    }
  }, [on, server.id]);

  useEffect(() => {
    void load();
  }, [load, changed]);

  /** The list itself comes when the backup is there, through `changed`. */
  async function make() {
    setBusy(true);
    try {
      await on.backUp(server.id);
    } catch (e) {
      reportError("Could not back up the server", e);
    } finally {
      setBusy(false);
    }
  }

  const restore = (backup: BackupInfo) =>
    setAsking({
      title: "Restore this backup?",
      body: `The server goes back to how it was ${relativeTime(backup.createdAt)}. Every file in the backup is written over what is there now, the world included. Files added since stay.`,
      verb: "Restore",
      danger: true,
      go: async () => {
        setBusy(true);
        try {
          await on.restore(server.id, backup.name);
          toast({ kind: "success", title: "Backup restored" });
        } catch (e) {
          reportError("Could not restore that backup", e);
        } finally {
          setBusy(false);
        }
      },
    });

  const remove = (backup: BackupInfo) =>
    setAsking({
      title: "Delete this backup?",
      body: `The one from ${relativeTime(backup.createdAt)}, ${fileSize(backup.size)}. It is kept nowhere else and cannot be got back. The server itself and its other backups stay as they are.`,
      verb: "Delete",
      danger: true,
      go: async () => {
        try {
          await on.deleteBackup(server.id, backup.name);
          await load();
          toast({ kind: "success", title: "Backup deleted" });
        } catch (e) {
          reportError("Could not delete that backup", e);
        }
      },
    });

  const occupied = busy || making || restoring;

  return (
    <>
      <button
        className="btn btn-primary"
        onClick={() => void make()}
        disabled={occupied}
        style={{ alignSelf: "flex-start" }}
      >
        {making ? <Loader2 size={15} className="spin" /> : <Plus size={15} />}
        {making ? "Backing up" : "Back up now"}
      </button>

      {problem ? (
        <Trouble computerId={computerId} why={problem} onRetry={() => void load()} />
      ) : items === null ? (
        <div className="skeleton" style={{ height: 120 }} />
      ) : items.length === 0 ? (
        <p className={styles.note}>
          No backups yet. A backup holds the world, the settings, the plugins'
          data and the lists of players.
        </p>
      ) : (
        <section className={styles.card}>
          <ul className={styles.rows}>
            {items.map((backup) => (
              <li key={backup.name} className={styles.row}>
                <span className={styles.rowText}>
                  <span className={styles.rowName}>
                    {new Date(backup.createdAt * 1000).toLocaleString([], {
                      dateStyle: "medium",
                      timeStyle: "short",
                    })}
                  </span>
                  <span className={styles.rowMeta}>
                    <span>{relativeTime(backup.createdAt)}</span>
                    <span>{fileSize(backup.size)}</span>
                  </span>
                </span>
                <button
                  className="btn btn-icon"
                  disabled={occupied || server.running}
                  onClick={() => restore(backup)}
                  title="Restore"
                  aria-label={`Restore the backup from ${relativeTime(backup.createdAt)}`}
                >
                  <ArchiveRestore size={15} />
                </button>
                <button
                  className="btn btn-ghost btn-icon"
                  disabled={occupied}
                  onClick={() => remove(backup)}
                  title="Delete"
                  aria-label={`Delete the backup from ${relativeTime(backup.createdAt)}`}
                >
                  <Trash2 size={15} />
                </button>
              </li>
            ))}
          </ul>
        </section>
      )}
      {server.running && items !== null && items.length > 0 && (
        <p className={styles.note}>Stop the server to restore a backup.</p>
      )}

      {asking && <Ask question={asking} onClose={() => setAsking(null)} />}
    </>
  );
}
