import { useEffect, useState } from "react";
import { Loader2, Plus, Trash2 } from "lucide-react";

import { api } from "../lib/api";
import { relativeTime } from "../lib/format";
import { homeAddress } from "../lib/homeNetwork";
import { useStore } from "../lib/store";
import type { Refused, Server } from "../lib/types";

import styles from "../views/ServerView.module.css";

/**
 * Save which devices at home a server may connect to, and say whether that was
 * done. Rust asks about a new one first, in a dialog of the system's own, so a
 * no comes back from here as an error like any other.
 */
export async function setHomeAllowed(server: Server, homeAllowed: string[]): Promise<boolean> {
  const { refreshServers, reportError } = useStore.getState();
  try {
    await api.updateServer(server.id, { settings: { ...server.settings, homeAllowed } });
    await refreshServers();
    return true;
  } catch (e) {
    reportError("The allowed addresses were not changed", e);
    return false;
  }
}

/** The addresses a server may connect to on the home network, and the last ones it was kept from. */
export default function HomeNetwork({ server }: { server: Server }) {
  const allowed = server.settings.homeAllowed ?? [];
  const [refused, setRefused] = useState<Refused[]>([]);
  const [typed, setTyped] = useState("");
  const [busy, setBusy] = useState(false);

  useEffect(() => {
    let cancelled = false;
    api
      .listServerRefused(server.id)
      .then((all) => !cancelled && setRefused(all))
      .catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [server.id, server.settings.homeAllowed]);

  async function change(to: string[]) {
    setBusy(true);
    const done = await setHomeAllowed(server, to);
    setBusy(false);
    return done;
  }

  const address = homeAddress(typed);
  async function add() {
    if (!address || busy) return;
    if (allowed.includes(address) || (await change([...allowed, address]))) setTyped("");
  }

  return (
    <>
      <p className={styles.pending} style={{ marginTop: 16 }}>
        Or allow only the addresses it needs. This counts right away, without a
        restart.
      </p>
      <div className={styles.rows} style={{ marginTop: 10 }}>
        {allowed.map((to) => (
          <div key={to} className={styles.row} data-menu>
            <span className={styles.rowName} style={{ flex: 1 }}>
              {to}
            </span>
            <button
              className={styles.rowRemove}
              onClick={() => void change(allowed.filter((one) => one !== to))}
              disabled={busy}
              title="Stop allowing this address"
              aria-label={`Stop allowing ${to}`}
            >
              <Trash2 size={14} />
            </button>
          </div>
        ))}
        <div style={{ display: "flex", gap: 8 }}>
          <input
            className="input"
            value={typed}
            placeholder="192.168.1.20:3306"
            aria-label="Address and port to allow"
            spellCheck={false}
            onChange={(e) => setTyped(e.target.value)}
            onKeyDown={(e) => e.key === "Enter" && void add()}
          />
          <button className="btn" onClick={() => void add()} disabled={!address || busy}>
            {busy ? <Loader2 size={13} className="spin" /> : <Plus size={13} />}
            Allow
          </button>
        </div>
      </div>
      {typed.trim() && !address && (
        <p className="hint">Type the device&apos;s address and the port, like 192.168.1.20:3306.</p>
      )}
      {refused.length > 0 && (
        <>
          <p className={styles.pending} style={{ marginTop: 16 }}>
            Blocked lately. If a mod is not working, one of these can be why.
          </p>
          <RefusedRows
            refused={refused}
            busy={busy}
            onAllow={(to) => void change([...allowed, to])}
          />
        </>
      )}
    </>
  );
}

/** What a server was kept from, each with the button that lets it through. */
export function RefusedRows({
  refused,
  busy,
  onAllow,
}: {
  refused: Refused[];
  busy: boolean;
  onAllow: (to: string) => void;
}) {
  return (
    <div className={styles.rows} style={{ marginTop: 10 }}>
      {refused.map(({ to, at }) => (
        <div key={to} className={styles.row} data-menu>
          <span className={styles.rowName} style={{ flex: 1 }}>
            {to}
          </span>
          <span className={styles.rowMeta}>{relativeTime(at)}</span>
          <button className="btn btn-sm" onClick={() => onAllow(to)} disabled={busy}>
            Allow
          </button>
        </div>
      ))}
    </div>
  );
}
