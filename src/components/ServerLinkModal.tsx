import { useState } from "react";
import { Loader2 } from "lucide-react";

import Modal from "./Modal";
import StatusNote from "./StatusNote";
import { api, errorMessage } from "../lib/api";
import { linkAddress, verificationLine } from "../lib/share";
import { useStore } from "../lib/store";
import type { Instance, JoinLink, JoinPreview } from "../lib/types";

/**
 * Where a joined instance gets its updates from, and the way to change it when
 * the server has moved or has a new password.
 *
 * The server is asked and named before anything is saved, because from then on
 * this instance takes its mods from whoever answers there.
 */
export default function ServerLinkModal({
  instance,
  joined,
  onClose,
}: {
  instance: Instance;
  joined: JoinLink;
  onClose: () => void;
}) {
  const refreshInstances = useStore((s) => s.refreshInstances);
  const toast = useStore((s) => s.toast);
  const [link, setLink] = useState("");
  const [found, setFound] = useState<JoinPreview | null>(null);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | null>(null);

  async function next() {
    if (busy || !link.trim()) return;
    setBusy(true);
    setError(null);
    try {
      if (!found) {
        setFound(await api.previewJoin({ link }));
      } else {
        await api.relinkJoinedInstance(instance.id, found.link);
        await refreshInstances();
        toast({ kind: "success", title: `${instance.name} is linked to ${found.address}` });
        onClose();
      }
    } catch (e) {
      setFound(null);
      setError(errorMessage(e));
    }
    setBusy(false);
  }

  return (
    <Modal
      title="Linked server"
      subtitle={`${instance.name} gets its updates from ${linkAddress(joined)} each time you press Play.`}
      onClose={onClose}
      width={480}
      footer={
        <>
          <button className="btn" onClick={onClose}>
            Cancel
          </button>
          <button
            className="btn btn-primary"
            onClick={() => void next()}
            disabled={!link.trim() || busy}
          >
            {busy && <Loader2 size={14} className="spin" />}
            {found ? "Change link" : "Look up"}
          </button>
        </>
      }
    >
      <div>
        <label className="label" htmlFor="server-link">
          New link
        </label>
        <input
          id="server-link"
          className="input"
          value={link}
          placeholder="Paste the link from the server's Share tab"
          readOnly={busy}
          onChange={(e) => {
            setLink(e.target.value);
            setFound(null);
            setError(null);
          }}
          onKeyDown={(e) => e.key === "Enter" && void next()}
        />
        <p className="hint">
          For when the server moved or its password changed. Your worlds, your own
          mods and your settings stay.
        </p>
      </div>
      {error && <StatusNote line={{ tone: "warn", title: "The link was not changed", detail: error }} />}
      {found && (
        <StatusNote
          line={{
            ...verificationLine(found.verified, false),
            title: `${found.info.name}, Minecraft ${found.info.mcVersion}, at ${found.address}`,
          }}
        />
      )}
    </Modal>
  );
}
