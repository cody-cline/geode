import { useState } from "react";
import { Download, ExternalLink, Loader2 } from "lucide-react";
import { openUrl } from "@tauri-apps/plugin-opener";

import Modal from "./Modal";
import { api } from "../lib/api";
import { useStore } from "../lib/store";
import type { UpdateStatus } from "../lib/types";
import { RELEASES_URL, plainNotes, skippedToast } from "../lib/update";

import styles from "../views/Settings.module.css";

/**
 * A newer Geode, asked about once at each start.
 *
 * Closing it is "later". Skipping is for this one version and is the same
 * setting Settings → About has, which is where it can be taken back.
 */
export default function UpdateModal({
  status,
  onClose,
}: {
  status: UpdateStatus;
  onClose: () => void;
}) {
  const toast = useStore((s) => s.toast);
  const reportError = useStore((s) => s.reportError);
  const patchConfig = useStore((s) => s.patchConfig);
  const [installing, setInstalling] = useState(false);
  const notes = plainNotes(status.notes);

  async function install() {
    setInstalling(true);
    try {
      // Ends in a restart, so nothing after it runs unless it did not happen.
      await api.installUpdate();
    } catch (e) {
      reportError("Could not install the update", e);
    }
    onClose();
  }

  async function skip() {
    const version = status.available!;
    onClose();
    try {
      await patchConfig({ skippedUpdate: version });
      toast({ kind: "info", ...skippedToast(version) });
    } catch (e) {
      reportError("Could not save that", e);
    }
  }

  return (
    <Modal
      title={`Geode ${status.available} is out`}
      subtitle={`You have ${status.current}.`}
      // It is about to restart, and closing this would not stop that.
      onClose={installing ? () => {} : onClose}
      width={480}
      footer={
        <>
          <button className="btn" onClick={() => void skip()} disabled={installing}>
            Skip this version
          </button>
          <button className="btn" onClick={onClose} disabled={installing}>
            Later
          </button>
          {status.configured ? (
            <button
              className="btn btn-primary"
              // It comes up by itself, so an Enter meant for something else
              // must not be what replaces Geode.
              data-enter="never"
              onClick={() => void install()}
              disabled={installing || Boolean(status.blocked)}
            >
              {installing ? <Loader2 size={14} className="spin" /> : <Download size={14} />}
              {installing ? "Installing…" : "Install and restart"}
            </button>
          ) : (
            <button
              className="btn btn-primary"
              data-enter="never"
              onClick={() => {
                void openUrl(RELEASES_URL);
                onClose();
              }}
            >
              <ExternalLink size={14} />
              Open the download page
            </button>
          )}
        </>
      }
    >
      <p className={styles.releaseNotes}>{notes || "What changed is on its release page."}</p>
      {status.blocked && <p className="hint">{status.blocked}</p>}
    </Modal>
  );
}
