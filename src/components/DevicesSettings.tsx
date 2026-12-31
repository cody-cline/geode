import { useEffect, useRef, useState } from "react";
import { listen } from "@tauri-apps/api/event";
import clsx from "clsx";
import {
  AlertTriangle,
  Copy,
  Laptop,
  Loader2,
  Monitor,
  Smartphone,
  Trash2,
} from "lucide-react";

import Modal from "./Modal";
import StatusNote from "./StatusNote";
import { api, errorMessage } from "../lib/api";
import { relativeTime } from "../lib/format";
import { parsePort } from "../lib/share";
import type { StatusLine } from "../lib/share";
import { useStore } from "../lib/store";
import { peerLine } from "../lib/sync";
import type { SyncStatus } from "../lib/types";
import { managed } from "../manage/api";
import type { ManageStatus, PairedDevice, Pairing } from "../manage/types";

import settings from "../views/Settings.module.css";
import styles from "./DevicesSettings.module.css";

/** As the core asks for one, which refuses anything shorter. */
const MIN_PASSWORD = 8;

/** What the port and the router add up to, for the person who turned this on. */
function reachLine(status: ManageStatus): StatusLine {
  if (!status.listening) {
    return {
      tone: "bad",
      title: "Your devices cannot connect",
      detail: status.problem ?? "Geode is not listening yet.",
    };
  }
  if (status.router === "checking") {
    return {
      tone: "info",
      title: "Asking your router to open the port",
      detail: "Devices at home can connect already.",
    };
  }
  if (status.router === "open") {
    return {
      tone: "ok",
      title: "Your devices can connect from home and from outside",
      detail: status.outside
        ? `At home it is ${status.local ?? "not known"}, from outside ${status.outside}.`
        : "Your router opened the port.",
    };
  }
  const here = status.local?.replace(/:\d+$/, "") ?? "this computer";
  return {
    tone: "warn",
    title: "Your router did not open the port",
    detail: `Devices at home can connect. To connect from outside, forward TCP port ${status.port} to ${here} in the router's settings.`,
  };
}

/** A paired device again is a new one here, so that pairing it is noticed. */
const paired = (d: PairedDevice) => `${d.id} ${d.addedAt}`;

/** Who may manage this computer's servers from somewhere else. */
export default function DevicesSettings() {
  const reportError = useStore((s) => s.reportError);
  const all = useStore((s) => s.computers);
  // A host has no instances to keep the same.
  const computers = all.filter((computer) => !computer.host);
  const [status, setStatus] = useState<ManageStatus | null>(null);
  const [failed, setFailed] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  /** The password being typed, or null while none is asked for. */
  const [password, setPassword] = useState<string | null>(null);
  const [port, setPort] = useState<string | null>(null);
  const [pairing, setPairing] = useState(false);
  const [removing, setRemoving] = useState<PairedDevice | null>(null);

  function load() {
    managed.status().then(
      (now) => {
        setStatus(now);
        setFailed(null);
      },
      (e) => setFailed(errorMessage(e)),
    );
  }

  useEffect(() => {
    load();
    const heard = listen<ManageStatus>("geode://manage-status", ({ payload }) =>
      setStatus(payload),
    );
    return () => void heard.then((stop) => stop());
  }, []);

  async function change(what: Parameters<typeof managed.set>[0], title: string) {
    setBusy(true);
    try {
      setStatus(await managed.set(what));
      setPassword(null);
      setPort(null);
    } catch (e) {
      reportError(title, e);
    } finally {
      setBusy(false);
    }
  }

  if (!status) {
    return failed ? (
      <div className={settings.form}>
        <p className={settings.checkBad}>
          <AlertTriangle size={13} />
          <span>Could not read which devices are paired. {failed}</span>
        </p>
        <button className="btn btn-sm" style={{ alignSelf: "flex-start" }} onClick={load}>
          Try again
        </button>
      </div>
    ) : (
      <div className={settings.loading}>
        <Loader2 size={16} className="spin" />
      </div>
    );
  }

  const typedPort = port === null ? status.port : parsePort(port);
  const choosing = password !== null;

  return (
    <div className={settings.form}>
      <section className={settings.section}>
        <h2 className={settings.sectionTitle}>Managing this computer</h2>
        <label className={settings.toggleRow}>
          <input
            type="checkbox"
            checked={status.enabled}
            disabled={busy}
            onChange={(e) => {
              if (e.target.checked && !status.hasPassword) setPassword("");
              else void change({ enabled: e.target.checked }, "Could not change this");
            }}
          />
          <span>
            <strong>Let my other devices manage this computer</strong>
            <span className={settings.toggleHint}>
              Start, stop and watch the servers here from a laptop with Geode or from the phone
              app, at home or away. Only a device you paired can connect, and everything is
              encrypted. Geode has to be running here.
            </span>
          </span>
        </label>

        {choosing && (
          <form
            className={settings.field}
            onSubmit={(e) => {
              e.preventDefault();
              if (password.length < MIN_PASSWORD) return;
              void change(
                status.hasPassword ? { password } : { enabled: true, password },
                "Could not save the password",
              );
            }}
          >
            <label className="label" htmlFor="manage-password">
              {status.hasPassword ? "New password" : "Choose a password"}
            </label>
            <input
              id="manage-password"
              className="input"
              type="password"
              autoComplete="new-password"
              autoFocus
              value={password}
              onChange={(e) => setPassword(e.target.value)}
            />
            <p className="hint">
              At least {MIN_PASSWORD} characters. Each device asks for it once, when you pair it.
              {status.hasPassword && " Devices that are paired already stay paired."}
            </p>
            <div className={settings.inlineRow} style={{ marginTop: 10 }}>
              <button
                className="btn btn-primary"
                disabled={busy || password.length < MIN_PASSWORD}
              >
                {busy && <Loader2 size={13} className="spin" />}
                {status.hasPassword ? "Save password" : "Turn on"}
              </button>
              <button type="button" className="btn" onClick={() => setPassword(null)}>
                Cancel
              </button>
            </div>
          </form>
        )}

        {status.enabled && (
          <>
            <StatusNote
              line={reachLine(status)}
              busy={status.listening && status.router === "checking"}
            />
            <form
              className={settings.field}
              onSubmit={(e) => {
                e.preventDefault();
                if (typedPort !== null) void change({ port: typedPort }, "Could not change the port");
              }}
            >
              <label className="label" htmlFor="manage-port">
                Port
              </label>
              <div className={settings.inlineRow}>
                <input
                  id="manage-port"
                  className="input"
                  style={{ width: 110 }}
                  inputMode="numeric"
                  value={port ?? String(status.port)}
                  onChange={(e) => setPort(e.target.value)}
                />
                {port !== null && port !== String(status.port) && (
                  <button className="btn" disabled={busy || typedPort === null}>
                    Change port
                  </button>
                )}
              </div>
              {typedPort === null ? (
                <p className={settings.checkBad}>
                  <AlertTriangle size={13} />
                  <span>A whole number from 1024 to 65535.</span>
                </p>
              ) : (
                <p className="hint">
                  Paired devices look for this computer on this port. If you change it, pair each
                  of them again.
                </p>
              )}
            </form>
          </>
        )}
        {status.hasPassword && !choosing && (
          <button
            className="btn btn-sm"
            style={{ alignSelf: "flex-start" }}
            onClick={() => setPassword("")}
          >
            Change password
          </button>
        )}
      </section>

      <section className={settings.section}>
        <div className={settings.sectionHead}>
          <h2 className={settings.sectionTitle}>Paired devices</h2>
          <button
            className="btn btn-sm btn-primary"
            onClick={() => setPairing(true)}
            disabled={!status.enabled || !status.listening}
            title={status.enabled ? undefined : "Turn this on first"}
          >
            Pair a device
          </button>
        </div>
        {status.devices.length === 0 ? (
          <p className="hint">None yet.</p>
        ) : (
          <div className={settings.accountList}>
            {status.devices.map((device) => (
              <div
                key={device.id}
                className={clsx(settings.accountRow, styles.withSwitch)}
                data-menu
              >
                {device.kind === "phone" ? <Smartphone size={16} /> : <Laptop size={16} />}
                <span className={settings.accountText}>
                  {device.name}
                  <span className={settings.accountKind}>
                    {device.connected
                      ? "Connected now"
                      : device.lastSeen
                        ? `Last used ${relativeTime(device.lastSeen)}`
                        : `Paired ${relativeTime(device.addedAt)}, not used yet`}
                  </span>
                </span>
                <button className="btn btn-sm" onClick={() => setRemoving(device)}>
                  <Trash2 size={13} />
                  Remove
                </button>
                {device.kind === "computer" && (
                  <SameInstances id={device.id} name={device.name} turn={api.syncAllow} />
                )}
              </div>
            ))}
          </div>
        )}
        <p className="hint">
          A paired device can do everything here that a server&apos;s own page can. Remove one that
          is lost or sold.
        </p>
      </section>

      {computers.length > 0 && (
        <section className={settings.section}>
          <h2 className={settings.sectionTitle}>Computers you manage from here</h2>
          <div className={settings.accountList}>
            {computers.map((computer) => (
              <div key={computer.id} className={clsx(settings.accountRow, styles.withSwitch)}>
                <Monitor size={16} />
                <span className={settings.accountText}>{computer.name}</span>
                <SameInstances id={computer.id} name={computer.name} turn={api.syncWith} />
              </div>
            ))}
          </div>
        </section>
      )}

      {pairing && (
        <PairDevice
          devices={status.devices}
          taken={status.pairing}
          onClose={() => setPairing(false)}
        />
      )}
      {removing && (
        <RemoveDevice device={removing} onRemoved={setStatus} onClose={() => setRemoving(null)} />
      )}
    </div>
  );
}

/** This end's switch for having the same instances here and on that computer. */
function SameInstances({
  id,
  name,
  turn,
}: {
  id: string;
  name: string;
  turn: (id: string, on: boolean) => Promise<SyncStatus>;
}) {
  const sync = useStore((s) => s.sync);
  const setSync = useStore((s) => s.setSync);
  const reportError = useStore((s) => s.reportError);
  const [busy, setBusy] = useState(false);
  const peer = sync.peers.find((p) => p.id === id);

  async function change(on: boolean) {
    setBusy(true);
    try {
      setSync(await turn(id, on));
    } catch (e) {
      reportError("Could not change this", e);
    } finally {
      setBusy(false);
    }
  }

  return (
    <div className={styles.same}>
      <label className={settings.toggleRow}>
        <input
          type="checkbox"
          checked={peer?.on ?? false}
          disabled={busy}
          onChange={(e) => void change(e.target.checked)}
        />
        <span>
          <strong>Same instances on both computers</strong>
          <span className={settings.toggleHint}>
            Both show the same instances, with their worlds, mods and settings. Memory, Java and
            graphics settings stay each computer&apos;s own. It has to be turned on here and on{" "}
            {name}.
          </span>
        </span>
      </label>
      {peer?.on && <p className={styles.peer}>{peerLine(peer, sync.instances)}</p>}
    </div>
  );
}

/** The picture and the link, for as long as this is open and they are good. */
function PairDevice({
  devices,
  taken,
  onClose,
}: {
  devices: PairedDevice[];
  /** Whether the code is still taken, which wrong tries end before its time. */
  taken: boolean;
  onClose: () => void;
}) {
  const toast = useStore((s) => s.toast);
  const reportError = useStore((s) => s.reportError);
  const [open, setOpen] = useState<Pairing | null>(null);
  const [now, setNow] = useState(Date.now());
  const before = useRef(new Set(devices.map(paired)));
  const wasTaken = useRef(false);
  const [spent, setSpent] = useState(false);
  useEffect(() => {
    setSpent(wasTaken.current && !taken);
    wasTaken.current = taken;
  }, [taken]);

  function begin() {
    setOpen(null);
    managed.pair().then(
      (made) => {
        setOpen(made);
        setNow(Date.now());
      },
      (e) => {
        reportError("Could not make a code", e);
        onClose();
      },
    );
  }

  useEffect(() => {
    begin();
    const tick = setInterval(() => setNow(Date.now()), 1000);
    return () => {
      clearInterval(tick);
      managed.stopPairing().catch(() => {});
    };
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const added = devices.find((d) => !before.current.has(paired(d)));
  useEffect(() => {
    if (!added) return;
    toast({ kind: "success", title: `${added.name} is paired` });
    onClose();
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [added?.id]);

  async function copy(link: string) {
    try {
      await navigator.clipboard.writeText(link);
      toast({ kind: "success", title: "Link copied" });
    } catch (e) {
      reportError("Could not reach the clipboard", e);
    }
  }

  const left = open ? Math.floor((Date.parse(open.expiresAt) - now) / 1000) : 0;
  const good = open !== null && left > 0 && !spent;

  return (
    <Modal
      title="Pair a device"
      onClose={onClose}
      width={460}
      footer={
        <>
          <button className="btn" onClick={begin} disabled={open === null}>
            New code
          </button>
          <button
            className="btn btn-primary"
            onClick={() => open && void copy(open.link)}
            disabled={!good}
          >
            <Copy size={14} />
            Copy link
          </button>
        </>
      }
    >
      <div className={styles.pair}>
        {good ? (
          <img
            className={styles.code}
            src={`data:image/svg+xml,${encodeURIComponent(open.qr)}`}
            alt="The code for a phone to scan"
          />
        ) : (
          <div className={styles.code}>
            {open === null ? <Loader2 size={20} className="spin" /> : "This code no longer works."}
          </div>
        )}
        <p>
          <strong>On a phone</strong>, open the Geode app and scan this.
        </p>
        <p>
          <strong>On a laptop</strong>, copy the link, open Geode there, and paste it under
          Servers, Add a computer.
        </p>
        <p className="hint">
          {good
            ? `Good for one device and another ${Math.floor(left / 60)}:${String(left % 60).padStart(2, "0")}. The device asks for your password too.`
            : "Press New code for another one."}
        </p>
      </div>
    </Modal>
  );
}

function RemoveDevice({
  device,
  onRemoved,
  onClose,
}: {
  device: PairedDevice;
  onRemoved: (status: ManageStatus) => void;
  onClose: () => void;
}) {
  const reportError = useStore((s) => s.reportError);

  async function remove() {
    try {
      onRemoved(await managed.removeDevice(device.id));
    } catch (e) {
      reportError(`Could not remove ${device.name}`, e);
    }
    onClose();
  }

  return (
    <Modal
      title={`Remove ${device.name}?`}
      onClose={onClose}
      width={420}
      footer={
        <>
          <button className="btn" onClick={onClose}>
            Cancel
          </button>
          <button className="btn btn-danger" onClick={() => void remove()}>
            Remove
          </button>
        </>
      }
    >
      <p>It is cut off at once, and gets back in only if you pair it again.</p>
    </Modal>
  );
}
