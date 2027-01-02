import { useState } from "react";

import Modal from "./Modal";
import { RefusedRows, setHomeAllowed } from "./HomeNetwork";
import { api } from "../lib/api";
import { useStore } from "../lib/store";
import type { Refused, Server } from "../lib/types";

/**
 * Asked when a server's page is opened after Geode kept it from something on
 * the home network, because all the game says of that is that it could not
 * connect. Once for each address: after that they are in the server's Settings.
 */
export default function RefusedModal({
  server,
  refused,
  onClose,
}: {
  server: Server;
  refused: Refused[];
  onClose: () => void;
}) {
  const patchConfig = useStore((s) => s.patchConfig);
  const reportError = useStore((s) => s.reportError);
  const [never, setNever] = useState(false);
  const [busy, setBusy] = useState(false);
  const allowed = server.settings.homeAllowed ?? [];
  const left = refused.filter(({ to }) => !allowed.includes(to));

  function close() {
    api.serverRefusedSeen(server.id).catch(() => {});
    if (never) {
      patchConfig({ askAboutRefused: false }).catch((e) => reportError("Could not save settings", e));
    }
    onClose();
  }

  async function allow(to: string) {
    setBusy(true);
    const done = await setHomeAllowed(server, [...allowed, to]);
    setBusy(false);
    if (done && left.length === 1) close();
  }

  return (
    <Modal
      title="A connection was blocked"
      subtitle={`${server.name} tried to connect to ${left.length === 1 ? "a device" : "devices"} on your network, and Geode stopped it. If a mod is not working, this can be why.`}
      onClose={close}
      width={480}
      footer={
        <>
          <label style={{ display: "flex", alignItems: "center", gap: 8, marginRight: "auto", fontSize: 12.5 }}>
            <input type="checkbox" checked={never} onChange={(e) => setNever(e.target.checked)} />
            Never show this again
          </label>
          <button className="btn" onClick={close}>
            Not now
          </button>
        </>
      }
    >
      <RefusedRows refused={left} busy={busy} onAllow={(to) => void allow(to)} />
      <p className="hint">
        Allow only what you recognise, such as a database or a page you run
        yourself. You can change this later in this server&apos;s Settings, under
        Home network.
      </p>
    </Modal>
  );
}
